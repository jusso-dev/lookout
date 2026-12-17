//! Ignore-selector suggestions (Issue #68):
//!
//! 1. Build a trimmed DOM outline of the regions that changed between two
//!    HTML snapshots (or around the diff lines of the latest change). Only
//!    safe structural attributes (`id`, `class`, `role`, `data-testid`, ...)
//!    and short text snippets are kept; unchanged subtrees are collapsed.
//! 2. Validate every model-suggested CSS selector against the real parsed
//!    HTML document, dropping selectors that are invalid, already ignored,
//!    match nothing, target root elements (`html`/`head`/`body`), or match
//!    half or more of the page's visible text or elements.

use std::collections::{HashMap, HashSet};

use ego_tree::NodeId;
use ego_tree::iter::Edge;
use scraper::{ElementRef, Html, Node};
use serde::Serialize;

use super::output::SelectorSuggestion;
use crate::filter;
use crate::html::{self, HtmlError, HtmlLimits};

/// Maximum characters of visible text preview per changed leaf in the outline.
const LEAF_PREVIEW_CHARS: usize = 80;
/// Maximum characters of visible text preview returned to the UI per suggestion.
const MATCH_PREVIEW_CHARS: usize = 160;
/// Maximum DOM depth included in the outline.
const MAX_OUTLINE_DEPTH: usize = 10;
/// Maximum total elements rendered in the outline.
const MAX_OUTLINE_NODES: usize = 120;
/// A suggestion matching this fraction (or more) of the page's visible text or
/// elements is dropped as too broad.
const MAX_PAGE_COVERAGE: f64 = 0.5;
/// Structural attributes safe to include in the DOM outline. Never includes
/// `href`, `src`, `style`, `onclick`, or arbitrary attributes that may carry
/// tokens or personal data.
const SAFE_ATTRS: &[&str] = &[
    "id",
    "class",
    "role",
    "name",
    "type",
    "data-testid",
    "data-test",
    "data-component",
    "data-section",
    "aria-label",
];
/// Maximum characters for a single attribute value in the outline.
const MAX_ATTR_CHARS: usize = 80;

/// A validated ignore-selector suggestion ready for the API and UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidatedSuggestion {
    pub selector: String,
    pub reason: String,
    pub match_count: usize,
    /// Short visible-text excerpt of the first matched element.
    pub preview: String,
}

/// Output of validating model suggestions against a real document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationReport {
    pub suggestions: Vec<ValidatedSuggestion>,
    pub dropped: usize,
}

/// Result of extracting a trimmed DOM outline from a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomOutline {
    pub outline: String,
    pub changed_elements: usize,
    pub truncated: bool,
}

/// Build a trimmed DOM outline of the changed regions in `after_html`.
///
/// Changed elements are identified by comparing leaf/block text against
/// `before_html` (when provided) and matching lines added or removed in
/// `diff`. Ancestors of changed elements are retained so the model sees
/// structural context; unchanged sibling subtrees are collapsed.
pub fn build_dom_outline(
    before_html: Option<&str>,
    after_html: &str,
    diff: &str,
    limits: &HtmlLimits,
    max_chars: usize,
) -> Result<DomOutline, HtmlError> {
    let after_doc = html::parse(after_html, limits)?;
    let before_doc = match before_html {
        Some(raw) if html::is_html(None, raw) => Some(html::parse(raw, limits)?),
        _ => None,
    };
    Ok(dom_outline_from_docs(
        before_doc.as_ref(),
        &after_doc,
        diff,
        max_chars,
    ))
}

/// Build a trimmed DOM outline from already-parsed HTML documents.
pub fn dom_outline_from_docs(
    before_doc: Option<&Html>,
    after_doc: &Html,
    diff: &str,
    max_chars: usize,
) -> DomOutline {
    let mut changed_nodes: HashSet<NodeId> = HashSet::new();

    if let Some(before) = before_doc {
        let before_sigs = collect_leaf_signatures(before);
        let mut hidden_depth = 0usize;
        for edge in after_doc.tree.root().traverse() {
            match edge {
                Edge::Open(node) => {
                    if let Node::Element(el) = node.value() {
                        if is_hidden(el.name()) {
                            hidden_depth += 1;
                            continue;
                        }
                        if hidden_depth > 0 || is_structural_root(el.name()) {
                            continue;
                        }
                        if !has_non_hidden_element_child(node) {
                            let sig = leaf_signature(el, node);
                            if !sig.is_empty() && !before_sigs.contains(&sig) {
                                changed_nodes.insert(node.id());
                            }
                        }
                    }
                }
                Edge::Close(node) => {
                    if let Node::Element(el) = node.value()
                        && is_hidden(el.name())
                    {
                        hidden_depth = hidden_depth.saturating_sub(1);
                    }
                }
            }
        }
    } else {
        let changed_tokens = extract_diff_tokens(diff);
        let mut hidden_depth = 0usize;
        for edge in after_doc.tree.root().traverse() {
            match edge {
                Edge::Open(node) => {
                    if let Node::Element(el) = node.value() {
                        if is_hidden(el.name()) {
                            hidden_depth += 1;
                            continue;
                        }
                        if hidden_depth > 0 || is_structural_root(el.name()) {
                            continue;
                        }
                        let own_text = direct_text(node);
                        let elem_text = html::visible_text(node);
                        let is_leafish = !has_non_hidden_element_child(node);
                        let text_to_check = if is_leafish {
                            elem_text.as_str()
                        } else {
                            own_text.as_str()
                        };
                        let trimmed = text_to_check.trim();
                        let matches_diff = !trimmed.is_empty()
                            && changed_tokens
                                .iter()
                                .any(|tok| trimmed.contains(tok) || tok.contains(trimmed));
                        let matches_attr_diff = element_matches_attr_diff(el, &changed_tokens);
                        if matches_diff || matches_attr_diff {
                            changed_nodes.insert(node.id());
                        }
                    }
                }
                Edge::Close(node) => {
                    if let Node::Element(el) = node.value()
                        && is_hidden(el.name())
                    {
                        hidden_depth = hidden_depth.saturating_sub(1);
                    }
                }
            }
        }
    }

    // Keep ancestors of changed nodes so the model gets the path from <body>.
    let mut kept_nodes: HashSet<NodeId> = HashSet::new();
    for &id in &changed_nodes {
        kept_nodes.insert(id);
        if let Some(node) = after_doc.tree.get(id) {
            for ancestor in node.ancestors() {
                if matches!(ancestor.value(), Node::Element(_)) {
                    kept_nodes.insert(ancestor.id());
                }
            }
        }
    }

    // Fallback: if nothing could be matched to specific elements (e.g. an
    // attribute-only diff), include a shallow structural outline of <body>.
    let fallback = kept_nodes.is_empty();
    if fallback {
        collect_shallow_outline(after_doc, &mut kept_nodes);
    }

    let mut out = String::new();
    let mut rendered = 0usize;
    let mut truncated = false;
    let mut skipped_siblings: HashMap<Option<NodeId>, usize> = HashMap::new();

    // Start from <body> if present, else root.
    let root = find_body(after_doc).unwrap_or_else(|| after_doc.tree.root());
    render_outline(
        root,
        0,
        &kept_nodes,
        &changed_nodes,
        max_chars,
        &mut out,
        &mut rendered,
        &mut truncated,
        &mut skipped_siblings,
    );

    DomOutline {
        outline: out.trim_end().to_owned(),
        changed_elements: changed_nodes.len(),
        truncated,
    }
}

/// Validate model-suggested CSS selectors against `doc`.
///
/// Drops selectors that:
/// - are already in `existing_ignore`
/// - are invalid CSS, XPath, or use `:has()`
/// - match 0 elements
/// - match `html`, `head`, or `body`
/// - match >= 50% of the page's visible text or >= 50% of its non-hidden
///   body elements
pub fn validate_suggestions(
    doc: &Html,
    suggestions: Vec<SelectorSuggestion>,
    existing_ignore: &[String],
) -> ValidationReport {
    let existing: HashSet<&str> = existing_ignore.iter().map(|s| s.trim()).collect();
    let total_text_chars = html::visible_text(doc.tree.root()).chars().count();
    let total_elements = count_body_elements(doc);

    let mut seen: HashSet<String> = HashSet::new();
    let mut valid = Vec::new();
    let mut dropped = 0usize;

    for s in suggestions {
        let selector_str = s.selector.trim().to_owned();
        if selector_str.is_empty()
            || existing.contains(selector_str.as_str())
            || !seen.insert(selector_str.clone())
        {
            dropped += 1;
            continue;
        }
        // Only CSS selectors are accepted here (no XPath or `:has()`).
        if filter::as_xpath(&selector_str).is_some() {
            dropped += 1;
            continue;
        }
        let css = match filter::parse_selector(&selector_str) {
            Ok(filter::Selector::Css(css)) => css,
            _ => {
                dropped += 1;
                continue;
            }
        };

        let matched: Vec<ElementRef<'_>> = doc.select(&css).collect();
        if matched.is_empty() {
            dropped += 1;
            continue;
        }
        if matched
            .iter()
            .any(|el| is_structural_root(el.value().name()))
        {
            dropped += 1;
            continue;
        }

        // Compute coverage using outermost matched elements so nested matches
        // are never double-counted.
        let matched_ids: HashSet<NodeId> = matched.iter().map(|el| el.id()).collect();
        let outermost = outermost_matches(doc, &matched_ids);

        let matched_text_chars: usize = outermost
            .iter()
            .filter_map(|&id| doc.tree.get(id))
            .map(|node| html::visible_text(node).chars().count())
            .sum();

        if total_text_chars > 0
            && (matched_text_chars as f64 / total_text_chars as f64) >= MAX_PAGE_COVERAGE
        {
            dropped += 1;
            continue;
        }

        let matched_elements: usize = outermost
            .iter()
            .filter_map(|&id| doc.tree.get(id))
            .map(count_subtree_elements)
            .sum();

        if total_elements > 0
            && (matched_elements as f64 / total_elements as f64) >= MAX_PAGE_COVERAGE
        {
            dropped += 1;
            continue;
        }

        let preview = matched
            .iter()
            .map(|el| html::collapse_whitespace(&html::visible_text(**el)))
            .find(|t| !t.is_empty())
            .map(|t| html::excerpt(&t, MATCH_PREVIEW_CHARS))
            .unwrap_or_default();

        valid.push(ValidatedSuggestion {
            selector: selector_str,
            reason: s.reason,
            match_count: matched.len(),
            preview,
        });
    }

    ValidationReport {
        suggestions: valid,
        dropped,
    }
}

fn is_hidden(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "noscript" | "template")
}

fn is_structural_root(tag: &str) -> bool {
    matches!(tag, "html" | "head" | "body")
}

fn find_body(doc: &Html) -> Option<ego_tree::NodeRef<'_, Node>> {
    for node in doc.tree.nodes() {
        if let Node::Element(el) = node.value()
            && el.name() == "body"
        {
            return Some(node);
        }
    }
    None
}

fn has_non_hidden_element_child(node: ego_tree::NodeRef<'_, Node>) -> bool {
    node.children().any(|c| match c.value() {
        Node::Element(el) => !is_hidden(el.name()),
        _ => false,
    })
}

fn direct_text(node: ego_tree::NodeRef<'_, Node>) -> String {
    let mut out = String::new();
    for child in node.children() {
        if let Node::Text(t) = child.value() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(t.text.trim());
        }
    }
    html::collapse_whitespace(&out)
}

fn leaf_signature(el: &scraper::node::Element, node: ego_tree::NodeRef<'_, Node>) -> String {
    let text = html::collapse_whitespace(&html::visible_text(node));
    if text.is_empty() {
        return String::new();
    }
    let id = el.attr("id").unwrap_or("");
    let cls = el.attr("class").unwrap_or("");
    format!("{}|{id}|{cls}|{text}", el.name())
}

fn collect_leaf_signatures(doc: &Html) -> HashSet<String> {
    let mut set = HashSet::new();
    let mut hidden_depth = 0usize;
    for edge in doc.tree.root().traverse() {
        match edge {
            Edge::Open(node) => {
                if let Node::Element(el) = node.value() {
                    if is_hidden(el.name()) {
                        hidden_depth += 1;
                        continue;
                    }
                    if hidden_depth == 0
                        && !is_structural_root(el.name())
                        && !has_non_hidden_element_child(node)
                    {
                        let sig = leaf_signature(el, node);
                        if !sig.is_empty() {
                            set.insert(sig);
                        }
                    }
                }
            }
            Edge::Close(node) => {
                if let Node::Element(el) = node.value()
                    && is_hidden(el.name())
                {
                    hidden_depth = hidden_depth.saturating_sub(1);
                }
            }
        }
    }
    set
}

fn extract_diff_tokens(diff: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    let limits = HtmlLimits {
        max_bytes: 64 * 1024,
        max_depth: 64,
        max_nodes: 2_000,
    };
    for line in diff.lines() {
        if line.starts_with("--- ") || line.starts_with("+++ ") || line.starts_with("@@") {
            continue;
        }
        let Some(rest) = line.strip_prefix('+').or_else(|| line.strip_prefix('-')) else {
            continue;
        };
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            continue;
        }
        // If the diff line contains HTML, extract its visible text as well as
        // any id/class tokens so we match elements cleanly.
        if trimmed.contains('<')
            && let Ok(frag) = html::parse(trimmed, &limits)
        {
            let visible = html::collapse_whitespace(&html::visible_text(frag.tree.root()));
            if visible.len() >= 2 && seen.insert(visible.clone()) {
                tokens.push(visible);
            }
            for node in frag.tree.nodes() {
                if let Node::Element(el) = node.value() {
                    if let Some(id) = el.attr("id").filter(|s| !s.is_empty()) {
                        let tok = format!("id={id}");
                        if seen.insert(tok.clone()) {
                            tokens.push(tok);
                        }
                    }
                    if let Some(cls) = el.attr("class") {
                        for c in cls.split_whitespace().take(3) {
                            let tok = format!("class={c}");
                            if seen.insert(tok.clone()) {
                                tokens.push(tok);
                            }
                        }
                    }
                }
            }
        }
        let plain = html::collapse_whitespace(trimmed);
        if plain.len() >= 2 && seen.insert(plain.clone()) {
            tokens.push(plain);
        }
        if tokens.len() >= 80 {
            break;
        }
    }
    tokens
}

fn element_matches_attr_diff(el: &scraper::node::Element, tokens: &[String]) -> bool {
    if let Some(id) = el.attr("id") {
        let needle = format!("id={id}");
        if tokens.iter().any(|t| t == &needle) {
            return true;
        }
    }
    if let Some(cls) = el.attr("class") {
        for c in cls.split_whitespace() {
            let needle = format!("class={c}");
            if tokens.iter().any(|t| t == &needle) {
                return true;
            }
        }
    }
    false
}

fn collect_shallow_outline(doc: &Html, kept: &mut HashSet<NodeId>) {
    let root = find_body(doc).unwrap_or_else(|| doc.tree.root());
    let mut stack = vec![(root, 0usize)];
    let mut count = 0usize;
    while let Some((node, depth)) = stack.pop() {
        if count >= 40 || depth > 3 {
            continue;
        }
        if let Node::Element(el) = node.value() {
            if is_hidden(el.name()) {
                continue;
            }
            kept.insert(node.id());
            count += 1;
        }
        let children: Vec<_> = node.children().collect();
        for child in children.into_iter().rev() {
            if matches!(child.value(), Node::Element(_)) {
                stack.push((child, depth + 1));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_outline(
    root: ego_tree::NodeRef<'_, Node>,
    start_depth: usize,
    kept: &HashSet<NodeId>,
    changed: &HashSet<NodeId>,
    max_chars: usize,
    out: &mut String,
    rendered: &mut usize,
    truncated: &mut bool,
    skipped_siblings: &mut HashMap<Option<NodeId>, usize>,
) {
    // Iterative DFS to prevent stack overflow on deeply nested HTML.
    enum Frame<'a> {
        Visit(ego_tree::NodeRef<'a, Node>, usize),
        FlushSkipped(Option<NodeId>, usize),
    }

    let mut stack = vec![Frame::Visit(root, start_depth)];
    while let Some(frame) = stack.pop() {
        match frame {
            Frame::FlushSkipped(parent_id, depth) => {
                if let Some(n) = skipped_siblings.remove(&parent_id)
                    && n > 0
                {
                    let indent = "  ".repeat(depth);
                    let line = format!("{indent}<!-- {n} unchanged sibling(s) -->\n");
                    if out.chars().count() + line.chars().count() <= max_chars {
                        out.push_str(&line);
                    } else {
                        *truncated = true;
                    }
                }
            }
            Frame::Visit(node, depth) => {
                if depth > MAX_OUTLINE_DEPTH {
                    *truncated = true;
                    continue;
                }
                if let Node::Element(el) = node.value() {
                    if is_hidden(el.name()) {
                        continue;
                    }
                    if !kept.contains(&node.id()) && node.id() != root.id() {
                        *skipped_siblings
                            .entry(node.parent().map(|p| p.id()))
                            .or_insert(0) += 1;
                        continue;
                    }
                    if *rendered >= MAX_OUTLINE_NODES {
                        *truncated = true;
                        break;
                    }
                    let indent = "  ".repeat(depth);
                    let attrs = format_safe_attrs(el);
                    let marker = if changed.contains(&node.id()) {
                        " [changed]"
                    } else {
                        ""
                    };
                    let snippet = if changed.contains(&node.id()) {
                        let text = html::collapse_whitespace(&html::visible_text(node));
                        if text.is_empty() {
                            String::new()
                        } else {
                            format!(" \"{}\"", html::excerpt(&text, LEAF_PREVIEW_CHARS))
                        }
                    } else {
                        String::new()
                    };
                    let line = format!("{indent}<{}{attrs}>{marker}{snippet}\n", el.name());
                    if out.chars().count() + line.chars().count() > max_chars {
                        *truncated = true;
                        break;
                    }
                    out.push_str(&line);
                    *rendered += 1;

                    let children: Vec<_> = node
                        .children()
                        .filter(|c| matches!(c.value(), Node::Element(_)))
                        .collect();
                    if !children.is_empty() {
                        stack.push(Frame::FlushSkipped(Some(node.id()), depth + 1));
                        for child in children.into_iter().rev() {
                            stack.push(Frame::Visit(child, depth + 1));
                        }
                    }
                } else {
                    let children: Vec<_> = node
                        .children()
                        .filter(|c| matches!(c.value(), Node::Element(_)))
                        .collect();
                    for child in children.into_iter().rev() {
                        stack.push(Frame::Visit(child, depth));
                    }
                }
            }
        }
    }
}

fn format_safe_attrs(el: &scraper::node::Element) -> String {
    let mut out = String::new();
    for &name in SAFE_ATTRS {
        if let Some(val) = el.attr(name) {
            let clean = html::collapse_whitespace(val);
            if !clean.is_empty() {
                let shown = html::excerpt(&clean, MAX_ATTR_CHARS);
                out.push_str(&format!(" {name}=\"{shown}\""));
            }
        }
    }
    out
}

fn outermost_matches(doc: &Html, ids: &HashSet<NodeId>) -> Vec<NodeId> {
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

fn count_body_elements(doc: &Html) -> usize {
    let root = find_body(doc).unwrap_or_else(|| doc.tree.root());
    count_subtree_elements(root).saturating_sub(1)
}

fn count_subtree_elements(root: ego_tree::NodeRef<'_, Node>) -> usize {
    let mut count = 0usize;
    let mut hidden_depth = 0usize;
    for edge in root.traverse() {
        match edge {
            Edge::Open(node) => {
                if let Node::Element(el) = node.value() {
                    if is_hidden(el.name()) {
                        hidden_depth += 1;
                    } else if hidden_depth == 0 {
                        count += 1;
                    }
                }
            }
            Edge::Close(node) => {
                if let Node::Element(el) = node.value()
                    && is_hidden(el.name())
                {
                    hidden_depth = hidden_depth.saturating_sub(1);
                }
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = r#"<!doctype html>
<html>
  <head><title>City Council</title></head>
  <body>
    <header id="top-nav"><nav class="menu"><a href="/home?secret=123">Home</a><a href="/rates">Rates</a></nav></header>
    <main id="content">
      <h1>City Council Services</h1>
      <p>Rates are due at the end of the quarter. Please visit the town hall or pay online.</p>
      <p>Rubbish collection runs every Tuesday morning across all wards.</p>
      <p>Library hours are Monday through Saturday from 9am to 5pm.</p>
      <aside class="promo-banner" data-testid="ad-slot"><span class="ad-text">Spring Sale 10% off</span></aside>
    </main>
    <footer id="site-footer">
      <p>Copyright City Council</p>
      <span class="live-clock" onclick="evil()">Updated 10:00 UTC</span>
    </footer>
  </body>
</html>"#;

    const AFTER: &str = r#"<!doctype html>
<html>
  <head><title>City Council</title></head>
  <body>
    <header id="top-nav"><nav class="menu"><a href="/home?secret=123">Home</a><a href="/rates">Rates</a></nav></header>
    <main id="content">
      <h1>City Council Services</h1>
      <p>Rates are due at the end of the quarter. Please visit the town hall or pay online.</p>
      <p>Rubbish collection runs every Tuesday morning across all wards.</p>
      <p>Library hours are Monday through Saturday from 9am to 5pm.</p>
      <aside class="promo-banner" data-testid="ad-slot"><span class="ad-text">Summer Sale 20% off</span></aside>
    </main>
    <footer id="site-footer">
      <p>Copyright City Council</p>
      <span class="live-clock" onclick="evil()">Updated 10:05 UTC</span>
    </footer>
  </body>
</html>"#;

    const DIFF: &str = "@@ -10,1 +10,1 @@\n-Spring Sale 10% off\n+Summer Sale 20% off\n@@ -15,1 +15,1 @@\n-Updated 10:00 UTC\n+Updated 10:05 UTC\n";

    #[test]
    fn outline_trims_to_changed_regions_and_strips_unsafe_attrs() {
        let out =
            build_dom_outline(Some(BEFORE), AFTER, DIFF, &HtmlLimits::default(), 4_000).unwrap();
        assert!(out.changed_elements >= 2, "{}", out.outline);
        assert!(
            out.outline.contains("class=\"live-clock\""),
            "{}",
            out.outline
        );
        assert!(
            out.outline.contains("data-testid=\"ad-slot\""),
            "{}",
            out.outline
        );
        assert!(out.outline.contains("[changed]"), "{}", out.outline);
        assert!(out.outline.contains("unchanged sibling"), "{}", out.outline);
        // Unchanged header and unsafe attributes must not appear.
        assert!(!out.outline.contains("top-nav"), "{}", out.outline);
        assert!(!out.outline.contains("secret=123"), "{}", out.outline);
        assert!(!out.outline.contains("onclick"), "{}", out.outline);
    }

    #[test]
    fn outline_trims_single_line_minified_html() {
        let before = "<html><body><header id=\"nav\"><a href=\"/a?tok=secret123\">Nav</a></header>\
            <main id=\"main\"><h1>Council</h1><p>Rates due quarterly.</p></main>\
            <footer><span class=\"clock\">10:00 UTC</span></footer></body></html>";
        let after = "<html><body><header id=\"nav\"><a href=\"/a?tok=secret123\">Nav</a></header>\
            <main id=\"main\"><h1>Council</h1><p>Rates due quarterly.</p></main>\
            <footer><span class=\"clock\">10:05 UTC</span></footer></body></html>";
        let diff = format!("@@ -1 +1 @@\n-{before}\n+{after}\n");
        let out =
            build_dom_outline(Some(before), after, &diff, &HtmlLimits::default(), 4_000).unwrap();
        assert_eq!(out.changed_elements, 1, "{}", out.outline);
        assert!(out.outline.contains("class=\"clock\""), "{}", out.outline);
        assert!(!out.outline.contains("id=\"nav\""), "{}", out.outline);
        assert!(!out.outline.contains("id=\"main\""), "{}", out.outline);
        assert!(!out.outline.contains("secret123"), "{}", out.outline);
    }

    #[test]
    fn validation_keeps_narrow_selectors_and_drops_empty_broad_and_existing() {
        let doc = html::parse(AFTER, &HtmlLimits::default()).unwrap();
        let candidates = vec![
            SelectorSuggestion {
                selector: ".live-clock".into(),
                reason: "Clock updates every few minutes".into(),
            },
            SelectorSuggestion {
                selector: "[data-testid=\"ad-slot\"]".into(),
                reason: "Rotating promotional banner".into(),
            },
            // Matches nothing
            SelectorSuggestion {
                selector: ".does-not-exist".into(),
                reason: "Ghost element".into(),
            },
            // Matches root element
            SelectorSuggestion {
                selector: "body".into(),
                reason: "Whole body".into(),
            },
            // Matches most of the page text (>50%)
            SelectorSuggestion {
                selector: "#content".into(),
                reason: "Main content area".into(),
            },
            // Matches all elements
            SelectorSuggestion {
                selector: "*".into(),
                reason: "Everything".into(),
            },
            // Invalid CSS / unsupported :has() / XPath
            SelectorSuggestion {
                selector: "div:has(span)".into(),
                reason: "Has pseudo".into(),
            },
            SelectorSuggestion {
                selector: "//span".into(),
                reason: "XPath".into(),
            },
            SelectorSuggestion {
                selector: "div[".into(),
                reason: "Broken syntax".into(),
            },
            // Already ignored on the watch
            SelectorSuggestion {
                selector: ".promo-banner".into(),
                reason: "Already ignored".into(),
            },
            // Duplicate of first
            SelectorSuggestion {
                selector: ".live-clock".into(),
                reason: "Duplicate".into(),
            },
        ];

        let report = validate_suggestions(&doc, candidates, &[".promo-banner".into()]);
        assert_eq!(report.suggestions.len(), 2, "{report:?}");
        assert_eq!(report.dropped, 9);
        assert_eq!(report.suggestions[0].selector, ".live-clock");
        assert_eq!(report.suggestions[0].match_count, 1);
        assert_eq!(report.suggestions[0].preview, "Updated 10:05 UTC");
        assert_eq!(report.suggestions[1].selector, "[data-testid=\"ad-slot\"]");
        assert_eq!(report.suggestions[1].match_count, 1);
        assert_eq!(report.suggestions[1].preview, "Summer Sale 20% off");
    }

    #[test]
    fn validation_drops_selector_matching_majority_of_elements() {
        let html = "<html><body><div class=\"item\">a</div><div class=\"item\">b</div><div class=\"item\">c</div><span>d</span></body></html>";
        let doc = html::parse(html, &HtmlLimits::default()).unwrap();
        let report = validate_suggestions(
            &doc,
            vec![
                SelectorSuggestion {
                    selector: ".item".into(),
                    reason: "Too broad".into(),
                },
                SelectorSuggestion {
                    selector: "span".into(),
                    reason: "Narrow".into(),
                },
            ],
            &[],
        );
        assert_eq!(report.suggestions.len(), 1);
        assert_eq!(report.suggestions[0].selector, "span");
        assert_eq!(report.dropped, 1);
    }
}
