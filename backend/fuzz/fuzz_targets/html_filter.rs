#![no_main]

use libfuzzer_sys::fuzz_target;
use lookout::filter::{self, Filters};
use lookout::html::HtmlLimits;

// Fuzz CSS/XPath selector parsing and HTML filter application.
//
// Input layout: NUL-separated fields `[include, exclude, ignore, html]`.
// Inputs with fewer fields fall back cleanly so raw HTML or selector strings
// are valid seeds as well.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let mut parts = text.splitn(4, '\0');
    let first = parts.next().unwrap_or_default();
    let second = parts.next();
    let third = parts.next();
    let fourth = parts.next();

    let (include, exclude, ignore, body) = match (second, third, fourth) {
        (Some(exc), Some(ign), Some(html)) => (first, exc, ign, html),
        (Some(exc), Some(html), None) => (first, exc, "", html),
        (Some(html), None, None) => (first, "", "", html),
        _ => ("", "", "", first),
    };

    let _ = filter::parse_selector(include);
    let _ = filter::parse_selector(exclude);
    let _ = filter::parse_selector(ignore);

    let inc_vec: Vec<String> = include
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(4)
        .map(str::to_owned)
        .collect();
    let exc_vec: Vec<String> = exclude
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(4)
        .map(str::to_owned)
        .collect();
    let ign_vec: Vec<String> = ignore
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(4)
        .map(str::to_owned)
        .collect();

    let filters = Filters {
        include: &inc_vec,
        exclude: &exc_vec,
        ignore: &ign_vec,
    };
    let limits = HtmlLimits {
        max_bytes: 128 * 1024,
        max_depth: 128,
        max_nodes: 15_000,
    };

    let _ = filter::apply(body, Some("text/html"), &filters, &limits);
    let _ = filter::apply(body, None, &filters, &limits);
});
