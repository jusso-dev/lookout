//! Trigger conditions (#205): which changes raise alerts.
//!
//! A change is always recorded. Its alerts are queued only when the watch's
//! trigger rules pass, evaluated on the normalised text before and after
//! the change, in the same transaction that records it. With no rules every
//! change alerts. With several rules any one passing is enough.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pattern;

pub const MAX_TEXT_LEN: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TriggerRules {
    /// Alert when any of these strings is in the new text but was not in
    /// the old (case-insensitive).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub appears: Vec<String>,
    /// Alert when any of these strings was in the old text but is gone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disappears: Vec<String>,
    /// Alert when any added or removed line matches one of these patterns.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regex: Vec<String>,
    /// Alert when at least this percentage of lines changed (0-100).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_change_percent: Option<f64>,
}

/// What evaluation needs to know about a change.
#[derive(Debug, Clone, Copy)]
pub struct ChangeFacts<'a> {
    pub before: &'a str,
    pub after: &'a str,
    pub added: i32,
    pub removed: i32,
    /// The unified diff, for regex rules on changed lines.
    pub diff: &'a str,
}

impl TriggerRules {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Validate an API value. Every pattern is compiled with the limits in
    /// [`crate::pattern`].
    pub fn validate(value: &Value) -> Result<Self, String> {
        if !value.is_object() {
            return Err("must be an object of trigger rules".into());
        }
        let rules: Self = serde_json::from_value(value.clone())
            .map_err(|e| format!("must be an object of trigger rules: {e}"))?;
        for (name, list) in [
            ("appears", &rules.appears),
            ("disappears", &rules.disappears),
        ] {
            if list.len() > pattern::MAX_PATTERNS {
                return Err(format!(
                    "{name} must have at most {} entries",
                    pattern::MAX_PATTERNS
                ));
            }
            if list
                .iter()
                .any(|s| s.trim().is_empty() || s.chars().count() > MAX_TEXT_LEN)
            {
                return Err(format!(
                    "{name} entries must be 1 to {MAX_TEXT_LEN} characters"
                ));
            }
        }
        if rules.regex.len() > pattern::MAX_PATTERNS {
            return Err(format!(
                "regex must have at most {} entries",
                pattern::MAX_PATTERNS
            ));
        }
        for p in &rules.regex {
            pattern::compile(p).map_err(|e| format!("regex: {e}"))?;
        }
        if let Some(p) = rules.min_change_percent
            && !(0.0..=100.0).contains(&p)
        {
            return Err("min_change_percent must be between 0 and 100".into());
        }
        Ok(rules)
    }

    /// Whether `change` should alert, and why not if it should not.
    pub fn evaluate(&self, change: &ChangeFacts<'_>) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        let (before, after) = (change.before.to_lowercase(), change.after.to_lowercase());
        if let Some(s) = self.appears.iter().find(|s| {
            let s = s.to_lowercase();
            after.contains(&s) && !before.contains(&s)
        }) {
            tracing::debug!(rule = "appears", text_len = s.len(), "trigger matched");
            return Ok(());
        }
        if self.disappears.iter().any(|s| {
            let s = s.to_lowercase();
            before.contains(&s) && !after.contains(&s)
        }) {
            return Ok(());
        }
        if !self.regex.is_empty() {
            // Skip only the two file header lines at the top; a changed
            // line may itself start with `++` or `--`.
            let changed: Vec<&str> = change
                .diff
                .lines()
                .skip_while(|l| l.starts_with("--- ") || l.starts_with("+++ "))
                .filter(|l| l.starts_with('+') || l.starts_with('-'))
                .map(|l| &l[1..])
                .collect();
            for p in &self.regex {
                // Validated on save; a stored pattern that no longer compiles
                // is skipped rather than failing the check.
                if let Ok(re) = pattern::compile(p)
                    && changed.iter().any(|l| re.is_match(l))
                {
                    return Ok(());
                }
            }
        }
        if let Some(min) = self.min_change_percent
            && change_percent(change) >= min
        {
            return Ok(());
        }
        Err("no trigger rule matched".into())
    }
}

/// Changed lines as a percentage of the larger version's line count.
pub fn change_percent(change: &ChangeFacts<'_>) -> f64 {
    let lines = change
        .before
        .lines()
        .count()
        .max(change.after.lines().count())
        .max(1);
    let changed = change.added.max(change.removed).max(0) as f64;
    (changed / lines as f64 * 100.0).min(100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::unified_diff;
    use serde_json::json;

    fn facts<'a>(
        before: &'a str,
        after: &'a str,
        diff: &'a crate::content::Diff,
    ) -> ChangeFacts<'a> {
        ChangeFacts {
            before,
            after,
            added: diff.added,
            removed: diff.removed,
            diff: &diff.unified,
        }
    }

    fn check(rules: serde_json::Value, before: &str, after: &str) -> bool {
        let rules = TriggerRules::validate(&rules).unwrap();
        let diff = unified_diff(before, after, "a", "b");
        rules.evaluate(&facts(before, after, &diff)).is_ok()
    }

    #[test]
    fn empty_rules_always_alert() {
        assert!(check(json!({}), "a\n", "b\n"));
    }

    #[test]
    fn appears_and_disappears() {
        let r = json!({"appears": ["In stock"]});
        assert!(check(r.clone(), "Sold out\n", "IN STOCK now\n"));
        assert!(!check(r.clone(), "in stock\n", "in stock, 3 left\n"));
        assert!(!check(r, "a\n", "b\n"));
        let r = json!({"disappears": ["Maintenance"]});
        assert!(check(r.clone(), "Maintenance window\n", "All good\n"));
        assert!(!check(r, "x\n", "y\n"));
    }

    #[test]
    fn regex_matches_changed_lines_only() {
        let r = json!({"regex": [r"(?i)hacked\s+by"]});
        assert!(check(r.clone(), "Home\nNews\n", "Hacked  by x\nNews\n"));
        // Unchanged context lines do not count.
        assert!(!check(r.clone(), "hacked by\nNews\n", "hacked by\nSport\n"));
        // A changed line that itself starts with `++` still counts.
        assert!(check(r, "safe\n", "++hacked by x\n"));
    }

    #[test]
    fn percent_changed() {
        let before = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let small = before.replace("5\n", "five\n");
        let large = "a\nb\nc\nd\ne\n6\n7\n8\n9\n10\n";
        let r = json!({"min_change_percent": 40});
        assert!(!check(r.clone(), before, &small));
        assert!(check(r, before, large));
    }

    #[test]
    fn any_rule_is_enough() {
        let r = json!({"appears": ["never"], "min_change_percent": 0});
        assert!(check(r, "a\n", "b\n"));
    }

    #[test]
    fn validation() {
        for (bad, msg) in [
            (json!({"regex": ["("]}), "not a valid"),
            (json!({"appears": [""]}), "1 to 500"),
            (json!({"min_change_percent": 101}), "between 0 and 100"),
            (json!({"other": 1}), "unknown field"),
            (json!([]), "must be an object"),
        ] {
            let err = TriggerRules::validate(&bad).unwrap_err();
            assert!(err.contains(msg), "{bad}: {err}");
        }
    }
}
