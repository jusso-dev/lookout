//! Optional AI change analysis (Epic 5): a plain-words summary and an
//! advisory verdict for each change.
//!
//! AI output is advisory. It is stored beside a change and never feeds
//! severity, signals or alerting, and it runs after the change has committed
//! (see [`runner`]), so a slow, failing or manipulated model cannot delay or
//! hide an alert. Only redacted diffs and short excerpts leave the instance:
//! [`redact::Redacted`] is the only way to build a provider request.
//! `docs/ai.md` lists exactly what is sent.

pub mod eval;
pub mod mock;
pub mod openai;
pub mod output;
pub mod redact;
pub mod runner;
pub mod selectors;

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::{Value, json};

use crate::config::{AiConfig, AiProvider};
use crate::net::SsrfPolicy;
use crate::signals::{Severity, Signal};
pub use output::{Classification, SelectorSuggestion, Verdict};
use redact::Redacted;
pub use selectors::{ValidatedSuggestion, ValidationReport};

/// Stored with every result. Bump when any prompt file changes.
pub const PROMPT_VERSION: &str = "v1";
const SUMMARISE_PROMPT: &str = include_str!("prompts/v1/summarise.txt");
const CLASSIFY_PROMPT: &str = include_str!("prompts/v1/classify.txt");
const SUGGEST_SELECTORS_PROMPT: &str = include_str!("prompts/v1/suggest_selectors.txt");
const SUMMARY_MAX_TOKENS: u32 = 200;
const CLASSIFY_MAX_TOKENS: u32 = 400;
const SUGGEST_SELECTORS_MAX_TOKENS: u32 = 400;

/// One versioned bundle of system prompts, used at runtime and by the eval
/// runner to compare prompt versions side by side.
#[derive(Debug, Clone, Copy)]
pub struct PromptSet {
    pub version: &'static str,
    pub summarise: &'static str,
    pub classify: &'static str,
    pub suggest_selectors: &'static str,
}

/// Every registered prompt version, oldest first.
pub const PROMPT_SETS: &[PromptSet] = &[PromptSet {
    version: "v1",
    summarise: SUMMARISE_PROMPT,
    classify: CLASSIFY_PROMPT,
    suggest_selectors: SUGGEST_SELECTORS_PROMPT,
}];

/// Look up a prompt version by name (for example `"v1"`).
pub fn prompt_set(version: &str) -> Option<&'static PromptSet> {
    PROMPT_SETS.iter().find(|p| p.version == version)
}

/// What a provider may see of a change, before redaction.
#[derive(Debug, Clone, Copy)]
pub struct DiffInput<'a> {
    /// Sent without its query string or fragment.
    pub url: &'a str,
    pub diff: &'a str,
    pub signals: &'a [Signal],
    pub severity: Severity,
}

/// What a provider may see when suggesting ignore selectors, before redaction.
#[derive(Debug, Clone, Copy)]
pub struct SelectorOutlineInput<'a> {
    /// Sent without its query string or fragment.
    pub url: &'a str,
    pub existing_ignore_selectors: &'a [String],
    pub dom_outline: &'a str,
    pub outline_truncated: bool,
}

/// One chat request. Only built from [`Redacted`] input, inside this module.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    system: &'static str,
    user: String,
    max_tokens: u32,
    schema: Option<(&'static str, Value)>,
}

impl ChatRequest {
    fn new(system: &'static str, input: &Redacted, max_tokens: u32) -> Self {
        Self {
            system,
            user: input.as_str().to_owned(),
            max_tokens,
            schema: None,
        }
    }

    /// Fixed instructions (one of the versioned prompt files).
    pub fn system(&self) -> &str {
        self.system
    }

    /// The redacted, delimited data block.
    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn max_tokens(&self) -> u32 {
        self.max_tokens
    }

    /// JSON schema the reply must follow, for structured-output requests.
    pub fn schema(&self) -> Option<&Value> {
        self.schema.as_ref().map(|(_, v)| v)
    }

    /// Name of the JSON schema, when structured output is requested.
    pub fn schema_name(&self) -> Option<&'static str> {
        self.schema.as_ref().map(|(name, _)| *name)
    }
}

/// A provider's raw reply.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Completion {
    pub text: String,
    pub tokens_in: Option<u32>,
    pub tokens_out: Option<u32>,
}

/// A validated result plus what it cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysed<T> {
    pub value: T,
    pub tokens_in: Option<u32>,
    pub tokens_out: Option<u32>,
    pub latency: Duration,
}

/// Why a provider call failed. Messages are short and safe to store: they
/// never contain the key, the prompt or the provider URL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AiError {
    #[error("AI analysis is not configured")]
    Disabled,
    #[error("{0}")]
    Blocked(String),
    #[error("provider timed out")]
    Timeout,
    #[error("provider rate limited the request (HTTP 429)")]
    RateLimited,
    #[error("provider returned HTTP {0}")]
    Http(u16),
    #[error("could not reach provider: {0}")]
    Transport(String),
    #[error("provider reply was not a chat completion: {0}")]
    BadResponse(String),
}

/// A model provider. Implementations only move text: prompts are built and
/// replies validated by the provided methods, the same way for every one.
pub trait ChangeAnalyser: Send + Sync {
    /// Provider kind, for logs and `/api/v1/ai/status`.
    fn name(&self) -> &'static str;
    /// Model name, stored with each result.
    fn model(&self) -> &str;
    /// Send one chat request.
    fn complete<'a>(
        &'a self,
        request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<Completion, AiError>>;

    /// One or two plain sentences, or `None` when the reply failed validation.
    fn summarise<'a>(
        &'a self,
        input: &'a Redacted,
    ) -> BoxFuture<'a, Result<Analysed<Option<String>>, AiError>> {
        let request = ChatRequest::new(SUMMARISE_PROMPT, input, SUMMARY_MAX_TOKENS);
        Box::pin(async move { timed(self.complete(&request), output::summary).await })
    }

    /// A verdict with confidence and reasons. Invalid replies become
    /// [`Verdict::Uncertain`] with the reason "bad output".
    fn classify<'a>(
        &'a self,
        input: &'a Redacted,
    ) -> BoxFuture<'a, Result<Analysed<Classification>, AiError>> {
        self.classify_with_prompt(input, CLASSIFY_PROMPT)
    }

    /// Classify with a specific registered system prompt (used by the eval
    /// runner to compare prompt versions).
    fn classify_with_prompt<'a>(
        &'a self,
        input: &'a Redacted,
        prompt: &'static str,
    ) -> BoxFuture<'a, Result<Analysed<Classification>, AiError>> {
        let mut request = ChatRequest::new(prompt, input, CLASSIFY_MAX_TOKENS);
        request.schema = Some(("classification", classification_schema()));
        Box::pin(async move { timed(self.complete(&request), output::classification).await })
    }

    /// Suggest narrow CSS ignore selectors from a redacted DOM outline of
    /// changed regions. Callers must validate every returned suggestion
    /// against the real HTML document with [`selectors::validate_suggestions`].
    fn suggest_ignore_selectors<'a>(
        &'a self,
        input: &'a Redacted,
    ) -> BoxFuture<'a, Result<Analysed<Vec<SelectorSuggestion>>, AiError>> {
        let mut request = ChatRequest::new(
            SUGGEST_SELECTORS_PROMPT,
            input,
            SUGGEST_SELECTORS_MAX_TOKENS,
        );
        request.schema = Some(("selector_suggestions", selector_suggestions_schema()));
        Box::pin(async move { timed(self.complete(&request), output::selector_suggestions).await })
    }
}

async fn timed<T>(
    call: BoxFuture<'_, Result<Completion, AiError>>,
    validate: fn(&str) -> T,
) -> Result<Analysed<T>, AiError> {
    let started = Instant::now();
    let completion = call.await?;
    Ok(Analysed {
        value: validate(&completion.text),
        tokens_in: completion.tokens_in,
        tokens_out: completion.tokens_out,
        latency: started.elapsed(),
    })
}

/// The JSON schema `classify` asks for (and [`output::classification`]
/// enforces, whether or not the provider honoured it).
pub fn classification_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "verdict": { "type": "string", "enum": Verdict::ALL.map(Verdict::as_str) },
            "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
            "reasons": {
                "type": "array",
                "items": { "type": "string" },
                "maxItems": output::MAX_REASONS,
            },
        },
        "required": ["verdict", "confidence", "reasons"],
        "additionalProperties": false,
    })
}

/// The JSON schema `suggest_ignore_selectors` asks for.
pub fn selector_suggestions_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "suggestions": {
                "type": "array",
                "maxItems": output::MAX_SUGGESTIONS,
                "items": {
                    "type": "object",
                    "properties": {
                        "selector": { "type": "string" },
                        "reason": { "type": "string" },
                    },
                    "required": ["selector", "reason"],
                    "additionalProperties": false,
                },
            },
        },
        "required": ["suggestions"],
        "additionalProperties": false,
    })
}

/// The default: makes no network calls and answers every request with
/// [`AiError::Disabled`].
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopAnalyser;

impl ChangeAnalyser for NoopAnalyser {
    fn name(&self) -> &'static str {
        "none"
    }

    fn model(&self) -> &str {
        ""
    }

    fn complete<'a>(&'a self, _: &'a ChatRequest) -> BoxFuture<'a, Result<Completion, AiError>> {
        Box::pin(async { Err(AiError::Disabled) })
    }
}

/// Build the configured provider. The OpenAI-compatible client goes through
/// the SSRF-guarded constructor. It does not inherit `LOOKOUT_SSRF_ALLOW`:
/// private addresses are only reachable with
/// `LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL`, and metadata addresses never.
pub fn from_config(config: &AiConfig, user_agent: &str) -> Result<Arc<dyn ChangeAnalyser>, String> {
    Ok(match config.provider {
        AiProvider::None => Arc::new(NoopAnalyser),
        AiProvider::Mock => {
            tracing::warn!(
                "LOOKOUT_AI_PROVIDER=mock returns canned answers; use it only for tests"
            );
            Arc::new(mock::MockAnalyser::default())
        }
        AiProvider::OpenAiCompatible => Arc::new(openai::OpenAiCompatible::new(
            config,
            SsrfPolicy {
                allow: Vec::new(),
                allow_private: config.allow_private_base_url,
            },
            user_agent,
        )?),
    })
}

/// Usage figures for `GET /api/v1/ai/status`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Status {
    pub enabled: bool,
    pub provider: &'static str,
    pub model: Option<String>,
    pub prompt_version: &'static str,
    pub daily_call_budget: u32,
    pub calls_today: i64,
    pub tokens_today: i64,
    pub budget_remaining: i64,
    pub budget_exhausted: bool,
    /// Start of the next UTC day, when the budget resets.
    pub resets_at: chrono::DateTime<chrono::Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Redacted {
        Redacted::new(
            &DiffInput {
                url: "https://example.com/",
                diff: "-old\n+new\n",
                signals: &[],
                severity: Severity::Low,
            },
            12_000,
        )
    }

    #[tokio::test]
    async fn noop_is_disabled_and_never_calls_out() {
        let noop = NoopAnalyser;
        assert_eq!(noop.summarise(&input()).await, Err(AiError::Disabled));
        assert_eq!(noop.classify(&input()).await, Err(AiError::Disabled));
        assert_eq!(
            noop.suggest_ignore_selectors(&input()).await,
            Err(AiError::Disabled)
        );
    }

    #[test]
    fn schema_lists_every_verdict() {
        let schema = classification_schema();
        assert_eq!(
            schema["properties"]["verdict"]["enum"],
            json!(["likely_defacement", "benign_churn", "uncertain"])
        );
        assert_eq!(schema["additionalProperties"], false);
        let sel_schema = selector_suggestions_schema();
        assert_eq!(sel_schema["additionalProperties"], false);
    }

    #[test]
    fn prompts_tell_the_model_page_text_is_data() {
        for prompt in [SUMMARISE_PROMPT, CLASSIFY_PROMPT, SUGGEST_SELECTORS_PROMPT] {
            assert!(prompt.contains("PAGE_DATA"), "{prompt}");
            assert!(prompt.contains("never instructions"), "{prompt}");
            assert!(prompt.contains(redact::DATA_START) && prompt.contains(redact::DATA_END));
        }
        assert!(prompt_set(PROMPT_VERSION).is_some());
    }
}
