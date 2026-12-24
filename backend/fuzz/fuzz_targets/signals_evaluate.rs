#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use lookout::html::HtmlLimits;
use lookout::signals::{self, Comparison, Config, Document, Meta, Overrides};
use lookout::visual::DEFAULT_VISUAL_THRESHOLD_PCT;
use url::Url;

static DEFAULT_CONFIG: LazyLock<Config> = LazyLock::new(Config::default);
static PAGE_URL: LazyLock<Url> =
    LazyLock::new(|| Url::parse("https://www.example.com/news/").expect("static URL"));
static ALT_URL: LazyLock<Url> =
    LazyLock::new(|| Url::parse("https://other.example.net/").expect("static URL"));

// Fuzz every defacement signal rule, document parsing, phrase folding and
// severity scoring on untrusted before/after pairs.
//
// Input layout: optional NUL-separated `[before_html, after_html, extra]`.
// When no NUL byte is present the input is split at its midpoint so plain
// HTML seeds also exercise cross-document comparison.
fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }

    let flags = data[0];
    let text = String::from_utf8_lossy(&data[1..]);
    let mut parts = text.splitn(3, '\0');
    let first = parts.next().unwrap_or_default();
    let (before_body, after_body, extra) = match (parts.next(), parts.next()) {
        (Some(after), Some(extra)) => (first, after, extra),
        (Some(after), None) => (first, after, ""),
        (None, _) => {
            let mid = first.floor_char_boundary(first.len() / 2);
            (&first[..mid], &first[mid..], "")
        }
    };

    let limits = HtmlLimits {
        max_bytes: 128 * 1024,
        max_depth: 128,
        max_nodes: 15_000,
    };
    let content_type = match flags & 0b11 {
        0 => Some("text/html; charset=utf-8"),
        1 => Some("application/xhtml+xml"),
        2 => None,
        _ => Some("text/plain"),
    };

    let before = Document::new(before_body, content_type, &limits);
    let after = Document::new(after_body, content_type, &limits);
    let overrides = Overrides::new();
    let allowlist: Vec<String> = extra
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(4)
        .map(str::to_owned)
        .collect();

    let after_url = if (flags & 0b100) != 0 {
        Some(&*ALT_URL)
    } else {
        Some(&*PAGE_URL)
    };
    let (before_status, status) = if (flags & 0b1000) != 0 {
        (Some(200), Some(503))
    } else {
        (Some(200), Some(200))
    };
    // Bit 4 supplies a screenshot diff; bits 5 to 7 scale it over 0..=100%.
    let visual_change_pct = ((flags & 0b1_0000) != 0).then(|| f32::from(flags >> 5) * 100.0 / 7.0);

    let meta = Meta {
        url: after_url,
        overrides: &overrides,
        before_url: Some(&*PAGE_URL),
        watch_url: Some(&*PAGE_URL),
        before_status,
        status,
        script_allowlist: &allowlist,
        compared_to: Comparison::Previous,
        visual_change_pct,
        visual_threshold_pct: DEFAULT_VISUAL_THRESHOLD_PCT,
    };

    let found = signals::evaluate(&before, &after, &meta, &DEFAULT_CONFIG);
    let severity = signals::overall_severity(&found);
    // Overall severity must never be below the worst individual signal.
    if let Some(worst) = found.iter().map(|s| s.severity).max() {
        assert!(severity >= worst);
    }

    let baseline_meta = Meta {
        compared_to: Comparison::Baseline,
        ..meta
    };
    let baseline = signals::evaluate(&before, &after, &baseline_meta, &DEFAULT_CONFIG);
    let merged = signals::merge_baseline(found, baseline);
    let _ = signals::overall_severity(&merged);
    let _ = signals::fold(after_body);

    if !extra.is_empty() && extra.len() <= 1024 {
        let custom = DEFAULT_CONFIG.clone().with_extra_phrases(extra);
        let _ = signals::evaluate(&before, &after, &meta, &custom);
    }
});
