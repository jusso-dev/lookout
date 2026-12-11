//! Watch filters: include, exclude and ignore CSS selectors.
//!
//! Applied to HTML pages before normalising and hashing, in this order (see
//! `docs/filters.md`):
//!
//! 1. Parse the page, with the limits in [`crate::html`].
//! 2. Match every selector against the page as fetched.
//! 3. Ignore: each matching element loses its attributes and content but
//!    stays in place, so changes inside it never count but adding or
//!    removing the element does.
//! 4. Exclude: each matching element is removed with everything inside it.
//! 5. Include: if any include selectors are set, only the outermost matching
//!    elements that are still in the page are kept, in document order, one
//!    per line. Otherwise the whole page is kept.
//! 6. Serialise back to HTML. The caller then normalises and hashes it.
//!
//! A page that is not HTML, or a watch with no selectors, passes through
//! untouched.

use std::collections::HashSet;

use ego_tree::NodeId;
use ego_tree::iter::Edge;
use scraper::{ElementRef, Html, Node, Selector};
use uuid::Uuid;

use crate::fetch::{FetchError, Page};
use crate::html::{self, HtmlError, HtmlLimits};

/// The three selector lists of a watch.
#[derive(Debug, Clone, Copy, Default)]
pub struct Filters<'a> {
    pub include: &'a [String],
    pub exclude: &'a [String],
    pub ignore: &'a [String],
}

impl Filters<'_> {
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty() && self.ignore.is_empty()
    }
}

/// How many elements each selector matched, in the order given.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Matches {
    pub include_selectors: Vec<usize>,
    pub exclude_selectors: Vec<usize>,
    pub ignore_selectors: Vec<usize>,
}

#[derive(Debug)]
pub struct Filtered {
    /// The page after filtering: HTML when filters applied, else the input.
    pub body: String,
    /// `false` when the page passed through untouched (not HTML, or no
    /// selectors).
    pub applied: bool,
    pub matches: Matches,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FilterError {
    #[error("{0}")]
    Html(#[from] HtmlError),
    #[error("selector \"{selector}\" {message}")]
    Selector { selector: String, message: String },
}

/// Check that `selector` is a CSS selector Lookout accepts.
pub fn parse_selector(selector: &str) -> Result<Selector, String> {
    // `:has()` matching walks every descendant of every candidate, which is
    // too slow on large pages.
    if selector.to_ascii_lowercase().contains(":has(") {
        return Err("uses :has(), which is not supported".into());
    }
    Selector::parse(selector).map_err(|e| match e {
        scraper::error::SelectorErrorKind::UnexpectedSelectorParseError(_) => {
            "is not a valid CSS selector".to_owned()
        }
        other => format!("is not a valid CSS selector ({other})"),
    })
}

fn compile(selectors: &[String]) -> Result<Vec<Selector>, FilterError> {
    selectors
        .iter()
        .map(|s| {
            parse_selector(s).map_err(|message| FilterError::Selector {
                selector: s.clone(),
                message,
            })
        })
        .collect()
}

/// Apply `filters` to a page body.
pub fn apply(
    body: &str,
    content_type: Option<&str>,
    filters: &Filters<'_>,
    limits: &HtmlLimits,
) -> Result<Filtered, FilterError> {
    if filters.is_empty() || !html::is_html(content_type, body) {
        return Ok(Filtered {
            body: body.to_owned(),
            applied: false,
            matches: Matches::default(),
        });
    }
    let (include, exclude, ignore) = (
        compile(filters.include)?,
        compile(filters.exclude)?,
        compile(filters.ignore)?,
    );
    let mut doc = html::parse(body, limits)?;

    let (include_ids, include_counts) = select(&doc, &include);
    let (exclude_ids, exclude_counts) = select(&doc, &exclude);
    let (ignore_ids, ignore_counts) = select(&doc, &ignore);

    for &id in &ignore_ids {
        empty_element(&mut doc, id);
    }
    for &id in &exclude_ids {
        if let Some(mut node) = doc.tree.get_mut(id) {
            node.detach();
        }
    }
    let body = if include.is_empty() {
        doc.html()
    } else {
        outermost_attached(&doc, &include_ids)
            .into_iter()
            .filter_map(|id| doc.tree.get(id).and_then(ElementRef::wrap))
            .map(|el| el.html())
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(Filtered {
        body,
        applied: true,
        matches: Matches {
            include_selectors: include_counts,
            exclude_selectors: exclude_counts,
            ignore_selectors: ignore_counts,
        },
    })
}

/// Apply a watch's filters to a fetched page. A page that cannot be filtered
/// becomes a failed fetch, so its error is recorded instead of a change
/// built from the unfiltered page.
pub fn apply_to_page(
    mut page: Page,
    filters: &Filters<'_>,
    limits: &HtmlLimits,
    watch_id: Uuid,
) -> Result<Page, FetchError> {
    if page.not_modified() {
        return Ok(page);
    }
    match apply(&page.text, page.content_type.as_deref(), filters, limits) {
        Ok(filtered) => {
            if filtered.applied && filtered.matches.include_selectors.iter().all(|&n| n == 0) {
                tracing::warn!(
                    %watch_id,
                    include_selectors = ?filters.include,
                    "include selectors matched nothing"
                );
            }
            page.text = filtered.body;
            Ok(page)
        }
        Err(e) => Err(FetchError::unusable(
            &page,
            format!("could not apply filters: {e}"),
        )),
    }
}

/// Elements matched by any selector, and the count per selector.
fn select(doc: &Html, selectors: &[Selector]) -> (HashSet<NodeId>, Vec<usize>) {
    let mut ids = HashSet::new();
    let counts = selectors
        .iter()
        .map(|s| doc.select(s).map(|el| ids.insert(el.id())).count())
        .collect();
    (ids, counts)
}

/// Remove an element's children and attributes, keeping the element.
fn empty_element(doc: &mut Html, id: NodeId) {
    while let Some(child) = doc
        .tree
        .get(id)
        .and_then(|n| n.first_child())
        .map(|c| c.id())
    {
        if let Some(mut child) = doc.tree.get_mut(child) {
            child.detach();
        }
    }
    if let Some(mut node) = doc.tree.get_mut(id)
        && let Node::Element(el) = node.value()
    {
        el.attrs.clear();
    }
}

/// `ids` still reachable from the document root, without those nested
/// inside another, in document order.
fn outermost_attached(doc: &Html, ids: &HashSet<NodeId>) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut open = 0usize;
    for edge in doc.tree.root().traverse() {
        match edge {
            Edge::Open(node) if ids.contains(&node.id()) => {
                if open == 0 {
                    out.push(node.id());
                }
                open += 1;
            }
            Edge::Close(node) if ids.contains(&node.id()) => open -= 1,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{content_hash, normalise};

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn run(body: &str, include: &[&str], exclude: &[&str], ignore: &[&str]) -> Filtered {
        let (include, exclude, ignore) = (list(include), list(exclude), list(ignore));
        apply(
            body,
            Some("text/html"),
            &Filters {
                include: &include,
                exclude: &exclude,
                ignore: &ignore,
            },
            &HtmlLimits::default(),
        )
        .unwrap()
    }

    const PAGE: &str = "<html><head><title>T</title></head><body>\
        <nav>Menu</nav>\
        <main><h1>News</h1><p class=ad>Buy now</p><p>Story</p>\
        <time datetime=2026-01-01>1 Jan</time></main>\
        <footer>Footer</footer></body></html>";

    #[test]
    fn no_filters_or_not_html_pass_through() {
        let out = run(PAGE, &[], &[], &[]);
        assert!(!out.applied);
        assert_eq!(out.body, PAGE);
        let json = list(&["main"]);
        let out = apply(
            "{\"a\":1}",
            Some("application/json"),
            &Filters {
                include: &json,
                ..Filters::default()
            },
            &HtmlLimits::default(),
        )
        .unwrap();
        assert!(!out.applied);
        assert_eq!(out.body, "{\"a\":1}");
    }

    #[test]
    fn include_keeps_only_matching_regions() {
        let out = run(PAGE, &["main h1", "footer"], &[], &[]);
        assert_eq!(out.body, "<h1>News</h1>\n<footer>Footer</footer>");
        assert_eq!(out.matches.include_selectors, vec![1, 1]);
    }

    #[test]
    fn include_keeps_outermost_matches_once() {
        let out = run(
            "<div class=a><div class=a>x</div></div><p class=a>y</p>",
            &[".a"],
            &[],
            &[],
        );
        assert_eq!(
            out.body,
            "<div class=\"a\"><div class=\"a\">x</div></div>\n<p class=\"a\">y</p>"
        );
        assert_eq!(out.matches.include_selectors, vec![3]);
    }

    #[test]
    fn exclude_removes_regions() {
        let out = run(PAGE, &["main"], &[".ad"], &[]);
        assert_eq!(
            out.body,
            "<main><h1>News</h1><p>Story</p><time datetime=\"2026-01-01\">1 Jan</time></main>"
        );
        // Exclude wins over include.
        let out = run(PAGE, &["p"], &["main"], &[]);
        assert_eq!(out.body, "");
        assert_eq!(out.matches.include_selectors, vec![2]);
    }

    #[test]
    fn ignore_keeps_an_empty_placeholder() {
        let out = run(PAGE, &["main"], &[], &["time"]);
        assert!(
            out.body.ends_with("<p>Story</p><time></time></main>"),
            "{}",
            out.body
        );
        // Ignored content changing does not change the hash...
        let edited = PAGE.replace("2026-01-01>1 Jan", "2026-01-02>2 Jan");
        let again = run(&edited, &["main"], &[], &["time"]);
        assert_eq!(
            content_hash(&normalise(&out.body)),
            content_hash(&normalise(&again.body))
        );
        // ...but a new ignored element appearing does.
        let added = PAGE.replace("</main>", "<time>later</time></main>");
        let more = run(&added, &["main"], &[], &["time"]);
        assert_ne!(
            content_hash(&normalise(&out.body)),
            content_hash(&normalise(&more.body))
        );
        // Ignoring an ancestor hides included content inside it.
        assert_eq!(run(PAGE, &["h1"], &[], &["main"]).body, "");
    }

    #[test]
    fn whole_page_kept_when_only_exclude_or_ignore() {
        let out = run(PAGE, &[], &["nav", "footer"], &[".ad"]);
        assert!(
            out.body
                .starts_with("<html><head><title>T</title></head><body><main>"),
            "{}",
            out.body
        );
        assert!(
            !out.body.contains("Menu") && !out.body.contains("Footer") && !out.body.contains("Buy")
        );
        assert!(out.body.contains("<p></p>"));
        assert_eq!(out.matches.exclude_selectors, vec![1, 1]);
        assert_eq!(out.matches.ignore_selectors, vec![1]);
    }

    #[test]
    fn noise_outside_the_filter_keeps_the_hash() {
        let hash = |page: &str| content_hash(&normalise(&run(page, &["main"], &[".ad"], &[]).body));
        let base = hash(PAGE);
        assert_eq!(base, hash(&PAGE.replace("Menu", "Menu 2")));
        assert_eq!(base, hash(&PAGE.replace("Buy now", "Sale!")));
        assert_ne!(base, hash(&PAGE.replace("Story", "New story")));
    }

    #[test]
    fn matches_nothing() {
        let out = run(PAGE, &["#missing"], &[".nope"], &[]);
        assert_eq!(out.body, "");
        assert_eq!(out.matches.include_selectors, vec![0]);
        assert_eq!(out.matches.exclude_selectors, vec![0]);
    }

    #[test]
    fn selector_validation() {
        for ok in [
            "div",
            ".a > p:nth-child(2)",
            "a[href^='https://']",
            "main, footer",
            "*",
        ] {
            assert!(parse_selector(ok).is_ok(), "{ok}");
        }
        for bad in [
            "div[",
            "..a",
            "p:unknown-pseudo",
            ">>",
            "a:has(b)",
            "A:HAS(b)",
        ] {
            assert!(parse_selector(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_selector("..a").unwrap_err(),
            "is not a valid CSS selector"
        );
    }

    #[test]
    fn errors_from_limits_and_bad_stored_selectors() {
        let deep = "<div>".repeat(600);
        let main = list(&["main"]);
        let err = apply(
            &deep,
            Some("text/html"),
            &Filters {
                include: &main,
                ..Filters::default()
            },
            &HtmlLimits::default(),
        )
        .unwrap_err();
        assert_eq!(err, FilterError::Html(HtmlError::TooDeep { max: 512 }));
        let bad = list(&["div["]);
        let err = apply(
            PAGE,
            Some("text/html"),
            &Filters {
                exclude: &bad,
                ..Filters::default()
            },
            &HtmlLimits::default(),
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("selector \"div[\" is not a valid"),
            "{err}"
        );
    }

    #[test]
    fn unfilterable_page_becomes_a_fetch_error() {
        let page = Page {
            status: 200,
            final_url: "https://example.com/".into(),
            content_type: Some("text/html".into()),
            text: "<div>".repeat(600),
            ..Page::default()
        };
        let main = list(&["main"]);
        let err = apply_to_page(
            page,
            &Filters {
                include: &main,
                ..Filters::default()
            },
            &HtmlLimits::default(),
            Uuid::nil(),
        )
        .unwrap_err();
        assert_eq!(
            err.kind.to_string(),
            "could not apply filters: HTML is nested more than 512 elements deep"
        );
        assert_eq!(err.status, Some(200));
        assert!(!err.is_retryable());
    }
}
