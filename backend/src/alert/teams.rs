//! Microsoft Teams incoming webhooks: an Adaptive Card payload.
//!
//! Page-derived text (watch name, URL, signal messages, diff) is untrusted:
//! Markdown control characters are escaped, fences are broken up, only
//! Lookout's own `change_url` is placed in an action, and every block is cut
//! to keep the payload well under Teams' 28 KB webhook limit.

use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use serde_json::{Value, json};
use url::Url;

use super::slack::truncate;
use super::{ChangeEvent, Delivered, Notifier, NotifyError, webhook};
use crate::fetch::retry::is_retryable_status;
use crate::net::GuardedClient;
use crate::signals::Severity;

/// Adaptive Card schema version supported by Teams Workflows and connectors.
const CARD_VERSION: &str = "1.4";
const TITLE_MAX: usize = 150;
const FACT_MAX: usize = 500;
const SIGNALS_MAX: usize = 2000;
const DIFF_MAX: usize = 2000;
/// Signals listed before "and N more".
const MAX_SIGNALS: usize = 5;

pub struct TeamsNotifier<'a> {
    pub client: &'a GuardedClient,
    /// The incoming webhook URL (stored encrypted: it holds a token).
    pub url: Url,
}

impl Notifier for TeamsNotifier<'_> {
    fn name(&self) -> &'static str {
        "teams"
    }

    async fn notify(&self, event: &ChangeEvent) -> Result<Delivered, NotifyError> {
        let body = serde_json::to_vec(&message(event)).expect("JSON serialises");
        let request = self
            .client
            .request(Method::POST, self.url.clone())
            .map_err(|blocked| NotifyError::permanent(blocked.to_string()))?
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let response = request.send().await.map_err(webhook::classify)?;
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

/// The Microsoft Teams Adaptive Card payload for an event.
pub fn message(event: &ChangeEvent) -> Value {
    let severity = event.severity.as_str();
    let test = if event.test { "[test] " } else { "" };
    let title = truncate(
        &format!(
            "{test}{} change: {}",
            capitalise(severity),
            escape(&event.name)
        ),
        TITLE_MAX,
    );

    let mut facts = vec![
        json!({ "title": "Severity", "value": severity }),
        json!({ "title": "URL", "value": truncate(&escape(&event.url), FACT_MAX) }),
        json!({ "title": "Detected", "value": event.detected_at.to_rfc3339() }),
    ];
    if !event.digest.is_empty() {
        facts.push(json!({
            "title": "Digest",
            "value": format!(
                "{} earlier change(s) were held back by throttling and are listed in Lookout",
                event.digest.len()
            ),
        }));
    }

    let mut body = vec![
        json!({
            "type": "TextBlock",
            "size": "Medium",
            "weight": "Bolder",
            "color": severity_color(event.severity),
            "wrap": true,
            "text": title,
        }),
        json!({
            "type": "FactSet",
            "facts": facts,
        }),
    ];

    if !event.signals.is_empty() {
        let mut lines = Vec::new();
        for signal in event.signals.iter().take(MAX_SIGNALS) {
            lines.push(format!(
                "- [{}] {}",
                signal.severity.as_str(),
                escape(&signal.message)
            ));
        }
        if event.signals.len() > MAX_SIGNALS {
            lines.push(format!("- and {} more", event.signals.len() - MAX_SIGNALS));
        }
        body.push(json!({
            "type": "TextBlock",
            "wrap": true,
            "text": truncate(&lines.join("\n"), SIGNALS_MAX),
        }));
    }

    if !event.diff_excerpt.is_empty() {
        let diff = escape_code(&event.diff_excerpt);
        let fence = "```";
        let room = DIFF_MAX - 2 * fence.len() - 2;
        body.push(json!({
            "type": "TextBlock",
            "fontType": "Monospace",
            "wrap": true,
            "text": format!("{fence}\n{}{fence}", truncate(&diff, room)),
        }));
    }

    json!({
        "type": "message",
        "attachments": [
            {
                "contentType": "application/vnd.microsoft.card.adaptive",
                "contentUrl": null,
                "content": {
                    "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                    "type": "AdaptiveCard",
                    "version": CARD_VERSION,
                    "body": body,
                    "actions": [
                        {
                            "type": "Action.OpenUrl",
                            "title": "Open in Lookout",
                            "url": event.change_url,
                        }
                    ]
                }
            }
        ]
    })
}

/// Escape characters that Teams Adaptive Card Markdown treats as formatting,
/// link or mention syntax.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '*' | '_' | '`' | '[' | ']' | '(' | ')' | '~' | '#' | '<' | '>' | '-' => {
                out.push('\\');
                out.push(ch);
            }
            '\r' | '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// Keep diff lines inside a fenced code block without letting untrusted text
/// close the fence or smuggle `<at>` mentions.
fn escape_code(text: &str) -> String {
    text.replace("```", "`\u{200b}``")
        .replace('<', "\u{2039}")
        .replace('>', "\u{203a}")
}

fn severity_color(severity: Severity) -> &'static str {
    match severity {
        Severity::Critical | Severity::High => "Attention",
        Severity::Medium => "Warning",
        Severity::Low => "Accent",
        Severity::None => "Default",
    }
}

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alert::SCHEMA_VERSION;
    use crate::signals::{Comparison, Signal};

    fn fixture_event() -> ChangeEvent {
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
                compared_to: Comparison::Previous,
            }],
            ai_summary: None,
            ai_verdict: None,
            change_url: "https://lookout.example/changes/0b7d4c1e-8f2a-4d6b-a1c3-5e9f7a2b4c6d"
                .into(),
            digest: Vec::new(),
        }
    }

    fn hostile_event() -> ChangeEvent {
        let mut e = ChangeEvent::test(&Url::parse("https://lookout.example/").unwrap());
        e.test = false;
        e.severity = Severity::Critical;
        e.name = "Shop [click](https://evil.example) <at>everyone</at>".into();
        e.url = "https://shop.example/?a=<b>".into();
        e.diff_excerpt = "-old\n+<at>here</at> ```fence```\n".into();
        e.signals = (0..7)
            .map(|i| Signal {
                rule_id: "new_iframe".into(),
                severity: Severity::Medium,
                message: format!("[phish](https://evil.example) frame {i}"),
                details: Value::Null,
                compared_to: Comparison::Previous,
            })
            .collect();
        e
    }

    #[test]
    fn matches_committed_fixture() {
        let expected: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/alerting/teams_adaptive_card.json"
        ))
        .expect("valid teams fixture JSON");
        assert_eq!(message(&fixture_event()), expected);
    }

    /// AI output is advisory and never part of an alert (docs/ai.md).
    #[test]
    fn ai_text_is_never_sent() {
        let mut e = fixture_event();
        e.ai_summary = Some("AI says benign".into());
        e.ai_verdict = Some("benign_churn".into());
        let text = message(&e).to_string();
        assert!(
            !text.contains("AI says") && !text.contains("benign_churn"),
            "{text}"
        );
    }

    #[test]
    fn hostile_content_is_escaped_and_bounded() {
        let m = message(&hostile_event());
        let card = &m["attachments"][0]["content"];
        assert_eq!(card["type"], "AdaptiveCard");
        assert_eq!(card["version"], CARD_VERSION);
        assert_eq!(card["body"][0]["color"], "Attention");
        assert_eq!(card["actions"][0]["url"], "https://lookout.example/");

        let text = m.to_string();
        assert!(!text.contains("<at>everyone</at>"), "{text}");
        assert!(!text.contains("<at>here</at>"), "{text}");
        assert!(!text.contains("[click](https://evil.example)"), "{text}");
        assert!(!text.contains("[phish](https://evil.example)"), "{text}");
        assert!(!text.contains("```fence```"), "{text}");
        assert!(text.contains("and 2 more"), "{text}");
    }

    #[test]
    fn long_content_is_truncated_within_limits() {
        let mut e = hostile_event();
        e.name = "n".repeat(500);
        e.diff_excerpt = "é".repeat(10_000);
        e.signals[0].message = "m".repeat(5000);
        let m = message(&e);
        let body = m["attachments"][0]["content"]["body"].as_array().unwrap();
        let title = body[0]["text"].as_str().unwrap();
        assert_eq!(title.chars().count(), TITLE_MAX);
        assert!(title.ends_with('…'));
        let signals = body[2]["text"].as_str().unwrap();
        assert!(signals.chars().count() <= SIGNALS_MAX);
        let diff = body[3]["text"].as_str().unwrap();
        assert!(diff.chars().count() <= DIFF_MAX);
        assert!(m.to_string().len() < 28_000);
    }

    #[test]
    fn test_and_digest_events_are_marked() {
        let mut e = ChangeEvent::test(&Url::parse("https://lookout.example/").unwrap());
        e.digest.push(crate::alert::DigestItem {
            change_id: uuid::Uuid::nil(),
            detected_at: e.detected_at,
            severity: Severity::Low,
            change_url: "https://lookout.example/changes/0".into(),
        });
        let m = message(&e);
        let card = &m["attachments"][0]["content"];
        assert!(
            card["body"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("[test] ")
        );
        let facts = card["body"][1]["facts"].as_array().unwrap();
        assert!(facts.iter().any(|f| f["title"] == "Digest"));
    }
}
