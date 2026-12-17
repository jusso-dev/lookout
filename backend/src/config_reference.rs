//! The configuration reference: every environment variable Lookout reads,
//! with its default, the component that reads it and what it does.
//!
//! `lookout config --print-reference` renders it as Markdown, and
//! `docs/configuration.md` is that output. Tests keep all three in step:
//! `tests/config_reference.rs` fails when a variable used in the code, the
//! nginx render script or a compose file is missing here, when an entry here
//! is no longer used, or when the doc is stale. Regenerate the doc with
//! `LOOKOUT_UPDATE_CONFIG_REFERENCE=1 cargo test --test config_reference`.

use std::fmt::Write as _;

/// Which part of the stack reads a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    /// The `lookout` binary (`serve`, `worker`, `migrate`).
    Backend,
    /// The web container's start-up script (`frontend/nginx/40-lookout-render.sh`).
    Web,
    /// Docker Compose itself, through `.env`.
    Compose,
}

/// A variable's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultValue {
    /// Must be set.
    Required,
    /// Unset or empty unless given.
    Unset,
    /// A literal value. For backend variables a test checks that setting the
    /// variable to this value changes nothing.
    Value(&'static str),
    /// A description of a computed default.
    Text(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct EnvVar {
    pub name: &'static str,
    pub component: Component,
    /// Processes or services that read it, for example `api, worker`.
    pub read_by: &'static str,
    pub default: DefaultValue,
    /// Holds a credential, so it also accepts `<name>_FILE` pointing at a
    /// file with the value.
    pub file_variant: bool,
    pub description: &'static str,
}

const fn var(
    name: &'static str,
    component: Component,
    read_by: &'static str,
    default: DefaultValue,
    description: &'static str,
) -> EnvVar {
    EnvVar {
        name,
        component,
        read_by,
        default,
        file_variant: false,
        description,
    }
}

const fn file_var(
    name: &'static str,
    read_by: &'static str,
    default: DefaultValue,
    description: &'static str,
) -> EnvVar {
    EnvVar {
        name,
        component: Component::Backend,
        read_by,
        default,
        file_variant: true,
        description,
    }
}

use Component::{Backend, Compose, Web};
use DefaultValue::{Required, Text, Unset, Value};

const AW: &str = "api, worker";

/// Every variable, in the order the reference lists them.
pub const ENV_VARS: &[EnvVar] = &[
    // --- backend: core ---------------------------------------------------
    var(
        "LOOKOUT_ENV",
        Backend,
        AW,
        Value("development"),
        "`development` or `production`. Production refuses to start with a default or example database password, or without a real `LOOKOUT_SECRET_KEY`.",
    ),
    file_var(
        "DATABASE_URL",
        "api, worker, migrate",
        Required,
        "Postgres connection URL. Percent-encode reserved characters in the password, or use `DATABASE_URL_FILE`.",
    ),
    var(
        "LOOKOUT_BIND",
        Backend,
        "api",
        Value("0.0.0.0:8080"),
        "Address and port the HTTP API listens on.",
    ),
    var(
        "LOOKOUT_PUBLIC_URL",
        Backend,
        AW,
        Value("http://localhost:8080/"),
        "External URL of the UI, used for links in alerts. http or https, no query or fragment.",
    ),
    var(
        "LOOKOUT_AUTH_MODE",
        Backend,
        "api",
        Value("password"),
        "`password` (accounts, sessions and API tokens; optionally alongside OIDC), `oidc` (OpenID Connect sign-in only) or `none` (no sign-in; everyone is owner of the default workspace). See docs/auth.md.",
    ),
    var(
        "LOOKOUT_ALLOW_INSECURE",
        Backend,
        "api",
        Value("false"),
        "Allow `LOOKOUT_AUTH_MODE=none` on a non-loopback `LOOKOUT_BIND` or with `LOOKOUT_ENV=production`. Only for instances reachable from a trusted network.",
    ),
    var(
        "LOOKOUT_SESSION_TTL_HOURS",
        Backend,
        "api",
        Value("168"),
        "How long a sign-in lasts, in hours (1 to 8760).",
    ),
    var(
        "LOOKOUT_COOKIE_SECURE",
        Backend,
        "api",
        Text("`true` when `LOOKOUT_PUBLIC_URL` is https, else `false`"),
        "`Secure` flag on the `lookout_session` cookie.",
    ),
    var(
        "LOOKOUT_LOGIN_MAX_ATTEMPTS",
        Backend,
        "api",
        Value("10"),
        "Failed sign-ins per account within the lockout window before it is locked. Per client IP the limit is five times this.",
    ),
    var(
        "LOOKOUT_LOGIN_LOCKOUT_MINUTES",
        Backend,
        "api",
        Value("15"),
        "Window for counting failed sign-ins, and how long a lockout lasts (1 to 1440).",
    ),
    var(
        "LOOKOUT_PASSWORD_RESET_TTL_MINUTES",
        Backend,
        "api",
        Value("60"),
        "How long an emailed password reset link stays valid, in minutes (5 to 1440).",
    ),
    var(
        "LOOKOUT_PASSWORD_RESET_ALLOW_INSECURE_SMTP",
        Backend,
        "api",
        Value("false"),
        "Allow sending password reset links over plaintext `smtp://` without TLS (for a trusted local relay only). By default reset emails require `smtps://` or `smtp://...?tls=required`.",
    ),
    var(
        "LOOKOUT_OIDC_ISSUER",
        Backend,
        "api",
        Unset,
        "OpenID Connect provider HTTPS issuer URL (for example `https://accounts.google.com` or `https://idp.example.com/dex`). Required when `LOOKOUT_AUTH_MODE=oidc`; may also be set alongside `password` mode.",
    ),
    var(
        "LOOKOUT_OIDC_CLIENT_ID",
        Backend,
        "api",
        Unset,
        "OAuth 2.0 / OIDC client ID registered with the identity provider. Required when `LOOKOUT_OIDC_ISSUER` is set or `LOOKOUT_AUTH_MODE=oidc`.",
    ),
    file_var(
        "LOOKOUT_OIDC_CLIENT_SECRET",
        "api",
        Unset,
        "Optional OIDC client secret for confidential clients. Leave unset for public PKCE-only clients.",
    ),
    var(
        "LOOKOUT_OIDC_TOKEN_AUTH_METHOD",
        Backend,
        "api",
        Value("client_secret_basic"),
        "Token endpoint authentication method when `LOOKOUT_OIDC_CLIENT_SECRET` is set (`client_secret_basic` or `client_secret_post`). Ignored for public PKCE clients.",
    ),
    var(
        "LOOKOUT_OIDC_SCOPES",
        Backend,
        "api",
        Value("openid email profile"),
        "Space-separated scopes requested during OIDC authorisation.",
    ),
    var(
        "LOOKOUT_OIDC_ALLOW_SIGNUP",
        Backend,
        "api",
        Value("false"),
        "Create a Lookout user on first OIDC sign-in when no account with that email exists yet. The first user on an empty instance becomes owner of the Default workspace; later users get `LOOKOUT_OIDC_DEFAULT_ROLE`.",
    ),
    var(
        "LOOKOUT_OIDC_DEFAULT_ROLE",
        Backend,
        "api",
        Value("viewer"),
        "Role in the Default workspace for users created automatically by OIDC sign-in (`viewer`, `editor` or `owner`).",
    ),
    var(
        "LOOKOUT_OIDC_PROVIDER_NAME",
        Backend,
        "api",
        Value("OIDC"),
        "Display label shown on the sign-in page button (for example `Entra ID`, `Google` or `Authentik`).",
    ),
    var(
        "LOOKOUT_CORS_ORIGIN",
        Backend,
        "api",
        Unset,
        "Comma-separated origins (for example `https://lookout.example.com`) allowed to call the API from a browser. Only needed when the UI is served from another origin.",
    ),
    var(
        "LOOKOUT_API_MAX_PAGE_SIZE",
        Backend,
        "api",
        Value("200"),
        "Largest `limit` a list endpoint accepts (1 to 1000).",
    ),
    var(
        "LOOKOUT_API_DOCS_ENABLED",
        Backend,
        "api",
        Value("true"),
        "Serve interactive API docs at `/api/docs` and the OpenAPI 3.1 spec at `/api/v1/openapi.json`. Set `false` to return 404 on both.",
    ),
    var(
        "LOOKOUT_SSE_MAX_CONNECTIONS_PER_TOKEN",
        Backend,
        "api",
        Value("5"),
        "Maximum concurrent `/api/v1/events` SSE streams per API token or session (1 to 100).",
    ),
    var(
        "LOOKOUT_SSE_HEARTBEAT_SECS",
        Backend,
        "api",
        Value("15"),
        "Seconds between SSE heartbeat comments on `/api/v1/events` (1 to 300).",
    ),
    var(
        "LOOKOUT_LOG_FORMAT",
        Backend,
        AW,
        Value("json"),
        "`json` (one object per line) or `text`.",
    ),
    var(
        "RUST_LOG",
        Backend,
        AW,
        Text("`info,sqlx=warn,hyper=warn,reqwest=warn`"),
        "Log filter in `tracing` `EnvFilter` syntax.",
    ),
    // --- backend: secrets -------------------------------------------------
    file_var(
        "LOOKOUT_SECRET_KEY",
        AW,
        Unset,
        "32 bytes, base64 (`openssl rand -base64 32`). Encrypts alert channel secrets at rest. Required in production; back it up.",
    ),
    file_var(
        "LOOKOUT_SECRET_KEY_PREVIOUS",
        AW,
        Unset,
        "The old key while rotating `LOOKOUT_SECRET_KEY`. Remove it once the api logs that secrets were re-encrypted.",
    ),
    // --- backend: scheduler -----------------------------------------------
    var(
        "LOOKOUT_WORKER_TICK_SECS",
        Backend,
        "worker",
        Value("15"),
        "How often the scheduler looks for due watches, in seconds (1 to 3600).",
    ),
    var(
        "LOOKOUT_WORKER_BATCH",
        Backend,
        "worker",
        Value("20"),
        "Most watches claimed per tick (1 to 1000).",
    ),
    var(
        "LOOKOUT_WORKER_CONCURRENCY",
        Backend,
        "worker",
        Value("8"),
        "Checks run at once per worker (1 to 256).",
    ),
    var(
        "LOOKOUT_PER_HOST_CONCURRENCY",
        Backend,
        "worker",
        Value("2"),
        "Checks run at once against one host (1 to 64).",
    ),
    var(
        "LOOKOUT_LEASE_SECS",
        Backend,
        "worker",
        Value("300"),
        "How long a claimed watch stays leased before another worker may take it, in seconds (30 to 86400).",
    ),
    var(
        "LOOKOUT_HOST_MIN_GAP_MS",
        Backend,
        "worker",
        Value("1000"),
        "Minimum time between requests to one site (scheme, host and port), shared by all workers through the database, in milliseconds (0 to 600000).",
    ),
    var(
        "LOOKOUT_RESPECT_ROBOTS",
        Backend,
        "worker",
        Value("true"),
        "Honour robots.txt (cached per site for a day). A watch's `ignore_robots` overrides it.",
    ),
    var(
        "LOOKOUT_SHUTDOWN_GRACE_SECS",
        Backend,
        AW,
        Value("25"),
        "After SIGTERM, how long open requests and running checks get to finish, in seconds (1 to 3600). Unfinished checks then release their claims. Keep it below the container's stop grace period.",
    ),
    // --- backend: fetching ------------------------------------------------
    var(
        "LOOKOUT_FETCH_TIMEOUT_SECS",
        Backend,
        AW,
        Value("20"),
        "Timeout for one page fetch, in seconds (1 to 300).",
    ),
    var(
        "LOOKOUT_MAX_BODY_BYTES",
        Backend,
        AW,
        Value("5242880"),
        "Largest response body read; longer bodies are truncated (1 KiB to 100 MiB).",
    ),
    var(
        "LOOKOUT_MAX_REDIRECTS",
        Backend,
        AW,
        Value("5"),
        "Redirects followed per fetch (0 to 20). Every hop is checked by the SSRF guard.",
    ),
    var(
        "LOOKOUT_FETCH_RETRIES",
        Backend,
        "worker",
        Value("3"),
        "Attempts per check, including the first (1 to 10). Filter previews always make one.",
    ),
    var(
        "LOOKOUT_USER_AGENT",
        Backend,
        AW,
        Text("`Lookout/<version> (+https://github.com/jusso-dev/lookout)`"),
        "User agent for page fetches and webhooks. Keep it identifying; see docs/acceptable-use.md.",
    ),
    var(
        "LOOKOUT_SSRF_ALLOW",
        Backend,
        AW,
        Unset,
        "Comma-separated CIDRs, IP addresses or host names that may resolve to private addresses. Cloud metadata addresses stay blocked.",
    ),
    var(
        "LOOKOUT_SSRF_ALLOW_PRIVATE",
        Backend,
        AW,
        Value("false"),
        "Allow every private, loopback and link-local range except cloud metadata. Only for trusted, single-user installs.",
    ),
    // --- backend: analysis ------------------------------------------------
    var(
        "LOOKOUT_HTML_MAX_BYTES",
        Backend,
        AW,
        Value("8388608"),
        "Largest HTML document parsed for filters and signals (1 KiB to 100 MiB).",
    ),
    var(
        "LOOKOUT_HTML_MAX_DEPTH",
        Backend,
        AW,
        Value("512"),
        "Deepest element nesting parsed (16 to 4096).",
    ),
    var(
        "LOOKOUT_HTML_MAX_NODES",
        Backend,
        AW,
        Value("200000"),
        "Most nodes parsed per document (100 to 10000000).",
    ),
    var(
        "LOOKOUT_PDF_MAX_BYTES",
        Backend,
        AW,
        Value("10485760"),
        "Largest PDF document accepted for `pdf` extract mode, in bytes (1 KiB to 100 MiB).",
    ),
    var(
        "LOOKOUT_PDF_MAX_PAGES",
        Backend,
        AW,
        Value("200"),
        "Most pages extracted from one PDF document (1 to 10000).",
    ),
    var(
        "LOOKOUT_PDF_TIMEOUT_MS",
        Backend,
        AW,
        Value("5000"),
        "Timeout for extracting text from one PDF document, in milliseconds (100 to 60000).",
    ),
    var(
        "LOOKOUT_SHRINK_RATIO",
        Backend,
        AW,
        Value("0.2"),
        "`content_shrank` fires when the new text is below this fraction of the old (0 to 1).",
    ),
    var(
        "LOOKOUT_MIN_BODY_FOR_SHRINK",
        Backend,
        AW,
        Value("500"),
        "Pages with less text than this, in bytes, never count as shrinking.",
    ),
    var(
        "LOOKOUT_PHRASES_FILE",
        Backend,
        AW,
        Unset,
        "Path to extra defacement phrases, one per line, added to the built-in list.",
    ),
    var(
        "LOOKOUT_DOM_DISTANCE_THRESHOLD",
        Backend,
        AW,
        Value("0.5"),
        "`dom_structure_shift` fires when the tag-sequence distance reaches this value (0 identical, 1 nothing shared).",
    ),
    // --- backend: alerting ------------------------------------------------
    var(
        "LOOKOUT_ALERT_TICK_SECS",
        Backend,
        "worker",
        Value("5"),
        "How often the dispatcher looks for due deliveries, in seconds (1 to 3600).",
    ),
    var(
        "LOOKOUT_ALERT_MAX_ATTEMPTS",
        Backend,
        "worker",
        Value("6"),
        "Attempts per alert delivery, including the first (1 to 20).",
    ),
    var(
        "LOOKOUT_ALERT_TIMEOUT_SECS",
        Backend,
        AW,
        Value("10"),
        "Timeout for one webhook request or SMTP command, in seconds (1 to 60).",
    ),
    var(
        "LOOKOUT_ALERT_THROTTLE_SECS",
        Backend,
        "worker",
        Value("900"),
        "At most one alert per watch and channel per window; later changes go out as one digest. Critical changes are never held. 0 turns throttling off (0 to 86400).",
    ),
    file_var(
        "LOOKOUT_SMTP_URL",
        AW,
        Unset,
        "SMTP server for email channels: `smtps://user:pass@host:465` or `smtp://user:pass@host:587?tls=required`. Plain `smtp://` only without credentials. Certificates are always verified.",
    ),
    var(
        "LOOKOUT_SMTP_FROM",
        Backend,
        AW,
        Unset,
        "Sender for email alerts, for example `Lookout <lookout@example.com>`. Required with `LOOKOUT_SMTP_URL`.",
    ),
    // --- backend: API limits and metrics ------------------------------------
    var(
        "LOOKOUT_RATE_LIMIT_PER_MIN",
        Backend,
        "api",
        Value("600"),
        "API requests per minute per client IP and per bearer token; over it the API answers 429 with `Retry-After`. 0 turns it off.",
    ),
    var(
        "LOOKOUT_TRUSTED_PROXIES",
        Backend,
        "api",
        Unset,
        "Comma-separated CIDRs or addresses whose `X-Forwarded-For` is believed when finding the client IP, for rate limiting and sign-in lockout. Compose sets it to web's fixed `backend` address (`LOOKOUT_WEB_BACKEND_IP`); add a TLS proxy's address as web sees it if it sets `X-Forwarded-For` too.",
    ),
    var(
        "LOOKOUT_MAX_REQUEST_BYTES",
        Backend,
        "api",
        Value("65536"),
        "Largest API request body; bigger ones get 413 (1 KiB to 16 MiB).",
    ),
    var(
        "LOOKOUT_METRICS_BIND",
        Backend,
        AW,
        Unset,
        "Address for the Prometheus `/metrics` listener, for example `127.0.0.1:9090`. Off when unset. See docs/metrics.md.",
    ),
    file_var(
        "LOOKOUT_METRICS_TOKEN",
        AW,
        Unset,
        "Bearer token required on `/metrics` when set.",
    ),
    // --- backend: AI analysis (docs/ai.md) ---------------------------------
    var(
        "LOOKOUT_AI_PROVIDER",
        Backend,
        AW,
        Value("none"),
        "`none`, `openai-compatible` or `mock` (canned answers, tests and demos only). Unknown values log a warning and leave AI off. AI output is advisory and never changes severity or alerts.",
    ),
    var(
        "LOOKOUT_AI_BASE_URL",
        Backend,
        AW,
        Unset,
        "OpenAI-compatible API base, for example `https://api.openai.com/v1`; `/chat/completions` is appended. Required for `openai-compatible`. No credentials or query string.",
    ),
    var(
        "LOOKOUT_AI_MODEL",
        Backend,
        AW,
        Unset,
        "Model name sent to the provider. Required for `openai-compatible`.",
    ),
    file_var(
        "LOOKOUT_AI_API_KEY",
        AW,
        Unset,
        "Provider API key, sent as a bearer token. Never stored or logged. Leave unset for local servers that need none.",
    ),
    var(
        "LOOKOUT_AI_TIMEOUT_SECS",
        Backend,
        AW,
        Value("30"),
        "Timeout per provider request, in seconds (1 to 300). 429 and 5xx are retried up to 3 attempts.",
    ),
    var(
        "LOOKOUT_AI_MAX_INPUT_CHARS",
        Backend,
        AW,
        Value("12000"),
        "Size limit for the redacted diff and signals sent per call (1000 to 200000). Larger diffs keep their biggest hunks.",
    ),
    var(
        "LOOKOUT_AI_DAILY_CALL_BUDGET",
        Backend,
        AW,
        Value("200"),
        "Summarise and classify calls per UTC day for the whole instance; each change uses up to 2. `0` stops all calls.",
    ),
    var(
        "LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL",
        Backend,
        AW,
        Value("false"),
        "Let the AI base URL resolve to a private or loopback address, for local models. Metadata addresses stay blocked.",
    ),
    // --- backend: watch options, retention, import and export -----------
    var(
        "LOOKOUT_DEFAULT_TZ",
        Backend,
        AW,
        Value("UTC"),
        "IANA time zone for watch schedules that do not name one.",
    ),
    var(
        "LOOKOUT_ALLOWED_METHODS",
        Backend,
        AW,
        Value("GET,HEAD,POST"),
        "Request methods watches may use, comma separated (from GET, HEAD, POST).",
    ),
    var(
        "LOOKOUT_ALLOW_POST_REQUESTS",
        Backend,
        AW,
        Value("true"),
        "Set false to stop watches sending POST requests, whatever LOOKOUT_ALLOWED_METHODS says.",
    ),
    var(
        "LOOKOUT_RETENTION_DAYS",
        Backend,
        AW,
        Value("90"),
        "Keep successful snapshots and reviewed changes this many days. 0 turns off the age limit only; LOOKOUT_RETENTION_SNAPSHOTS still applies, so keeping everything needs both at 0. The settings API and each watch can override it.",
    ),
    var(
        "LOOKOUT_RETENTION_SNAPSHOTS",
        Backend,
        AW,
        Value("200"),
        "Keep at most this many successful snapshots per watch (0 for no limit). The latest snapshot, the trusted baseline and snapshots behind unreviewed changes are always kept.",
    ),
    var(
        "LOOKOUT_RETENTION_ERRORS_DAYS",
        Backend,
        AW,
        Value("30"),
        "Keep failed checks this many days (0 keeps them forever).",
    ),
    var(
        "LOOKOUT_RETENTION_DELIVERIES_DAYS",
        Backend,
        AW,
        Value("90"),
        "Keep sent and dead alert deliveries this many days (0 keeps them forever). A reviewed change is not pruned while it has a delivery inside this window or still being sent.",
    ),
    var(
        "LOOKOUT_RETENTION_AUDIT_DAYS",
        Backend,
        AW,
        Value("365"),
        "Keep audit entries this many days (0 keeps them forever).",
    ),
    var(
        "LOOKOUT_PRUNE_INTERVAL_SECS",
        Backend,
        AW,
        Value("3600"),
        "How often the worker prunes old data, in seconds (60 to 604800).",
    ),
    var(
        "LOOKOUT_PRUNE_BATCH",
        Backend,
        AW,
        Value("500"),
        "Rows deleted per prune statement (1 to 100000).",
    ),
    var(
        "LOOKOUT_COMPRESS_BODIES",
        Backend,
        AW,
        Value("true"),
        "Compress snapshot bodies and change diffs with zstd when smaller than plain text. Existing rows stay readable and are compressed lazily in batches.",
    ),
    var(
        "LOOKOUT_BODY_OFFLOAD_THRESHOLD_BYTES",
        Backend,
        AW,
        Value("65536"),
        "Minimum uncompressed snapshot body size, in bytes, before offloading to object storage when configured (0 to 100 MiB).",
    ),
    var(
        "LOOKOUT_OBJECT_STORAGE_DIR",
        Backend,
        AW,
        Unset,
        "Local directory for offloaded snapshot bodies (mutually exclusive with `LOOKOUT_S3_*`). Unset keeps all bodies in Postgres.",
    ),
    var(
        "LOOKOUT_S3_ENDPOINT",
        Backend,
        AW,
        Unset,
        "Custom S3-compatible endpoint URL (for example `http://minio:9000`). Defaults to AWS S3 for `LOOKOUT_S3_REGION` when unset.",
    ),
    var(
        "LOOKOUT_S3_BUCKET",
        Backend,
        AW,
        Unset,
        "S3 bucket name for offloaded snapshot bodies. Requires `LOOKOUT_S3_ACCESS_KEY` and `LOOKOUT_S3_SECRET_KEY`.",
    ),
    var(
        "LOOKOUT_S3_REGION",
        Backend,
        AW,
        Value("us-east-1"),
        "S3 signing region.",
    ),
    var(
        "LOOKOUT_S3_FORCE_PATH_STYLE",
        Backend,
        AW,
        Value("true"),
        "Use path-style S3 URLs (`<endpoint>/<bucket>/<key>`). Keep `true` for MinIO, Garage, R2 and LocalStack.",
    ),
    var(
        "LOOKOUT_S3_PREFIX",
        Backend,
        AW,
        Unset,
        "Optional key prefix inside the S3 bucket (for example `lookout/prod`).",
    ),
    file_var(
        "LOOKOUT_S3_ACCESS_KEY",
        AW,
        Unset,
        "S3 access key ID. Required when `LOOKOUT_S3_BUCKET` is set.",
    ),
    file_var(
        "LOOKOUT_S3_SECRET_KEY",
        AW,
        Unset,
        "S3 secret access key. Required when `LOOKOUT_S3_BUCKET` is set.",
    ),
    var(
        "LOOKOUT_MAX_IMPORT_BYTES",
        Backend,
        AW,
        Value("52428800"),
        "Largest import upload, in bytes (1024 to 1073741824). Zip archives may expand to four times this. The bundled web proxy accepts import bodies up to 50 MiB; post larger ones to the API directly.",
    ),
    var(
        "LOOKOUT_EXPORT_INCLUDE_HISTORY_DEFAULT",
        Backend,
        AW,
        Value("false"),
        "Include change history in exports when the request does not say.",
    ),
    // --- backend: visual comparison & browser sidecar (docs/visual.md) -----
    var(
        "LOOKOUT_BROWSER_URL",
        Backend,
        AW,
        Unset,
        "Base URL of the optional headless browser sidecar (for example `http://browser:3000`). Unset disables browser rendering; browser watches fall back to plain HTTP.",
    ),
    var(
        "LOOKOUT_SCREENSHOT_DIR",
        Backend,
        AW,
        Unset,
        "Local directory for screenshots and visual diff PNGs. When unset, falls back to `LOOKOUT_OBJECT_STORAGE_DIR` or `LOOKOUT_S3_*`. Compose defaults this to `/data/screenshots` on a shared volume.",
    ),
    var(
        "LOOKOUT_RENDER_TIMEOUT_SECS",
        Backend,
        "worker, browser",
        Value("45"),
        "Timeout for one browser sidecar render, in seconds (5 to 300).",
    ),
    var(
        "LOOKOUT_BROWSER_MAX_CONCURRENCY",
        Backend,
        "worker, browser",
        Value("2"),
        "Maximum concurrent browser renders across the pool (1 to 32).",
    ),
    var(
        "LOOKOUT_VISUAL_DEFAULT_THRESHOLD_PCT",
        Backend,
        AW,
        Value("1.0"),
        "Default visual change percentage threshold for new watches (0.0 to 100.0).",
    ),
    // --- web container ----------------------------------------------------
    var(
        "LOOKOUT_WEB_API_BASE_URL",
        Web,
        "web",
        Value("/api/v1"),
        "API base URL the UI calls, served in `/config.json`. Keep the default unless the API is on another origin.",
    ),
    var(
        "LOOKOUT_WEB_API_UPSTREAM",
        Web,
        "web",
        Value("http://api:8080"),
        "Where nginx proxies `/api/` and `/healthz`.",
    ),
    var(
        "LOOKOUT_WEB_AUTH_MODE",
        Web,
        "web",
        Value("none"),
        "Fallback only, passed to the UI as `authMode`; the UI reads the real mode from `GET /api/v1/auth/session`. Compose sets it from `LOOKOUT_AUTH_MODE`.",
    ),
    var(
        "LOOKOUT_WEB_AI_ENABLED",
        Web,
        "web",
        Value("false"),
        "Show AI features in the UI.",
    ),
    var(
        "LOOKOUT_WEB_CSP_CONNECT_SRC",
        Web,
        "web",
        Unset,
        "Extra `connect-src` origins (space separated) for an API on another origin.",
    ),
    var(
        "NGINX_RESOLVER",
        Web,
        "web",
        Text("first `nameserver` in `/etc/resolv.conf`"),
        "DNS server nginx uses to find the API upstream.",
    ),
    var(
        "LOOKOUT_WEB_TEMPLATE_DIR",
        Web,
        "web",
        Value("/etc/lookout/templates"),
        "Where the render script reads its templates. For tests only.",
    ),
    var(
        "LOOKOUT_WEB_OUTPUT_DIR",
        Web,
        "web",
        Value("/tmp/nginx"),
        "Where the render script writes nginx config and `config.json`. For tests only.",
    ),
    // --- compose ----------------------------------------------------------
    var(
        "POSTGRES_PASSWORD",
        Compose,
        "db, api, worker",
        Required,
        "Database password, used by `db` and embedded in `DATABASE_URL`. Letters and digits, or percent-encode it. `make env` generates one.",
    ),
    var(
        "POSTGRES_USER",
        Compose,
        "db, api, worker",
        Value("lookout"),
        "Database user.",
    ),
    var(
        "POSTGRES_DB",
        Compose,
        "db, api, worker",
        Value("lookout"),
        "Database name.",
    ),
    var(
        "LOOKOUT_WEB_PORT",
        Compose,
        "web",
        Value("8080"),
        "Host port for the UI.",
    ),
    var(
        "LOOKOUT_WEB_BIND",
        Compose,
        "web",
        Value("127.0.0.1"),
        "Host interface for the UI. Localhost until the owner account exists (see docs/auth.md); then `0.0.0.0`, or keep `127.0.0.1` behind a reverse proxy on the same host.",
    ),
    var(
        "LOOKOUT_BACKEND_SUBNET",
        Compose,
        "db, api, worker, web",
        Value("172.31.250.0/24"),
        "Subnet of the internal `backend` network. Fixed so web's address there is stable; change it with `LOOKOUT_WEB_BACKEND_IP` if it clashes with a host network.",
    ),
    var(
        "LOOKOUT_WEB_BACKEND_IP",
        Compose,
        "web, api",
        Value("172.31.250.10"),
        "web's address on `backend`. The api trusts `X-Forwarded-For` from it by default (`LOOKOUT_TRUSTED_PROXIES`).",
    ),
    var(
        "LOOKOUT_VERSION",
        Compose,
        "api, worker, web",
        Value("edge"),
        "Image tag to run or to tag local builds with, for example `0.2.0`.",
    ),
    var(
        "LOOKOUT_BACKEND_IMAGE",
        Compose,
        "api, worker",
        Value("ghcr.io/jusso-dev/lookout-backend"),
        "Backend image repository.",
    ),
    var(
        "LOOKOUT_WEB_IMAGE",
        Compose,
        "web",
        Value("ghcr.io/jusso-dev/lookout-web"),
        "Web image repository.",
    ),
    var(
        "LOOKOUT_BROWSER_IMAGE",
        Compose,
        "browser (browser profile)",
        Value("ghcr.io/jusso-dev/lookout-browser"),
        "Optional browser sidecar image repository.",
    ),
    var(
        "LOOKOUT_API_PORT",
        Compose,
        "api (dev profile)",
        Value("8081"),
        "Host port the `dev` compose file publishes the API on, bound to 127.0.0.1.",
    ),
    var(
        "LOOKOUT_DEV_WEB_PORT",
        Compose,
        "web-dev (dev profile)",
        Value("5173"),
        "Host port of the Vite dev server in the `dev` profile, bound to 127.0.0.1.",
    ),
    var(
        "LOOKOUT_DOMAIN",
        Compose,
        "caddy, traefik",
        Required,
        "Public host name for the reverse proxy examples, for example `lookout.example.com`.",
    ),
    var(
        "LOOKOUT_ACME_EMAIL",
        Compose,
        "caddy, traefik",
        Required,
        "Contact email for Let's Encrypt in the reverse proxy examples.",
    ),
];

/// Look a variable up by name. `<NAME>_FILE` resolves to `<NAME>` when that
/// is a secret.
pub fn find(name: &str) -> Option<&'static EnvVar> {
    ENV_VARS.iter().find(|v| v.name == name).or_else(|| {
        let base = name.strip_suffix("_FILE")?;
        ENV_VARS.iter().find(|v| v.name == base && v.file_variant)
    })
}

/// The reference as Markdown (the content of `docs/configuration.md`).
pub fn markdown() -> String {
    let mut out = String::from(
        "# Configuration reference\n\n\
         <!-- Generated by `lookout config --print-reference`. Do not edit by hand:\n\
         change `backend/src/config_reference.rs`, then run\n\
         `LOOKOUT_UPDATE_CONFIG_REFERENCE=1 cargo test --test config_reference` in backend/. -->\n\n\
         Every environment variable Lookout reads. Empty values count as unset.\n\
         Variables marked **secret** also accept `<NAME>_FILE`: a path to a file\n\
         holding the value (for example a Docker secret). The file wins if both\n\
         are set, and one trailing newline is ignored.\n\n\
         Invalid values stop the process at start with an error that names the\n\
         variable. See [self-hosting](self-hosting.md) for how to set them with\n\
         Docker Compose.\n",
    );
    for (component, title, intro) in [
        (
            Backend,
            "Backend (`lookout` binary)",
            "Read by `lookout serve` (api), `lookout worker` and `lookout migrate`. \
             In compose, set them in `.env` if the compose file passes them through, \
             or in the `environment` of `api` and `worker` in a `docker-compose.override.yml`.",
        ),
        (
            Web,
            "Web container",
            "Read at start by the web image's render script, which writes the nginx \
             config and `/config.json`.",
        ),
        (
            Compose,
            "Docker Compose (`.env`)",
            "Read by `docker compose` while it renders the compose files. \
             The last four belong to `docker-compose.dev.yml` and the reverse proxy examples in `deploy/`.",
        ),
    ] {
        let _ = write!(
            out,
            "\n## {title}\n\n{intro}\n\n| Variable | Default | Read by | Description |\n| --- | --- | --- | --- |\n"
        );
        for v in ENV_VARS.iter().filter(|v| v.component == component) {
            let default = match v.default {
                Required => "**required**".to_owned(),
                Unset => "unset".to_owned(),
                Value(value) => format!("`{value}`"),
                Text(text) => text.to_owned(),
            };
            let file_note = if v.file_variant {
                format!(" **Secret:** also `{}_FILE`.", v.name)
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "| `{}` | {default} | {} | {}{file_note} |",
                v.name, v.read_by, v.description
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn names_are_unique() {
        let mut seen = HashSet::new();
        for v in ENV_VARS {
            assert!(seen.insert(v.name), "{} listed twice", v.name);
        }
    }

    #[test]
    fn file_variants_resolve_for_secrets_only() {
        assert_eq!(find("DATABASE_URL_FILE").unwrap().name, "DATABASE_URL");
        assert!(find("LOOKOUT_BIND_FILE").is_none());
        assert!(find("LOOKOUT_NOPE").is_none());
    }

    /// Setting a backend variable to its documented default must load the
    /// same configuration as leaving it unset.
    #[test]
    fn documented_backend_defaults_match_the_loader() {
        let base: HashMap<String, String> = [(
            "DATABASE_URL".to_owned(),
            "postgres://app:Str0ng-unique-pw@db/lookout".to_owned(),
        )]
        .into();
        let expected = format!("{:?}", Config::load(&base).unwrap());
        for v in ENV_VARS.iter().filter(|v| v.component == Backend) {
            let Value(value) = v.default else { continue };
            let mut env = base.clone();
            env.insert(v.name.to_owned(), value.to_owned());
            let got = Config::load(&env)
                .unwrap_or_else(|e| panic!("{}={value} does not load: {e}", v.name));
            assert_eq!(
                format!("{got:?}"),
                expected,
                "{}: documented default {value:?} differs from the real default",
                v.name
            );
        }
    }
}
