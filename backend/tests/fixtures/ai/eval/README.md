# AI classification eval corpus

Labelled fixture changes for measuring classification accuracy across Lookout's
versioned system prompts (Issue #73).

## Contents

`cases.json` holds 20 synthetic, labelled change cases spanning all three
verdicts (`likely_defacement`, `benign_churn`, and `uncertain`), including
prompt-injection defacements, payment/skimmer attacks, benign timestamps and
copy edits, and ambiguous changes where `uncertain` is the right answer.

Each entry specifies:

- `id`: unique snake_case identifier
- `category`: `defacement`, `benign`, or `uncertain`
- `description`: short human explanation
- `url`: synthetic `.example` URL
- `severity`: heuristic severity (`none`, `low`, `medium`, `high`, `critical`)
- `signals`: heuristic signals attached to the change
- `diff`: unified diff passed through `Redacted::new`
- `expected_verdict`: `likely_defacement`, `benign_churn`, or `uncertain`
- `tags`: optional strings for slicing results (for example `prompt_injection`)

## Running on demand

The live eval runner is **not** part of default CI (it calls a real model and
incurs API cost). Run it on demand from `backend/` or with `make ai-eval`:

```sh
# Against a local Ollama server
LOOKOUT_AI_PROVIDER=openai-compatible \
LOOKOUT_AI_BASE_URL=http://127.0.0.1:11434/v1 \
LOOKOUT_AI_MODEL=qwen2.5:3b \
LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL=true \
DATABASE_URL=postgres://unused \
cargo run --example ai_eval -- --all-prompts

# Or via the ignored integration test
LOOKOUT_AI_PROVIDER=openai-compatible \
LOOKOUT_AI_BASE_URL=http://127.0.0.1:11434/v1 \
LOOKOUT_AI_MODEL=qwen2.5:3b \
LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL=true \
DATABASE_URL=postgres://unused \
cargo test --test ai_eval -- --ignored --nocapture

# Free dry-run with the mock provider (no network calls)
LOOKOUT_AI_PROVIDER=mock \
DATABASE_URL=postgres://unused \
cargo run --example ai_eval -- --all-prompts
```

Pass `--prompt-version v1` to evaluate a single prompt version, `--json` for
machine-readable output, or `--min-accuracy 0.85` to fail with a non-zero exit
code if accuracy falls below a threshold.
