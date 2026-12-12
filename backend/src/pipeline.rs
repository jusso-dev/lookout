//! From fetched body to the text a watch compares (see `docs/filters.md`):
//!
//! 1. Selectors: include, exclude and ignore (CSS or XPath) on HTML pages.
//! 2. Extract: `html` keeps the filtered markup, `text` keeps the visible
//!    text, `json` parses the body, applies `json_path` and re-serialises it
//!    with sorted keys so key order never counts as a change.
//! 3. Ignore text: every exact `ignore_text` string and every `ignore_regex`
//!    match is removed (`.` does not cross lines, so `.*Updated.*` blanks
//!    a whole line).
//! 4. Whitespace and case: `ignore_whitespace` collapses runs of spaces
//!    within lines, `ignore_case` lowercases.
//! 5. Normalise (trim lines, drop blank ones); the caller hashes the result.

use regex::Regex;
use serde_json::Value;
use serde_json_path::JsonPath;

use crate::content::normalise;
use crate::filter::{self, Filters, Matches};
use crate::html::{self, HtmlLimits};
use crate::pattern;

pub const EXTRACT_MODES: &[&str] = &["html", "text", "json"];
pub const MAX_JSON_PATH_LEN: usize = 500;
pub const MAX_IGNORE_TEXT_LEN: usize = 500;
/// Most values a JSONPath may select.
pub const MAX_JSON_MATCHES: usize = 10_000;
/// Most bytes of selected JSON (duplicates included).
pub const MAX_JSON_SELECTED_BYTES: usize = 8 * 1024 * 1024;

/// A watch's comparison options.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options<'a> {
    pub filters: Filters<'a>,
    /// `html` (default), `text` or `json`.
    pub extract_mode: &'a str,
    pub json_path: Option<&'a str>,
    pub ignore_text: &'a [String],
    pub ignore_regex: &'a [String],
    pub ignore_whitespace: bool,
    pub ignore_case: bool,
}

#[derive(Debug)]
pub struct Output {
    /// Normalised text to hash and store.
    pub text: String,
    pub matches: Matches,
    /// Include selectors were set and applied, and none matched anything.
    pub include_matched_nothing: bool,
    pub is_html: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PipelineError {
    #[error("{0}")]
    Filter(#[from] filter::FilterError),
    #[error("the page is not valid JSON: {0}")]
    NotJson(String),
    #[error("json_path {0}")]
    JsonPath(String),
    #[error("ignore_regex {0}")]
    Regex(String),
}

/// Check a JSONPath expression.
pub fn parse_json_path(path: &str) -> Result<JsonPath, String> {
    if path.chars().count() > MAX_JSON_PATH_LEN {
        return Err(format!("must be at most {MAX_JSON_PATH_LEN} characters"));
    }
    JsonPath::parse(path).map_err(|e| format!("is not a valid JSONPath expression: {e}"))
}

/// Run the pipeline on a page body.
pub fn run(
    body: &str,
    content_type: Option<&str>,
    options: &Options<'_>,
    limits: &HtmlLimits,
) -> Result<Output, PipelineError> {
    let is_html = html::is_html(content_type, body);
    let (text, matches, include_matched_nothing) = if options.extract_mode == "json" {
        (
            extract_json(body, options.json_path)?,
            Matches::default(),
            false,
        )
    } else {
        let filtered = filter::apply(body, content_type, &options.filters, limits)?;
        let empty = filtered.applied
            && !filtered.matches.include_selectors.is_empty()
            && filtered.matches.include_selectors.iter().all(|&n| n == 0);
        let text = if options.extract_mode == "text" && is_html {
            // The filtered HTML is no bigger than the page, which parsed.
            html::parse(&filtered.body, limits)
                .map(|doc| html::visible_text(doc.tree.root()))
                .map_err(filter::FilterError::from)?
        } else {
            filtered.body
        };
        (text, filtered.matches, empty)
    };
    let text = ignore(text, options)?;
    Ok(Output {
        text: normalise(&text),
        matches,
        include_matched_nothing,
        is_html,
    })
}

fn extract_json(body: &str, path: Option<&str>) -> Result<String, PipelineError> {
    let value: Value =
        serde_json::from_str(body).map_err(|e| PipelineError::NotJson(e.to_string()))?;
    let selected = match path {
        None => value,
        Some(path) => {
            let path = parse_json_path(path).map_err(PipelineError::JsonPath)?;
            let found = path.query(&value).all();
            if found.len() > MAX_JSON_MATCHES {
                return Err(PipelineError::JsonPath(format!(
                    "selects more than {MAX_JSON_MATCHES} values"
                )));
            }
            // Measured before cloning: a path can select one big value many
            // times.
            let mut bytes = 0usize;
            for node in &found {
                bytes = bytes.saturating_add(json_size(node));
                if bytes > MAX_JSON_SELECTED_BYTES {
                    return Err(PipelineError::JsonPath(format!(
                        "selects more than {MAX_JSON_SELECTED_BYTES} bytes"
                    )));
                }
            }
            let nodes: Vec<Value> = found.into_iter().cloned().collect();
            match nodes.len() {
                1 => nodes.into_iter().next().unwrap_or_default(),
                _ => Value::Array(nodes),
            }
        }
    };
    // serde_json's map is a BTreeMap, so keys come out sorted.
    Ok(serde_json::to_string_pretty(&selected).expect("serialisable"))
}

/// Approximate serialised size of a JSON value, without allocating.
fn json_size(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => 8,
        Value::String(s) => s.len() + 2,
        Value::Array(a) => a.iter().map(json_size).fold(2, usize::saturating_add),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| k.len() + 3 + json_size(v))
            .fold(2, usize::saturating_add),
    }
}

/// Time all ignore patterns of one check may spend removing matches. Each
/// search is linear, but removing every match can rescan the rest of a
/// line per match (`.*x|y` on a long line), so the total is bounded too.
pub const REGEX_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);

/// Remove every match of `re`, one line at a time (`.` never crosses a
/// line, and short lines keep each search short), stopping at `deadline`.
fn remove_matches(
    text: &str,
    re: &regex::Regex,
    deadline: std::time::Instant,
) -> Result<String, PipelineError> {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut last = 0;
        for m in re.find_iter(line) {
            if std::time::Instant::now() > deadline {
                return Err(PipelineError::Regex(format!(
                    "took longer than {} ms on this page; simplify the pattern",
                    REGEX_BUDGET.as_millis()
                )));
            }
            out.push_str(&line[last..m.start()]);
            last = m.end();
        }
        out.push_str(&line[last..]);
    }
    Ok(out)
}

fn ignore(mut text: String, options: &Options<'_>) -> Result<String, PipelineError> {
    let deadline = std::time::Instant::now() + REGEX_BUDGET;
    for needle in options.ignore_text {
        text = if options.ignore_case {
            let re = Regex::new(&format!("(?i){}", regex::escape(needle)))
                .map_err(|e| PipelineError::Regex(e.to_string()))?;
            remove_matches(&text, &re, deadline)?
        } else {
            text.replace(needle.as_str(), "")
        };
    }
    for p in options.ignore_regex {
        let re = pattern::compile(p).map_err(PipelineError::Regex)?;
        text = remove_matches(&text, &re, deadline)?;
    }
    if options.ignore_whitespace {
        text = text
            .lines()
            .map(html::collapse_whitespace)
            .collect::<Vec<_>>()
            .join("\n");
    }
    if options.ignore_case {
        text = text.to_lowercase();
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::content_hash;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn run_with(body: &str, ct: &str, options: Options<'_>) -> String {
        run(body, Some(ct), &options, &HtmlLimits::default())
            .unwrap()
            .text
    }

    const PAGE: &str = "<html><head><title>Shop</title><script>var t=1</script></head>\
        <body><main><h1>Widgets</h1><p>Price: $10</p>\
        <p class=ts>Updated 10:32</p></main><footer>F</footer></body></html>";

    #[test]
    fn html_mode_keeps_markup_and_text_mode_keeps_visible_text() {
        let main = strings(&["main"]);
        let filters = Filters {
            include: &main,
            ..Filters::default()
        };
        let html = run_with(
            PAGE,
            "text/html",
            Options {
                filters,
                extract_mode: "html",
                ..Default::default()
            },
        );
        assert!(html.starts_with("<main><h1>"), "{html}");
        let text = run_with(
            PAGE,
            "text/html",
            Options {
                filters,
                extract_mode: "text",
                ..Default::default()
            },
        );
        assert_eq!(text, "Widgets\nPrice: $10\nUpdated 10:32\n");
        // Scripts never reach the text.
        let whole = run_with(
            PAGE,
            "text/html",
            Options {
                extract_mode: "text",
                ..Default::default()
            },
        );
        assert!(!whole.contains("var t"), "{whole}");
        assert!(whole.starts_with("Shop\n"), "{whole}");
    }

    #[test]
    fn xpath_selectors_work_in_the_pipeline() {
        let include = strings(&["//main/p[1]", "xpath://h1"]);
        let out = run(
            PAGE,
            Some("text/html"),
            &Options {
                filters: Filters {
                    include: &include,
                    ..Filters::default()
                },
                extract_mode: "text",
                ..Default::default()
            },
            &HtmlLimits::default(),
        )
        .unwrap();
        assert_eq!(out.text, "Widgets\nPrice: $10\n");
        assert_eq!(out.matches.include_selectors, vec![1, 1]);
    }

    #[test]
    fn json_mode_sorts_keys_and_applies_json_path() {
        let a = run_with(
            r#"{"b":1,"a":{"y":2,"x":[3]}}"#,
            "application/json",
            Options {
                extract_mode: "json",
                ..Default::default()
            },
        );
        let b = run_with(
            r#"{"a":{"x":[3],"y":2},"b":1}"#,
            "application/json",
            Options {
                extract_mode: "json",
                ..Default::default()
            },
        );
        assert_eq!(a, b);
        assert_eq!(content_hash(&a), content_hash(&b));
        let price = run_with(
            r#"{"items":[{"name":"w","price":10},{"name":"v","price":12}]}"#,
            "application/json",
            Options {
                extract_mode: "json",
                json_path: Some("$.items[*].price"),
                ..Default::default()
            },
        );
        assert_eq!(price, "[\n10,\n12\n]\n");
        let one = run_with(
            r#"{"a":{"b":"c"}}"#,
            "application/json",
            Options {
                extract_mode: "json",
                json_path: Some("$.a.b"),
                ..Default::default()
            },
        );
        assert_eq!(one, "\"c\"\n");
        let err = run(
            "not json",
            None,
            &Options {
                extract_mode: "json",
                ..Default::default()
            },
            &HtmlLimits::default(),
        )
        .unwrap_err();
        assert!(matches!(err, PipelineError::NotJson(_)));
        assert!(parse_json_path("$[").is_err());
    }

    #[test]
    fn ignore_text_regex_whitespace_and_case() {
        let ignore_regex = strings(&[r".*Updated \d+:\d+.*"]);
        let base = Options {
            extract_mode: "text",
            ignore_regex: &ignore_regex,
            ..Default::default()
        };
        let a = run_with(PAGE, "text/html", base);
        let b = run_with(&PAGE.replace("10:32", "11:05"), "text/html", base);
        assert_eq!(a, b);
        assert!(!a.contains("Updated"));
        assert_ne!(a, run_with(&PAGE.replace("$10", "$12"), "text/html", base));

        let ignore_text = strings(&["PRICE:"]);
        let text = run_with(
            "Price: 10\nOther",
            "text/plain",
            Options {
                ignore_text: &ignore_text,
                ignore_case: true,
                ignore_whitespace: true,
                ..Default::default()
            },
        );
        assert_eq!(text, "10\nother\n");
        let spaced = run_with(
            "a   b\t c",
            "text/plain",
            Options {
                ignore_whitespace: true,
                ..Default::default()
            },
        );
        assert_eq!(spaced, "a b c\n");
        // Without ignore_case, exact text only.
        let exact = run_with(
            "Price: 10",
            "text/plain",
            Options {
                ignore_text: &ignore_text,
                ..Default::default()
            },
        );
        assert_eq!(exact, "Price: 10\n");
    }

    #[test]
    fn json_path_selections_are_bounded() {
        let big = format!(r#"{{"a":["{}"]}}"#, "x".repeat(200_000));
        let path = format!("$.a[{}]", vec!["0"; 60].join(","));
        let err = run(
            &big,
            None,
            &Options {
                extract_mode: "json",
                json_path: Some(&path),
                ..Default::default()
            },
            &HtmlLimits::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("more than"), "{err}");
    }

    #[test]
    fn regex_removal_stays_fast_on_long_lines_of_matches() {
        // A pattern documented as quadratic for replace_all on one line.
        let ignore_regex = strings(&[".*[^A-Z]|[A-Z]"]);
        let body: String = (0..2000).map(|_| "A".repeat(500) + "\n").collect();
        let started = std::time::Instant::now();
        let out = run(
            &body,
            Some("text/plain"),
            &Options {
                ignore_regex: &ignore_regex,
                ..Default::default()
            },
            &HtmlLimits::default(),
        );
        // Either it finishes or it stops at the budget; it never runs on.
        match out {
            Ok(out) => assert_eq!(out.text, ""),
            Err(e) => assert!(e.to_string().contains("took longer"), "{e}"),
        }
        assert!(
            started.elapsed() < REGEX_BUDGET * 3,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn include_matching_nothing_is_reported() {
        let missing = strings(&["#gone"]);
        let out = run(
            PAGE,
            Some("text/html"),
            &Options {
                filters: Filters {
                    include: &missing,
                    ..Filters::default()
                },
                ..Default::default()
            },
            &HtmlLimits::default(),
        )
        .unwrap();
        assert!(out.include_matched_nothing);
        let out = run(
            PAGE,
            Some("text/html"),
            &Options::default(),
            &HtmlLimits::default(),
        )
        .unwrap();
        assert!(!out.include_matched_nothing);
    }
}
