# Lookout Fuzz Targets

`cargo-fuzz` harnesses for untrusted HTML parsing, CSS/XPath filtering, and defacement signal evaluation (#151).

## Targets

| Target | Exercises |
| --- | --- |
| `html_parse` | `lookout::html::{parse, max_depth, visible_text, is_html, collapse_whitespace, excerpt}` and `lookout::content::normalise` |
| `html_filter` | `lookout::filter::{parse_selector, apply}` (CSS and XPath include/exclude/ignore selectors against arbitrary HTML) |
| `signals_evaluate` | `lookout::signals::{Document::new, evaluate, merge_baseline, overall_severity, fold, Config::with_extra_phrases}` across all built-in rules |

## Running locally

Requires `cargo-fuzz` (`cargo install cargo-fuzz`) and a nightly Rust toolchain (`rustup toolchain install nightly`).

From `backend/`:

```bash
cargo +nightly fuzz run html_parse -- -max_total_time=60
cargo +nightly fuzz run html_filter -- -max_total_time=60
cargo +nightly fuzz run signals_evaluate -- -max_total_time=60
```

## Seed corpus

Committed seed files live in `corpus/<target>/`. All seeds are small, synthetic, non-malicious inputs written specifically for Lookout (no live payloads or personal data).
