//! Discord incoming webhooks: an embed payload with mentions disabled.
//!
//! Page-derived text (watch name, URL, signal messages, diff) is untrusted:
//! Discord Markdown and `@` mentions are neutralised, `allowed_mentions` is
//! locked to `{"parse": []}`, only Lookout's own `change_url` is placed in
//! `embed.url`, and every field is cut to Discord's documented limits.

use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use serde_json::{Value, json};
use url::Url;

use super::slack::truncate;
use super::{ChangeEvent, Delivered, Notifier, NotifyError, webhook};
use crate::fetch::retry::is_retryable_status;
use crate::net::GuardedClient;
use crate::signals::Severity;

/// Discord limits: content 2000, embed title 256, description 4096,
/// field value 1024, total embed characters 6000.
const CONTENT_MAX: usize = 2000;
const TITLE_MAX: usize = 256;
const FIELD_MAX: usize = 1024;
const DESCRIPTION_MAX: usize = 3500;
/// Signals listed before "and N more".
const MAX_SIGNALS: usize = 5;

pub struct DiscordNotifier<'a> {
    pub client: &'a GuardedClient,
    /// The incoming webhook URL (stored encrypted: it holds a token).
    pub url: Url,
}

impl Notifier for DiscordNotifier<'_> {
    fn name(&self) -> &'static str {
        "discord"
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

/// The Discord webhook payload for an event.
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

    let mut fields = vec![
        json!({ "name": "Severity", "value": severity, "inline": true }),
        json!({ "name": "URL", "value": truncate(&escape(&event.url), FIELD_MAX), "inline": false }),
    ];
    if !event.digest.is_empty() {
        fields.push(json!({
            "name": "Digest",
            "value": format!(
                "{} earlier change(s) were held back by throttling and are listed in Lookout",
                event.digest.len()
            ),
            "inline": false,
        }));
    }

    let mut description_parts = Vec::new();
    if !event.signals.is_empty() {
        let mut lines = Vec::new();
        for signal in event.signals.iter().take(MAX_SIGNALS) {
            lines.push(format!(
                "• [{}] {}",
                signal.severity.as_str(),
                escape(&signal.message)
            ));
        }
        if event.signals.len() > MAX_SIGNALS {
            lines.push(format!("• and {} more", event.signals.len() - MAX_SIGNALS));
        }
        description_parts.push(truncate(&lines.join("\n"), 1200));
    }

    if !event.diff_excerpt.is_empty() {
        let diff = escape_code(&event.diff_excerpt);
        let fence = "```diff\n";
        let close = "\n```";
        let used = description_parts
            .iter()
            .map(|s| s.chars().count() + 2)
            .sum::<usize>();
        let room = DESCRIPTION_MAX.saturating_sub(used + fence.len() + close.len());
        if room > 16 {
            description_parts.push(format!("{fence}{}{close}", truncate(&diff, room)));
        }
    }

    let mut embed = json!({
        "title": title,
        "url": event.change_url,
        "color": severity_color(event.severity),
        "timestamp": event.detected_at.to_rfc3339(),
        "fields": fields,
        "footer": { "text": "Lookout" },
    });
    if !description_parts.is_empty() {
        embed["description"] = json!(truncate(&description_parts.join("\n\n"), DESCRIPTION_MAX));
    }

    json!({
        "content": truncate(
            &format!("Lookout: {test}{severity} change on {}", escape(&event.name)),
            CONTENT_MAX,
        ),
        "allowed_mentions": { "parse": [] },
        "embeds": [embed],
    })
}

/// Escape Discord Markdown, masked links, `<@id>` mentions and `@everyone`/`@here`.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '*' | '_' | '~' | '`' | '|' | '[' | ']' | '(' | ')' | '<' | '>' | '#' => {
                out.push('\\');
                out.push(ch);
            }
            '@' => {
                out.push('@');
                out.push('\u{200b}');
            }
            '\r' | '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// Keep diff lines inside a fenced code block without letting untrusted text
/// close the fence or smuggle raw `@everyone`/`@here` strings.
fn escape_code(text: &str) -> String {
    text.trim_end_matches('\n')
        .replace("```", "`\u{200b}``")
        .replace('@', "@\u{200b}")
}

fn severity_color(severity: Severity) -> u32 {
    match severity {
        Severity::Critical => 0xB91C1C,
        Severity::High => 0xDC2626,
        Severity::Medium => 0xD97706,
        Severity::Low => 0x2563EB,
        Severity::None => 0x64748B,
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
        e.name = "Shop @everyone [click](https://evil.example)".into();
        e.url = "https://shop.example/?a=<b>".into();
        e.diff_excerpt = "-old\n+@here ```fence```\n".into();
        e.signals = (0..7)
            .map(|i| Signal {
                rule_id: "new_iframe".into(),
                severity: Severity::Medium,
                message: format!("<@&12345> @everyone frame {i}"),
                details: Value::Null,
                compared_to: Comparison::Previous,
            })
            .collect();
        e
    }

    #[test]
    fn matches_committed_fixture() {
        let expected: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/alerting/discord_embed.json"
        ))
        .expect("valid discord fixture JSON");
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
    fn mentions_and_markdown_are_neutralised() {
        let m = message(&hostile_event());
        assert_eq!(m["allowed_mentions"], json!({ "parse": [] }));
        assert_eq!(m["embeds"][0]["color"], 0xB91C1C);
        assert_eq!(m["embeds"][0]["url"], "https://lookout.example/");

        let text = m.to_string();
        assert!(!text.contains("@everyone"), "{text}");
        assert!(!text.contains("@here"), "{text}");
        assert!(!text.contains("<@&12345>"), "{text}");
        assert!(!text.contains("[click](https://evil.example)"), "{text}");
        assert!(!text.contains("```fence```"), "{text}");
        assert!(text.contains("and 2 more"), "{text}");
    }

    #[test]
    fn long_content_is_truncated_within_discord_limits() {
        let mut e = hostile_event();
        e.name = "n".repeat(500);
        e.diff_excerpt = "é".repeat(10_000);
        e.signals[0].message = "m".repeat(5000);
        let m = message(&e);
        assert!(m["content"].as_str().unwrap().chars().count() <= CONTENT_MAX);
        let embed = &m["embeds"][0];
        let title = embed["title"].as_str().unwrap();
        assert_eq!(title.chars().count(), TITLE_MAX);
        assert!(title.ends_with('…'));
        let desc = embed["description"].as_str().unwrap();
        assert!(desc.chars().count() <= DESCRIPTION_MAX);
        for f in embed["fields"].as_array().unwrap() {
            assert!(f["value"].as_str().unwrap().chars().count() <= FIELD_MAX);
        }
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
        assert!(m["content"].as_str().unwrap().contains("[test] "));
        assert!(
            m["embeds"][0]["title"]
                .as_str()
                .unwrap()
                .starts_with("[test] ")
        );
        let fields = m["embeds"][0]["fields"].as_array().unwrap();
        assert!(fields.iter().any(|f| f["name"] == "Digest"));
    }
}
