//! Shared helpers for integration tests.
#![allow(dead_code)]

pub mod db;
pub mod fixture;
pub mod smtp;

use lookout::alert::Alerting;
use lookout::auth::{AuthConfig, AuthMode};
use lookout::config::{AlertConfig, default_user_agent};
use lookout::crypto::{Keyring, SecretKey};
use lookout::net::SsrfPolicy;

/// Test-only key (never use outside tests).
pub const TEST_KEY: &str = "CoepXDjsk1Yd5V7jEX6Cn59+MiwYinZMRO3LfuQz4Lc=";

pub fn keyring() -> Keyring {
    Keyring::new(SecretKey::from_base64(TEST_KEY).unwrap())
}

/// Alerting with the test key, a short timeout and the given SSRF policy.
pub fn alerting(ssrf: SsrfPolicy) -> Alerting {
    Alerting::new(Some(keyring()), &alert_config(), ssrf, default_user_agent()).unwrap()
}

pub fn alert_config() -> AlertConfig {
    AlertConfig {
        public_url: url::Url::parse("https://lookout.example/").unwrap(),
        tick: std::time::Duration::from_millis(100),
        max_attempts: 3,
        timeout: std::time::Duration::from_millis(500),
        throttle: std::time::Duration::ZERO,
        smtp: None,
    }
}

/// `LOOKOUT_AUTH_MODE=none`: every request is owner of the default
/// workspace. Tests that are not about auth use it.
pub fn open_auth() -> AuthConfig {
    AuthConfig {
        mode: AuthMode::None,
        ..AuthConfig::default()
    }
}

/// The fixture server is on loopback, so tests allow exactly that address.
pub fn loopback_only() -> SsrfPolicy {
    SsrfPolicy {
        allow: vec!["127.0.0.1/32".parse().unwrap()],
        allow_private: false,
    }
}
