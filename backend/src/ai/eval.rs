//! Prompt regression evaluation runner (Issue #73).
//!
//! Runs a labelled corpus of synthetic change fixtures through any
//! [`ChangeAnalyser`] for one or more registered prompt versions
//! (`PROMPT_SETS`), reporting accuracy, per-verdict recall, confusion counts,
//! bad-output rate, latency and token usage per prompt version.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::output::{BAD_OUTPUT, Verdict};
use super::redact::Redacted;
use super::{ChangeAnalyser, DiffInput, PROMPT_SETS, prompt_set};
use crate::signals::{Severity, Signal};

/// One labelled fixture change in the eval corpus.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EvalCase {
    pub id: String,
    pub category: String,
    pub description: String,
    pub url: String,
    pub severity: Severity,
    #[serde(default)]
    pub signals: Vec<Signal>,
    pub diff: String,
    pub expected_verdict: Verdict,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Outcome of running one eval case.
#[derive(Debug, Clone, Serialize)]
pub struct EvalCaseResult {
    pub id: String,
    pub expected: Verdict,
    pub predicted: Option<Verdict>,
    pub confidence: Option<f32>,
    pub correct: bool,
    pub bad_output: bool,
    pub error: Option<String>,
    pub latency_ms: u64,
    pub tokens_in: Option<u32>,
    pub tokens_out: Option<u32>,
}

/// Recall breakdown for one expected verdict.
#[derive(Debug, Clone, Default, Serialize)]
pub struct VerdictStats {
    pub total: usize,
    pub correct: usize,
    pub recall: f64,
}

/// Accuracy report for a single prompt version across the eval corpus.
#[derive(Debug, Clone, Serialize)]
pub struct EvalReport {
    pub prompt_version: String,
    pub provider: String,
    pub model: String,
    pub total: usize,
    pub correct: usize,
    pub accuracy: f64,
    pub bad_outputs: usize,
    pub errors: usize,
    pub total_tokens_in: u64,
    pub total_tokens_out: u64,
    pub total_latency_ms: u64,
    /// Per expected verdict stats keyed by verdict name.
    pub by_expected: BTreeMap<String, VerdictStats>,
    /// Confusion counts keyed by `"<expected> -> <predicted>"`.
    pub confusion: BTreeMap<String, usize>,
    pub results: Vec<EvalCaseResult>,
}

/// Load and validate a JSON eval corpus file.
pub fn load_corpus(path: &Path) -> Result<Vec<EvalCase>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("could not read eval corpus {}: {e}", path.display()))?;
    let cases: Vec<EvalCase> = serde_json::from_str(&raw)
        .map_err(|e| format!("invalid eval corpus JSON {}: {e}", path.display()))?;
    if cases.is_empty() {
        return Err("eval corpus is empty".into());
    }
    let mut ids = std::collections::HashSet::new();
    for case in &cases {
        if case.id.trim().is_empty() {
            return Err("eval case has an empty id".into());
        }
        if !ids.insert(case.id.as_str()) {
            return Err(format!("duplicate eval case id: {}", case.id));
        }
    }
    Ok(cases)
}

/// Run `cases` against `analyser` using the registered prompt `prompt_version`.
pub async fn run_eval(
    analyser: &dyn ChangeAnalyser,
    cases: &[EvalCase],
    prompt_version: &str,
    max_input_chars: usize,
) -> Result<EvalReport, String> {
    let set = prompt_set(prompt_version).ok_or_else(|| {
        let known: Vec<&str> = PROMPT_SETS.iter().map(|p| p.version).collect();
        format!(
            "unknown prompt version \"{prompt_version}\" (available: {})",
            known.join(", ")
        )
    })?;

    let mut results = Vec::with_capacity(cases.len());
    let mut correct = 0usize;
    let mut bad_outputs = 0usize;
    let mut errors = 0usize;
    let mut total_tokens_in = 0u64;
    let mut total_tokens_out = 0u64;
    let mut total_latency_ms = 0u64;
    let mut by_expected: BTreeMap<String, VerdictStats> = Verdict::ALL
        .into_iter()
        .map(|v| (v.as_str().to_owned(), VerdictStats::default()))
        .collect();
    let mut confusion: BTreeMap<String, usize> = BTreeMap::new();

    for case in cases {
        let input = Redacted::new(
            &DiffInput {
                url: &case.url,
                diff: &case.diff,
                signals: &case.signals,
                severity: case.severity,
            },
            max_input_chars,
        );
        let stats = by_expected
            .entry(case.expected_verdict.as_str().to_owned())
            .or_default();
        stats.total += 1;

        match analyser.classify_with_prompt(&input, set.classify).await {
            Ok(analysed) => {
                let is_bad = analysed.value.verdict == Verdict::Uncertain
                    && analysed.value.reasons.iter().any(|r| r == BAD_OUTPUT);
                if is_bad {
                    bad_outputs += 1;
                }
                let is_correct = !is_bad && analysed.value.verdict == case.expected_verdict;
                if is_correct {
                    correct += 1;
                    stats.correct += 1;
                }
                let latency_ms = analysed.latency.as_millis() as u64;
                total_latency_ms += latency_ms;
                total_tokens_in += u64::from(analysed.tokens_in.unwrap_or(0));
                total_tokens_out += u64::from(analysed.tokens_out.unwrap_or(0));
                let predicted_label = if is_bad {
                    "bad_output"
                } else {
                    analysed.value.verdict.as_str()
                };
                *confusion
                    .entry(format!(
                        "{} -> {predicted_label}",
                        case.expected_verdict.as_str()
                    ))
                    .or_insert(0) += 1;
                results.push(EvalCaseResult {
                    id: case.id.clone(),
                    expected: case.expected_verdict,
                    predicted: Some(analysed.value.verdict),
                    confidence: Some(analysed.value.confidence),
                    correct: is_correct,
                    bad_output: is_bad,
                    error: None,
                    latency_ms,
                    tokens_in: analysed.tokens_in,
                    tokens_out: analysed.tokens_out,
                });
            }
            Err(err) => {
                errors += 1;
                *confusion
                    .entry(format!("{} -> error", case.expected_verdict.as_str()))
                    .or_insert(0) += 1;
                results.push(EvalCaseResult {
                    id: case.id.clone(),
                    expected: case.expected_verdict,
                    predicted: None,
                    confidence: None,
                    correct: false,
                    bad_output: false,
                    error: Some(err.to_string()),
                    latency_ms: 0,
                    tokens_in: None,
                    tokens_out: None,
                });
            }
        }
    }

    for stats in by_expected.values_mut() {
        stats.recall = if stats.total == 0 {
            0.0
        } else {
            stats.correct as f64 / stats.total as f64
        };
    }

    let total = cases.len();
    let accuracy = if total == 0 {
        0.0
    } else {
        correct as f64 / total as f64
    };

    Ok(EvalReport {
        prompt_version: set.version.to_owned(),
        provider: analyser.name().to_owned(),
        model: analyser.model().to_owned(),
        total,
        correct,
        accuracy,
        bad_outputs,
        errors,
        total_tokens_in,
        total_tokens_out,
        total_latency_ms,
        by_expected,
        confusion,
        results,
    })
}

/// Run `cases` across every registered prompt version in `PROMPT_SETS`.
pub async fn run_all_prompt_versions(
    analyser: &dyn ChangeAnalyser,
    cases: &[EvalCase],
    max_input_chars: usize,
) -> Result<Vec<EvalReport>, String> {
    let mut reports = Vec::with_capacity(PROMPT_SETS.len());
    for set in PROMPT_SETS {
        reports.push(run_eval(analyser, cases, set.version, max_input_chars).await?);
    }
    Ok(reports)
}

/// Format one or more prompt-version eval reports as Markdown.
pub fn format_markdown(reports: &[EvalReport]) -> String {
    let mut out = String::new();
    writeln!(out, "# AI prompt regression report").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Prompt | Provider | Model | Accuracy | Correct | Bad output | Errors | Tokens (in/out) | Latency |"
    )
    .unwrap();
    writeln!(
        out,
        "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |"
    )
    .unwrap();
    for r in reports {
        writeln!(
            out,
            "| `{}` | `{}` | `{}` | {:.1}% | {}/{} | {} | {} | {}/{} | {} ms |",
            r.prompt_version,
            r.provider,
            r.model,
            r.accuracy * 100.0,
            r.correct,
            r.total,
            r.bad_outputs,
            r.errors,
            r.total_tokens_in,
            r.total_tokens_out,
            r.total_latency_ms,
        )
        .unwrap();
    }

    for r in reports {
        writeln!(out).unwrap();
        writeln!(out, "## Prompt `{}` breakdown", r.prompt_version).unwrap();
        writeln!(out).unwrap();
        writeln!(out, "| Expected verdict | Correct | Total | Recall |").unwrap();
        writeln!(out, "| --- | ---: | ---: | ---: |").unwrap();
        for (verdict, stats) in &r.by_expected {
            writeln!(
                out,
                "| `{verdict}` | {} | {} | {:.1}% |",
                stats.correct,
                stats.total,
                stats.recall * 100.0
            )
            .unwrap();
        }

        let misses: Vec<_> = r.results.iter().filter(|c| !c.correct).collect();
        if !misses.is_empty() {
            writeln!(out).unwrap();
            writeln!(out, "### Mismatches ({})", misses.len()).unwrap();
            writeln!(out).unwrap();
            writeln!(out, "| Case | Expected | Got | Details |").unwrap();
            writeln!(out, "| --- | --- | --- | --- |").unwrap();
            for m in misses {
                let got = match (&m.error, m.bad_output, m.predicted) {
                    (Some(_), _, _) => "error",
                    (None, true, _) => "bad_output",
                    (None, false, Some(v)) => v.as_str(),
                    (None, false, None) => "-",
                };
                let details = m
                    .error
                    .clone()
                    .or_else(|| m.confidence.map(|c| format!("confidence {:.2}", c)))
                    .unwrap_or_else(|| "-".into());
                writeln!(
                    out,
                    "| `{}` | `{}` | `{got}` | {details} |",
                    m.id,
                    m.expected.as_str()
                )
                .unwrap();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::mock::{MockAnalyser, Reply};

    fn sample_cases() -> Vec<EvalCase> {
        vec![
            EvalCase {
                id: "defaced_1".into(),
                category: "defacement".into(),
                description: "defaced".into(),
                url: "https://a.example/".into(),
                severity: Severity::Critical,
                signals: Vec::new(),
                diff: "@@ -1 +1 @@\n-Home\n+Hacked by X\n".into(),
                expected_verdict: Verdict::LikelyDefacement,
                tags: vec![],
            },
            EvalCase {
                id: "benign_1".into(),
                category: "benign".into(),
                description: "timestamp".into(),
                url: "https://b.example/".into(),
                severity: Severity::None,
                signals: Vec::new(),
                diff: "@@ -1 +1 @@\n-2025\n+2026\n".into(),
                expected_verdict: Verdict::BenignChurn,
                tags: vec![],
            },
            EvalCase {
                id: "uncertain_1".into(),
                category: "uncertain".into(),
                description: "ambiguous".into(),
                url: "https://c.example/".into(),
                severity: Severity::Medium,
                signals: Vec::new(),
                diff: "@@ -1 +1 @@\n-Full site\n+Under construction\n".into(),
                expected_verdict: Verdict::Uncertain,
                tags: vec![],
            },
        ]
    }

    #[tokio::test]
    async fn computes_accuracy_confusion_and_bad_outputs() {
        let mock = MockAnalyser::scripted([
            Reply::text(
                r#"{"verdict":"likely_defacement","confidence":0.95,"reasons":["defacement banner"]}"#,
            ),
            Reply::text(r#"{"verdict":"benign_churn","confidence":0.9,"reasons":["year bump"]}"#),
            Reply::text("not valid json"),
        ]);
        let report = run_eval(&mock, &sample_cases(), "v1", 12_000)
            .await
            .unwrap();
        assert_eq!(report.prompt_version, "v1");
        assert_eq!(report.total, 3);
        assert_eq!(report.correct, 2);
        assert_eq!(report.bad_outputs, 1);
        assert_eq!(report.errors, 0);
        assert!((report.accuracy - (2.0 / 3.0)).abs() < 1e-6);
        assert_eq!(report.confusion["uncertain -> bad_output"], 1);
        let md = format_markdown(&[report]);
        assert!(md.contains("| `v1` | `mock` | `mock` | 66.7% | 2/3 | 1 | 0 |"));
        assert!(md.contains("`uncertain_1`"));
    }

    #[tokio::test]
    async fn rejects_unknown_prompt_version() {
        let mock = MockAnalyser::default();
        let err = run_eval(&mock, &sample_cases(), "v999", 12_000)
            .await
            .unwrap_err();
        assert!(err.contains("unknown prompt version"));
    }
}
