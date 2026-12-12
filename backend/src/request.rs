//! Per-watch request options (#206): method, headers, body, user agent and
//! timeout.
//!
//! Header values and the body may hold credentials, so they are sealed
//! together with the keyring (AES-256-GCM, the watch id as associated data)
//! into `watches.request_secret` and never returned by the API or exported.
//! `watches.request` keeps only what is safe to show: the method, the user
//! agent, the timeout, the header names and whether a body is set.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::config::Secret;
use crate::crypto::{DecryptError, Keyring};

pub const MAX_HEADERS: usize = 20;
pub const MAX_HEADER_VALUE_LEN: usize = 4096;
pub const MAX_BODY_LEN: usize = 16 * 1024;
pub const MAX_USER_AGENT_LEN: usize = 300;
/// Upper bound for `timeout_secs`; the fetch also never waits longer than
/// `LOOKOUT_FETCH_TIMEOUT_SECS`.
pub const MAX_TIMEOUT_SECS: u32 = 120;

/// Methods a watch may use. `LOOKOUT_ALLOWED_METHODS` narrows this.
pub const METHODS: &[&str] = &["GET", "HEAD", "POST"];

/// Headers the HTTP client manages itself, or that would change how the
/// request is routed or framed. Conditional headers belong to the fetcher's
/// cache logic, and the user agent has its own field.
const FORBIDDEN_HEADERS: &[&str] = &[
    "connection",
    "content-length",
    "expect",
    "host",
    "if-match",
    "if-modified-since",
    "if-none-match",
    "if-range",
    "if-unmodified-since",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
];

/// The non-secret part, stored in `watches.request` and shown by the API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestOptions {
    pub method: String,
    pub user_agent: Option<String>,
    pub timeout_secs: Option<u32>,
    pub header_names: Vec<String>,
    pub body_set: bool,
}

impl Default for RequestOptions {
    fn default() -> Self {
        Self {
            method: "GET".into(),
            user_agent: None,
            timeout_secs: None,
            header_names: Vec::new(),
            body_set: false,
        }
    }
}

/// The sealed part: header values and body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestSecret {
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
}

impl RequestSecret {
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() && self.body.is_none()
    }

    pub fn seal(&self, keys: &Keyring, watch_id: Uuid) -> Vec<u8> {
        let json = serde_json::to_string(self).expect("serialisable");
        keys.seal(&json, watch_id.as_bytes())
    }

    pub fn open(keys: &Keyring, sealed: &[u8], watch_id: Uuid) -> Result<Self, DecryptError> {
        let secret = keys.open(sealed, watch_id.as_bytes())?;
        serde_json::from_str(secret.expose()).map_err(|_| DecryptError)
    }
}

/// Everything a fetch needs, with secrets decrypted.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    pub headers: Vec<(String, Secret)>,
    pub body: Option<Secret>,
    pub user_agent: Option<String>,
    pub timeout: Option<Duration>,
}

impl Request {
    pub fn new(options: &RequestOptions, secret: RequestSecret) -> Self {
        Self {
            method: options.method.clone(),
            headers: secret
                .headers
                .into_iter()
                .map(|(k, v)| (k, Secret::new(v)))
                .collect(),
            body: secret.body.map(Secret::new),
            user_agent: options.user_agent.clone(),
            timeout: options.timeout_secs.map(|s| Duration::from_secs(s.into())),
        }
    }
}

/// A validated `request` object from the API, merged with what is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    pub options: RequestOptions,
    pub secret: RequestSecret,
}

/// Validate a `request` object and merge it with the stored secret.
///
/// - `headers` replaces the header set. A `null` value keeps the stored
///   value for that name; an absent `headers` keeps all stored headers.
/// - `body`: a string sets it, `null` removes it, absent keeps it.
/// - Other fields replace the stored value; absent resets to the default.
pub fn validate(
    value: &Value,
    stored: &RequestSecret,
    allowed_methods: &[String],
) -> Result<Validated, String> {
    let map = value.as_object().ok_or("must be an object")?;
    for key in map.keys() {
        if !matches!(
            key.as_str(),
            "method" | "headers" | "body" | "user_agent" | "timeout_secs"
        ) {
            return Err(format!("has an unknown field \"{key}\""));
        }
    }
    let method = match map.get("method") {
        None | Some(Value::Null) => "GET".to_owned(),
        Some(v) => {
            let m = v
                .as_str()
                .ok_or("method must be a string")?
                .to_ascii_uppercase();
            if !METHODS.contains(&m.as_str()) {
                return Err("method must be GET, HEAD or POST".into());
            }
            m
        }
    };
    check_method(&method, allowed_methods)?;
    let user_agent = match map.get("user_agent") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let ua = v.as_str().ok_or("user_agent must be a string")?.trim();
            if ua.is_empty() || ua.len() > MAX_USER_AGENT_LEN || ua.chars().any(char::is_control) {
                return Err(format!(
                    "user_agent must be 1 to {MAX_USER_AGENT_LEN} printable characters"
                ));
            }
            Some(ua.to_owned())
        }
    };
    let timeout_secs = match map.get("timeout_secs") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64() {
            Some(n @ 1..) if n <= u64::from(MAX_TIMEOUT_SECS) => Some(n as u32),
            _ => {
                return Err(format!(
                    "timeout_secs must be a whole number from 1 to {MAX_TIMEOUT_SECS}"
                ));
            }
        },
    };
    let headers = match map.get("headers") {
        None => stored.headers.clone(),
        Some(v) => validate_headers(v, stored)?,
    };
    let body = match map.get("body") {
        None => stored.body.clone(),
        Some(Value::Null) => None,
        Some(v) => {
            let body = v.as_str().ok_or("body must be a string or null")?;
            if body.len() > MAX_BODY_LEN {
                return Err(format!("body must be at most {MAX_BODY_LEN} bytes"));
            }
            Some(body.to_owned())
        }
    };
    if body.is_some() && method != "POST" {
        return Err("body can only be sent with POST".into());
    }
    Ok(Validated {
        options: RequestOptions {
            method,
            user_agent,
            timeout_secs,
            header_names: headers.keys().cloned().collect(),
            body_set: body.is_some(),
        },
        secret: RequestSecret { headers, body },
    })
}

/// The method (explicit or the GET default) must be allowed here.
pub fn check_method(method: &str, allowed_methods: &[String]) -> Result<(), String> {
    if allowed_methods.iter().any(|m| m == method) {
        Ok(())
    } else {
        Err(format!(
            "method {method} is not allowed on this instance (LOOKOUT_ALLOWED_METHODS)"
        ))
    }
}

fn validate_headers(
    value: &Value,
    stored: &RequestSecret,
) -> Result<BTreeMap<String, String>, String> {
    let map = value
        .as_object()
        .ok_or("headers must be an object of name to value")?;
    if map.len() > MAX_HEADERS {
        return Err(format!("headers must have at most {MAX_HEADERS} entries"));
    }
    let mut out = BTreeMap::new();
    for (name, value) in map {
        let lower = name.to_ascii_lowercase();
        if reqwest::header::HeaderName::from_bytes(lower.as_bytes()).is_err() {
            return Err(format!("header \"{name}\" is not a valid header name"));
        }
        if FORBIDDEN_HEADERS.contains(&lower.as_str()) {
            return Err(format!("header \"{name}\" cannot be set"));
        }
        let value = match value {
            // Keep the stored value (the UI only knows that one is set).
            Value::Null => stored
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone())
                .ok_or_else(|| format!("header \"{name}\" has no stored value to keep"))?,
            Value::String(s) => {
                // The value itself never appears in a message.
                if s.len() > MAX_HEADER_VALUE_LEN
                    || reqwest::header::HeaderValue::from_str(s).is_err()
                {
                    return Err(format!(
                        "header \"{name}\" must have a printable value of at most \
                         {MAX_HEADER_VALUE_LEN} bytes"
                    ));
                }
                s.clone()
            }
            _ => return Err(format!("header \"{name}\" must be a string or null")),
        };
        if out.insert(lower, value).is_some() {
            return Err(format!("header \"{name}\" is given more than once"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::SecretKey;
    use serde_json::json;

    fn all() -> Vec<String> {
        METHODS.iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn validates_and_masks() {
        let v = validate(
            &json!({"method": "post", "headers": {"Authorization": "Bearer t0ken"},
                    "body": "a=1", "user_agent": "Bot/1", "timeout_secs": 30}),
            &RequestSecret::default(),
            &all(),
        )
        .unwrap();
        assert_eq!(v.options.method, "POST");
        assert_eq!(v.options.header_names, ["authorization"]);
        assert!(v.options.body_set);
        assert_eq!(v.secret.headers["authorization"], "Bearer t0ken");
        let shown = serde_json::to_string(&v.options).unwrap();
        assert!(
            !shown.contains("t0ken") && !shown.contains("a=1"),
            "{shown}"
        );
    }

    #[test]
    fn null_keeps_stored_values_and_absent_fields_keep_secrets() {
        let stored = RequestSecret {
            headers: BTreeMap::from([("x-api-key".into(), "k1".into())]),
            body: Some("b".into()),
        };
        let v = validate(
            &json!({"method": "POST", "headers": {"X-Api-Key": null, "Accept": "text/html"}}),
            &stored,
            &all(),
        )
        .unwrap();
        assert_eq!(v.secret.headers["x-api-key"], "k1");
        assert_eq!(v.secret.body.as_deref(), Some("b"));
        let v = validate(
            &json!({"method": "POST", "headers": {}, "body": null}),
            &stored,
            &all(),
        )
        .unwrap();
        assert!(v.secret.is_empty());
        assert!(
            validate(&json!({"headers": {"X-New": null}}), &stored, &all())
                .unwrap_err()
                .contains("no stored value")
        );
    }

    #[test]
    fn rejects_bad_input_without_echoing_values() {
        let none = RequestSecret::default();
        for (bad, msg) in [
            (json!({"method": "DELETE"}), "GET, HEAD or POST"),
            (json!({"headers": {"Host": "x"}}), "cannot be set"),
            (json!({"headers": {"If-None-Match": "x"}}), "cannot be set"),
            (json!({"headers": {"User-Agent": "x"}}), "cannot be set"),
            (
                json!({"headers": {"bad name": "x"}}),
                "not a valid header name",
            ),
            (
                json!({"headers": {"X": "line\nbreak-s3cret"}}),
                "printable value",
            ),
            (json!({"body": "x"}), "only be sent with POST"),
            (json!({"timeout_secs": 0}), "timeout_secs"),
            (json!({"nope": 1}), "unknown field"),
            (json!([]), "must be an object"),
        ] {
            let err = validate(&bad, &none, &all()).unwrap_err();
            assert!(err.contains(msg), "{bad}: {err}");
            assert!(!err.contains("s3cret"));
        }
        let err = validate(&json!({"method": "POST"}), &none, &["GET".into()]).unwrap_err();
        assert!(err.contains("not allowed"), "{err}");
        // The implicit GET is checked too; explicit HEAD stays valid.
        let head = ["HEAD".to_owned()];
        assert!(
            validate(&json!({}), &none, &head)
                .unwrap_err()
                .contains("GET")
        );
        assert!(validate(&json!({"method": "HEAD"}), &none, &head).is_ok());
    }

    #[test]
    fn seal_round_trip_is_bound_to_the_watch() {
        let keys = Keyring::new(
            SecretKey::from_base64("CoepXDjsk1Yd5V7jEX6Cn59+MiwYinZMRO3LfuQz4Lc=").unwrap(),
        );
        let secret = RequestSecret {
            headers: BTreeMap::from([("authorization".into(), "Bearer s3cret".into())]),
            body: None,
        };
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let sealed = secret.seal(&keys, a);
        assert!(!sealed.windows(6).any(|w| w == b"s3cret"));
        assert_eq!(RequestSecret::open(&keys, &sealed, a).unwrap(), secret);
        assert!(RequestSecret::open(&keys, &sealed, b).is_err());
    }
}
