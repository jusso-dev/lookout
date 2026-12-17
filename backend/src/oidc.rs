//! OpenID Connect (OIDC) Authorization Code + PKCE client (#84).
//!
//! Handles provider discovery (`/.well-known/openid-configuration`), JWKS
//! fetching and caching, PKCE (S256) challenge generation, token exchange and
//! cryptographic ID token verification (RS256/384/512, PS256/384/512,
//! ES256/384 and EdDSA via `aws-lc-rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::signature::{
    self, ECDSA_P256_SHA256_FIXED, ECDSA_P384_SHA384_FIXED, ED25519, RSA_PKCS1_2048_8192_SHA256,
    RSA_PKCS1_2048_8192_SHA384, RSA_PKCS1_2048_8192_SHA512, RSA_PSS_2048_8192_SHA256,
    RSA_PSS_2048_8192_SHA384, RSA_PSS_2048_8192_SHA512, RsaPublicKeyComponents, UnparsedPublicKey,
};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

use crate::auth::{OidcConfig, OidcTokenAuthMethod};

/// How long discovery metadata and JWKS stay cached before a background refresh.
const CACHE_TTL: Duration = Duration::from_secs(300);
/// Minimum interval between forced JWKS refreshes on an unknown `kid`.
const FORCE_REFRESH_COOLDOWN: Duration = Duration::from_secs(10);
/// Allowed clock skew when validating `exp` and `nbf` claims.
const CLOCK_SKEW_SECS: i64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum OidcError {
    #[error("OIDC discovery failed: {0}")]
    Discovery(String),
    #[error("OIDC token exchange failed: {0}")]
    TokenExchange(String),
    #[error("OIDC JWKS fetch failed: {0}")]
    Jwks(String),
    #[error("OIDC ID token verification failed: {0}")]
    InvalidToken(String),
    #[error("OIDC userinfo fetch failed: {0}")]
    UserInfo(String),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DiscoveryDocument {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
    #[serde(default)]
    pub userinfo_endpoint: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JwkSet {
    pub keys: Vec<Jwk>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Jwk {
    pub kty: String,
    #[serde(default)]
    pub kid: Option<String>,
    #[serde(rename = "use", default)]
    pub key_use: Option<String>,
    #[serde(default)]
    pub alg: Option<String>,
    // RSA public key components
    #[serde(default)]
    pub n: Option<String>,
    #[serde(default)]
    pub e: Option<String>,
    // EC / OKP public key components
    #[serde(default)]
    pub crv: Option<String>,
    #[serde(default)]
    pub x: Option<String>,
    #[serde(default)]
    pub y: Option<String>,
}

/// Verified identity claims extracted from an OIDC ID token (and optionally userinfo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub issuer: String,
    pub subject: String,
    pub email: String,
    pub display_name: String,
}

#[derive(Default)]
struct CachedMetadata {
    discovery: Option<(DiscoveryDocument, Instant)>,
    jwks: Option<(JwkSet, Instant)>,
    last_forced_jwks_refresh: Option<Instant>,
}

/// Reusable OIDC client with discovery + JWKS caching.
#[derive(Clone)]
pub struct OidcClient {
    config: OidcConfig,
    http: reqwest::Client,
    cache: Arc<RwLock<CachedMetadata>>,
    /// Test-only escape hatch permitting `http://` on loopback hosts for the
    /// in-process mock OIDC provider. Never enabled in production.
    allow_insecure_http_loopback: bool,
}

impl std::fmt::Debug for OidcClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcClient")
            .field("issuer", &self.config.issuer)
            .field("client_id", &self.config.client_id)
            .finish_non_exhaustive()
    }
}

impl OidcClient {
    pub fn new(config: OidcConfig) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let allow_insecure_http_loopback = config.allow_insecure_http_loopback_for_tests;
        Ok(Self {
            config,
            http,
            cache: Arc::new(RwLock::new(CachedMetadata::default())),
            allow_insecure_http_loopback,
        })
    }

    /// Test-only helper allowing `http://` endpoints on loopback hosts
    /// (`127.0.0.1`, `[::1]`, `localhost`) for in-process mock OIDC providers.
    #[doc(hidden)]
    pub fn with_insecure_http_loopback_for_tests(mut self) -> Self {
        self.allow_insecure_http_loopback = true;
        self
    }

    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    /// Compute an RFC 7636 S256 PKCE code challenge from a verifier.
    pub fn pkce_challenge(verifier: &str) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    }

    fn validate_endpoint_url(&self, label: &str, raw: &str) -> Result<url::Url, OidcError> {
        let parsed = url::Url::parse(raw)
            .map_err(|e| OidcError::Discovery(format!("invalid {label} URL: {e}")))?;
        if parsed.host().is_none() {
            return Err(OidcError::Discovery(format!(
                "{label} URL must have a host"
            )));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(OidcError::Discovery(format!(
                "{label} URL must not contain credentials"
            )));
        }
        let scheme_ok = parsed.scheme() == "https"
            || (self.allow_insecure_http_loopback
                && parsed.scheme() == "http"
                && is_loopback_host(&parsed));
        if !scheme_ok {
            return Err(OidcError::Discovery(format!("{label} URL must use https")));
        }
        Ok(parsed)
    }

    /// Fetch (or return cached) OIDC discovery metadata for the configured issuer.
    pub async fn discovery(&self) -> Result<DiscoveryDocument, OidcError> {
        {
            let cache = self.cache.read().await;
            if let Some((doc, at)) = &cache.discovery
                && at.elapsed() < CACHE_TTL
            {
                return Ok(doc.clone());
            }
        }
        self.validate_endpoint_url("issuer", &self.config.issuer)?;
        let base = self.config.issuer.trim_end_matches('/');
        let url = format!("{base}/.well-known/openid-configuration");
        let resp = self
            .http
            .get(&url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| OidcError::Discovery(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(OidcError::Discovery(format!(
                "provider returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| OidcError::Discovery(e.to_string()))?;
        let doc: DiscoveryDocument = serde_json::from_slice(&bytes)
            .map_err(|e| OidcError::Discovery(format!("invalid discovery JSON: {e}")))?;
        if doc.issuer != self.config.issuer {
            return Err(OidcError::Discovery(format!(
                "issuer mismatch: expected {}, got {}",
                self.config.issuer, doc.issuer
            )));
        }
        // Validate every discovered endpoint uses HTTPS before caching or using it
        // (OpenID Connect Discovery 1.0 §3).
        self.validate_endpoint_url("authorization_endpoint", &doc.authorization_endpoint)?;
        self.validate_endpoint_url("token_endpoint", &doc.token_endpoint)?;
        self.validate_endpoint_url("jwks_uri", &doc.jwks_uri)?;
        if let Some(userinfo) = doc.userinfo_endpoint.as_deref() {
            self.validate_endpoint_url("userinfo_endpoint", userinfo)?;
        }
        let mut cache = self.cache.write().await;
        cache.discovery = Some((doc.clone(), Instant::now()));
        Ok(doc)
    }

    async fn jwks(&self, jwks_uri: &str, force_refresh: bool) -> Result<JwkSet, OidcError> {
        if !force_refresh {
            let cache = self.cache.read().await;
            if let Some((set, at)) = &cache.jwks
                && at.elapsed() < CACHE_TTL
            {
                return Ok(set.clone());
            }
        } else {
            let cache = self.cache.read().await;
            if let Some(last) = cache.last_forced_jwks_refresh
                && last.elapsed() < FORCE_REFRESH_COOLDOWN
                && let Some((set, _)) = &cache.jwks
            {
                return Ok(set.clone());
            }
        }
        let resp = self
            .http
            .get(jwks_uri)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| OidcError::Jwks(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(OidcError::Jwks(format!(
                "JWKS endpoint returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| OidcError::Jwks(e.to_string()))?;
        let set: JwkSet = serde_json::from_slice(&bytes)
            .map_err(|e| OidcError::Jwks(format!("invalid JWKS JSON: {e}")))?;
        let mut cache = self.cache.write().await;
        let now = Instant::now();
        cache.jwks = Some((set.clone(), now));
        if force_refresh {
            cache.last_forced_jwks_refresh = Some(now);
        }
        Ok(set)
    }

    /// Build the provider authorisation URL with PKCE (`S256`), `state` and `nonce`.
    pub async fn authorization_url(
        &self,
        redirect_uri: &str,
        state: &str,
        nonce: &str,
        code_challenge: &str,
    ) -> Result<String, OidcError> {
        let doc = self.discovery().await?;
        let mut url = url::Url::parse(&doc.authorization_endpoint)
            .map_err(|e| OidcError::Discovery(format!("invalid authorization_endpoint: {e}")))?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", &self.config.scopes)
            .append_pair("state", state)
            .append_pair("nonce", nonce)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        Ok(url.into())
    }

    /// Exchange an authorisation code at the token endpoint and verify the
    /// resulting ID token (signature, issuer, audience, expiry and nonce).
    pub async fn exchange_and_verify(
        &self,
        code: &str,
        redirect_uri: &str,
        code_verifier: &str,
        expected_nonce: &str,
    ) -> Result<VerifiedIdentity, OidcError> {
        let doc = self.discovery().await?;

        let (body, basic_auth) = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("grant_type", "authorization_code")
                .append_pair("code", code)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("code_verifier", code_verifier);
            let basic = match (&self.config.client_secret, self.config.token_auth_method) {
                (Some(secret), OidcTokenAuthMethod::ClientSecretBasic) => {
                    Some(basic_auth_header(&self.config.client_id, secret.expose()))
                }
                (Some(secret), OidcTokenAuthMethod::ClientSecretPost) => {
                    form.append_pair("client_id", &self.config.client_id)
                        .append_pair("client_secret", secret.expose());
                    None
                }
                (None, _) => {
                    form.append_pair("client_id", &self.config.client_id);
                    None
                }
            };
            (form.finish(), basic)
        };

        let mut req = self
            .http
            .post(&doc.token_endpoint)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(auth_header) = basic_auth {
            req = req.header(reqwest::header::AUTHORIZATION, auth_header);
        }
        let resp = req
            .body(body)
            .send()
            .await
            .map_err(|e| OidcError::TokenExchange(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(OidcError::TokenExchange(format!(
                "token endpoint returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| OidcError::TokenExchange(e.to_string()))?;
        let token_resp: TokenResponse = serde_json::from_slice(&bytes)
            .map_err(|e| OidcError::TokenExchange(format!("invalid token JSON: {e}")))?;
        let Some(id_token) = token_resp.id_token.as_deref() else {
            return Err(OidcError::TokenExchange(
                "provider response did not include an id_token".into(),
            ));
        };

        let jwks = self.jwks(&doc.jwks_uri, false).await?;
        let claims = match verify_id_token(
            id_token,
            &jwks,
            &self.config.issuer,
            &self.config.client_id,
            expected_nonce,
            Utc::now().timestamp(),
        ) {
            Ok(c) => c,
            Err(VerifyError::KeyNotFound) => {
                // Retry once after refreshing JWKS (key rotation).
                let fresh = self.jwks(&doc.jwks_uri, true).await?;
                verify_id_token(
                    id_token,
                    &fresh,
                    &self.config.issuer,
                    &self.config.client_id,
                    expected_nonce,
                    Utc::now().timestamp(),
                )
                .map_err(OidcError::from)?
            }
            Err(e) => return Err(OidcError::from(e)),
        };

        // Require an explicitly verified email before matching or linking an
        // account. If the ID token omits `email` or `email_verified`, fall back
        // to the userinfo endpoint before deciding.
        let (email, email_verified, display_name) =
            if claims.email.is_some() && claims.email_verified == Some(true) {
                (
                    claims.email.clone(),
                    claims.email_verified,
                    claims.display_name(),
                )
            } else if claims.email_verified == Some(false) {
                (claims.email.clone(), Some(false), claims.display_name())
            } else if let (Some(userinfo_url), Some(access_token)) = (
                doc.userinfo_endpoint.as_deref(),
                token_resp.access_token.as_deref(),
            ) {
                let info = self.fetch_userinfo(userinfo_url, access_token).await?;
                if info.sub.as_deref() != Some(claims.sub.as_str()) {
                    return Err(OidcError::UserInfo(
                        "userinfo subject does not match ID token subject".into(),
                    ));
                }
                (
                    info.email.clone().or_else(|| claims.email.clone()),
                    info.email_verified.or(claims.email_verified),
                    info.display_name().or_else(|| claims.display_name()),
                )
            } else {
                (
                    claims.email.clone(),
                    claims.email_verified,
                    claims.display_name(),
                )
            };

        if email_verified != Some(true) {
            return Err(OidcError::InvalidToken(
                "email address is not verified by the identity provider".into(),
            ));
        }
        let email = email
            .map(|e| e.trim().to_owned())
            .filter(|e| !e.is_empty())
            .ok_or_else(|| {
                OidcError::InvalidToken("provider did not return an email claim".into())
            })?;
        Ok(VerifiedIdentity {
            issuer: self.config.issuer.clone(),
            subject: claims.sub,
            email,
            display_name: display_name.unwrap_or_default(),
        })
    }

    async fn fetch_userinfo(
        &self,
        url: &str,
        access_token: &str,
    ) -> Result<UserInfoResponse, OidcError> {
        let resp = self
            .http
            .get(url)
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {access_token}"),
            )
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| OidcError::UserInfo(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(OidcError::UserInfo(format!(
                "userinfo endpoint returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| OidcError::UserInfo(e.to_string()))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| OidcError::UserInfo(format!("invalid userinfo JSON: {e}")))
    }
}

fn is_loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// RFC 6749 §2.3.1 HTTP Basic header for `client_secret_basic`.
fn basic_auth_header(client_id: &str, client_secret: &str) -> String {
    let encoded_id: String = url::form_urlencoded::byte_serialize(client_id.as_bytes()).collect();
    let encoded_secret: String =
        url::form_urlencoded::byte_serialize(client_secret.as_bytes()).collect();
    let encoded = STANDARD.encode(format!("{encoded_id}:{encoded_secret}"));
    format!("Basic {encoded}")
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct UserInfoResponse {
    sub: Option<String>,
    email: Option<String>,
    email_verified: Option<bool>,
    name: Option<String>,
    preferred_username: Option<String>,
}

impl UserInfoResponse {
    fn display_name(&self) -> Option<String> {
        self.name
            .as_deref()
            .or(self.preferred_username.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Audience {
    Single(String),
    Multiple(Vec<String>),
}

#[derive(Debug, Deserialize)]
pub struct IdTokenClaims {
    pub iss: String,
    pub sub: String,
    aud: Audience,
    pub exp: i64,
    #[serde(default)]
    pub nbf: Option<i64>,
    #[serde(default)]
    pub iat: Option<i64>,
    #[serde(default)]
    pub nonce: Option<String>,
    #[serde(default)]
    pub azp: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub email_verified: Option<bool>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub preferred_username: Option<String>,
}

impl IdTokenClaims {
    fn display_name(&self) -> Option<String> {
        self.name
            .as_deref()
            .or(self.preferred_username.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }
}

#[derive(Debug)]
enum VerifyError {
    KeyNotFound,
    Invalid(String),
}

impl From<VerifyError> for OidcError {
    fn from(e: VerifyError) -> Self {
        match e {
            VerifyError::KeyNotFound => {
                OidcError::InvalidToken("no matching signing key found in JWKS".into())
            }
            VerifyError::Invalid(msg) => OidcError::InvalidToken(msg),
        }
    }
}

/// Verify an OIDC ID token JWS signature and standard claims against `jwks`.
fn verify_id_token(
    token: &str,
    jwks: &JwkSet,
    expected_issuer: &str,
    expected_client_id: &str,
    expected_nonce: &str,
    now_unix: i64,
) -> Result<IdTokenClaims, VerifyError> {
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(VerifyError::Invalid(
            "ID token must have three dot-separated segments".into(),
        ));
    };

    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64)
        .map_err(|_| VerifyError::Invalid("malformed JWT header encoding".into()))?;
    let header: JwtHeader = serde_json::from_slice(&header_bytes)
        .map_err(|_| VerifyError::Invalid("malformed JWT header JSON".into()))?;
    if header.alg.eq_ignore_ascii_case("none") {
        return Err(VerifyError::Invalid("alg=none is forbidden".into()));
    }

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| VerifyError::Invalid("malformed JWT signature encoding".into()))?;
    let signing_input = format!("{header_b64}.{payload_b64}");

    let candidates: Vec<&Jwk> = jwks
        .keys
        .iter()
        .filter(|k| {
            // Skip encryption keys.
            if k.key_use.as_deref().is_some_and(|u| u != "sig") {
                return false;
            }
            if let Some(kid) = &header.kid {
                k.kid.as_deref() == Some(kid.as_str())
            } else {
                true
            }
        })
        .filter(|k| k.alg.as_deref().is_none_or(|a| a == header.alg))
        .collect();

    if candidates.is_empty() {
        return Err(VerifyError::KeyNotFound);
    }

    let mut verified = false;
    for key in candidates {
        if verify_jws_signature(&header.alg, key, signing_input.as_bytes(), &sig_bytes).is_ok() {
            verified = true;
            break;
        }
    }
    if !verified {
        return Err(VerifyError::Invalid(
            "ID token signature verification failed".into(),
        ));
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| VerifyError::Invalid("malformed JWT payload encoding".into()))?;
    let claims: IdTokenClaims = serde_json::from_slice(&payload_bytes)
        .map_err(|e| VerifyError::Invalid(format!("malformed JWT claims JSON: {e}")))?;

    if claims.iss != expected_issuer {
        return Err(VerifyError::Invalid("issuer mismatch".into()));
    }
    if claims.sub.trim().is_empty() {
        return Err(VerifyError::Invalid("missing subject claim".into()));
    }
    match &claims.aud {
        Audience::Single(a) => {
            if a != expected_client_id {
                return Err(VerifyError::Invalid("audience mismatch".into()));
            }
        }
        Audience::Multiple(list) => {
            if !list.iter().any(|a| a == expected_client_id) {
                return Err(VerifyError::Invalid("audience mismatch".into()));
            }
            if list.len() > 1 && claims.azp.as_deref() != Some(expected_client_id) {
                return Err(VerifyError::Invalid(
                    "authorized party (azp) mismatch for multi-audience token".into(),
                ));
            }
        }
    }
    if claims.exp <= now_unix - CLOCK_SKEW_SECS {
        return Err(VerifyError::Invalid("ID token has expired".into()));
    }
    if let Some(nbf) = claims.nbf
        && nbf > now_unix + CLOCK_SKEW_SECS
    {
        return Err(VerifyError::Invalid("ID token is not yet valid".into()));
    }
    if let Some(iat) = claims.iat
        && iat > now_unix + 300
    {
        return Err(VerifyError::Invalid(
            "ID token issued-at timestamp is too far in the future".into(),
        ));
    }
    let Some(nonce) = claims.nonce.as_deref() else {
        return Err(VerifyError::Invalid("missing nonce claim".into()));
    };
    if verify_slices_are_equal(nonce.as_bytes(), expected_nonce.as_bytes()).is_err() {
        return Err(VerifyError::Invalid("nonce mismatch".into()));
    }

    Ok(claims)
}

fn verify_jws_signature(
    alg: &str,
    jwk: &Jwk,
    message: &[u8],
    signature: &[u8],
) -> Result<(), String> {
    match alg {
        "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" => {
            if jwk.kty != "RSA" {
                return Err("key type is not RSA".into());
            }
            let n = URL_SAFE_NO_PAD
                .decode(jwk.n.as_deref().ok_or("missing RSA n")?)
                .map_err(|_| "invalid RSA n")?;
            let e = URL_SAFE_NO_PAD
                .decode(jwk.e.as_deref().ok_or("missing RSA e")?)
                .map_err(|_| "invalid RSA e")?;
            let rsa_alg: &signature::RsaParameters = match alg {
                "RS256" => &RSA_PKCS1_2048_8192_SHA256,
                "RS384" => &RSA_PKCS1_2048_8192_SHA384,
                "RS512" => &RSA_PKCS1_2048_8192_SHA512,
                "PS256" => &RSA_PSS_2048_8192_SHA256,
                "PS384" => &RSA_PSS_2048_8192_SHA384,
                "PS512" => &RSA_PSS_2048_8192_SHA512,
                _ => unreachable!(),
            };
            RsaPublicKeyComponents { n, e }
                .verify(rsa_alg, message, signature)
                .map_err(|_| "RSA verification failed".into())
        }
        "ES256" | "ES384" => {
            if jwk.kty != "EC" {
                return Err("key type is not EC".into());
            }
            let (expected_crv, coord_len, ec_alg): (
                &str,
                usize,
                &dyn signature::VerificationAlgorithm,
            ) = match alg {
                "ES256" => ("P-256", 32, &ECDSA_P256_SHA256_FIXED),
                "ES384" => ("P-384", 48, &ECDSA_P384_SHA384_FIXED),
                _ => unreachable!(),
            };
            if jwk.crv.as_deref() != Some(expected_crv) {
                return Err("curve mismatch".into());
            }
            let x = URL_SAFE_NO_PAD
                .decode(jwk.x.as_deref().ok_or("missing EC x")?)
                .map_err(|_| "invalid EC x")?;
            let y = URL_SAFE_NO_PAD
                .decode(jwk.y.as_deref().ok_or("missing EC y")?)
                .map_err(|_| "invalid EC y")?;
            if x.len() > coord_len || y.len() > coord_len {
                return Err("EC coordinate too long".into());
            }
            let mut uncompressed = vec![0u8; 1 + coord_len * 2];
            uncompressed[0] = 0x04;
            uncompressed[1 + (coord_len - x.len())..1 + coord_len].copy_from_slice(&x);
            uncompressed[1 + coord_len + (coord_len - y.len())..].copy_from_slice(&y);
            UnparsedPublicKey::new(ec_alg, uncompressed)
                .verify(message, signature)
                .map_err(|_| "ECDSA verification failed".into())
        }
        "EdDSA" => {
            if jwk.kty != "OKP" || jwk.crv.as_deref() != Some("Ed25519") {
                return Err("key type is not OKP Ed25519".into());
            }
            let x = URL_SAFE_NO_PAD
                .decode(jwk.x.as_deref().ok_or("missing Ed25519 x")?)
                .map_err(|_| "invalid Ed25519 x")?;
            UnparsedPublicKey::new(&ED25519, x)
                .verify(message, signature)
                .map_err(|_| "Ed25519 verification failed".into())
        }
        other => Err(format!("unsupported JWT algorithm {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
    use serde_json::json;

    fn sign_es256(
        key: &EcdsaKeyPair,
        header: &serde_json::Value,
        claims: &serde_json::Value,
    ) -> String {
        let h = URL_SAFE_NO_PAD.encode(serde_json::to_vec(header).unwrap());
        let p = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
        let input = format!("{h}.{p}");
        let rng = SystemRandom::new();
        let sig = key.sign(&rng, input.as_bytes()).unwrap();
        let s = URL_SAFE_NO_PAD.encode(sig.as_ref());
        format!("{input}.{s}")
    }

    fn es256_jwk(key: &EcdsaKeyPair, kid: &str) -> Jwk {
        let pub_bytes = key.public_key().as_ref();
        assert_eq!(pub_bytes[0], 0x04);
        assert_eq!(pub_bytes.len(), 65);
        Jwk {
            kty: "EC".into(),
            kid: Some(kid.into()),
            key_use: Some("sig".into()),
            alg: Some("ES256".into()),
            n: None,
            e: None,
            crv: Some("P-256".into()),
            x: Some(URL_SAFE_NO_PAD.encode(&pub_bytes[1..33])),
            y: Some(URL_SAFE_NO_PAD.encode(&pub_bytes[33..65])),
        }
    }

    #[test]
    fn pkce_challenge_matches_rfc7636_vector() {
        // RFC 7636 Appendix B test vector.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            OidcClient::pkce_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn id_token_verification_checks_signature_and_claims() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap();
        let jwks = JwkSet {
            keys: vec![es256_jwk(&key, "k1")],
        };
        let now = 1_750_000_000i64;
        let header = json!({ "alg": "ES256", "kid": "k1", "typ": "JWT" });
        let good_claims = json!({
            "iss": "https://idp.example.com",
            "sub": "user-42",
            "aud": "lookout-client",
            "exp": now + 600,
            "iat": now,
            "nonce": "nonce-123",
            "email": "alice@example.com",
            "email_verified": true,
            "name": "Alice"
        });
        let jwt = sign_es256(&key, &header, &good_claims);
        let verified = verify_id_token(
            &jwt,
            &jwks,
            "https://idp.example.com",
            "lookout-client",
            "nonce-123",
            now,
        )
        .unwrap();
        assert_eq!(verified.sub, "user-42");
        assert_eq!(verified.email.as_deref(), Some("alice@example.com"));

        // Reject alg=none
        let none_jwt = format!(
            "{}.{}.",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"none"}"#),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&good_claims).unwrap())
        );
        assert!(
            verify_id_token(
                &none_jwt,
                &jwks,
                "https://idp.example.com",
                "lookout-client",
                "nonce-123",
                now
            )
            .is_err()
        );

        // Reject wrong nonce
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://idp.example.com",
                "lookout-client",
                "wrong-nonce",
                now
            )
            .is_err()
        );

        // Reject wrong issuer
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://evil.example.com",
                "lookout-client",
                "nonce-123",
                now
            )
            .is_err()
        );

        // Reject wrong audience
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://idp.example.com",
                "other-client",
                "nonce-123",
                now
            )
            .is_err()
        );

        // Reject expired
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://idp.example.com",
                "lookout-client",
                "nonce-123",
                now + 700
            )
            .is_err()
        );

        // Unknown kid returns KeyNotFound (so caller can refresh JWKS)
        let unknown_kid_jwt = sign_es256(
            &key,
            &json!({ "alg": "ES256", "kid": "k-rotated" }),
            &good_claims,
        );
        assert!(matches!(
            verify_id_token(
                &unknown_kid_jwt,
                &jwks,
                "https://idp.example.com",
                "lookout-client",
                "nonce-123",
                now
            ),
            Err(VerifyError::KeyNotFound)
        ));

        // Multi-audience requires matching azp
        let multi_aud = json!({
            "iss": "https://idp.example.com",
            "sub": "user-42",
            "aud": ["lookout-client", "other-app"],
            "azp": "lookout-client",
            "exp": now + 600,
            "nonce": "nonce-123"
        });
        let multi_jwt = sign_es256(&key, &header, &multi_aud);
        assert!(
            verify_id_token(
                &multi_jwt,
                &jwks,
                "https://idp.example.com",
                "lookout-client",
                "nonce-123",
                now
            )
            .is_ok()
        );
    }
}
