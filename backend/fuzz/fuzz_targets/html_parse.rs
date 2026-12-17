#![no_main]

use libfuzzer_sys::fuzz_target;
use lookout::content;
use lookout::html::{self, HtmlLimits};

// Fuzz HTML parsing, depth/node guards, visible text extraction,
// serialisation and line normalisation on untrusted input.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let limits = HtmlLimits {
        max_bytes: 256 * 1024,
        max_depth: 128,
        max_nodes: 20_000,
    };

    let _ = html::is_html(None, &text);
    let _ = html::is_html(Some("text/html; charset=utf-8"), &text);
    let _ = html::collapse_whitespace(&text);
    let _ = html::excerpt(&text, 64);

    if let Ok(doc) = html::parse(&text, &limits) {
        let depth = html::max_depth(&doc);
        assert!(
            depth <= limits.max_depth,
            "parsed HTML depth {depth} exceeded limit {}",
            limits.max_depth
        );
        let visible = html::visible_text(doc.tree.root());
        let normalised = content::normalise(&visible);
        // Normalising twice must be idempotent.
        assert_eq!(content::normalise(&normalised), normalised);
        let _ = doc.html();
    }
});
