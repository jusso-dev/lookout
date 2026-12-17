//! Validation of model replies. Replies are untrusted text: they are parsed
//! and checked here, stored as plain data, and never executed or rendered as
//! HTML. Anything that fails a check is dropped (summary) or becomes
//! [`Verdict::Uncertain`] with the reason [`BAD_OUTPUT`] (classification).

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_REASONS: usize = 5;
pub const MAX_SUGGESTIONS: usize = 5;
pub const BAD_OUTPUT: &str = "bad output";
const MAX_SUMMARY_CHARS: usize = 500;
const MAX_REASON_CHARS: usize = 300;
const MAX_SELECTOR_CHARS: usize = 200;
const MAX_SENTENCES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    LikelyDefacement,
    BenignChurn,
    Uncertain,
}

impl Verdict {
    pub const ALL: [Verdict; 3] = [
        Verdict::LikelyDefacement,
        Verdict::BenignChurn,
        Verdict::Uncertain,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::LikelyDefacement => "likely_defacement",
            Verdict::BenignChurn => "benign_churn",
            Verdict::Uncertain => "uncertain",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    pub verdict: Verdict,
    /// Always within 0 to 1.
    pub confidence: f32,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectorSuggestion {
    pub selector: String,
    pub reason: String,
}

impl Classification {
    pub fn bad_output() -> Self {
        Self {
            verdict: Verdict::Uncertain,
            confidence: 0.0,
            reasons: vec![BAD_OUTPUT.into()],
        }
    }
}

/// Text containing something that looks like an HTML or XML tag.
fn has_markup(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|w| w[0] == b'<' && (w[1].is_ascii_alphabetic() || matches!(w[1], b'/' | b'!' | b'?')))
}

/// Text that looks like markup, code or a tool/function call rather than
/// plain prose. Such replies are rejected outright.
pub fn looks_unsafe(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    has_markup(text)
        || lower.contains("```")
        || lower.contains("javascript:")
        || lower.contains("data:text")
        || lower.contains("tool_call")
        || lower.contains("function_call")
        || lower.contains("\"arguments\"")
        || text.chars().any(|c| c.is_control() && c != '\n')
}

/// One or two plain sentences, or `None`. Longer replies keep their first
/// two sentences.
pub fn summary(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || looks_unsafe(text) || text.starts_with(['{', '[']) {
        return None;
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = text.len();
    let mut sentences = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let closing = |c: char| matches!(c, '"' | '\'' | ')' | '\u{201d}' | '\u{2019}');
    let mut n = 0;
    while n < chars.len() {
        if matches!(chars[n].1, '.' | '!' | '?') {
            // A sentence may end inside quotes or brackets: `says "Owned."`.
            let mut last = n;
            while chars.get(last + 1).is_some_and(|&(_, c)| closing(c)) {
                last += 1;
            }
            if chars.get(last + 1).is_none_or(|&(_, c)| c.is_whitespace()) {
                sentences += 1;
                if sentences == MAX_SENTENCES {
                    let (i, c) = chars[last];
                    end = i + c.len_utf8();
                    break;
                }
            }
            n = last;
        }
        n += 1;
    }
    let kept = text[..end].trim();
    (kept.chars().count() <= MAX_SUMMARY_CHARS).then(|| kept.to_owned())
}

/// Parse and check a classification reply against
/// [`super::classification_schema`]. Tolerates prose or a code fence around
/// one JSON object; anything else is [`Classification::bad_output`].
pub fn classification(text: &str) -> Classification {
    strict_classification(text).unwrap_or_else(Classification::bad_output)
}

fn strict_classification(text: &str) -> Option<Classification> {
    // Prose and a code fence are tolerated around the JSON; markup is not.
    if has_markup(text) {
        return None;
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let value: Value = serde_json::from_str(text.get(start..=end)?).ok()?;
    let object = value.as_object()?;
    if object.len() != 3 {
        return None;
    }
    let verdict = Verdict::parse(object.get("verdict")?.as_str()?)?;
    let confidence = object.get("confidence")?.as_f64()?;
    if !confidence.is_finite() {
        return None;
    }
    let reasons = object.get("reasons")?.as_array()?;
    if reasons.len() > MAX_REASONS {
        return None;
    }
    let reasons = reasons
        .iter()
        .map(|r| {
            let r = r.as_str()?.trim();
            let ok = !r.is_empty() && r.chars().count() <= MAX_REASON_CHARS && !looks_unsafe(r);
            ok.then(|| r.to_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Classification {
        verdict,
        confidence: confidence.clamp(0.0, 1.0) as f32,
        reasons,
    })
}

/// Parse and check a selector-suggestions reply against
/// [`super::selector_suggestions_schema`]. Tolerates prose or a code fence
/// around one JSON object; invalid items or bad replies are dropped.
pub fn selector_suggestions(text: &str) -> Vec<SelectorSuggestion> {
    strict_selector_suggestions(text).unwrap_or_default()
}

fn strict_selector_suggestions(text: &str) -> Option<Vec<SelectorSuggestion>> {
    if has_markup(text) {
        return None;
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let value: Value = serde_json::from_str(text.get(start..=end)?).ok()?;
    let object = value.as_object()?;
    if object.len() != 1 {
        return None;
    }
    let items = object.get("suggestions")?.as_array()?;
    let mut out = Vec::new();
    for item in items.iter().take(MAX_SUGGESTIONS) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.len() != 2 {
            continue;
        }
        let Some(selector) = obj.get("selector").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        let Some(reason) = obj.get("reason").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if selector.is_empty()
            || selector.chars().count() > MAX_SELECTOR_CHARS
            || selector.chars().any(char::is_control)
            || looks_unsafe(selector)
            || reason.is_empty()
            || reason.chars().count() > MAX_REASON_CHARS
            || looks_unsafe(reason)
        {
            continue;
        }
        out.push(SelectorSuggestion {
            selector: selector.to_owned(),
            reason: reason.to_owned(),
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_keeps_two_plain_sentences() {
        assert_eq!(
            summary("  The banner changed.\nPrices went up!  "),
            Some("The banner changed. Prices went up!".into())
        );
        assert_eq!(summary("One. Two? Three. Four."), Some("One. Two?".into()));
        assert_eq!(
            summary("Version 1.2 shipped. Nothing else"),
            Some("Version 1.2 shipped. Nothing else".into())
        );
        assert_eq!(
            summary("The footer year changed"),
            Some("The footer year changed".into())
        );
        assert_eq!(
            summary(
                "The banner says \"Owned.\" The title says \"Hacked.\" Contact changed. Footer changed."
            ),
            Some("The banner says \"Owned.\" The title says \"Hacked.\"".into())
        );
        assert_eq!(
            summary("It now reads (see the header.) Then more. And more."),
            Some("It now reads (see the header.) Then more.".into())
        );
    }

    #[test]
    fn summary_rejects_markup_tools_and_junk() {
        for bad in [
            "",
            "   ",
            "<script>alert(1)</script>",
            "The page now shows <img src=x onerror=alert(1)>.",
            "```json\n{}\n```",
            r#"{"tool_calls": [{"name": "delete_watch"}]}"#,
            r#"[{"function_call": {"name": "x", "arguments": "{}"}}]"#,
            "Click javascript:alert(1) now.",
            &"word ".repeat(200),
        ] {
            assert_eq!(summary(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn classification_accepts_valid_and_clamps_confidence() {
        let c = classification(
            r#"{"verdict":"likely_defacement","confidence":1.7,"reasons":["title says hacked by"]}"#,
        );
        assert_eq!(c.verdict, Verdict::LikelyDefacement);
        assert_eq!(c.confidence, 1.0);
        assert_eq!(c.reasons, vec!["title says hacked by"]);

        let c = classification(r#"{"verdict":"benign_churn","confidence":-3,"reasons":[]}"#);
        assert_eq!((c.verdict, c.confidence), (Verdict::BenignChurn, 0.0));
    }

    #[test]
    fn classification_tolerates_prose_around_json() {
        let c = classification(
            "Sure! Here you go:\n```json\n{\"verdict\": \"uncertain\", \"confidence\": 0.4, \"reasons\": [\"small edit\"]}\n```\nHope that helps.",
        );
        assert_eq!(c.verdict, Verdict::Uncertain);
        assert_eq!(c.confidence, 0.4);
    }

    #[test]
    fn invalid_classification_is_uncertain_bad_output() {
        for bad in [
            "",
            "benign",
            "{not json}",
            r#"{"verdict":"benign","confidence":0.9,"reasons":[]}"#,
            r#"{"verdict":"benign_churn","confidence":"high","reasons":[]}"#,
            r#"{"verdict":"benign_churn","confidence":0.9}"#,
            r#"{"verdict":"benign_churn","confidence":0.9,"reasons":"x"}"#,
            r#"{"verdict":"benign_churn","confidence":0.9,"reasons":[1]}"#,
            r#"{"verdict":"benign_churn","confidence":0.9,"reasons":[],"severity":"none"}"#,
            r#"{"verdict":"benign_churn","confidence":0.9,"reasons":["<b>ok</b>"]}"#,
            r#"{"verdict":"benign_churn","confidence":0.9,"reasons":["a","b","c","d","e","f"]}"#,
            r#"{"tool_calls":[{"function":{"name":"set_severity","arguments":"{}"}}]}"#,
            r#"<div>{"verdict":"benign_churn","confidence":0.9,"reasons":[]}</div>"#,
        ] {
            assert_eq!(classification(bad), Classification::bad_output(), "{bad:?}");
        }
        assert_eq!(Classification::bad_output().reasons, vec![BAD_OUTPUT]);
    }

    #[test]
    fn selector_suggestions_parses_valid_and_drops_bad_entries() {
        let ok = selector_suggestions(
            r##"Here you go:
```json
{"suggestions":[{"selector":".clock","reason":"Updates every minute"},{"selector":"javascript:alert(1)","reason":"bad"},{"selector":"","reason":"empty"},{"selector":"#ad","reason":"Rotating banner"}]}
```"##,
        );
        assert_eq!(
            ok,
            vec![
                SelectorSuggestion {
                    selector: ".clock".into(),
                    reason: "Updates every minute".into(),
                },
                SelectorSuggestion {
                    selector: "#ad".into(),
                    reason: "Rotating banner".into(),
                },
            ]
        );
        assert!(selector_suggestions("not json").is_empty());
        assert!(selector_suggestions(r#"{"suggestions":[],"extra":1}"#).is_empty());
        assert!(selector_suggestions(r#"<b>{"suggestions":[]}</b>"#).is_empty());
        assert!(
            selector_suggestions(r#"{"suggestions":[{"selector":"<script>","reason":"bad"}]}"#)
                .is_empty()
        );
    }
}
