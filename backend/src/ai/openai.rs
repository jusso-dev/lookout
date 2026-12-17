//! OpenAI-compatible chat completions (`POST {base_url}/chat/completions`).
//! Works with hosted APIs and local servers such as Ollama, vLLM and
//! llama.cpp.
//!
//! The client comes from the SSRF-guarded constructor, never follows
//! redirects (they could carry the key elsewhere), sends nothing but the
//! request below and the key, and retries 429 and 5xx a bounded number of
//! times. Errors never include the key, the prompt or the URL.

use std::time::Duration;

use futures_util::future::BoxFuture;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::{AiError, ChangeAnalyser, ChatRequest, Completion};
use crate::config::{AiConfig, Secret};
use crate::fetch::retry::{RetryPolicy, is_retryable_status, parse_retry_after};
use crate::net::client::find_blocked;
use crate::net::{ClientOptions, GuardedClient, SsrfPolicy};

const ATTEMPTS: u32 = 3;
/// Replies bigger than this are refused rather than parsed.
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

pub struct OpenAiCompatible {
    client: GuardedClient,
    endpoint: Url,
    model: String,
    api_key: Option<Secret>,
    retry: RetryPolicy,
}

impl OpenAiCompatible {
    pub fn new(config: &AiConfig, ssrf: SsrfPolicy, user_agent: &str) -> Result<Self, String> {
        let base = config
            .base_url
            .as_ref()
            .ok_or("LOOKOUT_AI_BASE_URL is not set")?;
        let client = GuardedClient::new(
            &ClientOptions {
                timeout: config.timeout,
                max_redirects: 0,
                user_agent: user_agent.to_owned(),
            },
            ssrf,
        )
        .map_err(|e| format!("could not build the AI client: {e}"))?;
        let mut endpoint = base.clone();
        endpoint
            .path_segments_mut()
            .map_err(|()| "LOOKOUT_AI_BASE_URL cannot be a base")?
            .pop_if_empty()
            .extend(["chat", "completions"]);
        Ok(Self {
            client,
            endpoint,
            model: config.model.clone(),
            api_key: config.api_key.clone(),
            retry: RetryPolicy {
                attempts: ATTEMPTS,
                base: Duration::from_secs(1),
                budget: Duration::from_secs(20),
            },
        })
    }

    /// Request body. `response_format` asks for schema-constrained JSON;
    /// servers that ignore it still get the schema in the prompt, and the
    /// reply is validated either way.
    fn body(&self, request: &ChatRequest) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": request.system() },
                { "role": "user", "content": request.user() },
            ],
            "temperature": 0,
            "max_tokens": request.max_tokens(),
            "stream": false,
        });
        if let Some(schema) = request.schema() {
            let name = request.schema_name().unwrap_or("response");
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": { "name": name, "strict": true, "schema": schema },
            });
        }
        body
    }

    async fn attempt(&self, body: &Value) -> Result<Completion, (AiError, Option<Duration>)> {
        let mut request = self
            .client
            .request(Method::POST, self.endpoint.clone())
            .map_err(|blocked| (AiError::Blocked(blocked.to_string()), None))?
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
        if let Some(key) = &self.api_key {
            request = request.header(AUTHORIZATION, format!("Bearer {}", key.expose()));
        }
        let mut response = request.send().await.map_err(|e| (transport(&e), None))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| parse_retry_after(v, std::time::SystemTime::now()));
            let err = if status == StatusCode::TOO_MANY_REQUESTS {
                AiError::RateLimited
            } else {
                AiError::Http(status.as_u16())
            };
            return Err((err, retry_after));
        }
        let too_large = || (AiError::BadResponse("reply too large".into()), None);
        if response
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
        {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| (transport(&e), None))? {
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        parse(&bytes).map_err(|e| (e, None))
    }
}

fn retryable(err: &AiError) -> bool {
    match err {
        AiError::RateLimited | AiError::Timeout | AiError::Transport(_) => true,
        AiError::Http(status) => StatusCode::from_u16(*status).is_ok_and(is_retryable_status),
        _ => false,
    }
}

impl ChangeAnalyser for OpenAiCompatible {
    fn name(&self) -> &'static str {
        "openai-compatible"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn complete<'a>(
        &'a self,
        request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<Completion, AiError>> {
        Box::pin(async move {
            let body = self.body(request);
            let mut waited = Duration::ZERO;
            let mut attempt = 1;
            loop {
                let (err, retry_after) = match self.attempt(&body).await {
                    Ok(completion) => return Ok(completion),
                    Err(failed) => failed,
                };
                let delay = retryable(&err)
                    .then(|| self.retry.next_delay(attempt, retry_after, waited))
                    .flatten();
                let Some(delay) = delay else { return Err(err) };
                tracing::debug!(attempt, error = %err, "AI request failed; retrying");
                tokio::time::sleep(delay).await;
                waited += delay;
                attempt += 1;
            }
        })
    }
}

/// Only the root cause: reqwest's own message includes the URL.
fn transport(err: &reqwest::Error) -> AiError {
    if let Some(blocked) = find_blocked(err) {
        return AiError::Blocked(blocked.to_string());
    }
    if err.is_timeout() {
        return AiError::Timeout;
    }
    if err.is_redirect() {
        return AiError::Transport(
            "provider redirected; set LOOKOUT_AI_BASE_URL to the final URL".into(),
        );
    }
    let mut cause: &dyn std::error::Error = err;
    while let Some(next) = cause.source() {
        cause = next;
    }
    AiError::Transport(cause.to_string())
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
    refusal: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    prompt_tokens: Option<u32>,
    completion_tokens: Option<u32>,
}

/// A refusal or a missing message is an empty reply, which the validators
/// turn into "no summary" or "uncertain: bad output".
fn parse(bytes: &[u8]) -> Result<Completion, AiError> {
    let response: Response = serde_json::from_slice(bytes)
        .map_err(|_| AiError::BadResponse("not chat completion JSON".into()))?;
    let message = response.choices.into_iter().next().and_then(|c| c.message);
    let text = match message {
        Some(Message {
            content: Some(text),
            refusal: None,
        }) => text,
        _ => String::new(),
    };
    let usage = response.usage;
    Ok(Completion {
        text,
        tokens_in: usage.as_ref().and_then(|u| u.prompt_tokens),
        tokens_out: usage.as_ref().and_then(|u| u.completion_tokens),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_completion_and_usage() {
        let c = parse(
            br#"{"choices":[{"message":{"role":"assistant","content":"Hi."}}],
                "usage":{"prompt_tokens":12,"completion_tokens":3}}"#,
        )
        .unwrap();
        assert_eq!(c.text, "Hi.");
        assert_eq!((c.tokens_in, c.tokens_out), (Some(12), Some(3)));
    }

    #[test]
    fn refusals_and_empty_choices_are_empty_text() {
        for body in [
            br#"{"choices":[{"message":{"content":null,"refusal":"I can't help"}}]}"#.as_slice(),
            br#"{"choices":[]}"#,
            br#"{"choices":[{}]}"#,
        ] {
            assert_eq!(parse(body).unwrap().text, "");
        }
        assert!(matches!(parse(b"<html>"), Err(AiError::BadResponse(_))));
    }

    #[test]
    fn endpoint_keeps_the_base_path() {
        for base in ["https://api.example.com/v1", "https://api.example.com/v1/"] {
            let config = AiConfig {
                base_url: Some(Url::parse(base).unwrap()),
                model: "m".into(),
                ..AiConfig::default()
            };
            let client = OpenAiCompatible::new(&config, SsrfPolicy::default(), "ua").unwrap();
            assert_eq!(
                client.endpoint.as_str(),
                "https://api.example.com/v1/chat/completions"
            );
        }
    }

    #[test]
    fn only_rate_limits_server_errors_and_transport_retry() {
        assert!(retryable(&AiError::RateLimited));
        assert!(retryable(&AiError::Http(503)));
        assert!(retryable(&AiError::Timeout));
        assert!(!retryable(&AiError::Http(401)));
        assert!(!retryable(&AiError::Http(400)));
        assert!(!retryable(&AiError::Blocked("x".into())));
        assert!(!retryable(&AiError::BadResponse("x".into())));
    }
}
