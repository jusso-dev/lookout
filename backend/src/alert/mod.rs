//! Alerting (Epic 3): the `ChangeEvent` payload, notifiers and the outbox
//! dispatcher.
//!
//! A change commits together with one `alert_deliveries` row per mapped,
//! enabled channel whose `min_severity` it meets. `lookout worker` runs the
//! [`dispatch::Dispatcher`], which claims due rows, sends them through a
//! [`Notifier`] and retries failures with backoff. See `docs/alerting.md`.

pub mod discord;
pub mod dispatch;
pub mod email;
pub mod slack;
pub mod teams;
pub mod webhook;

use std::future::Future;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::config::{AlertConfig, Config};
use crate::crypto::Keyring;
use crate::db::channels::Target;
use crate::net::{ClientOptions, GuardedClient, SsrfPolicy};
use crate::signals::{Severity, Signal};
use discord::DiscordNotifier;
use email::{EmailNotifier, Mailer};
use slack::SlackNotifier;
use teams::TeamsNotifier;
use webhook::WebhookNotifier;

/// Version of the [`ChangeEvent`] JSON. Bumped only for breaking changes.
pub const SCHEMA_VERSION: u32 = 1;
/// Webhooks never follow redirects: a redirected POST becomes a GET without
/// the body, so a "success" would be a lie. Receivers must use the final URL.
const MAX_REDIRECTS: usize = 0;
const DIFF_EXCERPT_MAX_BYTES: usize = 2000;
const DIFF_EXCERPT_MAX_LINES: usize = 40;
/// Appended when the excerpt was cut short.
pub const EXCERPT_CUT_MARKER: &str = "[diff truncated]";

/// The payload sent for each change (schema v1, documented in
/// `docs/alerting.md`). Never contains snapshot bodies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeEvent {
    pub schema: u32,
    /// Stable per (change, channel); repeats on retries so receivers can
    /// drop duplicates.
    pub delivery_id: Uuid,
    /// True for "send test alert"; the ids are then all zeros.
    pub test: bool,
    pub change_id: Uuid,
    pub watch_id: Uuid,
    pub name: String,
    pub url: String,
    pub detected_at: DateTime<Utc>,
    pub severity: Severity,
    pub diff_excerpt: String,
    pub signals: Vec<Signal>,
    pub ai_summary: Option<String>,
    pub ai_verdict: Option<String>,
    /// Link to the change in the Lookout UI.
    pub change_url: String,
    /// Earlier changes held back by throttling and rolled into this alert,
    /// oldest first. Empty unless this alert is a digest.
    #[serde(default)]
    pub digest: Vec<DigestItem>,
}

/// A change rolled into a digest alert.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct DigestItem {
    pub change_id: Uuid,
    pub detected_at: DateTime<Utc>,
    pub severity: Severity,
    pub change_url: String,
}

impl ChangeEvent {
    /// A clearly marked test event for `POST /channels/{id}/test`.
    pub fn test(public_url: &Url) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            delivery_id: Uuid::new_v4(),
            test: true,
            change_id: Uuid::nil(),
            watch_id: Uuid::nil(),
            name: "Lookout test alert".into(),
            url: public_url.to_string(),
            detected_at: Utc::now(),
            severity: Severity::None,
            diff_excerpt: "-before\n+after\n".into(),
            signals: Vec::new(),
            ai_summary: None,
            ai_verdict: None,
            change_url: public_url.to_string(),
            digest: Vec::new(),
        }
    }
}

/// UI link for a change, under `LOOKOUT_PUBLIC_URL`.
pub fn change_url(public_url: &Url, change_id: Uuid) -> String {
    public_url
        .join(&format!("changes/{change_id}"))
        .map_or_else(|_| public_url.to_string(), String::from)
}

/// The start of a unified diff without its `---`/`+++` file headers, cut at
/// a line boundary (or inside a single overlong line) so alerts stay small.
pub fn diff_excerpt(diff: &str) -> String {
    let mut out = String::new();
    let lines = diff
        .lines()
        .skip_while(|l| l.starts_with("--- ") || l.starts_with("+++ "));
    for (i, line) in lines.enumerate() {
        let room = DIFF_EXCERPT_MAX_BYTES.saturating_sub(out.len());
        if i == DIFF_EXCERPT_MAX_LINES || room == 0 {
            out.push_str(EXCERPT_CUT_MARKER);
            break;
        }
        if line.len() >= room {
            let mut end = room;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            out.push_str(&line[..end]);
            out.push('\n');
            out.push_str(EXCERPT_CUT_MARKER);
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// A successful send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delivered {
    pub status: u16,
}

/// A failed send. The message is short and safe to store and show: it never
/// contains the payload, the secret or the target URL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct NotifyError {
    pub message: String,
    pub status: Option<u16>,
    /// Worth another attempt later (timeouts, connection errors, 5xx, 408, 429).
    pub retryable: bool,
}

impl NotifyError {
    pub fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            retryable: false,
        }
    }
}

/// Sends a [`ChangeEvent`] to one channel.
pub trait Notifier {
    /// Channel kind, for logs.
    fn name(&self) -> &'static str;
    fn notify(
        &self,
        event: &ChangeEvent,
    ) -> impl Future<Output = Result<Delivered, NotifyError>> + Send;
}

/// What the API and the dispatcher share to send alerts.
#[derive(Debug, Clone)]
pub struct Alerting {
    /// `None` when `LOOKOUT_SECRET_KEY` is unset (allowed outside production).
    pub keys: Option<Keyring>,
    pub client: GuardedClient,
    pub public_url: Url,
    /// `None` when `LOOKOUT_SMTP_URL` is unset.
    pub mailer: Option<Mailer>,
}

impl Alerting {
    pub fn new(
        keys: Option<Keyring>,
        config: &AlertConfig,
        ssrf: SsrfPolicy,
        user_agent: String,
    ) -> reqwest::Result<Self> {
        let client = GuardedClient::new(
            &ClientOptions {
                timeout: config.timeout,
                max_redirects: MAX_REDIRECTS,
                user_agent,
            },
            ssrf,
        )?;
        let mailer = config.smtp.as_ref().and_then(|smtp| {
            Mailer::new(smtp, config.timeout)
                .inspect_err(|e| tracing::error!(error = e, "email channels are unavailable"))
                .ok()
        });
        Ok(Self {
            keys,
            client,
            public_url: config.public_url.clone(),
            mailer,
        })
    }

    pub fn from_config(config: &Config) -> reqwest::Result<Self> {
        Self::new(
            config.secret_keys.clone(),
            &config.alerts,
            config.ssrf.clone(),
            config.fetch.user_agent.clone(),
        )
    }

    /// Whether channels of `kind` can be sent from this process.
    pub fn supports(&self, kind: &str) -> bool {
        match kind {
            "webhook" | "slack" | "teams" | "discord" => true,
            "email" => self.mailer.is_some(),
            _ => false,
        }
    }

    /// Send `event` to a channel with the notifier for its kind.
    pub async fn send(
        &self,
        channel: &Target,
        event: &ChangeEvent,
    ) -> Result<Delivered, NotifyError> {
        match channel.kind.as_str() {
            "webhook" => self.webhook(channel)?.notify(event).await,
            "slack" => self.slack(channel)?.notify(event).await,
            "teams" => self.teams(channel)?.notify(event).await,
            "discord" => self.discord(channel)?.notify(event).await,
            "email" => self.email(channel)?.notify(event).await,
            other => Err(NotifyError::permanent(format!(
                "{other} channels are not supported"
            ))),
        }
    }

    fn incoming_webhook_url(&self, channel: &Target) -> Result<Url, NotifyError> {
        // Incoming webhook URLs (Slack, Teams, Discord) carry their own token,
        // so they are stored encrypted as the channel secret.
        let url = self.open_secret(channel, "channel has no webhook URL")?;
        Url::parse(url.expose())
            .map_err(|_| NotifyError::permanent("channel has no valid webhook URL"))
    }

    fn slack(&self, channel: &Target) -> Result<SlackNotifier<'_>, NotifyError> {
        Ok(SlackNotifier {
            client: &self.client,
            url: self.incoming_webhook_url(channel)?,
        })
    }

    fn teams(&self, channel: &Target) -> Result<TeamsNotifier<'_>, NotifyError> {
        Ok(TeamsNotifier {
            client: &self.client,
            url: self.incoming_webhook_url(channel)?,
        })
    }

    fn discord(&self, channel: &Target) -> Result<DiscordNotifier<'_>, NotifyError> {
        Ok(DiscordNotifier {
            client: &self.client,
            url: self.incoming_webhook_url(channel)?,
        })
    }

    fn email(&self, channel: &Target) -> Result<EmailNotifier<'_>, NotifyError> {
        let mailer = self.mailer.as_ref().ok_or_else(|| NotifyError {
            message: "LOOKOUT_SMTP_URL is not set".into(),
            status: None,
            retryable: true,
        })?;
        let to: Vec<String> = channel
            .config
            .get("to")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let to = email::parse_recipients(&to).map_err(NotifyError::permanent)?;
        Ok(EmailNotifier { mailer, to })
    }

    /// Decrypt a channel's secret. Configuration problems may be fixed by
    /// the operator, so they retry.
    fn open_secret(
        &self,
        channel: &Target,
        missing: &str,
    ) -> Result<crate::config::Secret, NotifyError> {
        let sealed = channel
            .secret_ciphertext
            .as_deref()
            .ok_or_else(|| NotifyError::permanent(missing))?;
        let config_error = |message: String| NotifyError {
            message,
            status: None,
            retryable: true,
        };
        let keys = self
            .keys
            .as_ref()
            .ok_or_else(|| config_error("LOOKOUT_SECRET_KEY is not set".into()))?;
        keys.open(sealed, channel.id.as_bytes())
            .map_err(|e| config_error(e.to_string()))
    }

    fn webhook(&self, channel: &Target) -> Result<WebhookNotifier<'_>, NotifyError> {
        let url = channel
            .config
            .get("url")
            .and_then(|u| u.as_str())
            .and_then(|u| Url::parse(u).ok())
            .ok_or_else(|| NotifyError::permanent("channel has no valid url"))?;
        let secret = self.open_secret(channel, "channel has no signing secret")?;
        Ok(WebhookNotifier {
            client: &self.client,
            url,
            secret,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event() -> ChangeEvent {
        ChangeEvent {
            schema: SCHEMA_VERSION,
            delivery_id: "6f1c1f8e-3c1a-4f57-9a4e-0d6a3c2b9e11".parse().unwrap(),
            test: false,
            change_id: "0b7d4c1e-8f2a-4d6b-a1c3-5e9f7a2b4c6d".parse().unwrap(),
            watch_id: "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d".parse().unwrap(),
            name: "Home page".into(),
            url: "https://example.com/".into(),
            detected_at: "2026-12-01T02:03:04Z".parse().unwrap(),
            severity: Severity::High,
            diff_excerpt: "-Welcome\n+Hacked by x\n".into(),
            signals: vec![Signal {
                rule_id: "defacement_phrase".into(),
                severity: Severity::High,
                message: "Page contains \"hacked by\"".into(),
                details: json!({}),
                compared_to: crate::signals::Comparison::Previous,
            }],
            ai_summary: None,
            ai_verdict: None,
            change_url: "https://lookout.example/changes/0b7d4c1e-8f2a-4d6b-a1c3-5e9f7a2b4c6d"
                .into(),
            digest: Vec::new(),
        }
    }

    #[test]
    fn payload_v1_shape() {
        let value = serde_json::to_value(event()).unwrap();
        assert_eq!(
            value,
            json!({
                "schema": 1,
                "delivery_id": "6f1c1f8e-3c1a-4f57-9a4e-0d6a3c2b9e11",
                "test": false,
                "change_id": "0b7d4c1e-8f2a-4d6b-a1c3-5e9f7a2b4c6d",
                "watch_id": "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d",
                "name": "Home page",
                "url": "https://example.com/",
                "detected_at": "2026-12-01T02:03:04Z",
                "severity": "high",
                "diff_excerpt": "-Welcome\n+Hacked by x\n",
                "signals": [{
                    "rule_id": "defacement_phrase",
                    "severity": "high",
                    "message": "Page contains \"hacked by\"",
                    "details": {},
                    "compared_to": "previous"
                }],
                "ai_summary": null,
                "ai_verdict": null,
                "change_url": "https://lookout.example/changes/0b7d4c1e-8f2a-4d6b-a1c3-5e9f7a2b4c6d",
                "digest": []
            })
        );
        let back: ChangeEvent = serde_json::from_value(value).unwrap();
        assert_eq!(back, event());
    }

    #[test]
    fn documented_example_matches_the_type() {
        let doc = include_str!("../../../docs/alerting.md");
        let start = doc
            .find("```json\n{\n  \"schema\": 1")
            .expect("example in docs");
        let json = &doc[start + 8..];
        let json = &json[..json.find("```").unwrap()];
        let parsed: ChangeEvent = serde_json::from_str(json).expect("docs example parses");
        assert_eq!(parsed.schema, SCHEMA_VERSION);
        // Every documented key is a field and vice versa.
        let keys = |v: serde_json::Value| {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(
            keys(serde_json::from_str(json).unwrap()),
            keys(serde_json::to_value(parsed).unwrap())
        );
    }

    #[test]
    fn test_event_is_marked() {
        let url = Url::parse("https://lookout.example/").unwrap();
        let e = ChangeEvent::test(&url);
        assert!(e.test);
        assert!(e.change_id.is_nil());
        assert_eq!(e.schema, 1);
    }

    #[test]
    fn change_links_keep_the_path_prefix() {
        let id = Uuid::nil();
        let url = Url::parse("https://ops.example/lookout/").unwrap();
        assert_eq!(
            change_url(&url, id),
            format!("https://ops.example/lookout/changes/{id}")
        );
    }

    #[test]
    fn excerpt_limits() {
        assert_eq!(diff_excerpt(""), "");
        assert_eq!(diff_excerpt("-a\n+b"), "-a\n+b\n");
        assert_eq!(
            diff_excerpt("--- before x\n+++ after y\n@@ -1 +1 @@\n-a\n+b\n"),
            "@@ -1 +1 @@\n-a\n+b\n"
        );

        let many: String = (0..100).map(|i| format!("+{i}\n")).collect();
        let e = diff_excerpt(&many);
        assert_eq!(e.lines().count(), DIFF_EXCERPT_MAX_LINES + 1);
        assert!(e.ends_with(EXCERPT_CUT_MARKER));

        let long = "é".repeat(5000);
        let e = diff_excerpt(&long);
        assert!(e.len() <= DIFF_EXCERPT_MAX_BYTES + EXCERPT_CUT_MARKER.len() + 1);
        assert!(e.ends_with(EXCERPT_CUT_MARKER));
    }
}
