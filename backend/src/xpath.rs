//! XPath 1.0 selectors over an already parsed HTML page.
//!
//! The page is parsed once by html5ever (with the limits in
//! [`crate::html`]) and copied into an in-memory `sxd-document` tree, so no
//! XML parser ever runs: there are no DTDs, entities or external resources
//! to resolve, and evaluation never touches the network.
//!
//! Expressions are limited to a safe subset (see [`parse`]) so a selector
//! cannot make evaluation quadratic in the size of the page.

use std::collections::HashMap;

use ego_tree::NodeId;
use scraper::{Html, Node};
use sxd_document::Package;
use sxd_document::dom::{Document, Element};
use sxd_xpath::nodeset::Node as XNode;
use sxd_xpath::{Context, Factory, Value, XPath};

/// Longest expression accepted, in characters.
pub const MAX_LEN: usize = 500;

/// Axes that scan many nodes from every candidate: a predicate using one
/// makes evaluation quadratic (`//div[following-sibling::div]`).
const SLOW_AXES: &[&str] = &[
    "following",
    "following-sibling",
    "preceding",
    "preceding-sibling",
    "ancestor",
    "ancestor-or-self",
    "descendant",
    "descendant-or-self",
];

/// Compile an XPath expression, refusing the constructs that make
/// evaluation slow on large pages: paths inside predicates (`//a[.//b]`,
/// `//a[count(//b) > 1]`), which run once per candidate node, and the
/// `following`, `preceding` and other scanning axes. Namespace prefixes are
/// refused too: the copied page has no namespaces, so they could never match,
/// and `sxd-xpath` panics on a prefix it does not know. Anything inside string
/// literals is ignored by these checks.
pub fn parse(expression: &str) -> Result<XPath, String> {
    let expr = expression.trim();
    if expr.is_empty() {
        return Err("is an empty XPath expression".into());
    }
    if expr.chars().count() > MAX_LEN {
        return Err(format!("is longer than {MAX_LEN} characters"));
    }
    if let Some(axis) = slow_axis(expr) {
        return Err(format!(
            "uses the {axis}:: axis, which is not supported (use // paths instead)"
        ));
    }
    if has_nested_path(expr) {
        return Err("uses a path inside a predicate, which is not supported".into());
    }
    if has_namespace_prefix(expr) {
        return Err(
            "uses a namespace prefix, which is not supported (use the name without it)".into(),
        );
    }
    Factory::new()
        .build(expr)
        .map_err(|e| format!("is not a valid XPath expression ({e})"))?
        .ok_or_else(|| "is an empty XPath expression".into())
}

/// `expr` with string literals blanked out.
fn unquoted(expr: &str) -> String {
    let mut quote = None;
    expr.chars()
        .map(|c| match (quote, c) {
            (Some(q), c) if c == q => {
                quote = None;
                ' '
            }
            (Some(_), _) => ' ',
            (None, '\'' | '"') => {
                quote = Some(c);
                ' '
            }
            (None, c) => c,
        })
        .collect()
}

/// The first scanning axis used outside string literals.
fn slow_axis(expr: &str) -> Option<&'static str> {
    let code = unquoted(expr);
    let mut found = None;
    for (i, _) in code.match_indices("::") {
        let name: String = code[..i]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if let Some(axis) = SLOW_AXES.iter().find(|a| **a == name) {
            found = Some(*axis);
            break;
        }
    }
    found
}

/// A `/` inside `[...]`, outside string literals.
fn has_nested_path(expr: &str) -> bool {
    let mut depth = 0i32;
    let mut quote = None;
    for c in expr.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '[') => depth += 1,
            (None, ']') => depth -= 1,
            (None, '/') if depth > 0 => return true,
            _ => {}
        }
    }
    false
}

/// A `prefix:name` outside string literals: any `:` that is not part of the
/// `::` after an axis.
fn has_namespace_prefix(expr: &str) -> bool {
    unquoted(expr).replace("::", " ").contains(':')
}

/// Evaluate `xpaths` against `html`, returning the matched elements of each
/// in document order. Text and attribute results select their element.
#[expect(
    clippy::mutable_key_type,
    reason = "sxd elements hash by node identity, which never changes"
)]
pub fn select(html: &Html, xpaths: &[&XPath]) -> Result<Vec<Vec<NodeId>>, String> {
    let package = Package::new();
    let doc = package.as_document();
    let ids = copy_tree(html, doc);
    let context = Context::new();
    xpaths
        .iter()
        .map(|xpath| {
            let value = xpath
                .evaluate(&context, doc.root())
                .map_err(|e| format!("could not be evaluated ({e})"))?;
            let Value::Nodeset(nodes) = value else {
                return Err("must select nodes, not a number, string or boolean".into());
            };
            let mut out: Vec<NodeId> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for node in nodes.document_order() {
                let element = match node {
                    XNode::Element(e) => Some(e),
                    XNode::Text(t) => t.parent(),
                    XNode::Attribute(a) => a.parent(),
                    _ => None,
                };
                if let Some(id) = element.and_then(|e| ids.get(&e))
                    && seen.insert(*id)
                {
                    out.push(*id);
                }
            }
            Ok(out)
        })
        .collect()
}

/// Copy elements, attributes and text into `doc`, remembering which page
/// node each element came from.
#[expect(
    clippy::mutable_key_type,
    reason = "sxd elements hash by node identity, which never changes"
)]
fn copy_tree<'d>(html: &Html, doc: Document<'d>) -> HashMap<Element<'d>, NodeId> {
    let mut ids = HashMap::new();
    let Some(root) = html.root_element().parent() else {
        return ids;
    };
    // (page node, sxd parent) pairs still to visit.
    let mut stack: Vec<(ego_tree::NodeRef<'_, Node>, Option<Element<'d>>)> =
        root.children().rev().map(|c| (c, None)).collect();
    while let Some((node, parent)) = stack.pop() {
        match node.value() {
            Node::Element(el) => {
                let element = doc.create_element(el.name());
                for (name, value) in el.attrs() {
                    if is_xml_name(name) {
                        element.set_attribute_value(name, value);
                    }
                }
                match parent {
                    Some(p) => p.append_child(element),
                    None => doc.root().append_child(element),
                }
                ids.insert(element, node.id());
                stack.extend(node.children().rev().map(|c| (c, Some(element))));
            }
            Node::Text(text) => {
                if let Some(p) = parent {
                    p.append_child(doc.create_text(text));
                }
            }
            _ => {}
        }
    }
    ids
}

/// Attribute names XPath can address; others (for example `@click` from
/// some frameworks) are dropped from the copy.
fn is_xml_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(page: &str, expr: &str) -> Vec<String> {
        let html = Html::parse_document(page);
        let xpath = parse(expr).unwrap();
        select(&html, &[&xpath])
            .unwrap()
            .remove(0)
            .into_iter()
            .map(|id| {
                scraper::ElementRef::wrap(html.tree.get(id).unwrap())
                    .unwrap()
                    .html()
            })
            .collect()
    }

    #[test]
    fn selects_elements_text_and_attributes() {
        let page = "<html><body><main><h1 id=t>News</h1><p class=a>One</p>\
                    <p class=b>Two</p></main><footer>F</footer></body></html>";
        assert_eq!(run(page, "//p[@class='b']"), ["<p class=\"b\">Two</p>"]);
        assert_eq!(run(page, "//main/p").len(), 2);
        assert_eq!(run(page, "//h1/text()"), ["<h1 id=\"t\">News</h1>"]);
        assert_eq!(run(page, "//h1/@id"), ["<h1 id=\"t\">News</h1>"]);
        assert_eq!(run(page, "(//p)[1]"), ["<p class=\"a\">One</p>"]);
        assert_eq!(run(page, "//p[contains(., 'Tw')] | //footer").len(), 2);
        // An element selected through its text and directly counts once.
        assert_eq!(run("<p>a<b>x</b>c</p>", "//p/text() | //b").len(), 2);
        assert!(run(page, "//nav").is_empty());
    }

    #[test]
    fn non_node_results_are_errors() {
        let html = Html::parse_document("<p>x</p>");
        let xpath = parse("count(//p)").unwrap();
        assert!(
            select(&html, &[&xpath])
                .unwrap_err()
                .contains("must select nodes")
        );
    }

    #[test]
    fn slow_and_invalid_expressions_are_refused() {
        for (bad, msg) in [
            ("//a[//b]", "inside a predicate"),
            ("//a[count(//b) > 1]", "inside a predicate"),
            ("//a/following::b", "following"),
            ("//div[following-sibling::div]", "following-sibling"),
            ("//p/ancestor::div", "ancestor"),
            ("//svg:path", "namespace prefix"),
            ("//svg:*", "namespace prefix"),
            ("//a[@xlink:href='/x']", "namespace prefix"),
            ("//child::svg:path", "namespace prefix"),
            ("//a[", "not a valid"),
            ("", "empty"),
        ] {
            let err = parse(bad).unwrap_err();
            assert!(err.contains(msg), "{bad}: {err}");
        }
        // Slashes and axis names inside string literals are fine.
        assert!(parse("//a[@href='/x/y']").is_ok());
        assert!(parse("//a[@title='preceding::']").is_ok());
        assert!(parse("//a[@href='https://example.com']").is_ok());
        assert!(parse("//p/parent::div | //b/child::i").is_ok());
        assert!(parse("//div[@class='x']/p[2]").is_ok());
    }

    #[test]
    fn svg_elements_are_selected_without_a_prefix() {
        let page = "<svg><path d=M0></path></svg>";
        assert_eq!(run(page, "//svg/path"), ["<path d=\"M0\"></path>"]);
    }

    #[test]
    fn doctype_and_entities_are_inert() {
        // An XXE payload: html5ever treats the DOCTYPE as a plain token and
        // never fetches or expands the entity.
        let page = "<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]>\
                    <html><body><p>&e;</p></body></html>";
        let got = run(page, "//p");
        assert_eq!(got, ["<p>&amp;e;</p>"]);
    }
}
