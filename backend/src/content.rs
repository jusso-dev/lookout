//! Normalise fetched text, hash it and diff two versions.

use sha2::{Digest, Sha256};
use similar::{ChangeTag, TextDiff};

/// Trim every line, drop blank lines and use `\n` line endings, so
/// whitespace-only edits do not count as changes. `\n`, `\r\n` and a lone
/// `\r` all end a line (the diff treats them the same way).
pub fn normalise(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Lowercase hex SHA-256 of already-normalised text.
pub fn content_hash(normalised: &str) -> String {
    let digest = Sha256::digest(normalised.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub unified: String,
    pub added: i32,
    pub removed: i32,
}

/// Unified diff with 3 lines of context and labelled headers.
pub fn unified_diff(old: &str, new: &str, old_label: &str, new_label: &str) -> Diff {
    let diff = TextDiff::from_lines(old, new);
    let (mut added, mut removed) = (0, 0);
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header(old_label, new_label)
        .to_string();
    Diff {
        unified,
        added,
        removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_handles_whitespace_blank_lines_and_crlf() {
        assert_eq!(normalise("  a  \r\n\r\n\tb\t\n\n\n c"), "a\nb\nc\n");
        assert_eq!(normalise(""), "");
        assert_eq!(normalise(" \n\t\r\n"), "");
        assert_eq!(
            normalise("one\rtwo"),
            "one\ntwo\n",
            "a lone CR ends a line, as it does for the diff"
        );
    }

    #[test]
    fn whitespace_only_edits_keep_the_hash() {
        let a = "<h1>Hello</h1>\n<p>World</p>\n";
        let b = "\r\n   <h1>Hello</h1>   \r\n\r\n\t<p>World</p>\r\n\n";
        assert_eq!(content_hash(&normalise(a)), content_hash(&normalise(b)));
        let c = "<h1>Hello</h1>\n<p>World!</p>\n";
        assert_ne!(content_hash(&normalise(a)), content_hash(&normalise(c)));
    }

    #[test]
    fn hash_is_sha256_hex() {
        assert_eq!(
            content_hash(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(content_hash("abc\n").len(), 64);
    }

    #[test]
    fn diff_counts_added_removed_and_moved_lines() {
        let d = unified_diff("a\nb\nc\n", "a\nc\nd\n", "before", "after");
        assert_eq!((d.added, d.removed), (1, 1));
        assert!(
            d.unified.starts_with("--- before\n+++ after\n"),
            "{}",
            d.unified
        );
        assert!(d.unified.contains("-b\n"));
        assert!(d.unified.contains("+d\n"));

        let added = unified_diff("a\n", "a\nnew\n", "x", "y");
        assert_eq!((added.added, added.removed), (1, 0));

        let removed = unified_diff("a\ngone\n", "a\n", "x", "y");
        assert_eq!((removed.added, removed.removed), (0, 1));

        let moved = unified_diff("1\n2\n3\n", "3\n1\n2\n", "x", "y");
        assert_eq!((moved.added, moved.removed), (1, 1));
    }

    #[test]
    fn diff_uses_three_lines_of_context() {
        let old: String = (1..=20).map(|i| format!("{i}\n")).collect();
        let new = old.replace("10\n", "ten\n");
        let d = unified_diff(&old, &new, "a", "b");
        assert!(d.unified.contains("@@ -7,7 +7,7 @@"), "{}", d.unified);
        assert!(!d.unified.contains("\n6\n"));
    }

    #[test]
    fn identical_text_has_empty_diff_body() {
        let d = unified_diff("a\n", "a\n", "x", "y");
        assert_eq!((d.added, d.removed), (0, 0));
        assert!(!d.unified.contains("@@"));
    }
}
