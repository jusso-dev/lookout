//! Accounts: roles, password hashing, random secrets and auth settings.
//!
//! Passwords use Argon2id with the crate defaults, which match the OWASP
//! minimum (m = 19 MiB, t = 2, p = 1) and a random 16-byte salt per hash.
//! Session cookies and API tokens are 256 random bits; only their SHA-256
//! is stored, so lookups by hash are constant time with respect to the
//! secret.

use std::sync::LazyLock;
use std::time::Duration;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

pub const MIN_PASSWORD_LEN: usize = 12;
/// Long inputs only cost hashing time.
pub const MAX_PASSWORD_LEN: usize = 1024;
/// API tokens start with this, so secret scanners and people can spot them.
pub const TOKEN_PREFIX: &str = "lk_";
/// Characters of a token kept for display (`lk_` plus 8).
const DISPLAY_PREFIX_LEN: usize = 11;
/// Marker stored as `password_hash` for accounts provisioned solely via OIDC.
/// Not a valid PHC string, so Argon2 verification always fails for it.
pub const UNUSABLE_PASSWORD_HASH: &str = "!";
/// Max password-reset email requests per address within the throttle window.
pub const PASSWORD_RESET_MAX_ATTEMPTS: u32 = 5;

/// What a member may do in a workspace. Ordered: owner > editor > viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Read everything in the workspace; manage their own tokens.
    Viewer,
    /// Also create, change and delete watches, channels and reviews.
    Editor,
    /// Also manage members.
    Owner,
}

impl Role {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "owner" => Some(Self::Owner),
            "editor" => Some(Self::Editor),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
        }
    }
}

impl sqlx::Type<sqlx::Postgres> for Role {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        <&str as sqlx::Type<sqlx::Postgres>>::type_info()
    }
}

impl<'r> sqlx::Decode<'r, sqlx::Postgres> for Role {
    fn decode(value: sqlx::postgres::PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let s = <&str as sqlx::Decode<sqlx::Postgres>>::decode(value)?;
        Self::parse(s).ok_or_else(|| format!("unknown role {s:?}").into())
    }
}

impl sqlx::Encode<'_, sqlx::Postgres> for Role {
    fn encode_by_ref(
        &self,
        buf: &mut sqlx::postgres::PgArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        <&str as sqlx::Encode<sqlx::Postgres>>::encode(self.as_str(), buf)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    /// Accounts, sessions and API tokens.
    Password,
    /// OpenID Connect Authorisation Code + PKCE sign-in.
    Oidc,
    /// No sign-in: every request acts as owner of the default workspace.
    None,
}

/// How a confidential OIDC client authenticates at the token endpoint.
///
/// Defaults to `client_secret_basic` (HTTP Basic auth, per OpenID Connect Core
/// 1.0 §9). Public PKCE clients omit `client_secret` and send `client_id` in
/// the form body regardless of this setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OidcTokenAuthMethod {
    #[default]
    ClientSecretBasic,
    ClientSecretPost,
}

/// OpenID Connect provider configuration (`LOOKOUT_OIDC_*`).
#[derive(Debug, Clone)]
pub struct OidcConfig {
    /// Exact HTTPS issuer URL (e.g. `https://accounts.google.com`).
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<crate::config::Secret>,
    pub token_auth_method: OidcTokenAuthMethod,
    pub scopes: String,
    /// Create a new Lookout user on first OIDC sign-in when true.
    pub allow_signup: bool,
    /// Workspace role assigned to JIT-created users (the first user on an
    /// empty instance always becomes owner of the Default workspace).
    pub default_role: Role,
    /// Human-readable label shown on the sign-in button (e.g. "OIDC", "Entra ID").
    pub provider_name: String,
    /// Test-only escape hatch permitting `http://` on loopback hosts for
    /// in-process mock OIDC providers. Never set from environment variables.
    #[doc(hidden)]
    pub allow_insecure_http_loopback_for_tests: bool,
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub mode: AuthMode,
    pub session_ttl: Duration,
    /// `Secure` on the session cookie. Defaults to on when the public URL is https.
    pub cookie_secure: bool,
    /// Failed sign-ins per account within `lockout` before it is locked.
    pub login_max_attempts: u32,
    /// Counting window and lockout length.
    pub lockout: Duration,
    /// How long a single-use password reset token stays valid.
    pub password_reset_ttl: Duration,
    /// Explicit opt-in to send password reset links over plaintext `smtp://`
    /// (for a trusted local relay). Off by default: reset links require TLS.
    pub password_reset_allow_insecure_smtp: bool,
    /// Peers whose `X-Forwarded-For` is believed (`LOOKOUT_TRUSTED_PROXIES`,
    /// shared with the rate limiter).
    pub trusted_proxies: Vec<ipnet::IpNet>,
    /// Optional OIDC provider settings. Required when `mode == AuthMode::Oidc`;
    /// may also be set alongside `AuthMode::Password`.
    pub oidc: Option<OidcConfig>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            mode: AuthMode::Password,
            session_ttl: Duration::from_secs(168 * 3600),
            cookie_secure: false,
            login_max_attempts: 10,
            lockout: Duration::from_secs(15 * 60),
            password_reset_ttl: Duration::from_secs(3600),
            password_reset_allow_insecure_smtp: false,
            trusted_proxies: Vec::new(),
            oidc: None,
        }
    }
}

impl AuthConfig {
    /// Failed sign-ins per client IP before it is locked. Higher than the
    /// per-account limit so one office behind NAT is not locked out by one
    /// person.
    pub fn ip_max_attempts(&self) -> u32 {
        self.login_max_attempts.saturating_mul(5)
    }
}

/// Argon2 needs 19 MiB per hash, so only a few run at once.
static HASHING: Semaphore = Semaphore::const_new(4);

/// Verifying against this when the account does not exist makes unknown
/// emails take as long as wrong passwords.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| hash_blocking(&random_secret()));

fn hash_blocking(password: &str) -> String {
    Argon2::default()
        .hash_password(password.as_bytes())
        .expect("argon2 with default parameters")
        .to_string()
}

fn verify_blocking(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

/// Compute the dummy hash now, so the first unknown-email sign-in is not
/// slower than the rest.
pub fn warm_up() {
    LazyLock::force(&DUMMY_HASH);
}

/// Hash a password (Argon2id, random salt) off the async runtime.
///
/// The permit moves into the blocking job, so a dropped request (client
/// disconnected) still counts against the limit until Argon2 finishes.
pub async fn hash_password(password: &str) -> String {
    let permit = HASHING.acquire().await.expect("never closed");
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        hash_blocking(&password)
    })
    .await
    .expect("hashing does not panic")
}

/// Check a password. With `hash` of `None` (no such user) a dummy hash is
/// checked instead and the result is always false.
pub async fn verify_password(password: &str, hash: Option<&str>) -> bool {
    let permit = HASHING.acquire().await.expect("never closed");
    let password = password.to_owned();
    let (hash, real) = match hash {
        Some(h) => (h.to_owned(), true),
        None => (DUMMY_HASH.clone(), false),
    };
    let ok = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        verify_blocking(&password, &hash)
    })
    .await
    .expect("verifying does not panic");
    ok && real
}

pub fn validate_password(password: &str) -> Result<(), String> {
    let len = password.chars().count();
    if len < MIN_PASSWORD_LEN {
        return Err(format!("must be at least {MIN_PASSWORD_LEN} characters"));
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(format!("must be at most {MAX_PASSWORD_LEN} bytes"));
    }
    Ok(())
}

/// 256 random bits, base64url without padding.
pub fn random_secret() -> String {
    let mut bytes = [0u8; 32];
    aws_lc_rs::rand::fill(&mut bytes).expect("system random number generator");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn sha256(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

/// A new API token: the value shown once, its display prefix and its hash.
pub struct NewToken {
    pub secret: String,
    pub prefix: String,
    pub hash: Vec<u8>,
}

pub fn new_token() -> NewToken {
    let secret = format!("{TOKEN_PREFIX}{}", random_secret());
    NewToken {
        prefix: secret[..DISPLAY_PREFIX_LEN].to_owned(),
        hash: sha256(&secret),
        secret,
    }
}

/// Throttle key for an email address. Hashed so the table never holds
/// addresses that were typed wrong.
pub fn email_key(email: &str) -> String {
    format!(
        "email:{}",
        hex::encode(sha256(&email.trim().to_lowercase()))
    )
}

/// Throttle key for password-reset requests for an email address.
pub fn reset_email_key(email: &str) -> String {
    format!(
        "reset_email:{}",
        hex::encode(sha256(&email.trim().to_lowercase()))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn password_hash_round_trip() {
        // Random per run: tests never embed a credential.
        let password = random_secret();
        let wrong = random_secret();
        let hash = hash_password(&password).await;
        assert!(
            hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{hash}"
        );
        assert!(verify_password(&password, Some(&hash)).await);
        assert!(!verify_password(&wrong, Some(&hash)).await);
        assert!(!verify_password(&password, None).await);
        assert!(!verify_password(&password, Some("not a phc string")).await);
        // A new salt every time.
        assert_ne!(hash, hash_password(&password).await);
    }

    #[test]
    fn password_rules() {
        assert!(validate_password(&"x".repeat(11)).is_err());
        assert!(validate_password(&"x".repeat(12)).is_ok());
        assert!(validate_password(&"x".repeat(1025)).is_err());
    }

    #[test]
    fn tokens_are_random_prefixed_and_hashed() {
        let a = new_token();
        let b = new_token();
        assert!(a.secret.starts_with("lk_"));
        assert_eq!(a.secret.len(), 3 + 43, "256 bits in base64url");
        assert!(a.secret.starts_with(&a.prefix) && a.prefix.len() == 11);
        assert_eq!(a.hash, sha256(&a.secret));
        assert_eq!(a.hash.len(), 32);
        assert_ne!(a.secret, b.secret);
    }

    #[test]
    fn roles_are_ordered() {
        assert!(Role::Owner > Role::Editor && Role::Editor > Role::Viewer);
        for r in [Role::Owner, Role::Editor, Role::Viewer] {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
        assert_eq!(Role::parse("admin"), None);
    }

    #[test]
    fn email_keys_ignore_case_and_hide_the_address() {
        assert_eq!(email_key("A@Example.com "), email_key("a@example.com"));
        assert!(!email_key("a@example.com").contains("example"));
    }
}
