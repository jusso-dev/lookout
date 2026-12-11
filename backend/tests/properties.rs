//! Property tests for normalise, hash and diff (#150).
//!
//! Runs a fixed number of cases from a fixed seed so CI is deterministic.
//! Override with `PROPTEST_CASES` and `PROPTEST_RNG_SEED` to explore more.

use lookout::content::{content_hash, normalise, unified_diff};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

fn config() -> Config {
    let seed = std::env::var("PROPTEST_RNG_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x10_0c_00_75);
    Config {
        cases: std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(256),
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Text with the awkward bits: blank lines, CRLF, bare CR, tabs, unicode
/// whitespace and multi-byte characters.
fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            "[a-z<>/ ]{0,12}",
            Just(String::new()),
            Just("\r".to_owned()),
            Just("\t  ".to_owned()),
            Just("\u{a0}é漢\u{2003}".to_owned()),
        ],
        0..24,
    )
    .prop_flat_map(|parts| {
        let n = parts.len();
        (
            Just(parts),
            prop::collection::vec(prop_oneof![Just("\n"), Just("\r\n"), Just("")], n),
        )
    })
    .prop_map(|(parts, breaks)| {
        parts
            .iter()
            .zip(breaks)
            .map(|(p, b)| format!("{p}{b}"))
            .collect()
    })
}

/// Apply a unified diff (as produced by `unified_diff`) to `old`.
fn apply(old: &str, diff: &str) -> String {
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let mut out = String::new();
    let mut at = 0usize;
    for line in diff.split_inclusive('\n') {
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        if let Some(header) = line.strip_prefix("@@ -") {
            // `@@ -start[,len] ...`: with len 0 the hunk inserts after
            // line `start`, otherwise it begins at line `start` (1-based).
            let range = header.split(' ').next().unwrap();
            let (start, len) = match range.split_once(',') {
                Some((s, l)) => (s.parse::<usize>().unwrap(), l.parse::<usize>().unwrap()),
                None => (range.parse().unwrap(), 1),
            };
            let first = if len == 0 { start } else { start - 1 };
            out.extend(old[at..first].iter().copied());
            at = first;
            continue;
        }
        if line.starts_with("\\ No newline") {
            out.pop();
            continue;
        }
        match line.as_bytes().first() {
            Some(b' ') => {
                out.push_str(&line[1..]);
                at += 1;
            }
            Some(b'-') => at += 1,
            Some(b'+') => out.push_str(&line[1..]),
            _ => {}
        }
    }
    out.extend(old[at.min(old.len())..].iter().copied());
    out
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn normalise_is_idempotent(t in text()) {
        let once = normalise(&t);
        prop_assert_eq!(normalise(&once), once);
    }

    #[test]
    fn normalised_text_has_no_blank_or_padded_lines(t in text()) {
        let n = normalise(&t);
        prop_assert!(n.is_empty() || n.ends_with('\n'));
        for line in n.split_terminator('\n') {
            prop_assert!(!line.is_empty());
            prop_assert_eq!(line, line.trim());
        }
    }

    #[test]
    fn whitespace_layout_never_changes_the_hash(t in text()) {
        let reflowed: String = t
            .lines()
            .map(|l| format!("  {l}\t\r\n\r\n"))
            .collect();
        prop_assert_eq!(
            content_hash(&normalise(&t)),
            content_hash(&normalise(&reflowed))
        );
    }

    #[test]
    fn diff_then_apply_gives_the_target(a in text(), b in text()) {
        let (old, new) = (normalise(&a), normalise(&b));
        let diff = unified_diff(&old, &new, "a", "b");
        prop_assert_eq!(apply(&old, &diff.unified), new.clone());
        let count = |s: &str| s.split_inclusive('\n').count() as i32;
        let (old_lines, new_lines) = (count(&old), count(&new));
        prop_assert_eq!(old_lines - diff.removed + diff.added, new_lines);
    }

    #[test]
    fn identical_inputs_have_an_empty_diff(a in text()) {
        let n = normalise(&a);
        let diff = unified_diff(&n, &n, "a", "b");
        prop_assert_eq!((diff.added, diff.removed), (0, 0));
        prop_assert!(!diff.unified.contains("@@"));
    }
}

#[test]
fn apply_handles_the_documented_examples() {
    let d = unified_diff("a\nb\nc\n", "a\nc\nd\n", "x", "y");
    assert_eq!(apply("a\nb\nc\n", &d.unified), "a\nc\nd\n");
    let d = unified_diff("", "new\n", "x", "y");
    assert_eq!(apply("", &d.unified), "new\n");
    let d = unified_diff("gone\n", "", "x", "y");
    assert_eq!(apply("gone\n", &d.unified), "");
}
