//! Slack incoming webhooks: a short Block Kit message.
//!
//! Page-derived text (watch name, URL, signal messages, diff) is untrusted:
//! it is escaped for mrkdwn (`&`, `<`, `>`), kept out of links, and every
//! block is cut to Slack's size limits at a character boundary.

use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use serde_json::{Value, json};
use url::Url;

use super::{ChangeEvent, Delivered, Notifier, NotifyError, webhook};
use crate::fetch::retry::is_retryable_status;
use crate::net::GuardedClient;

/// Slack's limits: header text 150 characters, section text 3000.
const HEADER_MAX: usize = 150;
const SECTION_MAX: usize = 3000;
/// Signals listed before "and N more".
const MAX_SIGNALS: usize = 5;

pub struct SlackNotifier<'a> {
    pub client: &'a GuardedClient,
    /// The incoming webhook URL (stored encrypted: it holds a token).
    pub url: Url,
}

impl Notifier for SlackNotifier<'_> {
    fn name(&self) -> &'static str {
        "slack"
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

/// The Slack payload for an event.
pub fn message(event: &ChangeEvent) -> Value {
    let severity = event.severity.as_str();
    let test = if event.test { "[test] " } else { "" };
    let header = truncate(
        &format!("{test}{} change: {}", capitalise(severity), event.name),
        HEADER_MAX,
    );
    let mut summary = format!("*Severity:* {severity}\n*URL:* {}", escape(&event.url));
    if !event.digest.is_empty() {
        summary.push_str(&format!(
            "\n*Also:* {} earlier change(s) were held back by throttling and are listed in Lookout",
            event.digest.len()
        ));
    }
    for signal in event.signals.iter().take(MAX_SIGNALS) {
        summary.push_str(&format!(
            "\n• [{}] {}",
            signal.severity.as_str(),
            escape(&signal.message)
        ));
    }
    if event.signals.len() > MAX_SIGNALS {
        summary.push_str(&format!(
            "\n• and {} more",
            event.signals.len() - MAX_SIGNALS
        ));
    }
    let mut blocks = vec![
        json!({ "type": "header", "text": { "type": "plain_text", "text": header } }),
        json!({ "type": "section", "text": { "type": "mrkdwn", "text": truncate(&summary, SECTION_MAX) } }),
    ];
    if !event.diff_excerpt.is_empty() {
        // Fences inside the diff would end the code block early.
        let diff = escape(&event.diff_excerpt).replace("```", "`\u{200b}``");
        let fence = "```";
        let room = SECTION_MAX - 2 * fence.len() - 2;
        blocks.push(json!({
            "type": "section",
            "text": { "type": "mrkdwn", "text": format!("{fence}\n{}{fence}", truncate(&diff, room)) }
        }));
    }
    // The link is built by Lookout from LOOKOUT_PUBLIC_URL and a UUID.
    blocks.push(json!({
        "type": "context",
        "elements": [{ "type": "mrkdwn", "text": format!("<{}|Open in Lookout>", event.change_url) }]
    }));
    json!({
        "text": truncate(&format!("Lookout: {test}{severity} change on {}", escape(&event.name)), SECTION_MAX),
        "blocks": blocks,
    })
}

/// Escape the three characters Slack's mrkdwn treats as control characters.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// At most `max` characters, ending in `…` when cut.
pub fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max.saturating_sub(1)) {
        Some((end, _)) if text.chars().count() > max => format!("{}…", &text[..end]),
        _ => text.to_owned(),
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
    use crate::signals::{Comparison, Severity, Signal};

    fn event() -> ChangeEvent {
        let mut e = ChangeEvent::test(&Url::parse("https://lookout.example/").unwrap());
        e.test = false;
        e.severity = Severity::High;
        e.name = "Shop <script>alert(1)</script> & co".into();
        e.url = "https://shop.example/?a=<b>".into();
        e.diff_excerpt = "-old\n+<b>hacked</b> ```fence```\n".into();
        e.signals = (0..7)
            .map(|i| Signal {
                rule_id: "new_iframe".into(),
                severity: Severity::Medium,
                message: format!("<!channel> frame {i}"),
                details: Value::Null,
                compared_to: Comparison::Previous,
            })
            .collect();
        e
    }

    /// AI output is advisory and never part of an alert (docs/ai.md).
    #[test]
    fn ai_text_is_never_sent() {
        let mut e = event();
        e.ai_summary = Some("AI says benign".into());
        e.ai_verdict = Some("benign_churn".into());
        let text = message(&e).to_string();
        assert!(
            !text.contains("AI says") && !text.contains("benign_churn"),
            "{text}"
        );
    }

    #[test]
    fn content_is_escaped() {
        let m = message(&event());
        // Header blocks are plain text (never parsed as markup); everything
        // in mrkdwn is escaped.
        assert_eq!(m["blocks"][0]["text"]["type"], "plain_text");
        let mrkdwn = format!("{}{}{}", m["text"], m["blocks"][1], m["blocks"][2]);
        assert!(
            !mrkdwn.contains("<script>") && !mrkdwn.contains("<!channel>"),
            "{mrkdwn}"
        );
        let text = m.to_string();
        assert!(text.contains("&lt;!channel&gt;"));
        assert!(text.contains("&lt;b&gt;hacked"));
        assert!(!text.contains("```fence```"), "fences are broken up");
        assert!(text.contains("and 2 more"));
        assert!(text.contains("<https://lookout.example/|Open in Lookout>"));
    }

    #[test]
    fn long_content_is_cut_to_slack_limits() {
        let mut e = event();
        e.name = "n".repeat(500);
        e.diff_excerpt = "é".repeat(10_000);
        e.signals[0].message = "m".repeat(5000);
        let m = message(&e);
        let blocks = m["blocks"].as_array().unwrap();
        let header = blocks[0]["text"]["text"].as_str().unwrap();
        assert_eq!(header.chars().count(), HEADER_MAX);
        assert!(header.ends_with('…'));
        for b in &blocks[1..3] {
            let t = b["text"]["text"].as_str().unwrap();
            assert!(t.chars().count() <= SECTION_MAX, "{}", t.chars().count());
        }
    }

    #[test]
    fn truncate_edges() {
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("abcd", 3), "ab…");
        assert_eq!(truncate("ééé", 2), "é…");
        assert_eq!(truncate("", 5), "");
    }
}
