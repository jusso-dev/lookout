//! User-supplied regular expressions, compiled with hard limits.
//!
//! The `regex` crate matches in linear time (no backtracking), so a pattern
//! such as `(a+)+$` cannot blow up. The limits below also cap the pattern
//! length and the memory its compiled program and lazy DFA may use, which
//! bounds the cost of compiling and running it. There is no separate
//! timeout: with linear matching and capped input, none is needed.

use regex::{Regex, RegexBuilder};

/// Longest pattern accepted, in characters.
pub const MAX_PATTERN_LEN: usize = 500;
/// Most patterns per list on a watch.
pub const MAX_PATTERNS: usize = 20;
/// Compiled program size limit, in bytes.
const SIZE_LIMIT: usize = 1 << 20;
/// Lazy DFA cache limit, in bytes.
const DFA_SIZE_LIMIT: usize = 2 << 20;

/// Compile `pattern` with Lookout's limits. The error is a short message
/// for a field error.
pub fn compile(pattern: &str) -> Result<Regex, String> {
    if pattern.is_empty() {
        return Err("patterns must not be empty".into());
    }
    if pattern.chars().count() > MAX_PATTERN_LEN {
        return Err(format!(
            "patterns must be at most {MAX_PATTERN_LEN} characters"
        ));
    }
    RegexBuilder::new(pattern)
        .size_limit(SIZE_LIMIT)
        .dfa_size_limit(DFA_SIZE_LIMIT)
        .nest_limit(64)
        .build()
        .map_err(|e| match e {
            regex::Error::CompiledTooBig(_) => {
                format!("\"{pattern}\" is too complex (compiled size limit reached)")
            }
            _ => format!("\"{pattern}\" is not a valid regular expression"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn valid_and_invalid_patterns() {
        assert!(compile(r"\d{2}:\d{2}").unwrap().is_match("at 10:32"));
        assert!(compile("(").unwrap_err().contains("not a valid"));
        assert!(compile("").is_err());
        assert!(
            compile(&"a".repeat(501))
                .unwrap_err()
                .contains("at most 500")
        );
        // Look-around and back-references are not supported by a linear engine.
        assert!(compile(r"(a)\1").is_err());
        assert!(compile(r"a(?=b)").is_err());
    }

    #[test]
    fn huge_programs_are_refused() {
        // A small pattern that expands into an enormous automaton.
        let err = compile(r"\w{1000}\w{1000}\w{1000}").unwrap_err();
        assert!(err.contains("too complex"), "{err}");
    }

    #[test]
    fn pathological_patterns_run_in_linear_time() {
        let input = format!("{}!", "a".repeat(100_000));
        for pattern in [
            r"(a+)+$",
            r"(a|aa)+$",
            r"(a*)*b",
            r"(.*a){20}x",
            r"^(\w+\s?)*$",
        ] {
            let re = compile(pattern).unwrap();
            let started = Instant::now();
            let _ = re.is_match(&input);
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "{pattern} took {:?}",
                started.elapsed()
            );
        }
    }
}
