//! Defacement signals attached to a change.
//!
//! This is the hook the check pipeline calls for every change. Rules (new
//! script sources, title swaps, "hacked by" text and so on) arrive with
//! Epic 4; until then no rule fires and every change has severity `none`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    #[default]
    None,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::None => "none",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "none" => Severity::None,
            "low" => Severity::Low,
            "medium" => Severity::Medium,
            "high" => Severity::High,
            "critical" => Severity::Critical,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default)]
    pub details: serde_json::Value,
}

/// What a rule can look at.
pub struct Input<'a> {
    pub url: &'a str,
    pub previous: &'a str,
    pub current: &'a str,
}

/// Run every rule against a change.
pub fn evaluate(_input: &Input<'_>) -> Vec<Signal> {
    Vec::new()
}

/// A change is as severe as its worst signal.
pub fn overall_severity(signals: &[Signal]) -> Severity {
    signals.iter().map(|s| s.severity).max().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(severity: Severity) -> Signal {
        Signal {
            rule_id: "test".into(),
            severity,
            message: "m".into(),
            details: serde_json::Value::Null,
        }
    }

    #[test]
    fn severity_is_the_worst_signal() {
        assert_eq!(overall_severity(&[]), Severity::None);
        assert_eq!(
            overall_severity(&[
                signal(Severity::Low),
                signal(Severity::High),
                signal(Severity::Medium)
            ]),
            Severity::High
        );
    }

    #[test]
    fn severity_round_trips() {
        for s in [
            Severity::None,
            Severity::Low,
            Severity::Medium,
            Severity::High,
            Severity::Critical,
        ] {
            assert_eq!(Severity::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert_eq!(Severity::parse("urgent"), None);
    }

    #[test]
    fn no_rules_fire_yet() {
        let input = Input {
            url: "https://example.com/",
            previous: "a\n",
            current: "b\n",
        };
        assert!(evaluate(&input).is_empty());
    }
}
