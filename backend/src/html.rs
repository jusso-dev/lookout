//! Parse untrusted HTML with limits on input size, tree depth and node count.
//!
//! html5ever never fails on malformed markup, but some inputs are expensive:
//! deeply nested elements make tree building quadratic (100,000 nested
//! `<div>`s take seconds). So input is fed in chunks and the tree is checked
//! between chunks, stopping as soon as a limit is passed. Everything that
//! walks the tree afterwards (ego-tree traversal, serialisation) is
//! iterative, so a deep tree cannot overflow the stack either.

use ego_tree::NodeRef;
use ego_tree::iter::Edge;
use html5ever::tendril::{StrTendril, TendrilSink};
use scraper::{Html, HtmlTreeSink, Node};

/// Bytes fed to the parser between limit checks. Small enough that one
/// chunk cannot add much work past a limit.
const CHUNK: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HtmlLimits {
    pub max_bytes: usize,
    pub max_depth: usize,
    pub max_nodes: usize,
}

impl Default for HtmlLimits {
    fn default() -> Self {
        Self {
            max_bytes: 8 * 1024 * 1024,
            max_depth: 512,
            max_nodes: 200_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HtmlError {
    #[error("HTML is {bytes} bytes, over the {max} byte limit")]
    TooLarge { bytes: usize, max: usize },
    #[error("HTML is nested more than {max} elements deep")]
    TooDeep { max: usize },
    #[error("HTML has more than {max} nodes")]
    TooManyNodes { max: usize },
}

/// Parse a document, or fail if it passes a limit.
pub fn parse(input: &str, limits: &HtmlLimits) -> Result<Html, HtmlError> {
    if input.len() > limits.max_bytes {
        return Err(HtmlError::TooLarge {
            bytes: input.len(),
            max: limits.max_bytes,
        });
    }
    let mut parser =
        html5ever::parse_document(HtmlTreeSink::new(Html::new_document()), Default::default());
    let mut rest = input;
    let mut checked = 0;
    while !rest.is_empty() {
        // CHUNK is far longer than one char, so this always makes progress.
        let (chunk, tail) = rest.split_at(rest.floor_char_boundary(CHUNK.min(rest.len())));
        rest = tail;
        parser.process(StrTendril::from_slice(chunk));
        let html = parser.tokenizer.sink.sink.0.borrow();
        let nodes = html.tree.nodes();
        if nodes.len() > limits.max_nodes {
            return Err(HtmlError::TooManyNodes {
                max: limits.max_nodes,
            });
        }
        // Check the depth of every node added by this chunk. Each walk stops
        // just past the limit, so the total work is bounded by
        // max_nodes * max_depth.
        if nodes
            .skip(checked)
            .any(|n| n.ancestors().take(limits.max_depth + 1).count() > limits.max_depth)
        {
            return Err(HtmlError::TooDeep {
                max: limits.max_depth,
            });
        }
        checked = html.tree.nodes().len();
    }
    let html = parser.finish();
    if max_depth(&html) > limits.max_depth {
        return Err(HtmlError::TooDeep {
            max: limits.max_depth,
        });
    }
    Ok(html)
}

/// Deepest element nesting in the tree (the document node is depth 0).
pub fn max_depth(html: &Html) -> usize {
    let (mut depth, mut max) = (0usize, 0usize);
    for edge in html.tree.root().traverse() {
        match edge {
            Edge::Open(_) => {
                max = max.max(depth);
                depth += 1;
            }
            Edge::Close(_) => depth -= 1,
        }
    }
    max
}

/// Whether a body should be treated as HTML: an HTML content type, or no
/// content type and markup-looking text.
pub fn is_html(content_type: Option<&str>, text: &str) -> bool {
    match content_type {
        Some(ct) => {
            let mime = ct.split(';').next().unwrap_or_default().trim();
            mime.eq_ignore_ascii_case("text/html")
                || mime.eq_ignore_ascii_case("application/xhtml+xml")
        }
        None => text.trim_start().starts_with('<'),
    }
}

/// Text a visitor would read under `root`: text outside `script`, `style`,
/// `noscript` and `template`, one line per block element, whitespace
/// collapsed. Includes the title. Markup inside a word does not split it,
/// so `hac<b>ked</b>` reads as `hacked`.
pub fn visible_text(root: NodeRef<'_, Node>) -> String {
    let mut text = TextBuf::default();
    let mut hidden = 0usize;
    for edge in root.traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Element(e) if is_hidden(e.name()) => hidden += 1,
                Node::Element(e) if is_block(e.name()) => text.line_break(),
                Node::Text(t) if hidden == 0 => text.push(&t.text),
                _ => {}
            },
            Edge::Close(node) => match node.value() {
                Node::Element(e) if is_hidden(e.name()) => hidden -= 1,
                Node::Element(e) if is_block(e.name()) => text.line_break(),
                _ => {}
            },
        }
    }
    let len = text.out.trim_end().len();
    text.out.truncate(len);
    text.out
}

fn is_hidden(name: &str) -> bool {
    matches!(name, "script" | "style" | "noscript" | "template")
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "br"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "td"
            | "th"
            | "title"
            | "tr"
            | "ul"
    )
}

#[derive(Default)]
struct TextBuf {
    out: String,
    space: bool,
}

impl TextBuf {
    fn push(&mut self, text: &str) {
        if text.starts_with(char::is_whitespace) {
            self.space = true;
        }
        for (i, word) in text.split_whitespace().enumerate() {
            if (i > 0 || self.space) && !self.out.is_empty() && !self.out.ends_with('\n') {
                self.out.push(' ');
            }
            self.out.push_str(word);
            self.space = false;
        }
        if text.ends_with(char::is_whitespace) {
            self.space = true;
        }
    }

    fn line_break(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.space = false;
    }
}

/// Collapse runs of whitespace to one space and trim.
pub fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Shorten `text` to at most `max` characters for messages, adding an ellipsis.
pub fn excerpt(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        None => text.to_owned(),
        Some((end, _)) => format!("{}…", &text[..end]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn limits(max_depth: usize, max_nodes: usize) -> HtmlLimits {
        HtmlLimits {
            max_bytes: 16 * 1024 * 1024,
            max_depth,
            max_nodes,
        }
    }

    #[test]
    fn parses_ordinary_pages() {
        let html = parse(
            "<!doctype html><title>Hi</title><p>One<p>Two <b>bold</b>",
            &HtmlLimits::default(),
        )
        .unwrap();
        assert_eq!(visible_text(html.tree.root()), "Hi\nOne\nTwo bold");
        assert!(max_depth(&html) >= 3);
    }

    #[test]
    fn size_limit() {
        let err = parse(
            &"a".repeat(2048),
            &HtmlLimits {
                max_bytes: 1024,
                ..HtmlLimits::default()
            },
        )
        .unwrap_err();
        assert_eq!(
            err,
            HtmlError::TooLarge {
                bytes: 2048,
                max: 1024
            }
        );
    }

    #[test]
    fn depth_limit_stops_deep_nesting_quickly() {
        // Unlimited, this input takes html5ever around ten seconds.
        let deep = "<div>".repeat(100_000);
        let started = Instant::now();
        let err = parse(&deep, &limits(512, 1_000_000)).unwrap_err();
        assert_eq!(err, HtmlError::TooDeep { max: 512 });
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );

        // Just under the limit is fine (html, body, then the divs).
        let ok = "<div>".repeat(500);
        assert!(parse(&ok, &limits(512, 1_000_000)).is_ok());
    }

    #[test]
    fn depth_limit_sees_nodes_hidden_behind_shallow_ones() {
        // A comment after </body> lands near the root, so it is the newest
        // node in each chunk while the divs keep nesting deeper.
        let sneaky = "<div>".repeat(1_000) + "</body><!---->";
        let started = Instant::now();
        let err = parse(&sneaky.repeat(100), &limits(512, 1_000_000)).unwrap_err();
        assert_eq!(err, HtmlError::TooDeep { max: 512 });
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn depth_limit_catches_nesting_in_the_final_chunk() {
        let small = "<span>".repeat(100);
        assert_eq!(
            parse(&small, &limits(50, 1_000_000)).unwrap_err(),
            HtmlError::TooDeep { max: 50 }
        );
    }

    #[test]
    fn node_limit() {
        let wide = "<p>x".repeat(10_000);
        assert_eq!(
            parse(&wide, &limits(512, 5_000)).unwrap_err(),
            HtmlError::TooManyNodes { max: 5_000 }
        );
        assert!(parse(&wide, &limits(512, 50_000)).is_ok());
    }

    #[test]
    fn malformed_input_never_panics() {
        let cases = [
            "",
            "<",
            "<<<<>>>>",
            "</p></div></html>",
            "<html><html><body><body>",
            "<table><td><tr><th><caption><colgroup><col>x",
            "<b><i><u><s>overlap</b></i></u></s>",
            "<a><a><a><a>nested links",
            "<svg><foreignObject><math><mi><svg><desc><p>",
            "<template><template><td></template>",
            "<script><!--<script></script>",
            "<select><option><optgroup><select>",
            "<frameset><frame><noframes>",
            "<!DOCTYPE><!--><!---->",
            "<p \u{0}=\u{0}>\u{0}</p>",
            "<div title='unterminated>",
            "&#0;&#xD800;&#x110000;&notanentity;&amp",
            "\u{feff}\u{fffd}\u{200b}<p>bom",
            "<isindex><keygen><menuitem><plaintext><p>",
        ];
        for case in cases {
            let html = parse(case, &HtmlLimits::default()).unwrap();
            let _ = visible_text(html.tree.root());
            let _ = html.html();
        }
        // Repeated awkward constructs, each well past one chunk.
        for unit in [
            "<b><p>",
            "<table><tr><td>",
            "<a href=x>",
            "<li><ul>",
            "<svg><g>",
        ] {
            let input = unit.repeat(20_000);
            let started = Instant::now();
            let _ = parse(&input, &HtmlLimits::default());
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "{unit}: {:?}",
                started.elapsed()
            );
        }
    }

    #[test]
    fn multibyte_text_across_chunk_boundaries() {
        let text = "é".repeat(CHUNK * 2 + 1);
        let html = parse(&format!("<p>{text}</p>"), &HtmlLimits::default()).unwrap();
        assert_eq!(visible_text(html.tree.root()), text);
    }

    #[test]
    fn visible_text_skips_code_and_collapses_whitespace() {
        let html = parse(
            "<title> A  title </title><style>p{}</style><script>var x</script>\
             <noscript>enable js</noscript><p>Hello\n\n  world</p><template>t</template>",
            &HtmlLimits::default(),
        )
        .unwrap();
        assert_eq!(visible_text(html.tree.root()), "A title\nHello world");
    }

    #[test]
    fn inline_markup_does_not_split_words() {
        let html = parse(
            "<p>hac<b>ked</b> <i>by</i>\u{a0}x</p><div>a</div>b<br>c",
            &HtmlLimits::default(),
        )
        .unwrap();
        assert_eq!(visible_text(html.tree.root()), "hacked by x\na\nb\nc");
    }

    #[test]
    fn html_detection() {
        assert!(is_html(Some("text/html; charset=utf-8"), ""));
        assert!(is_html(Some("application/xhtml+xml"), ""));
        assert!(!is_html(Some("application/json"), "<p>"));
        assert!(!is_html(Some("text/plain"), "<p>"));
        assert!(is_html(None, "  <!doctype html>"));
        assert!(!is_html(None, "{\"a\":1}"));
    }

    #[test]
    fn helpers() {
        assert_eq!(excerpt("abcdef", 3), "abc…");
        assert_eq!(excerpt("abc", 3), "abc");
        assert_eq!(collapse_whitespace("  a \n b  "), "a b");
    }
}
