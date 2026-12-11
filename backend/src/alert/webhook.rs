//! Generic JSON webhook, signed with HMAC-SHA256.
//!
//! Headers on every request:
//! - `X-Lookout-Timestamp`: Unix seconds when the request was signed.
//! - `X-Lookout-Signature`: `v1=` + hex HMAC-SHA256 of `"{timestamp}.{body}"`
//!   keyed with the channel's signing secret.
//! - `X-Lookout-Delivery`: the delivery id (same as `delivery_id` in the body).
//!
//! Receivers verify with a constant-time compare and a 5 minute window; see
//! `docs/alerting.md` and the snippets in `docs/webhooks/`.

use aws_lc_rs::hmac;
use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use url::Url;

use super::{ChangeEvent, Delivered, Notifier, NotifyError};
use crate::config::Secret;
use crate::fetch::retry::is_retryable_status;
use crate::net::GuardedClient;
use crate::net::client::{find_blocked, find_too_many_redirects};

pub const TIMESTAMP_HEADER: &str = "x-lookout-timestamp";
pub const SIGNATURE_HEADER: &str = "x-lookout-signature";
pub const DELIVERY_HEADER: &str = "x-lookout-delivery";

/// `v1=<hex HMAC-SHA256(secret, "{timestamp}.{body}")>`.
pub fn sign(secret: &[u8], timestamp: i64, body: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let mut ctx = hmac::Context::with_key(&key);
    ctx.update(timestamp.to_string().as_bytes());
    ctx.update(b".");
    ctx.update(body);
    format!("v1={}", hex::encode(ctx.sign().as_ref()))
}

pub struct WebhookNotifier<'a> {
    pub client: &'a GuardedClient,
    pub url: Url,
    pub secret: Secret,
}

impl Notifier for WebhookNotifier<'_> {
    fn name(&self) -> &'static str {
        "webhook"
    }

    async fn notify(&self, event: &ChangeEvent) -> Result<Delivered, NotifyError> {
        let body = serde_json::to_vec(event).expect("ChangeEvent serialises");
        let timestamp = chrono::Utc::now().timestamp();
        let signature = sign(self.secret.expose().as_bytes(), timestamp, &body);
        let request = self
            .client
            .request(Method::POST, self.url.clone())
            .map_err(|blocked| NotifyError::permanent(blocked.to_string()))?
            .header(CONTENT_TYPE, "application/json")
            .header(TIMESTAMP_HEADER, timestamp)
            .header(SIGNATURE_HEADER, signature)
            .header(DELIVERY_HEADER, event.delivery_id.to_string())
            .body(body);
        // The response body is never read: it is the receiver's data.
        let response = request.send().await.map_err(classify)?;
        let status = response.status();
        if status.is_success() {
            return Ok(Delivered {
                status: status.as_u16(),
            });
        }
        Err(NotifyError {
            message: format!("HTTP {}", status.as_u16()),
            status: Some(status.as_u16()),
            retryable: is_retryable_status(status),
        })
    }
}

/// Turn a transport error into a short message. reqwest's own message
/// includes the URL, which may hold a token, so only the root cause is kept.
pub(super) fn classify(err: reqwest::Error) -> NotifyError {
    if let Some(blocked) = find_blocked(&err) {
        return NotifyError::permanent(blocked.to_string());
    }
    if find_too_many_redirects(&err).is_some() {
        return NotifyError::permanent(
            "the webhook redirected; redirects are not followed, use the final URL",
        );
    }
    let retryable = err.is_timeout() || err.is_connect() || err.is_request();
    let message = if err.is_timeout() {
        "timed out".to_owned()
    } else {
        let mut cause: &dyn std::error::Error = &err;
        while let Some(next) = cause.source() {
            cause = next;
        }
        format!("request failed: {cause}")
    };
    NotifyError {
        message,
        status: None,
        retryable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vector {
        secret: String,
        timestamp: String,
        body: String,
        signature: String,
        valid: bool,
    }

    fn vectors() -> Vec<Vector> {
        serde_json::from_str(include_str!("../../../docs/webhooks/vectors.json")).unwrap()
    }

    // The documented Rust receiver snippet, compiled and run here.
    mod receiver {
        include!("../../../docs/webhooks/verify.rs");
    }

    const NOW: i64 = 1_767_225_660;

    #[test]
    fn signing_matches_shared_vectors() {
        let mut checked = 0;
        for v in vectors().iter().filter(|v| v.valid) {
            let ts: i64 = v.timestamp.parse().unwrap();
            assert_eq!(
                sign(v.secret.as_bytes(), ts, v.body.as_bytes()),
                v.signature
            );
            checked += 1;
        }
        assert!(checked >= 2);
    }

    #[test]
    fn documented_rust_verifier_accepts_and_rejects_vectors() {
        for v in vectors() {
            let ok = receiver::verify_lookout_webhook(
                v.secret.as_bytes(),
                &v.timestamp,
                &v.signature,
                v.body.as_bytes(),
                NOW,
            );
            assert_eq!(ok, v.valid, "vector {:?}", v.body);
        }
    }

    #[test]
    fn documented_rust_verifier_accepts_our_signatures() {
        let ts = chrono::Utc::now().timestamp();
        let sig = sign(b"s3cret", ts, b"{}");
        assert!(receiver::verify_lookout_webhook(
            b"s3cret",
            &ts.to_string(),
            &sig,
            b"{}",
            ts + 299
        ));
        assert!(!receiver::verify_lookout_webhook(
            b"s3cret",
            &ts.to_string(),
            &sig,
            b"{}",
            ts + 301
        ));
    }

    #[test]
    fn docs_embed_the_tested_snippets() {
        let doc = include_str!("../../../docs/alerting.md");
        for snippet in [
            include_str!("../../../docs/webhooks/verify.rs"),
            include_str!("../../../docs/webhooks/verify.mjs"),
        ] {
            assert!(
                doc.contains(snippet.trim()),
                "docs/alerting.md is out of date"
            );
        }
    }

    /// Runs the Node snippet against the same vectors when `node` exists
    /// (it does on GitHub's ubuntu-latest runners).
    #[test]
    fn documented_node_verifier_accepts_and_rejects_vectors() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/webhooks");
        let script = format!(
            "import {{ readFileSync }} from 'node:fs';\n\
             import {{ verifyLookoutWebhook }} from '{dir}/verify.mjs';\n\
             const vectors = JSON.parse(readFileSync('{dir}/vectors.json', 'utf8'));\n\
             for (const v of vectors) {{\n\
               const ok = verifyLookoutWebhook(v.secret, v.timestamp, v.signature, Buffer.from(v.body), {NOW});\n\
               if (ok !== v.valid) {{ console.error('mismatch', v.body); process.exit(1); }}\n\
             }}\n\
             console.log('ok', vectors.length);"
        );
        let output = match std::process::Command::new("node")
            .args(["--input-type=module", "-e", &script])
            .output()
        {
            Ok(output) => output,
            Err(e) => {
                eprintln!("skipping Node verifier test: {e}");
                return;
            }
        };
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
