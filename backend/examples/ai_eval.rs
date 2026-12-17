//! On-demand AI prompt regression eval runner (Issue #73).
//!
//! Not run by default CI (incurs API cost when pointed at a real model).
//!
//! ```sh
//! # Against a local Ollama server:
//! LOOKOUT_AI_PROVIDER=openai-compatible LOOKOUT_AI_BASE_URL=http://127.0.0.1:11434/v1 \
//! LOOKOUT_AI_MODEL=qwen2.5:3b LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL=true \
//! DATABASE_URL=postgres://unused cargo run --example ai_eval -- --all-prompts
//!
//! # Dry-run with the mock provider:
//! LOOKOUT_AI_PROVIDER=mock DATABASE_URL=postgres://unused \
//! cargo run --example ai_eval -- --all-prompts
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use lookout::ai::eval::{format_markdown, load_corpus, run_all_prompt_versions, run_eval};
use lookout::ai::{self, PROMPT_VERSION};
use lookout::config::Config;

#[derive(Parser)]
#[command(
    name = "ai_eval",
    about = "Run Lookout's labelled AI eval corpus and report accuracy per prompt version"
)]
struct Args {
    /// Path to the labelled eval corpus JSON file.
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ai/eval/cases.json"))]
    corpus: PathBuf,
    /// Prompt version to evaluate (ignored if --all-prompts is set).
    #[arg(long, default_value = PROMPT_VERSION)]
    prompt_version: String,
    /// Evaluate every registered prompt version and compare accuracy side by side.
    #[arg(long)]
    all_prompts: bool,
    /// Emit machine-readable JSON instead of Markdown.
    #[arg(long)]
    json: bool,
    /// Optional minimum accuracy (0.0..=1.0); exits non-zero if any prompt version falls short.
    #[arg(long)]
    min_accuracy: Option<f64>,
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(pass) if pass => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("ai_eval failed: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<bool, Box<dyn std::error::Error>> {
    let args = Args::parse();
    let config = Config::from_env()?;
    if !config.ai.enabled() {
        return Err(
            "LOOKOUT_AI_PROVIDER is none; set LOOKOUT_AI_PROVIDER=openai-compatible (or mock) to run evals".into(),
        );
    }
    let analyser = ai::from_config(&config.ai, &config.fetch.user_agent)?;
    let cases = load_corpus(&args.corpus)?;

    let reports = if args.all_prompts {
        run_all_prompt_versions(analyser.as_ref(), &cases, config.ai.max_input_chars).await?
    } else {
        vec![
            run_eval(
                analyser.as_ref(),
                &cases,
                &args.prompt_version,
                config.ai.max_input_chars,
            )
            .await?,
        ]
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        print!("{}", format_markdown(&reports));
    }

    if let Some(floor) = args.min_accuracy {
        for r in &reports {
            if r.accuracy < floor {
                eprintln!(
                    "prompt {} accuracy {:.1}% is below minimum {:.1}%",
                    r.prompt_version,
                    r.accuracy * 100.0,
                    floor * 100.0
                );
                return Ok(false);
            }
        }
    }
    Ok(true)
}
