//! Fetch a watched page over HTTP with limits and retries.

pub mod retry;

use std::time::{Duration, Instant, SystemTime};

use futures_util::StreamExt;
use reqwest::StatusCode;
use reqwest::header::{
    CONTENT_TYPE, ETAG, HeaderMap, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, RETRY_AFTER,
};
use url::Url;

use crate::config::FetchConfig;
use crate::net::client::{find_blocked, find_cross_origin, find_too_many_redirects};
use crate::net::{ClientOptions, GuardedClient, SsrfPolicy};
use crate::request::Request;
use retry::{RetryPolicy, is_retryable_status, parse_retry_after};

/// A successfully fetched, decoded page. A `304 Not Modified` answer to a
/// conditional request is also a page: status 304 and no text.
#[derive(Debug, Clone, Default)]
pub struct Page {
    pub status: u16,
    pub final_url: String,
    pub content_type: Option<String>,
    pub text: String,
    /// Raw response bytes, populated for binary extract modes such as `pdf`.
    pub raw_bytes: Option<Vec<u8>>,
    pub truncated: bool,
    pub validators: Validators,
}

/// Which content types a fetch accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcceptMode {
    /// HTML, plain text, JSON and XML/RSS/Atom feeds.
    #[default]
    Text,
    /// PDF documents (`application/pdf`, `application/x-pdf`, or `%PDF-` bytes).
    Pdf,
}

impl Page {
    pub fn not_modified(&self) -> bool {
        self.status == StatusCode::NOT_MODIFIED.as_u16()
    }
}

/// Cache validators from a response, sent back on the next fetch as
/// `If-None-Match` and `If-Modified-Since`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Validators {
    fn from_headers(headers: &HeaderMap) -> Self {
        // Oversized values are dropped rather than stored.
        let get = |name, max: usize| header_str(headers, name).filter(|v| v.len() <= max);
        Self {
            etag: get(ETAG, 512),
            last_modified: get(LAST_MODIFIED, 128),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.etag.is_none() && self.last_modified.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchErrorKind {
    #[error("{0}")]
    Blocked(String),
    #[error("timed out")]
    Timeout,
    #[error("connection failed: {0}")]
    Connect(String),
    #[error("too many redirects")]
    TooManyRedirects,
    #[error("HTTP {0}")]
    Status(u16),
    #[error("unsupported content type {0:?}")]
    UnsupportedContentType(String),
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("request failed: {0}")]
    Other(String),
    /// Fetched, but the page could not be used (for example the watch's
    /// filters could not be applied).
    #[error("{0}")]
    Unusable(String),
    #[error("disallowed by robots.txt (set ignore_robots on the watch to override)")]
    DisallowedByRobots,
}

/// A failed fetch, with whatever response metadata was seen.
#[derive(Debug, Clone)]
pub struct FetchError {
    pub kind: FetchErrorKind,
    pub status: Option<u16>,
    pub final_url: Option<String>,
    pub content_type: Option<String>,
    retry_after: Option<Duration>,
}

impl FetchError {
    pub fn new(kind: FetchErrorKind) -> Self {
        Self {
            kind,
            status: None,
            final_url: None,
            content_type: None,
            retry_after: None,
        }
    }

    /// A fetched page that cannot be used, keeping its response metadata.
    pub fn unusable(page: &Page, message: String) -> Self {
        Self {
            status: Some(page.status),
            final_url: Some(page.final_url.clone()),
            content_type: page.content_type.clone(),
            ..Self::new(FetchErrorKind::Unusable(message))
        }
    }

    /// The request could not be built (for example its sealed headers
    /// could not be decrypted).
    pub fn not_sent(message: String) -> Self {
        Self::new(FetchErrorKind::Unusable(message))
    }

    pub fn invalid_url(err: url::ParseError) -> Self {
        Self::new(FetchErrorKind::InvalidUrl(err.to_string()))
    }

    pub fn is_retryable(&self) -> bool {
        match &self.kind {
            FetchErrorKind::Timeout | FetchErrorKind::Connect(_) => true,
            FetchErrorKind::Status(code) => reqwest::StatusCode::from_u16(*code)
                .map(is_retryable_status)
                .unwrap_or(false),
            _ => false,
        }
    }
}

#[derive(Debug)]
pub struct FetchResult {
    pub outcome: Result<Page, FetchError>,
    pub attempts: u32,
    pub duration: Duration,
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    client: GuardedClient,
    /// For requests with custom headers or a body: never leaves the origin.
    same_origin: GuardedClient,
    timeout: Duration,
    max_body_bytes: usize,
    retry: RetryPolicy,
    robots_agent: String,
}

impl Fetcher {
    pub fn new(config: &FetchConfig, policy: SsrfPolicy) -> reqwest::Result<Self> {
        let options = ClientOptions {
            timeout: config.timeout,
            max_redirects: config.max_redirects,
            user_agent: config.user_agent.clone(),
        };
        Ok(Self {
            client: GuardedClient::new(&options, policy.clone())?,
            same_origin: GuardedClient::same_origin(&options, policy)?,
            timeout: config.timeout,
            max_body_bytes: config.max_body_bytes,
            retry: RetryPolicy::new(config.attempts),
            robots_agent: crate::robots::product_token(&config.user_agent),
        })
    }

    /// The product token robots.txt rules are matched against.
    pub fn robots_agent(&self) -> &str {
        &self.robots_agent
    }

    /// Replace the retry policy (tests use a short base delay).
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Maximum number of HTTP requests one check may make (initial attempts,
    /// inconsistent-304 recovery attempts, plus one `/robots.txt` fetch).
    pub fn max_requests_per_check(&self) -> u32 {
        self.retry.attempts.saturating_mul(2).saturating_add(1)
    }

    /// Upper bound on how long one check's active work (HTTP attempts, retries,
    /// backoff, inconsistent-304 recovery, robots.txt and write-back) may run,
    /// excluding queued host-concurrency and per-origin pacing waits.
    pub fn max_check_duration(&self) -> Duration {
        self.timeout
            .saturating_mul(self.max_requests_per_check())
            .saturating_add(self.retry.budget.saturating_mul(2))
            .saturating_add(Duration::from_secs(30))
    }

    /// GET with retries for timeouts, connection errors, 5xx, 408 and 429.
    pub async fn fetch(&self, url: &Url) -> FetchResult {
        self.fetch_with(url, &Validators::default(), || std::future::ready(()))
            .await
    }

    /// [`Self::fetch`] as a conditional request, calling `pace` before every
    /// attempt (the worker waits there for its turn on the host).
    pub async fn fetch_with<F: Future<Output = ()>>(
        &self,
        url: &Url,
        validators: &Validators,
        pace: impl Fn() -> F,
    ) -> FetchResult {
        self.fetch_request(url, &Request::default(), validators, pace)
            .await
    }

    /// Fetch with a watch's request options. The SSRF guard applies as for
    /// any fetch. A request with custom headers or a body only follows
    /// redirects within its origin, so credentials never reach another site.
    /// A per-watch timeout can shorten `LOOKOUT_FETCH_TIMEOUT_SECS`, never
    /// lengthen it. It bounds one attempt; retries add to the total.
    ///
    /// POST is never sent twice: it gets one attempt and no 304 recovery,
    /// since the server may have acted on the first request.
    ///
    /// A 304 with an `ETag` that differs from the one sent means the server's
    /// validators cannot be trusted, so the page is fetched again in full. A
    /// 304 to that unconditional request is unusable.
    pub async fn fetch_request<F: Future<Output = ()>>(
        &self,
        url: &Url,
        request: &Request,
        validators: &Validators,
        pace: impl Fn() -> F,
    ) -> FetchResult {
        self.fetch_request_with_mode(url, request, validators, AcceptMode::Text, pace)
            .await
    }

    /// Like [`Self::fetch_request`], allowing the caller to select an
    /// [`AcceptMode`] (for example [`AcceptMode::Pdf`] for `extract_mode=pdf`).
    pub async fn fetch_request_with_mode<F: Future<Output = ()>>(
        &self,
        url: &Url,
        request: &Request,
        validators: &Validators,
        accept: AcceptMode,
        pace: impl Fn() -> F,
    ) -> FetchResult {
        let result = self
            .fetch_retrying(url, request, validators, accept, &pace)
            .await;
        let is_post = request.method.eq_ignore_ascii_case("POST");
        let inconsistent = match &result.outcome {
            Ok(page) if page.not_modified() && is_post => {
                return FetchResult {
                    outcome: Err(FetchError::unusable(
                        page,
                        "304 Not Modified in answer to a POST".into(),
                    )),
                    ..result
                };
            }
            Ok(page) if page.not_modified() => {
                validators.is_empty()
                    || page
                        .validators
                        .etag
                        .as_ref()
                        .is_some_and(|e| Some(e) != validators.etag.as_ref())
            }
            _ => false,
        };
        if !inconsistent {
            return result;
        }
        tracing::debug!("inconsistent 304; fetching in full");
        let mut full = self
            .fetch_retrying(url, request, &Validators::default(), accept, &pace)
            .await;
        if let Ok(page) = &full.outcome
            && page.not_modified()
        {
            full.outcome = Err(FetchError::unusable(
                page,
                "304 Not Modified to an unconditional request".into(),
            ));
        }
        full.attempts += result.attempts;
        full.duration += result.duration;
        full
    }

    async fn fetch_retrying<F: Future<Output = ()>>(
        &self,
        url: &Url,
        request: &Request,
        validators: &Validators,
        accept: AcceptMode,
        pace: &impl Fn() -> F,
    ) -> FetchResult {
        let started = Instant::now();
        let mut waited = Duration::ZERO;
        let mut attempt = 1;
        loop {
            pace().await;
            let outcome = self.fetch_once(url, request, validators, accept).await;
            let delay = match &outcome {
                // A POST may have been acted on before it failed.
                Err(_) if request.method.eq_ignore_ascii_case("POST") => None,
                Err(e) if e.is_retryable() => self.retry.next_delay(attempt, e.retry_after, waited),
                _ => None,
            };
            let Some(delay) = delay else {
                return FetchResult {
                    outcome,
                    attempts: attempt,
                    duration: started.elapsed(),
                };
            };
            tracing::debug!(
                attempt,
                delay_ms = delay.as_millis() as u64,
                "retrying fetch"
            );
            tokio::time::sleep(delay).await;
            waited += delay;
            attempt += 1;
        }
    }

    async fn fetch_once(
        &self,
        url: &Url,
        options: &Request,
        validators: &Validators,
        accept: AcceptMode,
    ) -> Result<Page, FetchError> {
        let method =
            reqwest::Method::from_bytes(options.method.as_bytes()).unwrap_or(reqwest::Method::GET);
        let client = if options.headers.is_empty() && options.body.is_none() {
            &self.client
        } else {
            &self.same_origin
        };
        let mut request = client
            .request(method, url.clone())
            .map_err(|b| FetchError::new(FetchErrorKind::Blocked(b.to_string())))?;
        for (name, value) in &options.headers {
            request = request.header(name.as_str(), value.expose());
        }
        if let Some(ua) = &options.user_agent {
            request = request.header(reqwest::header::USER_AGENT, ua);
        }
        if let Some(body) = &options.body {
            request = request.body(body.expose().to_owned());
        }
        if let Some(timeout) = options.timeout {
            request = request.timeout(timeout.min(self.timeout));
        }
        if let Some(etag) = &validators.etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        if let Some(date) = &validators.last_modified {
            request = request.header(IF_MODIFIED_SINCE, date);
        }
        let response = request.send().await.map_err(classify)?;

        let status = response.status();
        let final_url = response.url().to_string();
        let content_type = header_str(response.headers(), CONTENT_TYPE);
        let with_meta = |kind| FetchError {
            kind,
            status: Some(status.as_u16()),
            final_url: Some(final_url.clone()),
            content_type: content_type.clone(),
            retry_after: None,
        };

        let validators = Validators::from_headers(response.headers());
        if status == StatusCode::NOT_MODIFIED {
            return Ok(Page {
                status: status.as_u16(),
                final_url,
                content_type,
                validators,
                ..Page::default()
            });
        }
        if !status.is_success() {
            let mut err = with_meta(FetchErrorKind::Status(status.as_u16()));
            err.retry_after = header_str(response.headers(), RETRY_AFTER)
                .and_then(|v| parse_retry_after(&v, SystemTime::now()));
            return Err(err);
        }
        if let Some(ct) = &content_type
            && !is_accepted_content_type_for(ct, accept)
        {
            return Err(with_meta(FetchErrorKind::UnsupportedContentType(
                ct.clone(),
            )));
        }

        let (bytes, truncated) =
            read_limited(response, self.max_body_bytes)
                .await
                .map_err(|e| {
                    let mut err = classify(e);
                    err.status = Some(status.as_u16());
                    err.final_url = Some(final_url.clone());
                    err
                })?;

        let (text, raw_bytes) = match accept {
            AcceptMode::Text => (decode(&bytes, content_type.as_deref()), None),
            AcceptMode::Pdf => (String::new(), Some(bytes)),
        };

        Ok(Page {
            status: status.as_u16(),
            text,
            raw_bytes,
            final_url,
            content_type,
            truncated,
            validators,
        })
    }

    /// GET `/robots.txt` for the origin of `url`: one attempt, at most
    /// 512 KiB. Returns the status and body, or `None` when nothing answered.
    pub async fn robots(&self, url: &Url) -> Option<(u16, String)> {
        let robots = url.join("/robots.txt").ok()?;
        let response = self.client.get(robots).ok()?.send().await.ok()?;
        let status = response.status().as_u16();
        let content_type = header_str(response.headers(), CONTENT_TYPE);
        let (bytes, _) = read_limited(response, crate::robots::MAX_BYTES)
            .await
            .ok()?;
        Some((status, decode(&bytes, content_type.as_deref())))
    }
}

/// Read the body as a stream and stop at `max` bytes. Counts decoded bytes,
/// so a small gzip body cannot expand past the limit.
async fn read_limited(response: reqwest::Response, max: usize) -> reqwest::Result<(Vec<u8>, bool)> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        let room = max - body.len();
        if chunk.len() > room {
            body.extend_from_slice(&chunk[..room]);
            return Ok((body, true));
        }
        body.extend_from_slice(&chunk);
    }
    Ok((body, false))
}

fn classify(err: reqwest::Error) -> FetchError {
    if let Some(blocked) = find_blocked(&err) {
        return FetchError::new(FetchErrorKind::Blocked(blocked.to_string()));
    }
    if let Some(e) = find_cross_origin(&err) {
        return FetchError::new(FetchErrorKind::Blocked(e.to_string()));
    }
    if find_too_many_redirects(&err).is_some() {
        return FetchError::new(FetchErrorKind::TooManyRedirects);
    }
    let kind = if err.is_timeout() {
        FetchErrorKind::Timeout
    } else if err.is_connect() || err.is_request() || err.is_body() {
        FetchErrorKind::Connect(root_cause(&err))
    } else {
        FetchErrorKind::Other(root_cause(&err))
    };
    FetchError::new(kind)
}

/// Innermost error message, without the URL reqwest adds at the top level.
fn root_cause(err: &(dyn std::error::Error + 'static)) -> String {
    let mut current = err;
    while let Some(next) = current.source() {
        current = next;
    }
    current.to_string()
}

fn header_str(headers: &HeaderMap, name: reqwest::header::HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn mime(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// `text/*`, `application/xhtml+xml`, `application/json`, `application/xml`
/// and XML feed types (`application/rss+xml`, `application/atom+xml`, etc.).
/// A missing content type is treated as text.
pub fn is_accepted_content_type(content_type: &str) -> bool {
    let mime = mime(content_type);
    mime.starts_with("text/")
        || mime == "application/xhtml+xml"
        || mime == "application/json"
        || mime == "application/xml"
        || (mime.starts_with("application/") && mime.ends_with("+xml"))
}

/// Content-type gate taking the watch's [`AcceptMode`] into account.
pub fn is_accepted_content_type_for(content_type: &str, accept: AcceptMode) -> bool {
    match accept {
        AcceptMode::Text => is_accepted_content_type(content_type),
        AcceptMode::Pdf => {
            let mime = mime(content_type);
            mime == "application/pdf"
                || mime == "application/x-pdf"
                || mime == "application/octet-stream"
        }
    }
}

/// Decode with the charset from the content type, falling back to lossy
/// UTF-8 for missing or unknown labels.
pub fn decode(bytes: &[u8], content_type: Option<&str>) -> String {
    let encoding = content_type
        .and_then(|ct| {
            ct.split(';').skip(1).find_map(|param| {
                let (key, value) = param.split_once('=')?;
                key.trim()
                    .eq_ignore_ascii_case("charset")
                    .then(|| value.trim().trim_matches('"').to_owned())
            })
        })
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = encoding.decode(bytes);
    text.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_gate() {
        for ok in [
            "text/html",
            "text/html; charset=utf-8",
            "TEXT/PLAIN",
            "application/xhtml+xml",
            "application/json; charset=utf-8",
        ] {
            assert!(is_accepted_content_type(ok), "{ok}");
        }
        for bad in [
            "image/png",
            "application/octet-stream",
            "application/pdf",
            "",
        ] {
            assert!(!is_accepted_content_type(bad), "{bad}");
        }
    }

    #[test]
    fn decodes_with_charset_hint() {
        assert_eq!(
            decode(b"caf\xe9", Some("text/html; charset=iso-8859-1")),
            "café"
        );
        assert_eq!(
            decode(b"caf\xe9", Some("text/html; charset=\"latin1\"")),
            "café"
        );
        assert_eq!(decode("café".as_bytes(), Some("text/html")), "café");
        assert_eq!(
            decode(b"caf\xe9", Some("text/html; charset=bogus")),
            "caf\u{fffd}"
        );
        assert_eq!(decode(b"ok", None), "ok");
    }

    #[test]
    fn retryable_errors() {
        assert!(FetchError::new(FetchErrorKind::Timeout).is_retryable());
        assert!(FetchError::new(FetchErrorKind::Connect("refused".into())).is_retryable());
        assert!(FetchError::new(FetchErrorKind::Status(503)).is_retryable());
        assert!(FetchError::new(FetchErrorKind::Status(429)).is_retryable());
        assert!(!FetchError::new(FetchErrorKind::Status(404)).is_retryable());
        assert!(!FetchError::new(FetchErrorKind::Blocked("x".into())).is_retryable());
        assert!(!FetchError::new(FetchErrorKind::TooManyRedirects).is_retryable());
    }
}
