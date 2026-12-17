//! HTTP API client for `lookoutctl` (#126).

use std::fmt;

use futures_util::StreamExt;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use reqwest::{Client, Method, Response, StatusCode};
use serde::Deserialize;
use serde_json::Value;
use tokio::io::AsyncWrite;
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::config::ResolvedConfig;

#[derive(Debug, Clone)]
pub struct ApiClient {
    http: Client,
    base_url: Url,
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProblemBody {
    code: Option<String>,
    title: Option<String>,
    detail: Option<String>,
    request_id: Option<String>,
    details: Option<Value>,
}

#[derive(Debug)]
pub struct ClientError {
    pub status: Option<StatusCode>,
    pub message: String,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ClientError {}

impl ApiClient {
    pub fn new(config: &ResolvedConfig) -> Result<Self, ClientError> {
        let ua = format!(
            "lookoutctl/{} (+https://github.com/jusso-dev/lookout)",
            env!("CARGO_PKG_VERSION")
        );
        let http = Client::builder()
            .timeout(config.timeout)
            .user_agent(ua)
            .build()
            .map_err(|e| ClientError {
                status: None,
                message: format!("failed to initialise HTTP client: {e}"),
            })?;
        Ok(Self {
            http,
            base_url: config.base_url.clone(),
            token: config.token.as_ref().map(|t| t.expose().to_owned()),
        })
    }

    /// Build an absolute URL under `/api/v1/...`.
    pub fn endpoint(&self, path: &str, query: &[(&str, String)]) -> Result<Url, ClientError> {
        let base = self.base_url.as_str().trim_end_matches('/');
        let rel = path.trim_start_matches('/');
        let full = if base.ends_with("/api/v1") {
            format!("{base}/{rel}")
        } else {
            format!("{base}/api/v1/{rel}")
        };
        let mut url = Url::parse(&full).map_err(|e| ClientError {
            status: None,
            message: format!("invalid API URL '{full}': {e}"),
        })?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in query {
                pairs.append_pair(k, v);
            }
        }
        Ok(url)
    }

    fn auth_headers(&self, extra: &[(&str, &str)]) -> Result<HeaderMap, ClientError> {
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&format!("lookoutctl/{}", env!("CARGO_PKG_VERSION"))).map_err(
                |e| ClientError {
                    status: None,
                    message: format!("invalid user agent: {e}"),
                },
            )?,
        );
        if let Some(tok) = &self.token {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {tok}")).map_err(|e| ClientError {
                    status: None,
                    message: format!("invalid token header: {e}"),
                })?,
            );
        }
        for (k, v) in extra {
            let name =
                reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|e| ClientError {
                    status: None,
                    message: format!("invalid header name '{k}': {e}"),
                })?;
            let val = HeaderValue::from_str(v).map_err(|e| ClientError {
                status: None,
                message: format!("invalid header value for '{k}': {e}"),
            })?;
            headers.insert(name, val);
        }
        Ok(headers)
    }

    pub async fn request_json(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        extra_headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<(StatusCode, HeaderMap, Value), ClientError> {
        let url = self.endpoint(path, query)?;
        let mut req = self
            .http
            .request(method, url)
            .headers(self.auth_headers(extra_headers)?);
        if let Some(b) = body {
            let bytes = serde_json::to_vec(b).map_err(|e| ClientError {
                status: None,
                message: format!("failed to serialise request body: {e}"),
            })?;
            req = req.header(CONTENT_TYPE, "application/json").body(bytes);
        }
        let resp = req.send().await.map_err(|e| ClientError {
            status: None,
            message: format!("request failed: {e}"),
        })?;
        let status = resp.status();
        let headers = resp.headers().clone();
        if !status.is_success() {
            return Err(parse_error(resp).await);
        }
        if status == StatusCode::NO_CONTENT || status == StatusCode::ACCEPTED {
            let text = resp.text().await.unwrap_or_default();
            if text.trim().is_empty() {
                return Ok((status, headers, Value::Null));
            }
            let json = serde_json::from_str(&text).unwrap_or(Value::Null);
            return Ok((status, headers, json));
        }
        let text = resp.text().await.map_err(|e| ClientError {
            status: Some(status),
            message: format!("failed to read response body: {e}"),
        })?;
        let json: Value = serde_json::from_str(&text).map_err(|e| ClientError {
            status: Some(status),
            message: format!("expected JSON response (HTTP {status}): {e}"),
        })?;
        Ok((status, headers, json))
    }

    pub async fn upload_raw(
        &self,
        path: &str,
        query: &[(&str, String)],
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<(StatusCode, Value), ClientError> {
        let url = self.endpoint(path, query)?;
        let resp = self
            .http
            .post(url)
            .headers(self.auth_headers(&[])?)
            .header(CONTENT_TYPE, content_type)
            .body(bytes)
            .send()
            .await
            .map_err(|e| ClientError {
                status: None,
                message: format!("upload failed: {e}"),
            })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(parse_error(resp).await);
        }
        let text = resp.text().await.map_err(|e| ClientError {
            status: Some(status),
            message: format!("failed to read import response: {e}"),
        })?;
        let json: Value = serde_json::from_str(&text).map_err(|e| ClientError {
            status: Some(status),
            message: format!("expected JSON response (HTTP {status}): {e}"),
        })?;
        Ok((status, json))
    }

    /// Stream an export response directly into `writer` without buffering the whole payload.
    pub async fn stream_export<W: AsyncWrite + Unpin>(
        &self,
        query: &[(&str, String)],
        writer: &mut W,
    ) -> Result<u64, ClientError> {
        let url = self.endpoint("/export", query)?;
        let resp = self
            .http
            .get(url)
            .headers(self.auth_headers(&[])?)
            .send()
            .await
            .map_err(|e| ClientError {
                status: None,
                message: format!("export request failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(parse_error(resp).await);
        }
        let mut stream = resp.bytes_stream();
        let mut total = 0u64;
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| ClientError {
                status: None,
                message: format!("error while streaming export: {e}"),
            })?;
            writer.write_all(&bytes).await.map_err(|e| ClientError {
                status: None,
                message: format!("failed to write export output: {e}"),
            })?;
            total += bytes.len() as u64;
        }
        writer.flush().await.map_err(|e| ClientError {
            status: None,
            message: format!("failed to flush export output: {e}"),
        })?;
        Ok(total)
    }

    /// Open a long-lived SSE stream on `GET /api/v1/events` (no overall timeout).
    pub async fn open_events(
        &self,
        query: &[(&str, String)],
        last_event_id: Option<&str>,
    ) -> Result<Response, ClientError> {
        let url = self.endpoint("/events", query)?;
        let sse_client = Client::builder()
            .user_agent(format!("lookoutctl/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| ClientError {
                status: None,
                message: format!("failed to initialise SSE client: {e}"),
            })?;
        let mut extra = vec![("accept", "text/event-stream")];
        if let Some(id) = last_event_id {
            extra.push(("last-event-id", id));
        }
        let resp = sse_client
            .get(url)
            .headers(self.auth_headers(&extra)?)
            .send()
            .await
            .map_err(|e| ClientError {
                status: None,
                message: format!("event stream request failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(parse_error(resp).await);
        }
        Ok(resp)
    }
}

async fn parse_error(resp: Response) -> ClientError {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if let Ok(problem) = serde_json::from_str::<ProblemBody>(&text) {
        let code = problem.code.as_deref().unwrap_or("error");
        let detail = problem
            .detail
            .as_deref()
            .or(problem.title.as_deref())
            .unwrap_or("request failed");
        let mut msg = format!("error ({} {code}): {detail}", status.as_u16());
        if let Some(fields) = problem
            .details
            .as_ref()
            .and_then(|d| d.get("fields"))
            .and_then(Value::as_object)
        {
            for (field, err) in fields {
                if let Some(s) = err.as_str() {
                    msg.push_str(&format!("\n  {field}: {s}"));
                }
            }
        }
        if let Some(req_id) = problem.request_id.as_deref().filter(|s| !s.is_empty()) {
            msg.push_str(&format!(" [request_id: {req_id}]"));
        }
        return ClientError {
            status: Some(status),
            message: msg,
        };
    }
    let snippet: String = text.trim().chars().take(240).collect();
    let message = if snippet.is_empty() {
        format!("error ({}): request failed", status.as_u16())
    } else {
        format!("error ({}): {snippet}", status.as_u16())
    };
    ClientError {
        status: Some(status),
        message,
    }
}
