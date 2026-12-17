//! Defacement signals attached to a change.
//!
//! [`evaluate`] runs every [`Rule`] over the previous and new versions of a
//! page and returns typed [`Signal`]s. Rules are pure: no I/O, no network,
//! nothing fetched from the page. Each document is parsed once (with the
//! limits in [`crate::html`]) and the tree is shared by every rule.
//!
//! A change's severity is derived from its signals by [`overall_severity`].
//! Rule defaults, the weights table and per-watch overrides are documented
//! in `docs/signals.md`.

mod rules;

use std::collections::BTreeMap;

use scraper::Html;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::html::{self, HtmlLimits};

pub use rules::RULES;

/// The default defacement phrases. See the comment at the top of the file.
const DEFAULT_PHRASES: &str = include_str!("phrases.txt");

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
    pub const ALL: [Severity; 5] = [
        Severity::None,
        Severity::Low,
        Severity::Medium,
        Severity::High,
        Severity::Critical,
    ];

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
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// Which earlier version a signal compared the new fetch with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Comparison {
    /// The previous successful fetch.
    #[default]
    Previous,
    /// The watch's trusted baseline snapshot.
    Baseline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default)]
    pub details: serde_json::Value,
    /// Signals stored before v0.2 have no label and compared with the
    /// previous fetch.
    #[serde(default)]
    pub compared_to: Comparison,
}

/// What a rule found: a plain message naming the offending value, plus
/// structured details for the UI.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub message: String,
    pub details: serde_json::Value,
}

/// A heuristic. Implementations must be pure functions of their inputs.
pub trait Rule: Sync {
    /// Stable id, stored on changes and used in overrides.
    fn id(&self) -> &'static str;
    /// One line for operators, shown by `GET /api/v1/rules`.
    fn description(&self) -> &'static str;
    /// Severity when no per-watch override applies.
    fn default_severity(&self) -> Severity;
    /// Compare the two versions. Rules fire at most once per change.
    fn check(
        &self,
        before: &Document,
        after: &Document,
        meta: &Meta<'_>,
        config: &Config,
    ) -> Option<Hit>;
}

/// Per-watch severity overrides: rule id to severity. `none` turns a rule
/// off for that watch.
pub type Overrides = BTreeMap<String, Severity>;

/// Response metadata and per-watch settings for one evaluation.
#[derive(Debug, Clone, Copy)]
pub struct Meta<'a> {
    /// Final URL of the new fetch, used to resolve links and decide what is
    /// third-party. `None` treats every absolute link as third-party.
    pub url: Option<&'a Url>,
    pub overrides: &'a Overrides,
    /// Final URL of the version compared against.
    pub before_url: Option<&'a Url>,
    /// The URL the watch is configured with.
    pub watch_url: Option<&'a Url>,
    /// HTTP status of the version compared against and of the new fetch.
    pub before_status: Option<u16>,
    pub status: Option<u16>,
    /// Hosts (and their subdomains) `new_script_src` ignores.
    pub script_allowlist: &'a [String],
    pub compared_to: Comparison,
    /// Visual pixel change percentage (`0.0..=100.0`) from screenshot diffing (#104).
    pub visual_change_pct: Option<f32>,
    /// Per-watch visual change threshold percentage (`0.0..=100.0`).
    pub visual_threshold_pct: f32,
}

static NO_OVERRIDES: Overrides = Overrides::new();

impl Default for Meta<'_> {
    fn default() -> Self {
        Self {
            url: None,
            overrides: &NO_OVERRIDES,
            before_url: None,
            watch_url: None,
            before_status: None,
            status: None,
            script_allowlist: &[],
            compared_to: Comparison::Previous,
            visual_change_pct: None,
            visual_threshold_pct: crate::visual::DEFAULT_VISUAL_THRESHOLD_PCT,
        }
    }
}

/// Rule settings from the environment.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `content_shrank` fires when the new size is below this fraction of
    /// the old one.
    pub shrink_ratio: f64,
    /// Pages smaller than this (bytes of text) never count as shrinking.
    pub min_body_for_shrink: usize,
    /// Folded (see [`fold`]) defacement phrases.
    pub phrases: Vec<String>,
    /// `dom_structure_shift` fires when the tag-sequence distance (0 is
    /// identical, 1 shares nothing) reaches this value.
    pub dom_distance_threshold: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            shrink_ratio: 0.2,
            min_body_for_shrink: 500,
            phrases: parse_phrases(DEFAULT_PHRASES),
            dom_distance_threshold: 0.5,
        }
    }
}

impl Config {
    /// Add phrases from a file in the same format as `phrases.txt`.
    pub fn with_extra_phrases(mut self, text: &str) -> Self {
        for phrase in parse_phrases(text) {
            if !self.phrases.contains(&phrase) {
                self.phrases.push(phrase);
            }
        }
        self
    }
}

/// One line per phrase; blank lines and `#` comments are skipped.
fn parse_phrases(text: &str) -> Vec<String> {
    let mut phrases: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(fold)
        .filter(|p| !p.is_empty())
        .collect();
    phrases.dedup();
    phrases
}

/// Lowercase, drop zero-width and soft-hyphen characters (which hide words
/// from naive matching) and collapse whitespace.
pub fn fold(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
            )
        })
        .flat_map(char::to_lowercase)
        .collect();
    html::collapse_whitespace(&cleaned)
}

/// One version of a page, parsed once and shared by every rule.
pub struct Document {
    /// The parsed tree, if the body is HTML within the parse limits.
    pub html: Option<Html>,
    /// Visible text for HTML, the raw body otherwise.
    pub text: String,
}

impl Document {
    pub fn new(body: &str, content_type: Option<&str>, limits: &HtmlLimits) -> Self {
        if html::is_html(content_type, body) {
            match html::parse(body, limits) {
                Ok(tree) => {
                    let text = html::visible_text(tree.tree.root());
                    return Self {
                        html: Some(tree),
                        text,
                    };
                }
                // HTML rules are skipped; text rules still run on the raw body.
                Err(e) => tracing::debug!(error = %e, "HTML not parsed for signals"),
            }
        }
        Self {
            html: None,
            text: body.to_owned(),
        }
    }

    /// Size used by `content_shrank`: bytes of visible text for HTML, bytes
    /// of body otherwise.
    pub fn size(&self) -> usize {
        self.text.len()
    }

    /// No content: for checks that only compare response metadata (a failed
    /// fetch), so every content rule stays quiet.
    pub fn empty() -> Self {
        Self {
            html: None,
            text: String::new(),
        }
    }
}

/// Run every rule, apply per-watch overrides and return the signals in rule
/// order.
pub fn evaluate(
    before: &Document,
    after: &Document,
    meta: &Meta<'_>,
    config: &Config,
) -> Vec<Signal> {
    RULES
        .iter()
        .filter_map(|rule| {
            let severity = meta
                .overrides
                .get(rule.id())
                .copied()
                .unwrap_or_else(|| rule.default_severity());
            if severity == Severity::None {
                return None;
            }
            let hit = rule.check(before, after, meta, config)?;
            Some(Signal {
                rule_id: rule.id().to_owned(),
                severity,
                message: hit.message,
                details: hit.details,
                compared_to: meta.compared_to,
            })
        })
        .collect()
}

/// Add signals from a comparison with the trusted baseline, skipping rules
/// that already fired against the previous fetch so one finding is not
/// counted twice.
pub fn merge_baseline(mut signals: Vec<Signal>, baseline: Vec<Signal>) -> Vec<Signal> {
    for signal in baseline {
        if !signals.iter().any(|s| s.rule_id == signal.rule_id) {
            signals.push(signal);
        }
    }
    signals
}

/// Score a change: each signal adds the weight of its severity and the
/// total maps back to a severity, so several medium signals together read as
/// high. A change is never less severe than its worst signal. The table is
/// in `docs/signals.md`; keep the two in step.
pub fn overall_severity(signals: &[Signal]) -> Severity {
    let worst = signals.iter().map(|s| s.severity).max().unwrap_or_default();
    let score: u32 = signals.iter().map(|s| weight(s.severity)).sum();
    let scored = match score {
        0 => Severity::None,
        1..3 => Severity::Low,
        3..6 => Severity::Medium,
        6..10 => Severity::High,
        _ => Severity::Critical,
    };
    worst.max(scored)
}

/// Points a signal of this severity adds to a change's score.
pub fn weight(severity: Severity) -> u32 {
    match severity {
        Severity::None => 0,
        Severity::Low => 1,
        Severity::Medium => 3,
        Severity::High => 6,
        Severity::Critical => 10,
    }
}

pub fn rule(id: &str) -> Option<&'static dyn Rule> {
    RULES.iter().copied().find(|r| r.id() == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(rule_id: &str, severity: Severity) -> Signal {
        Signal {
            rule_id: rule_id.into(),
            severity,
            message: "m".into(),
            details: serde_json::Value::Null,
            compared_to: Comparison::Previous,
        }
    }

    #[test]
    fn severity_is_the_worst_signal() {
        assert_eq!(overall_severity(&[]), Severity::None);
        assert_eq!(
            overall_severity(&[signal("a", Severity::Low), signal("b", Severity::High)]),
            Severity::High
        );
    }

    #[test]
    fn weights_add_up() {
        use Severity::*;
        let score = |sev: &[Severity]| {
            let signals: Vec<_> = sev.iter().map(|s| signal("r", *s)).collect();
            overall_severity(&signals)
        };
        assert_eq!(score(&[Low]), Low);
        assert_eq!(score(&[Low, Low, Low]), Medium);
        assert_eq!(score(&[Medium]), Medium);
        assert_eq!(score(&[Medium, Medium]), High);
        assert_eq!(score(&[High]), High);
        assert_eq!(score(&[High, Medium]), High);
        assert_eq!(score(&[High, Medium, Low]), Critical);
        assert_eq!(score(&[High, High]), Critical);
        assert_eq!(score(&[Critical]), Critical);
        // Never below the worst signal.
        assert_eq!(score(&[Critical, Low]), Critical);
    }

    #[test]
    fn severity_round_trips() {
        for s in Severity::ALL {
            assert_eq!(Severity::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert_eq!(Severity::parse("urgent"), None);
    }

    #[test]
    fn rule_ids_are_unique_and_described() {
        let mut ids: Vec<_> = RULES.iter().map(|r| r.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), RULES.len());
        for r in RULES {
            assert!(!r.description().is_empty());
            assert_ne!(r.default_severity(), Severity::None);
            assert!(rule(r.id()).is_some());
        }
        assert!(rule("nope").is_none());
    }

    fn doc(body: &str) -> Document {
        Document::new(body, Some("text/html"), &HtmlLimits::default())
    }

    #[test]
    fn evaluate_is_pure_and_applies_overrides() {
        let before = doc("<title>Home</title><p>Welcome</p>");
        let after = doc("<title>Hacked</title><p>Welcome</p>");
        let url = Url::parse("https://example.com/").unwrap();
        let none = Overrides::new();
        let meta = Meta {
            url: Some(&url),
            overrides: &none,
            ..Meta::default()
        };
        let config = Config::default();
        let first = evaluate(&before, &after, &meta, &config);
        assert_eq!(first, evaluate(&before, &after, &meta, &config));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].rule_id, "title_changed");
        assert_eq!(first[0].severity, Severity::Low);

        let raised = Overrides::from([("title_changed".to_owned(), Severity::Critical)]);
        let found = evaluate(
            &before,
            &after,
            &Meta {
                overrides: &raised,
                ..meta
            },
            &config,
        );
        assert_eq!(found[0].severity, Severity::Critical);

        let off = Overrides::from([("title_changed".to_owned(), Severity::None)]);
        let found = evaluate(
            &before,
            &after,
            &Meta {
                overrides: &off,
                ..meta
            },
            &config,
        );
        assert!(found.is_empty());
    }

    #[test]
    fn identical_documents_produce_no_signals() {
        let page = "<title>T</title><script src='https://cdn.example/a.js'></script>\
                    <iframe src='https://video.example/e'></iframe><p>hacked by nobody</p>";
        let url = Url::parse("https://example.com/").unwrap();
        let found = evaluate(
            &doc(page),
            &doc(page),
            &Meta {
                url: Some(&url),
                ..Meta::default()
            },
            &Config::default(),
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn signals_serialise_with_contract_fields() {
        let json = serde_json::to_value(signal("title_changed", Severity::Medium)).unwrap();
        assert_eq!(json["rule_id"], "title_changed");
        assert_eq!(json["severity"], "medium");
        assert_eq!(json["message"], "m");
        assert!(json.get("details").is_some());
        assert_eq!(json["compared_to"], "previous");
        // Signals stored before the label existed still load.
        let old: Signal = serde_json::from_value(serde_json::json!({
            "rule_id": "new_iframe", "severity": "low", "message": "m"
        }))
        .unwrap();
        assert_eq!(old.compared_to, Comparison::Previous);
    }

    #[test]
    fn baseline_signals_are_labelled_and_not_doubled() {
        let mut from_baseline = signal("title_changed", Severity::Low);
        from_baseline.compared_to = Comparison::Baseline;
        let mut extra = signal("new_iframe", Severity::Medium);
        extra.compared_to = Comparison::Baseline;
        let merged = merge_baseline(
            vec![signal("title_changed", Severity::Low)],
            vec![from_baseline, extra],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].compared_to, Comparison::Previous);
        assert_eq!(merged[1].rule_id, "new_iframe");
        assert_eq!(merged[1].compared_to, Comparison::Baseline);
    }

    #[test]
    fn phrases_parse_and_fold() {
        let config = Config::default();
        assert!(config.phrases.iter().any(|p| p == "hacked by"));
        assert!(config.phrases.iter().all(|p| !p.starts_with('#')));
        let extended = config
            .clone()
            .with_extra_phrases("# comment\n\n  Nous Avons   PIRATÉ \nhacked by\n");
        assert_eq!(extended.phrases.len(), config.phrases.len() + 1);
        assert_eq!(extended.phrases.last().unwrap(), "nous avons piraté");
        assert_eq!(fold("Ha\u{200b}CKED\u{ad}\n\t by"), "hacked by");
    }

    #[test]
    fn non_html_documents_keep_raw_text() {
        let d = Document::new(
            "{\"a\": 1}",
            Some("application/json"),
            &HtmlLimits::default(),
        );
        assert!(d.html.is_none());
        assert_eq!(d.text, "{\"a\": 1}");
        let too_deep = Document::new(
            &"<div>".repeat(600),
            Some("text/html"),
            &HtmlLimits::default(),
        );
        assert!(too_deep.html.is_none());
    }
}
