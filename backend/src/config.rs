//! Configuration from environment variables.
//!
//! Every value has a default except `DATABASE_URL`. Errors name the variable
//! that failed. Secret variables may be given as `<NAME>_FILE` pointing at a
//! file; the file wins when both are set.

use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;
use std::time::Duration;

use axum::http::HeaderValue;

use crate::auth::{AuthConfig, AuthMode, OidcConfig, OidcTokenAuthMethod, Role};
use ipnet::IpNet;

use crate::crypto::{Keyring, SecretKey};
use crate::html::HtmlLimits;
use crate::net::ssrf::{AllowEntry, SsrfPolicy};
use crate::pdf::PdfLimits;
use crate::signals;
use crate::storage::{ObjectBackendConfig, S3Config, StorageConfig};
use crate::visual::{
    DEFAULT_BROWSER_MAX_CONCURRENCY, DEFAULT_RENDER_TIMEOUT_SECS, DEFAULT_VISUAL_THRESHOLD_PCT,
    VisualConfig,
};

/// Passwords that ship in examples and must never reach production.
const DEFAULT_PASSWORDS: &[&str] = &[
    "lookout",
    "postgres",
    "password",
    "changeme",
    "change-me",
    "change_me",
    "example",
    "secret",
];

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ConfigError {
    #[error("{var} is required but not set")]
    Missing { var: String },
    #[error("{var} is invalid: {message}")]
    Invalid { var: String, message: String },
    #[error("{var}_FILE could not be read ({path}): {message}")]
    File {
        var: String,
        path: String,
        message: String,
    },
    #[error(
        "refusing to start: {var} uses a default or example password while LOOKOUT_ENV=production. \
         Set a strong, unique database password (for example in POSTGRES_PASSWORD and DATABASE_URL, \
         or via DATABASE_URL_FILE) and restart"
    )]
    DefaultCredentials { var: String },
    #[error(
        "refusing to start: LOOKOUT_SECRET_KEY is {problem} while LOOKOUT_ENV=production. \
         It encrypts alert channel secrets; generate one with `openssl rand -base64 32`, \
         set LOOKOUT_SECRET_KEY (or LOOKOUT_SECRET_KEY_FILE) and restart"
    )]
    SecretKey { problem: &'static str },
    #[error(
        "refusing to start: LOOKOUT_AUTH_MODE=none lets anyone who can reach Lookout change it, \
         and {reason}. Use LOOKOUT_AUTH_MODE=password, or if this instance is only reachable \
         from a trusted network set LOOKOUT_ALLOW_INSECURE=true"
    )]
    InsecureAuth { reason: &'static str },
}

/// Source of raw environment values. Lets tests use a map instead of the
/// process environment.
pub trait Env {
    fn var(&self, name: &str) -> Option<String>;
}

pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

impl<S: std::hash::BuildHasher> Env for std::collections::HashMap<String, String, S> {
    fn var(&self, name: &str) -> Option<String> {
        self.get(name).cloned()
    }
}

/// A string that never appears in `Debug` or `Display` output.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Development,
    Production,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Json,
    Text,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub env: Environment,
    pub database_url: Secret,
    pub bind: SocketAddr,
    pub cors_origins: Vec<HeaderValue>,
    pub api_max_page_size: u32,
    pub worker: WorkerConfig,
    pub fetch: FetchConfig,
    pub ssrf: SsrfPolicy,
    pub analysis: AnalysisConfig,
    /// Encrypts channel secrets. Optional outside production; alerting
    /// features that need it report that it is missing.
    pub secret_keys: Option<Keyring>,
    pub alerts: AlertConfig,
    pub ai: AiConfig,
    pub api: ApiLimits,
    pub metrics: MetricsConfig,
    /// How long `serve` and `worker` wait for in-flight work after SIGTERM.
    pub shutdown_grace: Duration,
    pub data: DataConfig,
    pub auth: AuthConfig,
    /// `LOOKOUT_ALLOW_INSECURE`: accept `LOOKOUT_AUTH_MODE=none` on a
    /// public bind address or in production.
    pub allow_insecure: bool,
}

/// Request limits and API surface options for `/api/v1` and `/api/docs`.
#[derive(Debug, Clone)]
pub struct ApiLimits {
    /// Requests per minute per client IP and per bearer token; 0 disables.
    pub rate_limit_per_min: u32,
    pub max_request_bytes: usize,
    /// Peers whose `X-Forwarded-For` is believed.
    pub trusted_proxies: Vec<IpNet>,
    /// Serve `/api/docs` and `/api/v1/openapi.json` (`LOOKOUT_API_DOCS_ENABLED`).
    pub docs_enabled: bool,
    /// Concurrent SSE streams allowed per API token/session (`LOOKOUT_SSE_MAX_CONNECTIONS_PER_TOKEN`).
    pub sse_max_connections_per_token: usize,
    /// Interval between SSE heartbeat comments (`LOOKOUT_SSE_HEARTBEAT_SECS`).
    pub sse_heartbeat: Duration,
    /// Fallback DB poll interval for SSE streams alongside Postgres LISTEN/NOTIFY.
    pub sse_poll_interval: Duration,
}

impl Default for ApiLimits {
    fn default() -> Self {
        Self {
            rate_limit_per_min: 600,
            max_request_bytes: 64 * 1024,
            trusted_proxies: Vec::new(),
            docs_enabled: true,
            sse_max_connections_per_token: 5,
            sse_heartbeat: Duration::from_secs(15),
            sse_poll_interval: Duration::from_secs(1),
        }
    }
}

/// The Prometheus endpoint. Off unless `bind` is set.
#[derive(Debug, Clone, Default)]
pub struct MetricsConfig {
    pub bind: Option<SocketAddr>,
    /// Bearer token required on `/metrics` when set.
    pub token: Option<Secret>,
}

/// Outgoing mail server for email channels.
#[derive(Debug, Clone)]
pub struct SmtpConfig {
    /// `smtps://`, `smtp://...?tls=required` or plain `smtp://`; may hold
    /// credentials.
    pub url: Secret,
    pub from: String,
}

/// Watch options, retention and import limits (Epics 14, 15 and 18).
#[derive(Debug, Clone)]
pub struct DataConfig {
    /// Time zone for schedules that do not name one.
    pub default_tz: jiff::tz::TimeZone,
    /// Request methods watches may use (upper case).
    pub allowed_methods: Vec<String>,
    /// Global retention defaults; the settings API can override them.
    pub retention: crate::retention::Policy,
    pub prune_interval: Duration,
    pub prune_batch: u32,
    pub max_import_bytes: usize,
    /// Include change history in exports unless `include=` says otherwise.
    pub export_history_default: bool,
    /// Imported and bulk-added URLs are checked against this policy.
    pub ssrf: SsrfPolicy,
    /// Compression and optional object storage offloading (#168, #171).
    pub storage: StorageConfig,
    /// Optional browser sidecar and screenshot comparison settings (Epic 8).
    pub visual: VisualConfig,
}

impl Default for DataConfig {
    fn default() -> Self {
        Self {
            default_tz: jiff::tz::TimeZone::UTC,
            allowed_methods: crate::request::METHODS
                .iter()
                .map(|m| m.to_string())
                .collect(),
            retention: crate::retention::Policy::default(),
            prune_interval: Duration::from_secs(3600),
            prune_batch: 500,
            max_import_bytes: 50 * 1024 * 1024,
            export_history_default: false,
            ssrf: SsrfPolicy::default(),
            storage: StorageConfig::default(),
            visual: VisualConfig::default(),
        }
    }
}

/// Limits and settings for filtering pages and evaluating signals.
#[derive(Debug, Clone, Default)]
pub struct AnalysisConfig {
    pub html: HtmlLimits,
    pub pdf: PdfLimits,
    pub signals: signals::Config,
    /// Queue AI analysis for new changes on watches with `ai_enabled`.
    /// Set when an AI provider is configured.
    pub queue_ai: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiProvider {
    #[default]
    None,
    OpenAiCompatible,
    /// Canned answers, no network. For tests and demos only.
    Mock,
}

impl AiProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            AiProvider::None => "none",
            AiProvider::OpenAiCompatible => "openai-compatible",
            AiProvider::Mock => "mock",
        }
    }
}

/// Optional AI change analysis (Epic 5). Off unless `LOOKOUT_AI_PROVIDER`
/// names a provider. The key is a [`Secret`]: never logged or serialised.
#[derive(Debug, Clone)]
pub struct AiConfig {
    pub provider: AiProvider,
    /// For example `https://api.openai.com/v1` or `http://ollama:11434/v1`.
    pub base_url: Option<url::Url>,
    pub model: String,
    pub api_key: Option<Secret>,
    /// Per request.
    pub timeout: Duration,
    /// Characters of redacted input sent per call.
    pub max_input_chars: usize,
    /// Provider calls per UTC day, across the instance.
    pub daily_call_budget: u32,
    /// Let the base URL's host resolve to a private address (local models).
    pub allow_private_base_url: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: AiProvider::None,
            base_url: None,
            model: String::new(),
            api_key: None,
            timeout: Duration::from_secs(30),
            max_input_chars: 12_000,
            daily_call_budget: 200,
            allow_private_base_url: false,
        }
    }
}

impl AiConfig {
    pub fn enabled(&self) -> bool {
        self.provider != AiProvider::None
    }
}

#[derive(Debug, Clone)]
pub struct AlertConfig {
    /// Base URL of the UI, for links in alerts.
    pub public_url: url::Url,
    /// How often the dispatcher looks for due deliveries.
    pub tick: Duration,
    /// Total attempts per delivery, including the first.
    pub max_attempts: u32,
    /// Per webhook request or SMTP command.
    pub timeout: Duration,
    /// At most one alert per watch and channel per window; later changes
    /// are rolled into a digest. Zero turns throttling off.
    pub throttle: Duration,
    pub smtp: Option<SmtpConfig>,
}

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            public_url: url::Url::parse("http://localhost:8080/").expect("valid"),
            tick: Duration::from_secs(5),
            max_attempts: 6,
            timeout: Duration::from_secs(10),
            throttle: Duration::from_secs(900),
            smtp: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub tick: Duration,
    pub batch: u32,
    pub concurrency: usize,
    pub per_host_concurrency: usize,
    pub lease: Duration,
    /// Minimum time between requests to one host, across all workers.
    pub host_min_gap: Duration,
    pub respect_robots: bool,
    pub shutdown_grace: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(15),
            batch: 20,
            concurrency: 8,
            per_host_concurrency: 2,
            lease: Duration::from_secs(300),
            host_min_gap: Duration::from_millis(1000),
            respect_robots: true,
            shutdown_grace: Duration::from_secs(25),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FetchConfig {
    pub timeout: Duration,
    pub max_body_bytes: usize,
    pub max_redirects: usize,
    pub attempts: u32,
    pub user_agent: String,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(&ProcessEnv)
    }

    pub fn load(env: &impl Env) -> Result<Self, ConfigError> {
        let r = Reader(env);
        let defaults = AnalysisConfig::default();
        let shutdown_grace = secs(r.bounded("LOOKOUT_SHUTDOWN_GRACE_SECS", 25, 1, 3600)?);
        let mut config = Config {
            env: r.parse_with("LOOKOUT_ENV", Environment::Development, |v| match v {
                "development" | "dev" => Ok(Environment::Development),
                "production" | "prod" => Ok(Environment::Production),
                _ => Err("expected development or production".into()),
            })?,
            database_url: r.secret("DATABASE_URL")?,
            bind: r.parse("LOOKOUT_BIND", "0.0.0.0:8080".parse().expect("valid"))?,
            cors_origins: r.parse_with("LOOKOUT_CORS_ORIGIN", Vec::new(), parse_origins)?,
            api_max_page_size: r.bounded("LOOKOUT_API_MAX_PAGE_SIZE", 200, 1, 1000)?,
            worker: WorkerConfig {
                tick: secs(r.bounded("LOOKOUT_WORKER_TICK_SECS", 15, 1, 3600)?),
                batch: r.bounded("LOOKOUT_WORKER_BATCH", 20, 1, 1000)?,
                concurrency: r.bounded("LOOKOUT_WORKER_CONCURRENCY", 8, 1, 256)?,
                per_host_concurrency: r.bounded("LOOKOUT_PER_HOST_CONCURRENCY", 2, 1, 64)?,
                lease: secs(r.bounded("LOOKOUT_LEASE_SECS", 300, 30, 86_400)?),
                host_min_gap: Duration::from_millis(r.bounded(
                    "LOOKOUT_HOST_MIN_GAP_MS",
                    1000,
                    0,
                    600_000,
                )?),
                respect_robots: r.parse("LOOKOUT_RESPECT_ROBOTS", true)?,
                shutdown_grace,
            },
            fetch: FetchConfig {
                timeout: secs(r.bounded("LOOKOUT_FETCH_TIMEOUT_SECS", 20, 1, 300)?),
                max_body_bytes: r.bounded(
                    "LOOKOUT_MAX_BODY_BYTES",
                    5 * 1024 * 1024,
                    1024,
                    100 * 1024 * 1024,
                )?,
                max_redirects: r.bounded("LOOKOUT_MAX_REDIRECTS", 5, 0, 20)?,
                attempts: r.bounded("LOOKOUT_FETCH_RETRIES", 3, 1, 10)?,
                user_agent: r.parse("LOOKOUT_USER_AGENT", default_user_agent())?,
            },
            ssrf: SsrfPolicy {
                allow: r.parse_with("LOOKOUT_SSRF_ALLOW", Vec::new(), parse_allow_list)?,
                allow_private: r.parse("LOOKOUT_SSRF_ALLOW_PRIVATE", false)?,
            },
            analysis: AnalysisConfig {
                html: HtmlLimits {
                    max_bytes: r.bounded(
                        "LOOKOUT_HTML_MAX_BYTES",
                        defaults.html.max_bytes,
                        1024,
                        100 * 1024 * 1024,
                    )?,
                    max_depth: r.bounded(
                        "LOOKOUT_HTML_MAX_DEPTH",
                        defaults.html.max_depth,
                        16,
                        4096,
                    )?,
                    max_nodes: r.bounded(
                        "LOOKOUT_HTML_MAX_NODES",
                        defaults.html.max_nodes,
                        100,
                        10_000_000,
                    )?,
                },
                pdf: PdfLimits {
                    max_bytes: r.bounded(
                        "LOOKOUT_PDF_MAX_BYTES",
                        defaults.pdf.max_bytes,
                        1024,
                        100 * 1024 * 1024,
                    )?,
                    max_pages: r.bounded(
                        "LOOKOUT_PDF_MAX_PAGES",
                        defaults.pdf.max_pages,
                        1,
                        10_000,
                    )?,
                    max_output_bytes: defaults.pdf.max_output_bytes,
                    timeout: Duration::from_millis(r.bounded(
                        "LOOKOUT_PDF_TIMEOUT_MS",
                        defaults.pdf.timeout.as_millis() as u64,
                        100,
                        60_000,
                    )?),
                },
                signals: signals::Config {
                    shrink_ratio: r.bounded(
                        "LOOKOUT_SHRINK_RATIO",
                        defaults.signals.shrink_ratio,
                        0.0,
                        1.0,
                    )?,
                    min_body_for_shrink: r.bounded(
                        "LOOKOUT_MIN_BODY_FOR_SHRINK",
                        defaults.signals.min_body_for_shrink,
                        0,
                        100 * 1024 * 1024,
                    )?,
                    dom_distance_threshold: r.bounded(
                        "LOOKOUT_DOM_DISTANCE_THRESHOLD",
                        defaults.signals.dom_distance_threshold,
                        0.0,
                        1.0,
                    )?,
                    ..defaults.signals.clone()
                },
                queue_ai: false,
            },
            secret_keys: secret_keys(&r)?,
            alerts: AlertConfig {
                public_url: r.parse_with(
                    "LOOKOUT_PUBLIC_URL",
                    AlertConfig::default().public_url,
                    parse_public_url,
                )?,
                tick: secs(r.bounded("LOOKOUT_ALERT_TICK_SECS", 5, 1, 3600)?),
                max_attempts: r.bounded("LOOKOUT_ALERT_MAX_ATTEMPTS", 6, 1, 20)?,
                timeout: secs(r.bounded("LOOKOUT_ALERT_TIMEOUT_SECS", 10, 1, 60)?),
                throttle: secs(r.bounded("LOOKOUT_ALERT_THROTTLE_SECS", 900, 0, 86_400)?),
                smtp: smtp(&r)?,
            },
            ai: ai_config(&r)?,
            api: ApiLimits {
                rate_limit_per_min: r.bounded("LOOKOUT_RATE_LIMIT_PER_MIN", 600, 0, 1_000_000)?,
                max_request_bytes: r.bounded(
                    "LOOKOUT_MAX_REQUEST_BYTES",
                    64 * 1024,
                    1024,
                    16 * 1024 * 1024,
                )?,
                trusted_proxies: r.parse_with(
                    "LOOKOUT_TRUSTED_PROXIES",
                    Vec::new(),
                    parse_networks,
                )?,
                docs_enabled: r.parse("LOOKOUT_API_DOCS_ENABLED", true)?,
                sse_max_connections_per_token: r.bounded(
                    "LOOKOUT_SSE_MAX_CONNECTIONS_PER_TOKEN",
                    5,
                    1,
                    100,
                )?,
                sse_heartbeat: secs(r.bounded("LOOKOUT_SSE_HEARTBEAT_SECS", 15, 1, 300)?),
                sse_poll_interval: Duration::from_secs(1),
            },
            metrics: MetricsConfig {
                bind: r.parse_with("LOOKOUT_METRICS_BIND", None, |v| {
                    v.parse().map(Some).map_err(|e| format!("{e}"))
                })?,
                token: r.optional_secret("LOOKOUT_METRICS_TOKEN")?,
            },
            shutdown_grace,
            data: data_config(&r)?,
            auth: AuthConfig::default(),
            allow_insecure: r.parse("LOOKOUT_ALLOW_INSECURE", false)?,
        };
        config.analysis.queue_ai = config.ai.enabled();
        let config = match r.raw("LOOKOUT_PHRASES_FILE") {
            None => config,
            Some(path) => {
                let text =
                    std::fs::read_to_string(path.trim()).map_err(|e| ConfigError::Invalid {
                        var: "LOOKOUT_PHRASES_FILE".into(),
                        message: format!("could not read {path}: {e}"),
                    })?;
                config.analysis.signals = config.analysis.signals.with_extra_phrases(&text);
                config
            }
        };
        let mut config = config;
        config.data.ssrf = config.ssrf.clone();
        config.auth = AuthConfig {
            // Lockout and rate limiting agree on who the client is.
            trusted_proxies: config.api.trusted_proxies.clone(),
            ..auth_config(&r, &config.alerts.public_url)?
        };
        config.check_auth()?;
        config.check_production()?;
        Ok(config)
    }

    /// `none` is for a trusted network only: refuse it on a public bind
    /// address or in production unless explicitly acknowledged.
    fn check_auth(&self) -> Result<(), ConfigError> {
        if self.auth.mode != AuthMode::None || self.allow_insecure {
            return Ok(());
        }
        if self.env == Environment::Production {
            return Err(ConfigError::InsecureAuth {
                reason: "LOOKOUT_ENV=production",
            });
        }
        if !self.bind.ip().is_loopback() {
            return Err(ConfigError::InsecureAuth {
                reason: "LOOKOUT_BIND is not a loopback address",
            });
        }
        Ok(())
    }

    /// Refuse example credentials and a missing or placeholder secret key
    /// when running in production.
    fn check_production(&self) -> Result<(), ConfigError> {
        if self.env != Environment::Production {
            return Ok(());
        }
        let password = url::Url::parse(self.database_url.expose())
            .ok()
            .and_then(|u| u.password().map(str::to_owned));
        if password.is_some_and(|p| is_default_password(&p)) {
            return Err(ConfigError::DefaultCredentials {
                var: "DATABASE_URL".into(),
            });
        }
        match &self.secret_keys {
            None => Err(ConfigError::SecretKey { problem: "not set" }),
            Some(keys) if keys.current.is_placeholder() => Err(ConfigError::SecretKey {
                problem: "a placeholder value",
            }),
            Some(_) => Ok(()),
        }
    }
}

fn is_default_password(password: &str) -> bool {
    let p = password.to_ascii_lowercase();
    DEFAULT_PASSWORDS.contains(&p.as_str())
        || p.contains("changeme")
        || p.contains("change_me")
        || p.contains("change-me")
        || p.contains("example")
        || p.contains("placeholder")
}

/// `LOOKOUT_LOG_FORMAT`, read on its own because logging starts before the
/// rest of the configuration is loaded.
pub fn log_format(env: &impl Env) -> Result<LogFormat, ConfigError> {
    Reader(env).parse_with("LOOKOUT_LOG_FORMAT", LogFormat::Json, |v| match v {
        "json" => Ok(LogFormat::Json),
        "text" => Ok(LogFormat::Text),
        _ => Err("expected json or text".into()),
    })
}

pub fn default_user_agent() -> String {
    format!(
        "Lookout/{} (+https://github.com/jusso-dev/lookout)",
        env!("CARGO_PKG_VERSION")
    )
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn parse_origins(value: &str) -> Result<Vec<HeaderValue>, String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|origin| {
            let url = url::Url::parse(origin).map_err(|e| format!("{origin:?}: {e}"))?;
            let is_bare_origin = matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.path() == "/"
                && url.query().is_none()
                && !origin.ends_with('/');
            if !is_bare_origin {
                return Err(format!(
                    "{origin:?} must be an origin like https://lookout.example.com (no path)"
                ));
            }
            HeaderValue::from_str(origin).map_err(|e| format!("{origin:?}: {e}"))
        })
        .collect()
}

/// `LOOKOUT_AUTH_MODE` and the session, sign-in and OIDC settings. Cookies are
/// `Secure` by default when the public URL is https.
fn auth_config<E: Env>(
    r: &Reader<'_, E>,
    public_url: &url::Url,
) -> Result<AuthConfig, ConfigError> {
    let defaults = AuthConfig::default();
    let mode = r.parse_with("LOOKOUT_AUTH_MODE", defaults.mode, |v| match v {
        "password" => Ok(AuthMode::Password),
        "oidc" => Ok(AuthMode::Oidc),
        "none" => Ok(AuthMode::None),
        _ => Err("expected password, oidc or none".into()),
    })?;
    let oidc = oidc_config(r, mode)?;
    Ok(AuthConfig {
        mode,
        session_ttl: secs(3600 * r.bounded("LOOKOUT_SESSION_TTL_HOURS", 168, 1, 8760)?),
        cookie_secure: r.parse("LOOKOUT_COOKIE_SECURE", public_url.scheme() == "https")?,
        login_max_attempts: r.bounded("LOOKOUT_LOGIN_MAX_ATTEMPTS", 10, 1, 1000)?,
        lockout: secs(60 * r.bounded("LOOKOUT_LOGIN_LOCKOUT_MINUTES", 15, 1, 1440)?),
        password_reset_ttl: secs(
            60 * r.bounded("LOOKOUT_PASSWORD_RESET_TTL_MINUTES", 60, 5, 1440)?,
        ),
        password_reset_allow_insecure_smtp: r
            .parse("LOOKOUT_PASSWORD_RESET_ALLOW_INSECURE_SMTP", false)?,
        trusted_proxies: Vec::new(),
        oidc,
    })
}

fn oidc_config<E: Env>(
    r: &Reader<'_, E>,
    mode: AuthMode,
) -> Result<Option<OidcConfig>, ConfigError> {
    let issuer = r.parse_with("LOOKOUT_OIDC_ISSUER", None, |v| {
        let url = url::Url::parse(v).map_err(|e| e.to_string())?;
        if url.scheme() != "https" || url.host().is_none() {
            return Err("must be an https URL".into());
        }
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("must not contain credentials, query or fragment".into());
        }
        Ok(Some(v.to_owned()))
    })?;
    let client_id = r.raw("LOOKOUT_OIDC_CLIENT_ID").map(|s| s.trim().to_owned());
    let client_secret = r.optional_secret("LOOKOUT_OIDC_CLIENT_SECRET")?;
    let token_auth_method = r.parse_with(
        "LOOKOUT_OIDC_TOKEN_AUTH_METHOD",
        OidcTokenAuthMethod::ClientSecretBasic,
        |v| match v {
            "client_secret_basic" => Ok(OidcTokenAuthMethod::ClientSecretBasic),
            "client_secret_post" => Ok(OidcTokenAuthMethod::ClientSecretPost),
            _ => Err("expected client_secret_basic or client_secret_post".into()),
        },
    )?;
    let scopes = r.parse("LOOKOUT_OIDC_SCOPES", "openid email profile".to_owned())?;
    let allow_signup = r.parse("LOOKOUT_OIDC_ALLOW_SIGNUP", false)?;
    let default_role = r.parse_with("LOOKOUT_OIDC_DEFAULT_ROLE", Role::Viewer, |v| {
        Role::parse(v).ok_or_else(|| "expected viewer, editor or owner".into())
    })?;
    let provider_name = r.parse("LOOKOUT_OIDC_PROVIDER_NAME", "OIDC".to_owned())?;

    let configured = issuer.is_some() || client_id.is_some();
    if mode == AuthMode::Oidc || configured {
        let Some(issuer) = issuer else {
            return Err(ConfigError::Missing {
                var: "LOOKOUT_OIDC_ISSUER (OIDC sign-in is enabled)".into(),
            });
        };
        let Some(client_id) = client_id else {
            return Err(ConfigError::Missing {
                var: "LOOKOUT_OIDC_CLIENT_ID (OIDC sign-in is enabled)".into(),
            });
        };
        return Ok(Some(OidcConfig {
            issuer,
            client_id,
            client_secret,
            token_auth_method,
            scopes,
            allow_signup,
            default_role,
            provider_name,
            allow_insecure_http_loopback_for_tests: false,
        }));
    }
    Ok(None)
}

/// `LOOKOUT_SECRET_KEY` (required in production) and, during a rotation,
/// `LOOKOUT_SECRET_KEY_PREVIOUS`. Both accept `_FILE`.
fn secret_keys<E: Env>(r: &Reader<'_, E>) -> Result<Option<Keyring>, ConfigError> {
    let key = |var: &str| -> Result<Option<SecretKey>, ConfigError> {
        r.optional_secret(var)?
            .map(|s| {
                SecretKey::from_base64(s.expose()).map_err(|message| ConfigError::Invalid {
                    var: var.into(),
                    message,
                })
            })
            .transpose()
    };
    let current = key("LOOKOUT_SECRET_KEY")?;
    let previous = key("LOOKOUT_SECRET_KEY_PREVIOUS")?;
    match (current, previous) {
        (Some(current), previous) => Ok(Some(Keyring { current, previous })),
        (None, Some(_)) => Err(ConfigError::Missing {
            var: "LOOKOUT_SECRET_KEY (LOOKOUT_SECRET_KEY_PREVIOUS is set)".into(),
        }),
        (None, None) => Ok(None),
    }
}

fn data_config<E: Env>(r: &Reader<'_, E>) -> Result<DataConfig, ConfigError> {
    let d = DataConfig::default();
    let mut allowed_methods = r.parse_with("LOOKOUT_ALLOWED_METHODS", d.allowed_methods, |v| {
        v.split(',')
            .map(|m| m.trim().to_ascii_uppercase())
            .filter(|m| !m.is_empty())
            .map(|m| {
                if crate::request::METHODS.contains(&m.as_str()) {
                    Ok(m)
                } else {
                    Err(format!("{m} is not one of GET, HEAD, POST"))
                }
            })
            .collect()
    })?;
    if !r.parse("LOOKOUT_ALLOW_POST_REQUESTS", true)? {
        allowed_methods.retain(|m| m != "POST");
    }
    let days = |var, default| r.bounded(var, default, 0, 36_500);
    let p = d.retention;
    Ok(DataConfig {
        default_tz: r.parse_with("LOOKOUT_DEFAULT_TZ", d.default_tz, crate::schedule::zone)?,
        allowed_methods,
        retention: crate::retention::Policy {
            days: days("LOOKOUT_RETENTION_DAYS", p.days)?,
            snapshots: r.bounded("LOOKOUT_RETENTION_SNAPSHOTS", p.snapshots, 0, 1_000_000)?,
            errors_days: days("LOOKOUT_RETENTION_ERRORS_DAYS", p.errors_days)?,
            deliveries_days: days("LOOKOUT_RETENTION_DELIVERIES_DAYS", p.deliveries_days)?,
            audit_days: days("LOOKOUT_RETENTION_AUDIT_DAYS", p.audit_days)?,
        },
        prune_interval: secs(r.bounded("LOOKOUT_PRUNE_INTERVAL_SECS", 3600, 60, 604_800)?),
        prune_batch: r.bounded("LOOKOUT_PRUNE_BATCH", d.prune_batch, 1, 100_000)?,
        max_import_bytes: r.bounded(
            "LOOKOUT_MAX_IMPORT_BYTES",
            d.max_import_bytes,
            1024,
            1024 * 1024 * 1024,
        )?,
        export_history_default: r.parse("LOOKOUT_EXPORT_INCLUDE_HISTORY_DEFAULT", false)?,
        ssrf: d.ssrf,
        storage: storage_config(r)?,
        visual: visual_config(r)?,
    })
}

fn visual_config<E: Env>(r: &Reader<'_, E>) -> Result<VisualConfig, ConfigError> {
    let browser_url = r.parse_with("LOOKOUT_BROWSER_URL", None, |v| {
        let url = url::Url::parse(v).map_err(|e| e.to_string())?;
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
            return Err("must be an http or https URL".into());
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
            return Err("must not contain credentials or a query".into());
        }
        Ok(Some(url))
    })?;
    let screenshot_dir = r
        .raw("LOOKOUT_SCREENSHOT_DIR")
        .map(|s| std::path::PathBuf::from(s.trim()));
    let render_timeout = secs(r.bounded(
        "LOOKOUT_RENDER_TIMEOUT_SECS",
        DEFAULT_RENDER_TIMEOUT_SECS,
        5,
        300,
    )?);
    let max_concurrency = r.bounded(
        "LOOKOUT_BROWSER_MAX_CONCURRENCY",
        DEFAULT_BROWSER_MAX_CONCURRENCY,
        1,
        32,
    )?;
    let default_threshold_pct = r.bounded(
        "LOOKOUT_VISUAL_DEFAULT_THRESHOLD_PCT",
        DEFAULT_VISUAL_THRESHOLD_PCT,
        0.0,
        100.0,
    )?;
    Ok(VisualConfig {
        browser_url,
        screenshot_dir,
        render_timeout,
        max_concurrency,
        default_threshold_pct,
    })
}

fn storage_config<E: Env>(r: &Reader<'_, E>) -> Result<StorageConfig, ConfigError> {
    let d = StorageConfig::default();
    let compress_bodies = r.parse("LOOKOUT_COMPRESS_BODIES", d.compress_bodies)?;
    let offload_threshold_bytes = r.bounded(
        "LOOKOUT_BODY_OFFLOAD_THRESHOLD_BYTES",
        d.offload_threshold_bytes,
        0,
        100 * 1024 * 1024,
    )?;

    let local_dir = r
        .raw("LOOKOUT_OBJECT_STORAGE_DIR")
        .map(|s| s.trim().to_owned());
    let bucket = r.raw("LOOKOUT_S3_BUCKET").map(|s| s.trim().to_owned());
    let endpoint = r.parse_with("LOOKOUT_S3_ENDPOINT", None, |v| {
        let url = url::Url::parse(v).map_err(|e| e.to_string())?;
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
            return Err("must be an http or https URL".into());
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
            return Err(
                "must not contain credentials or a query; use LOOKOUT_S3_ACCESS_KEY and LOOKOUT_S3_SECRET_KEY"
                    .into(),
            );
        }
        Ok(Some(url))
    })?;
    let region = r.parse("LOOKOUT_S3_REGION", "us-east-1".to_owned())?;
    let force_path_style = r.parse("LOOKOUT_S3_FORCE_PATH_STYLE", true)?;
    let prefix = r.parse_with("LOOKOUT_S3_PREFIX", None, |v| {
        let trimmed = v.trim_matches('/');
        if trimmed.is_empty() {
            return Ok(None);
        }
        crate::storage::validate_key(trimmed).map_err(|e| e.to_string())?;
        Ok(Some(trimmed.to_owned()))
    })?;
    let access_key = r.optional_secret("LOOKOUT_S3_ACCESS_KEY")?;
    let secret_key = r.optional_secret("LOOKOUT_S3_SECRET_KEY")?;

    let any_s3 = bucket.is_some()
        || endpoint.is_some()
        || access_key.is_some()
        || secret_key.is_some()
        || prefix.is_some();

    let backend = if any_s3 {
        if local_dir.is_some() {
            return Err(ConfigError::Invalid {
                var: "LOOKOUT_OBJECT_STORAGE_DIR".into(),
                message: "cannot be set at the same time as LOOKOUT_S3_*".into(),
            });
        }
        let bucket = bucket.ok_or_else(|| ConfigError::Missing {
            var: "LOOKOUT_S3_BUCKET (LOOKOUT_S3_* is set)".into(),
        })?;
        let access_key = access_key.ok_or_else(|| ConfigError::Missing {
            var: "LOOKOUT_S3_ACCESS_KEY (LOOKOUT_S3_BUCKET is set)".into(),
        })?;
        let secret_key = secret_key.ok_or_else(|| ConfigError::Missing {
            var: "LOOKOUT_S3_SECRET_KEY (LOOKOUT_S3_BUCKET is set)".into(),
        })?;
        let s3 = S3Config {
            endpoint,
            bucket,
            region,
            access_key,
            secret_key,
            force_path_style,
            prefix,
        };
        // Validate S3 settings upfront so misconfiguration fails fast at start.
        crate::storage::S3ObjectStore::new(s3.clone()).map_err(|e| ConfigError::Invalid {
            var: "LOOKOUT_S3_BUCKET".into(),
            message: e.to_string(),
        })?;
        ObjectBackendConfig::S3(s3)
    } else if let Some(dir) = local_dir {
        ObjectBackendConfig::Local { dir: dir.into() }
    } else {
        ObjectBackendConfig::None
    };

    Ok(StorageConfig {
        compress_bodies,
        offload_threshold_bytes,
        max_decompressed_bytes: d.max_decompressed_bytes,
        backend,
        object_store: None,
    })
}

/// `LOOKOUT_AI_*`. An unknown provider logs a warning and leaves AI off; a
/// real provider needs a base URL and a model.
fn ai_config<E: Env>(r: &Reader<'_, E>) -> Result<AiConfig, ConfigError> {
    let defaults = AiConfig::default();
    let provider = match r.raw("LOOKOUT_AI_PROVIDER").as_deref().map(str::trim) {
        None | Some("none") => AiProvider::None,
        Some("openai-compatible") => AiProvider::OpenAiCompatible,
        Some("mock") => AiProvider::Mock,
        Some(other) => {
            tracing::warn!(
                provider = other,
                "unknown LOOKOUT_AI_PROVIDER; AI analysis is off (expected none or openai-compatible)"
            );
            AiProvider::None
        }
    };
    let base_url = r.parse_with("LOOKOUT_AI_BASE_URL", None, |v| {
        let url = url::Url::parse(v).map_err(|e| e.to_string())?;
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
            return Err("must be an http or https URL".into());
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
            return Err("must not contain credentials or a query; use LOOKOUT_AI_API_KEY".into());
        }
        Ok(Some(url))
    })?;
    let model = r.raw("LOOKOUT_AI_MODEL").map(|m| m.trim().to_owned());
    let config = AiConfig {
        provider,
        base_url,
        model: model.clone().unwrap_or_default(),
        api_key: r.optional_secret("LOOKOUT_AI_API_KEY")?,
        timeout: secs(r.bounded("LOOKOUT_AI_TIMEOUT_SECS", 30, 1, 300)?),
        max_input_chars: r.bounded(
            "LOOKOUT_AI_MAX_INPUT_CHARS",
            defaults.max_input_chars,
            1000,
            200_000,
        )?,
        daily_call_budget: r.bounded(
            "LOOKOUT_AI_DAILY_CALL_BUDGET",
            defaults.daily_call_budget,
            0,
            1_000_000,
        )?,
        allow_private_base_url: r.parse("LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL", false)?,
    };
    if config.provider == AiProvider::OpenAiCompatible {
        for (var, missing) in [
            ("LOOKOUT_AI_BASE_URL", config.base_url.is_none()),
            ("LOOKOUT_AI_MODEL", model.is_none()),
        ] {
            if missing {
                return Err(ConfigError::Missing {
                    var: format!("{var} (LOOKOUT_AI_PROVIDER is set)"),
                });
            }
        }
    }
    Ok(config)
}

fn parse_public_url(value: &str) -> Result<url::Url, String> {
    let mut url = url::Url::parse(value).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err("must be an http or https URL".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("must not have a query or fragment".into());
    }
    // A trailing slash makes `Url::join` keep any path prefix.
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

/// CIDRs or bare addresses, comma separated.
fn parse_networks(value: &str) -> Result<Vec<IpNet>, String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<IpNet>()
                .or_else(|_| s.parse::<std::net::IpAddr>().map(IpNet::from))
                .map(|n| n.trunc())
                .map_err(|_| format!("{s:?} is not a CIDR or IP address"))
        })
        .collect()
}

/// `LOOKOUT_SMTP_URL` (accepts `_FILE`) and `LOOKOUT_SMTP_FROM`.
///
/// TLS is either implicit (`smtps://`) or required STARTTLS
/// (`smtp://...?tls=required`), with certificate verification always on.
/// Plain `smtp://` is allowed only without credentials, for a local relay.
/// `tls=opportunistic` is refused because it silently falls back to plain
/// text.
fn smtp<E: Env>(r: &Reader<'_, E>) -> Result<Option<SmtpConfig>, ConfigError> {
    let Some(url) = r.optional_secret("LOOKOUT_SMTP_URL")? else {
        return Ok(None);
    };
    let invalid = |message: &str| ConfigError::Invalid {
        var: "LOOKOUT_SMTP_URL".into(),
        message: message.into(),
    };
    let parsed = url::Url::parse(url.expose())
        .map_err(|_| invalid("expected smtps://host:465 or smtp://host:587?tls=required"))?;
    let tls = parsed
        .query_pairs()
        .find(|(k, _)| k == "tls")
        .map(|(_, v)| v.into_owned());
    let encrypted = match (parsed.scheme(), tls.as_deref()) {
        ("smtps", None) | ("smtp", Some("required")) => true,
        ("smtp", None) => false,
        ("smtp", Some("opportunistic")) => {
            return Err(invalid(
                "tls=opportunistic can fall back to plain text; use tls=required or smtps://",
            ));
        }
        _ => {
            return Err(invalid(
                "expected smtps://host:465 or smtp://host:587?tls=required",
            ));
        }
    };
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(invalid("must include a host"));
    }
    if !encrypted && (parsed.password().is_some() || !parsed.username().is_empty()) {
        return Err(invalid(
            "credentials need TLS; use smtps:// or ?tls=required",
        ));
    }
    let from = r
        .raw("LOOKOUT_SMTP_FROM")
        .ok_or_else(|| ConfigError::Missing {
            var: "LOOKOUT_SMTP_FROM (LOOKOUT_SMTP_URL is set)".into(),
        })?;
    let from = from.trim().to_owned();
    from.parse::<lettre::message::Mailbox>()
        .map_err(|e| ConfigError::Invalid {
            var: "LOOKOUT_SMTP_FROM".into(),
            message: e.to_string(),
        })?;
    Ok(Some(SmtpConfig { url, from }))
}

fn parse_allow_list(value: &str) -> Result<Vec<AllowEntry>, String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(AllowEntry::from_str)
        .collect()
}

struct Reader<'a, E: Env>(&'a E);

impl<E: Env> Reader<'_, E> {
    /// Non-empty raw value of a variable.
    fn raw(&self, var: &str) -> Option<String> {
        self.0.var(var).filter(|v| !v.trim().is_empty())
    }

    fn parse_with<T>(
        &self,
        var: &str,
        default: T,
        parse: impl FnOnce(&str) -> Result<T, String>,
    ) -> Result<T, ConfigError> {
        match self.raw(var) {
            None => Ok(default),
            Some(v) => parse(v.trim()).map_err(|message| ConfigError::Invalid {
                var: var.into(),
                message,
            }),
        }
    }

    fn parse<T: FromStr>(&self, var: &str, default: T) -> Result<T, ConfigError>
    where
        T::Err: fmt::Display,
    {
        self.parse_with(var, default, |v| {
            v.parse().map_err(|e: T::Err| e.to_string())
        })
    }

    fn bounded<T>(&self, var: &str, default: T, min: T, max: T) -> Result<T, ConfigError>
    where
        T: FromStr + PartialOrd + fmt::Display + Copy,
        T::Err: fmt::Display,
    {
        let value = self.parse(var, default)?;
        if value < min || value > max {
            return Err(ConfigError::Invalid {
                var: var.into(),
                message: format!("must be between {min} and {max}, got {value}"),
            });
        }
        Ok(value)
    }

    /// A required secret, from `<var>_FILE` if set, else `<var>`.
    fn secret(&self, var: &str) -> Result<Secret, ConfigError> {
        self.optional_secret(var)?
            .ok_or_else(|| ConfigError::Missing { var: var.into() })
    }

    /// An optional secret, from `<var>_FILE` if set, else `<var>`.
    fn optional_secret(&self, var: &str) -> Result<Option<Secret>, ConfigError> {
        let file_var = format!("{var}_FILE");
        if let Some(path) = self.raw(&file_var) {
            if self.raw(var).is_some() {
                tracing::warn!(
                    variable = var,
                    "both {var} and {file_var} are set; using {file_var}"
                );
            }
            let contents = std::fs::read_to_string(&path).map_err(|e| ConfigError::File {
                var: var.into(),
                path: path.clone(),
                message: e.to_string(),
            })?;
            let value = contents.trim_end_matches(['\n', '\r']);
            if value.is_empty() {
                return Err(ConfigError::File {
                    var: var.into(),
                    path,
                    message: "file is empty".into(),
                });
            }
            return Ok(Some(Secret::new(value)));
        }
        Ok(self.raw(var).map(Secret::new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Write;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    const DB: (&str, &str) = ("DATABASE_URL", "postgres://app:Str0ng-unique-pw@db/lookout");
    const KEY: (&str, &str) = (
        "LOOKOUT_SECRET_KEY",
        "CoepXDjsk1Yd5V7jEX6Cn59+MiwYinZMRO3LfuQz4Lc=",
    );

    #[test]
    fn defaults_apply() {
        let c = Config::load(&env(&[DB])).unwrap();
        assert_eq!(c.env, Environment::Development);
        assert_eq!(c.bind.to_string(), "0.0.0.0:8080");
        assert_eq!(c.worker.tick, Duration::from_secs(15));
        assert_eq!(c.worker.batch, 20);
        assert_eq!(c.worker.concurrency, 8);
        assert_eq!(c.worker.per_host_concurrency, 2);
        assert_eq!(c.worker.lease, Duration::from_secs(300));
        assert_eq!(c.fetch.timeout, Duration::from_secs(20));
        assert_eq!(c.fetch.max_body_bytes, 5_242_880);
        assert_eq!(c.fetch.max_redirects, 5);
        assert_eq!(c.fetch.attempts, 3);
        assert!(c.fetch.user_agent.starts_with("Lookout/"));
        assert_eq!(c.api_max_page_size, 200);
        assert!(c.cors_origins.is_empty());
        assert!(!c.ssrf.allow_private);
        assert_eq!(c.analysis.html, HtmlLimits::default());
        assert_eq!(c.analysis.signals, signals::Config::default());
        assert_eq!(c.worker.host_min_gap, Duration::from_secs(1));
        assert!(c.worker.respect_robots);
        assert_eq!(c.shutdown_grace, Duration::from_secs(25));
        assert_eq!(c.alerts.throttle, Duration::from_secs(900));
        assert!(c.alerts.smtp.is_none());
        assert_eq!(c.api.rate_limit_per_min, 600);
        assert_eq!(c.api.max_request_bytes, 65_536);
        assert!(c.metrics.bind.is_none(), "metrics are opt-in");
    }

    #[test]
    fn v02_settings_parse() {
        let c = Config::load(&env(&[
            DB,
            ("LOOKOUT_TRUSTED_PROXIES", "172.16.0.0/12, 10.0.0.1"),
            ("LOOKOUT_METRICS_BIND", "127.0.0.1:9090"),
            ("LOOKOUT_METRICS_TOKEN", "metrics-token-value"),
            ("LOOKOUT_SMTP_URL", "smtps://user:pw@mail.example:465"),
            ("LOOKOUT_SMTP_FROM", "Lookout <lookout@example.com>"),
            ("LOOKOUT_ALERT_THROTTLE_SECS", "0"),
        ]))
        .unwrap();
        assert_eq!(c.api.trusted_proxies.len(), 2);
        assert_eq!(c.metrics.bind.unwrap().port(), 9090);
        assert_eq!(c.alerts.throttle, Duration::ZERO);
        let debug = format!("{c:?}");
        assert!(!debug.contains("metrics-token-value") && !debug.contains("user:pw"));

        for (url, ok) in [
            ("smtp://mail.example:587?tls=required", true),
            ("smtp://127.0.0.1:1025", true),
            ("smtp://u:p@mail.example:25", false),
            ("smtp://mail.example?tls=opportunistic", false),
            ("http://mail.example", false),
        ] {
            let r = Config::load(&env(&[
                DB,
                ("LOOKOUT_SMTP_URL", url),
                ("LOOKOUT_SMTP_FROM", "a@example.com"),
            ]));
            assert_eq!(r.is_ok(), ok, "{url}: {r:?}");
        }
        let err =
            Config::load(&env(&[DB, ("LOOKOUT_SMTP_URL", "smtps://mail.example")])).unwrap_err();
        assert!(matches!(err, ConfigError::Missing { .. }), "{err}");
    }

    #[test]
    fn analysis_settings_and_phrases_file() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "# local phrases\nnous avons pirate").unwrap();
        let c = Config::load(&env(&[
            DB,
            ("LOOKOUT_SHRINK_RATIO", "0.5"),
            ("LOOKOUT_MIN_BODY_FOR_SHRINK", "100"),
            ("LOOKOUT_HTML_MAX_DEPTH", "64"),
            ("LOOKOUT_PHRASES_FILE", file.path().to_str().unwrap()),
        ]))
        .unwrap();
        assert_eq!(c.analysis.signals.shrink_ratio, 0.5);
        assert_eq!(c.analysis.signals.min_body_for_shrink, 100);
        assert_eq!(c.analysis.html.max_depth, 64);
        let phrases = &c.analysis.signals.phrases;
        assert_eq!(phrases.last().unwrap(), "nous avons pirate");
        assert!(
            phrases.iter().any(|p| p == "hacked by"),
            "defaults are kept"
        );

        let err = Config::load(&env(&[
            DB,
            ("LOOKOUT_PHRASES_FILE", "/nonexistent/phrases"),
        ]))
        .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("LOOKOUT_PHRASES_FILE is invalid"),
            "{err}"
        );
    }

    #[test]
    fn missing_database_url_names_variable() {
        let err = Config::load(&env(&[])).unwrap_err();
        assert_eq!(err.to_string(), "DATABASE_URL is required but not set");
    }

    #[test]
    fn invalid_values_name_the_variable() {
        for (var, value) in [
            ("LOOKOUT_BIND", "nope"),
            ("LOOKOUT_WORKER_TICK_SECS", "abc"),
            ("LOOKOUT_WORKER_CONCURRENCY", "0"),
            ("LOOKOUT_LEASE_SECS", "5"),
            ("LOOKOUT_SSRF_ALLOW_PRIVATE", "maybe"),
            ("LOOKOUT_SSRF_ALLOW", "10.0.0.0/99"),
            ("LOOKOUT_CORS_ORIGIN", "https://ui.example/path"),
            ("LOOKOUT_ENV", "staging"),
            ("LOOKOUT_SHRINK_RATIO", "1.5"),
            ("LOOKOUT_HTML_MAX_DEPTH", "1"),
            ("LOOKOUT_ALERT_MAX_ATTEMPTS", "0"),
            ("LOOKOUT_PUBLIC_URL", "mailto:a@b"),
            ("LOOKOUT_DEFAULT_TZ", "Mars/Base"),
            ("LOOKOUT_ALLOWED_METHODS", "GET,DELETE"),
            ("LOOKOUT_RETENTION_DAYS", "-1"),
            ("LOOKOUT_PRUNE_INTERVAL_SECS", "1"),
            ("LOOKOUT_AI_TIMEOUT_SECS", "0"),
            ("LOOKOUT_AI_DAILY_CALL_BUDGET", "-1"),
            ("LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL", "sometimes"),
            ("LOOKOUT_TRUSTED_PROXIES", "proxy.example"),
            ("LOOKOUT_METRICS_BIND", "nope"),
            ("LOOKOUT_RESPECT_ROBOTS", "sometimes"),
            ("LOOKOUT_DOM_DISTANCE_THRESHOLD", "2"),
            ("LOOKOUT_MAX_REQUEST_BYTES", "10"),
        ] {
            let err = Config::load(&env(&[DB, (var, value)])).unwrap_err();
            assert!(
                matches!(&err, ConfigError::Invalid { var: v, .. } if v == var),
                "{var}={value} gave {err}"
            );
            assert!(err.to_string().starts_with(var), "{err}");
        }
    }

    #[test]
    fn cors_origins_parse_as_list() {
        let c = Config::load(&env(&[
            DB,
            (
                "LOOKOUT_CORS_ORIGIN",
                "https://ui.example.com, http://localhost:5173",
            ),
        ]))
        .unwrap();
        assert_eq!(c.cors_origins.len(), 2);
        assert_eq!(c.cors_origins[1], "http://localhost:5173");
    }

    #[test]
    fn debug_output_redacts_secrets() {
        let c = Config::load(&env(&[DB])).unwrap();
        let debug = format!("{c:?}");
        assert!(!debug.contains("Str0ng-unique-pw"), "{debug}");
        assert!(debug.contains("[redacted]"));
    }

    #[test]
    fn secret_file_is_read_and_wins_over_env() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "postgres://app:from-file-pw@db/lookout").unwrap();
        let path = file.path().to_str().unwrap();

        let only_file = Config::load(&env(&[("DATABASE_URL_FILE", path)])).unwrap();
        assert_eq!(
            only_file.database_url.expose(),
            "postgres://app:from-file-pw@db/lookout"
        );

        let (logs, both) = crate::logging::capture(|| {
            Config::load(&env(&[DB, ("DATABASE_URL_FILE", path)])).unwrap()
        });
        assert_eq!(
            both.database_url.expose(),
            "postgres://app:from-file-pw@db/lookout"
        );
        assert!(
            logs.contains("both DATABASE_URL and DATABASE_URL_FILE are set"),
            "{logs}"
        );
        assert!(!logs.contains("from-file-pw") && !logs.contains("Str0ng"));
    }

    #[test]
    fn unreadable_or_empty_secret_file_is_an_error() {
        let err = Config::load(&env(&[("DATABASE_URL_FILE", "/nonexistent/lookout")])).unwrap_err();
        assert!(matches!(err, ConfigError::File { ref var, .. } if var == "DATABASE_URL"));

        let empty = tempfile::NamedTempFile::new().unwrap();
        let err = Config::load(&env(&[(
            "DATABASE_URL_FILE",
            empty.path().to_str().unwrap(),
        )]))
        .unwrap_err();
        assert!(err.to_string().contains("file is empty"), "{err}");
    }

    #[test]
    fn production_refuses_default_passwords() {
        for url in [
            "postgres://lookout:lookout@db/lookout",
            "postgres://lookout:CHANGEME@db/lookout",
            "postgres://lookout:change-me-please@db/lookout",
            "postgres://lookout:postgres@db/lookout",
        ] {
            let err = Config::load(&env(&[
                ("LOOKOUT_ENV", "production"),
                ("DATABASE_URL", url),
            ]))
            .unwrap_err();
            assert_eq!(
                err,
                ConfigError::DefaultCredentials {
                    var: "DATABASE_URL".into()
                }
            );
            assert!(
                err.to_string()
                    .contains("Set a strong, unique database password")
            );
            // Same URL is fine outside production.
            Config::load(&env(&[("DATABASE_URL", url)])).unwrap();
        }
        Config::load(&env(&[("LOOKOUT_ENV", "production"), DB, KEY])).unwrap();
    }

    #[test]
    fn production_requires_a_real_secret_key() {
        let prod = ("LOOKOUT_ENV", "production");
        let err = Config::load(&env(&[prod, DB])).unwrap_err();
        assert_eq!(err, ConfigError::SecretKey { problem: "not set" });
        assert!(err.to_string().contains("openssl rand -base64 32"), "{err}");

        let zeros = (
            "LOOKOUT_SECRET_KEY",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let err = Config::load(&env(&[prod, DB, zeros])).unwrap_err();
        assert!(matches!(err, ConfigError::SecretKey { .. }), "{err}");

        // Outside production the key is optional and placeholders are allowed.
        assert!(Config::load(&env(&[DB])).unwrap().secret_keys.is_none());
        Config::load(&env(&[DB, zeros])).unwrap();
    }

    #[test]
    fn secret_key_parsing_and_rotation() {
        let c = Config::load(&env(&[DB, KEY])).unwrap();
        assert!(c.secret_keys.unwrap().previous.is_none());

        let err = Config::load(&env(&[DB, ("LOOKOUT_SECRET_KEY", "changeme")])).unwrap_err();
        assert!(
            matches!(&err, ConfigError::Invalid { var, .. } if var == "LOOKOUT_SECRET_KEY"),
            "{err}"
        );
        assert!(!err.to_string().contains("changeme"), "{err}");

        let previous = (
            "LOOKOUT_SECRET_KEY_PREVIOUS",
            "UyoERo6DyV4P2wJ/z+EfJEnLh9PEPYbIHiBOddeXqx8=",
        );
        let c = Config::load(&env(&[DB, KEY, previous])).unwrap();
        assert!(c.secret_keys.unwrap().previous.is_some());
        assert!(matches!(
            Config::load(&env(&[DB, previous])).unwrap_err(),
            ConfigError::Missing { .. }
        ));

        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{}", KEY.1).unwrap();
        let c = Config::load(&env(&[
            DB,
            ("LOOKOUT_SECRET_KEY_FILE", file.path().to_str().unwrap()),
        ]))
        .unwrap();
        assert!(c.secret_keys.is_some());
        assert!(!format!("{c:?}").contains(KEY.1));
    }

    #[test]
    fn public_url_gets_a_trailing_slash() {
        let c = Config::load(&env(&[DB])).unwrap();
        assert_eq!(c.alerts.public_url.as_str(), "http://localhost:8080/");
        assert_eq!(c.alerts.max_attempts, 6);
        let c = Config::load(&env(&[
            DB,
            ("LOOKOUT_PUBLIC_URL", "https://ops.example/lookout"),
        ]))
        .unwrap();
        assert_eq!(c.alerts.public_url.as_str(), "https://ops.example/lookout/");
        for bad in ["ftp://x", "https://x/?a=b", "nope"] {
            assert!(Config::load(&env(&[DB, ("LOOKOUT_PUBLIC_URL", bad)])).is_err());
        }
    }

    #[test]
    fn auth_settings_and_defaults() {
        let c = Config::load(&env(&[DB])).unwrap();
        assert_eq!(c.auth.mode, AuthMode::Password);
        assert_eq!(c.auth.session_ttl, Duration::from_secs(168 * 3600));
        assert_eq!(c.auth.login_max_attempts, 10);
        assert_eq!(c.auth.lockout, Duration::from_secs(15 * 60));
        assert!(!c.auth.cookie_secure, "http public URL");
        let c = Config::load(&env(&[DB, ("LOOKOUT_PUBLIC_URL", "https://x.example")])).unwrap();
        assert!(c.auth.cookie_secure, "https public URL");
        let c = Config::load(&env(&[
            DB,
            ("LOOKOUT_PUBLIC_URL", "https://x.example"),
            ("LOOKOUT_COOKIE_SECURE", "false"),
            ("LOOKOUT_SESSION_TTL_HOURS", "1"),
            ("LOOKOUT_LOGIN_MAX_ATTEMPTS", "3"),
            ("LOOKOUT_LOGIN_LOCKOUT_MINUTES", "2"),
        ]))
        .unwrap();
        assert!(!c.auth.cookie_secure);
        assert_eq!(c.auth.session_ttl, Duration::from_secs(3600));
        assert_eq!(c.auth.login_max_attempts, 3);
        assert_eq!(c.auth.lockout, Duration::from_secs(120));
        for (var, value) in [
            ("LOOKOUT_AUTH_MODE", "off"),
            ("LOOKOUT_LOGIN_MAX_ATTEMPTS", "0"),
            ("LOOKOUT_PASSWORD_RESET_TTL_MINUTES", "1"),
            ("LOOKOUT_OIDC_DEFAULT_ROLE", "admin"),
        ] {
            let err = Config::load(&env(&[DB, (var, value)])).unwrap_err();
            assert!(
                matches!(&err, ConfigError::Invalid { var: v, .. } if v == var),
                "{err}"
            );
        }
        // OIDC mode requires issuer and client id.
        assert!(matches!(
            Config::load(&env(&[DB, ("LOOKOUT_AUTH_MODE", "oidc")])).unwrap_err(),
            ConfigError::Missing { .. }
        ));
        let mut secret_file = tempfile::NamedTempFile::new().unwrap();
        writeln!(secret_file, "oidc-client-secret-value").unwrap();
        let c = Config::load(&env(&[
            DB,
            ("LOOKOUT_AUTH_MODE", "oidc"),
            ("LOOKOUT_OIDC_ISSUER", "https://idp.example.com/dex"),
            ("LOOKOUT_OIDC_CLIENT_ID", "lookout-web"),
            (
                "LOOKOUT_OIDC_CLIENT_SECRET_FILE",
                secret_file.path().to_str().unwrap(),
            ),
            ("LOOKOUT_OIDC_ALLOW_SIGNUP", "true"),
            ("LOOKOUT_OIDC_DEFAULT_ROLE", "editor"),
            ("LOOKOUT_OIDC_PROVIDER_NAME", "Acme SSO"),
        ]))
        .unwrap();
        assert_eq!(c.auth.mode, AuthMode::Oidc);
        let oidc = c.auth.oidc.as_ref().unwrap();
        assert_eq!(oidc.issuer, "https://idp.example.com/dex");
        assert_eq!(oidc.client_id, "lookout-web");
        assert_eq!(
            oidc.client_secret.as_ref().unwrap().expose(),
            "oidc-client-secret-value"
        );
        assert!(oidc.allow_signup);
        assert_eq!(oidc.default_role, Role::Editor);
        assert_eq!(oidc.provider_name, "Acme SSO");
        assert!(!format!("{c:?}").contains("oidc-client-secret-value"));
    }

    #[test]
    fn auth_none_needs_loopback_or_acknowledgement() {
        let none = ("LOOKOUT_AUTH_MODE", "none");
        let loopback = ("LOOKOUT_BIND", "127.0.0.1:8080");
        let ack = ("LOOKOUT_ALLOW_INSECURE", "true");
        let err = Config::load(&env(&[DB, none])).unwrap_err();
        assert!(matches!(err, ConfigError::InsecureAuth { .. }), "{err}");
        assert!(err.to_string().contains("LOOKOUT_ALLOW_INSECURE=true"));
        let c = Config::load(&env(&[DB, none, loopback])).unwrap();
        assert_eq!(c.auth.mode, AuthMode::None);
        Config::load(&env(&[DB, none, ack])).unwrap();

        let prod = ("LOOKOUT_ENV", "production");
        let err = Config::load(&env(&[prod, DB, KEY, none, loopback])).unwrap_err();
        assert_eq!(
            err,
            ConfigError::InsecureAuth {
                reason: "LOOKOUT_ENV=production"
            }
        );
        Config::load(&env(&[prod, DB, KEY, none, ack])).unwrap();
    }

    #[test]
    fn data_settings() {
        let c = Config::load(&env(&[DB])).unwrap().data;
        assert_eq!(c.default_tz, jiff::tz::TimeZone::UTC);
        assert_eq!(c.allowed_methods, ["GET", "HEAD", "POST"]);
        assert_eq!((c.retention.days, c.retention.snapshots), (90, 200));
        assert_eq!(
            (c.retention.errors_days, c.retention.deliveries_days),
            (30, 90)
        );
        assert_eq!(c.max_import_bytes, 50 * 1024 * 1024);
        let c = Config::load(&env(&[
            DB,
            ("LOOKOUT_DEFAULT_TZ", "Australia/Sydney"),
            ("LOOKOUT_ALLOW_POST_REQUESTS", "false"),
            ("LOOKOUT_RETENTION_SNAPSHOTS", "0"),
        ]))
        .unwrap()
        .data;
        assert_eq!(c.default_tz.iana_name(), Some("Australia/Sydney"));
        assert_eq!(c.allowed_methods, ["GET", "HEAD"]);
        assert_eq!(c.retention.snapshots, 0);
    }

    #[test]
    fn ai_is_off_by_default_and_unknown_provider_falls_back() {
        let c = Config::load(&env(&[DB])).unwrap();
        assert_eq!(c.ai.provider, AiProvider::None);
        assert!(!c.analysis.queue_ai);
        assert_eq!(c.ai.daily_call_budget, 200);
        assert_eq!(c.ai.max_input_chars, 12_000);
        assert_eq!(c.ai.timeout, Duration::from_secs(30));

        let (logs, c) = crate::logging::capture(|| {
            Config::load(&env(&[DB, ("LOOKOUT_AI_PROVIDER", "skynet")])).unwrap()
        });
        assert_eq!(c.ai.provider, AiProvider::None);
        assert!(logs.contains("unknown LOOKOUT_AI_PROVIDER"), "{logs}");
    }

    #[test]
    fn ai_provider_needs_url_and_model_and_hides_the_key() {
        let provider = ("LOOKOUT_AI_PROVIDER", "openai-compatible");
        let url = ("LOOKOUT_AI_BASE_URL", "https://api.example.com/v1");
        let model = ("LOOKOUT_AI_MODEL", "small-model");
        for partial in [[DB, provider, model], [DB, provider, url]] {
            assert!(matches!(
                Config::load(&env(&partial)).unwrap_err(),
                ConfigError::Missing { .. }
            ));
        }
        for bad in ["ftp://x", "https://user:pw@x/v1", "https://x/v1?key=abc"] {
            let err = Config::load(&env(&[DB, provider, model, ("LOOKOUT_AI_BASE_URL", bad)]))
                .unwrap_err();
            assert!(err.to_string().starts_with("LOOKOUT_AI_BASE_URL"), "{err}");
            assert!(!err.to_string().contains("abc"), "{err}");
        }

        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "sk-test-file-key-0123456789").unwrap();
        let c = Config::load(&env(&[
            DB,
            provider,
            url,
            model,
            ("LOOKOUT_AI_API_KEY_FILE", file.path().to_str().unwrap()),
            ("LOOKOUT_AI_DAILY_CALL_BUDGET", "10"),
        ]))
        .unwrap();
        assert!(c.ai.enabled() && c.analysis.queue_ai);
        assert_eq!(c.ai.daily_call_budget, 10);
        assert_eq!(
            c.ai.api_key.as_ref().unwrap().expose(),
            "sk-test-file-key-0123456789"
        );
        assert!(!format!("{c:?}").contains("sk-test-file-key"));
    }

    #[test]
    fn log_format_parses() {
        assert_eq!(log_format(&env(&[])).unwrap(), LogFormat::Json);
        assert_eq!(
            log_format(&env(&[("LOOKOUT_LOG_FORMAT", "text")])).unwrap(),
            LogFormat::Text
        );
        assert!(log_format(&env(&[("LOOKOUT_LOG_FORMAT", "xml")])).is_err());
    }
}
