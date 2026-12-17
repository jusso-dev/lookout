//! A scripted provider for tests and demos (`LOOKOUT_AI_PROVIDER=mock`).
//! Never makes a network call.
//!
//! Scripted replies are served in order; once they run out, a canned answer
//! is derived from the input: a summary sentence, and a verdict that follows
//! the heuristic severity in the data block.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;

use super::{AiError, ChangeAnalyser, ChatRequest, Completion};

/// One scripted reply.
#[derive(Debug, Clone)]
pub enum Reply {
    /// Raw model text, returned as is (valid, malformed, hostile...).
    Text(String),
    Error(AiError),
    /// Wait this long, then fail with [`AiError::Timeout`].
    Hang(Duration),
}

impl Reply {
    pub fn text(s: impl Into<String>) -> Self {
        Self::Text(s.into())
    }
}

#[derive(Debug, Clone, Default)]
pub struct MockAnalyser {
    script: Arc<Mutex<VecDeque<Reply>>>,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
}

impl MockAnalyser {
    pub fn scripted(replies: impl IntoIterator<Item = Reply>) -> Self {
        let mock = Self::default();
        mock.push(replies);
        mock
    }

    pub fn push(&self, replies: impl IntoIterator<Item = Reply>) {
        self.script.lock().expect("script").extend(replies);
    }

    /// Every request received so far, oldest first.
    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().expect("requests").clone()
    }
}

/// The default reply when nothing is scripted.
fn canned(request: &ChatRequest) -> String {
    if request.schema_name() == Some("selector_suggestions") {
        let mut suggestions = Vec::new();
        for line in request.user().lines() {
            if !line.contains("[changed]") {
                continue;
            }
            if let Some(id) = extract_attr(line, "id") {
                suggestions.push(serde_json::json!({
                    "selector": format!("#{id}"),
                    "reason": "Region changed in the latest snapshot (canned mock suggestion)",
                }));
            } else if let Some(cls) = extract_attr(line, "class")
                .and_then(|c| c.split_whitespace().next().map(str::to_owned))
            {
                suggestions.push(serde_json::json!({
                    "selector": format!(".{cls}"),
                    "reason": "Region changed in the latest snapshot (canned mock suggestion)",
                }));
            }
            if suggestions.len() >= 3 {
                break;
            }
        }
        return serde_json::json!({ "suggestions": suggestions }).to_string();
    }
    if request.schema().is_none() {
        return "The page content changed. This is a canned summary from the mock AI provider."
            .into();
    }
    let severe = ["Heuristic severity: high", "Heuristic severity: critical"]
        .iter()
        .any(|s| request.user().contains(s));
    let (verdict, confidence) = if severe {
        ("likely_defacement", 0.8)
    } else {
        ("benign_churn", 0.6)
    };
    serde_json::json!({
        "verdict": verdict,
        "confidence": confidence,
        "reasons": ["canned answer from the mock AI provider"],
    })
    .to_string()
}

fn extract_attr(line: &str, name: &str) -> Option<String> {
    let needle = format!(" {name}=\"");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_owned())
}

impl ChangeAnalyser for MockAnalyser {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock"
    }

    fn complete<'a>(
        &'a self,
        request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<Completion, AiError>> {
        self.requests
            .lock()
            .expect("requests")
            .push(request.clone());
        let next = self.script.lock().expect("script").pop_front();
        Box::pin(async move {
            let text = match next {
                None => canned(request),
                Some(Reply::Text(text)) => text,
                Some(Reply::Error(e)) => return Err(e),
                Some(Reply::Hang(d)) => {
                    tokio::time::sleep(d).await;
                    return Err(AiError::Timeout);
                }
            };
            Ok(Completion {
                tokens_in: Some((request.system().len() + request.user().len()) as u32 / 4),
                tokens_out: Some(text.len() as u32 / 4),
                text,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::redact::Redacted;
    use crate::ai::{DiffInput, Verdict};
    use crate::signals::Severity;

    fn input(severity: Severity) -> Redacted {
        Redacted::new(
            &DiffInput {
                url: "https://example.com/",
                diff: "@@ -1 +1 @@\n-a\n+b\n",
                signals: &[],
                severity,
            },
            12_000,
        )
    }

    #[tokio::test]
    async fn scripted_then_canned() {
        let mock = MockAnalyser::scripted([
            Reply::text("not json"),
            Reply::Error(AiError::RateLimited),
            Reply::Hang(Duration::from_millis(1)),
        ]);
        let high = input(Severity::High);
        let c = mock.classify(&high).await.unwrap();
        assert_eq!(c.value.reasons, vec!["bad output"]);
        assert_eq!(mock.classify(&high).await, Err(AiError::RateLimited));
        assert_eq!(mock.summarise(&high).await, Err(AiError::Timeout));

        let c = mock.classify(&high).await.unwrap().value;
        assert_eq!(c.verdict, Verdict::LikelyDefacement);
        let c = mock.classify(&input(Severity::Low)).await.unwrap().value;
        assert_eq!(c.verdict, Verdict::BenignChurn);
        let s = mock.summarise(&high).await.unwrap();
        assert!(s.value.unwrap().starts_with("The page content changed."));
        assert!(s.tokens_in.unwrap() > 0);
        assert_eq!(mock.requests().len(), 6);
    }
}
