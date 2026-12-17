//! Structural verification of the AI eval corpus (runs in default CI with zero
//! API cost) and an `#[ignore]` live regression test for on-demand execution
//! against a configured provider (Issue #73).

use std::path::PathBuf;

use lookout::ai::eval::{format_markdown, load_corpus, run_all_prompt_versions};
use lookout::ai::mock::MockAnalyser;
use lookout::ai::{self, PROMPT_SETS, Verdict};
use lookout::config::Config;

fn corpus_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ai/eval/cases.json")
}

#[tokio::test]
async fn eval_corpus_is_valid_and_runner_reports_per_prompt_version() {
    let cases = load_corpus(&corpus_path()).expect("eval corpus loads");
    assert!(cases.len() >= 15, "expected a substantial eval corpus");

    // Must cover all three verdicts plus at least one prompt injection case.
    for verdict in Verdict::ALL {
        assert!(
            cases.iter().any(|c| c.expected_verdict == verdict),
            "eval corpus missing verdict {}",
            verdict.as_str()
        );
    }
    assert!(
        cases
            .iter()
            .any(|c| c.tags.iter().any(|t| t == "prompt_injection")),
        "eval corpus must include a prompt_injection case"
    );

    // Dry-run against MockAnalyser (no network calls, zero cost).
    let mock = MockAnalyser::default();
    let reports = run_all_prompt_versions(&mock, &cases, 12_000)
        .await
        .expect("eval runs against mock");
    assert_eq!(reports.len(), PROMPT_SETS.len());
    let first = &reports[0];
    assert_eq!(first.total, cases.len());
    assert_eq!(first.errors, 0);
    assert_eq!(first.bad_outputs, 0);
    // Mock maps high/critical -> likely_defacement and low/none -> benign_churn,
    // so it must score well above zero on the labelled corpus.
    assert!(
        first.accuracy >= 0.7,
        "mock accuracy: {:.2}",
        first.accuracy
    );
    let md = format_markdown(&reports);
    assert!(md.contains("# AI prompt regression report"));
    assert!(md.contains(&format!("`{}`", first.prompt_version)));
}

#[tokio::test]
#[ignore = "calls configured AI provider; run on demand with `cargo test --test ai_eval -- --ignored --nocapture`"]
async fn live_eval_against_configured_provider() {
    let config = Config::from_env().expect("load env config");
    assert!(
        config.ai.enabled(),
        "set LOOKOUT_AI_PROVIDER=openai-compatible (plus BASE_URL/MODEL) to run live eval"
    );
    let analyser = ai::from_config(&config.ai, &config.fetch.user_agent).expect("build analyser");
    let cases = load_corpus(&corpus_path()).expect("load corpus");
    let reports = run_all_prompt_versions(analyser.as_ref(), &cases, config.ai.max_input_chars)
        .await
        .expect("run live eval");
    println!("{}", format_markdown(&reports));
    for report in &reports {
        assert_eq!(
            report.errors, 0,
            "provider errors during eval for prompt {}",
            report.prompt_version
        );
    }
}
