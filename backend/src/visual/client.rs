//! HTTP client for the optional browser sidecar (`POST /render`, #97, #100, #102).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use url::Url;

use crate::metrics::METRICS;

/// Request payload sent to the browser sidecar's `POST /render`.
#[derive(Debug, Clone, Serialize)]
pub struct RenderRequest {
    pub url: String,
    pub viewport: Viewport,
    pub wait_until: String,
    pub mask_selectors: Vec<String>,
    pub timeout_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Viewport {
    pub width: i32,
    pub height: i32,
}

/// Decoded render result returned by the browser sidecar.
#[derive(Debug, Clone)]
pub struct RenderResponse {
    pub html: String,
    pub screenshot_png: Vec<u8>,
    pub status_code: u16,
    pub final_url: String,
    pub content_type: Option<String>,
    pub masked_count: usize,
    pub blocked_requests: usize,
    pub duration: Duration,
    pub truncated_height: bool,
}

#[derive(Debug, Deserialize)]
struct WireRenderResponse {
    html: String,
    screenshot_png_base64: String,
    status_code: u16,
    final_url: String,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    masked_count: usize,
    #[serde(default)]
    blocked_requests: usize,
    #[serde(default)]
    truncated_height: bool,
}

#[derive(Debug, Deserialize)]
struct WireErrorResponse {
    #[serde(default)]
    error: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    invalid_selectors: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("browser sidecar timed out after {0:?}")]
    Timeout(Duration),
    #[error("browser sidecar unreachable: {0}")]
    Unreachable(String),
    #[error("browser sidecar returned HTTP {status}: {message}")]
    SidecarStatus { status: u16, message: String },
    #[error("invalid mask selector: {message}")]
    InvalidSelector {
        message: String,
        selectors: Vec<String>,
    },
    #[error("{0}")]
    SsrfBlocked(String),
    #[error("browser sidecar returned an invalid response: {0}")]
    InvalidResponse(String),
}

impl RenderError {
    /// Metric label for `lookout_render_failures_total{reason="..."}`.
    pub fn metric_reason(&self) -> &'static str {
        match self {
            RenderError::Timeout(_) => "timeout",
            RenderError::Unreachable(_) => "unreachable",
            RenderError::SidecarStatus { status, .. } if *status == 503 => "pool_exhausted",
            RenderError::SidecarStatus { status, .. } if *status == 504 => "timeout",
            RenderError::SidecarStatus { .. } => "http_5xx",
            RenderError::InvalidSelector { .. } => "invalid_selector",
            RenderError::SsrfBlocked(_) => "ssrf_blocked",
            RenderError::InvalidResponse(_) => "invalid_response",
        }
    }

    /// Whether the worker should degrade cleanly to plain HTTP fetch (#102).
    /// SSRF blocks and invalid mask selectors are NOT degraded silently.
    pub fn should_fallback(&self) -> bool {
        !matches!(
            self,
            RenderError::SsrfBlocked(_) | RenderError::InvalidSelector { .. }
        )
    }

    /// Human-readable fallback reason stored on the snapshot and watch (capped to 512 chars).
    pub fn fallback_reason(&self) -> String {
        let raw = match self {
            RenderError::Timeout(d) => {
                format!(
                    "Browser render timed out after {}s; used plain HTTP fetch",
                    d.as_secs()
                )
            }
            RenderError::Unreachable(_) => {
                "Browser sidecar unreachable; used plain HTTP fetch".to_owned()
            }
            RenderError::SidecarStatus { status, message } => {
                format!("Browser sidecar returned HTTP {status} ({message}); used plain HTTP fetch")
            }
            RenderError::InvalidResponse(msg) => {
                format!("Browser sidecar returned invalid data ({msg}); used plain HTTP fetch")
            }
            RenderError::InvalidSelector { message, .. } => message.clone(),
            RenderError::SsrfBlocked(msg) => msg.clone(),
        };
        if raw.len() > 500 {
            format!("{}...", &raw[..497])
        } else {
            raw
        }
    }
}

/// Decrements `browser_pool_in_use` when a render permit drops.
struct PoolGaugeGuard;

impl PoolGaugeGuard {
    fn enter() -> Self {
        METRICS.browser_pool_in_use.inc();
        Self
    }
}

impl Drop for PoolGaugeGuard {
    fn drop(&mut self) {
        METRICS.browser_pool_in_use.dec();
    }
}

/// Client for the Lookout browser sidecar with bounded concurrency.
#[derive(Debug, Clone)]
pub struct BrowserClient {
    render_url: Url,
    timeout: Duration,
    pool: Arc<Semaphore>,
    http: reqwest::Client,
}

impl BrowserClient {
    pub fn new(
        base_url: Url,
        timeout: Duration,
        max_concurrency: usize,
    ) -> Result<Self, reqwest::Error> {
        let mut render_url = base_url;
        let path = render_url.path().trim_end_matches('/');
        render_url.set_path(&format!("{path}/render"));
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            render_url,
            timeout,
            pool: Arc::new(Semaphore::new(max_concurrency.max(1))),
            http,
        })
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Render a page through the browser sidecar.
    pub async fn render(&self, req: &RenderRequest) -> Result<RenderResponse, RenderError> {
        let started = Instant::now();
        let req_timeout = Duration::from_millis(req.timeout_ms).min(self.timeout);
        // Give the HTTP wrapper slightly more time than the inner page timeout
        // so structured 504 responses come back cleanly before reqwest aborts.
        let http_timeout = req_timeout + Duration::from_secs(5);

        let permit = tokio::time::timeout(req_timeout, self.pool.clone().acquire_owned())
            .await
            .map_err(|_| RenderError::Timeout(req_timeout))?
            .map_err(|_| RenderError::Unreachable("browser pool closed".into()))?;
        let _gauge = PoolGaugeGuard::enter();

        let result = self.send_render(req, http_timeout, req_timeout).await;
        drop(_gauge);
        drop(permit);

        let elapsed = started.elapsed();
        METRICS.render_duration.observe(elapsed.as_secs_f64());
        match &result {
            Ok(_) => {}
            Err(err) => {
                METRICS
                    .render_failures
                    .get_or_create(&[("reason", err.metric_reason())])
                    .inc();
            }
        }
        result
    }

    async fn send_render(
        &self,
        req: &RenderRequest,
        http_timeout: Duration,
        req_timeout: Duration,
    ) -> Result<RenderResponse, RenderError> {
        let started = Instant::now();
        let body = serde_json::to_vec(req)
            .map_err(|e| RenderError::InvalidResponse(format!("serialize error: {e}")))?;
        let response = self
            .http
            .post(self.render_url.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .timeout(http_timeout)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    RenderError::Timeout(req_timeout)
                } else {
                    RenderError::Unreachable(e.to_string())
                }
            })?;

        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|e| RenderError::InvalidResponse(e.to_string()))?;

        if !status.is_success() {
            let wire_err: Option<WireErrorResponse> = serde_json::from_slice(&bytes).ok();
            let code = wire_err
                .as_ref()
                .map(|w| w.error.as_str())
                .unwrap_or_default();
            let message = wire_err
                .as_ref()
                .filter(|w| !w.message.is_empty())
                .map(|w| w.message.clone())
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
            if status.as_u16() == 403 && code == "ssrf_blocked" {
                return Err(RenderError::SsrfBlocked(message));
            }
            if status.as_u16() == 400 && code == "invalid_selector" {
                return Err(RenderError::InvalidSelector {
                    message,
                    selectors: wire_err.map(|w| w.invalid_selectors).unwrap_or_default(),
                });
            }
            if status.as_u16() == 504 {
                return Err(RenderError::Timeout(req_timeout));
            }
            return Err(RenderError::SidecarStatus {
                status: status.as_u16(),
                message,
            });
        }

        let wire: WireRenderResponse = serde_json::from_slice(&bytes)
            .map_err(|e| RenderError::InvalidResponse(format!("malformed JSON: {e}")))?;
        let screenshot_png = base64::engine::general_purpose::STANDARD
            .decode(wire.screenshot_png_base64.as_bytes())
            .map_err(|e| RenderError::InvalidResponse(format!("invalid base64 screenshot: {e}")))?;
        if screenshot_png.len() > super::MAX_SCREENSHOT_BYTES {
            return Err(RenderError::InvalidResponse(
                "screenshot exceeds maximum size limit".into(),
            ));
        }

        Ok(RenderResponse {
            html: wire.html,
            screenshot_png,
            status_code: wire.status_code,
            final_url: wire.final_url,
            content_type: wire.content_type,
            masked_count: wire.masked_count,
            blocked_requests: wire.blocked_requests,
            duration: started.elapsed(),
            truncated_height: wire.truncated_height,
        })
    }
}
