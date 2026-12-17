//! RSS 2.0, RSS 1.0 (RDF) and Atom 1.0 feed extraction mode (#210).
//!
//! Extracts items from a feed and renders a deterministic, line-per-item
//! representation keyed by stable `id` (`<guid>` in RSS, `<id>` in Atom),
//! falling back to `<link>` and finally to a deterministic content hash when
//! both are missing. Reordering items, changing raw XML formatting, or
//! updating feed-level timestamps produces no diff; adding, removing or
//! editing items produces a clean item diff.

use std::collections::BTreeMap;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use sha2::{Digest, Sha256};

/// Most items extracted from a single feed.
pub const MAX_FEED_ITEMS: usize = 5_000;
/// Maximum XML nesting depth accepted.
pub const MAX_FEED_DEPTH: usize = 64;
/// Maximum summary excerpt length used when an item lacks both title and id/link.
const MAX_SUMMARY_EXCERPT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FeedError {
    #[error("feed is not valid XML: {0}")]
    Xml(String),
    #[error("feed must not contain a DOCTYPE")]
    DocType,
    #[error("feed XML is nested more than {MAX_FEED_DEPTH} levels deep")]
    TooDeep,
    #[error("document is not a recognised RSS or Atom feed")]
    NotAFeed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedItem {
    /// Stable identifier: `<guid>` / `<id>`, or `<link>`, or `hash:<hex>`.
    pub key: String,
    pub title: String,
    pub link: Option<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedKind {
    Rss,
    Atom,
}

#[derive(Debug, Default)]
struct RawItem {
    id: Option<String>,
    link: Option<String>,
    link_is_alternate: bool,
    title: Option<String>,
    summary: Option<String>,
}

/// Parse an RSS 2.0, RSS 1.0 (RDF) or Atom 1.0 feed into deduplicated,
/// canonically sorted [`FeedItem`]s.
pub fn parse(xml: &str) -> Result<Vec<FeedItem>, FeedError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut depth = 0usize;
    let mut kind: Option<FeedKind> = None;
    let mut in_item_depth: Option<usize> = None;
    let mut current_field: Option<&'static str> = None;
    let mut field_buf = String::new();
    let mut current: Option<RawItem> = None;
    let mut raw_items: Vec<RawItem> = Vec::new();

    loop {
        let event = reader
            .read_event()
            .map_err(|e| FeedError::Xml(e.to_string()))?;
        match event {
            Event::DocType(_) => return Err(FeedError::DocType),
            Event::Start(ref e) => {
                depth += 1;
                if depth > MAX_FEED_DEPTH {
                    return Err(FeedError::TooDeep);
                }
                let name = e.name();
                let local = local_name(name.as_ref());
                if kind.is_none() && depth == 1 {
                    kind = match local {
                        "rss" | "RDF" => Some(FeedKind::Rss),
                        "feed" => Some(FeedKind::Atom),
                        _ => return Err(FeedError::NotAFeed),
                    };
                } else if let Some(feed_kind) = kind {
                    if in_item_depth.is_none() {
                        let is_item = match feed_kind {
                            FeedKind::Rss => local == "item",
                            FeedKind::Atom => local == "entry",
                        };
                        if is_item && raw_items.len() < MAX_FEED_ITEMS {
                            in_item_depth = Some(depth);
                            current = Some(RawItem::default());
                        }
                    } else if Some(depth) == in_item_depth.map(|d| d + 1) {
                        match (feed_kind, local) {
                            (FeedKind::Rss, "guid") | (FeedKind::Atom, "id") => {
                                current_field = Some("id");
                                field_buf.clear();
                            }
                            (FeedKind::Rss, "link") => {
                                current_field = Some("link");
                                field_buf.clear();
                            }
                            (FeedKind::Atom, "link") => {
                                if let Some(item) = current.as_mut() {
                                    apply_atom_link(item, e);
                                }
                                current_field = Some("atom_link_text");
                                field_buf.clear();
                            }
                            (_, "title") => {
                                current_field = Some("title");
                                field_buf.clear();
                            }
                            (FeedKind::Rss, "description")
                            | (FeedKind::Atom, "summary")
                            | (FeedKind::Atom, "content") => {
                                current_field = Some("summary");
                                field_buf.clear();
                            }
                            _ => {}
                        }
                    }
                }
            }
            Event::Empty(ref e) => {
                let name = e.name();
                let local = local_name(name.as_ref());
                if kind.is_none() && depth == 0 {
                    kind = match local {
                        "rss" | "RDF" => Some(FeedKind::Rss),
                        "feed" => Some(FeedKind::Atom),
                        _ => return Err(FeedError::NotAFeed),
                    };
                } else if kind == Some(FeedKind::Atom)
                    && in_item_depth.is_some_and(|d| depth == d)
                    && local == "link"
                    && let Some(item) = current.as_mut()
                {
                    apply_atom_link(item, e);
                }
            }
            Event::Text(e) => {
                if current_field.is_some() {
                    field_buf.push_str(e.as_ref());
                }
            }
            Event::CData(e) => {
                if current_field.is_some() {
                    field_buf.push_str(e.as_ref());
                }
            }
            Event::GeneralRef(e) => {
                if current_field.is_some() {
                    let name: &str = e.as_ref();
                    match name {
                        "amp" => field_buf.push('&'),
                        "lt" => field_buf.push('<'),
                        "gt" => field_buf.push('>'),
                        "quot" => field_buf.push('"'),
                        "apos" => field_buf.push('\''),
                        other => {
                            if let Ok(Some(ch)) = e.resolve_char_ref() {
                                field_buf.push(ch);
                            } else {
                                field_buf.push('&');
                                field_buf.push_str(other);
                                field_buf.push(';');
                            }
                        }
                    }
                }
            }
            Event::End(_) => {
                if let Some(item_depth) = in_item_depth {
                    if depth == item_depth + 1
                        && let (Some(field), Some(item)) = (current_field.take(), current.as_mut())
                    {
                        let value = collapse(&field_buf);
                        if !value.is_empty() {
                            match field {
                                "id" => item.id = Some(value),
                                "link" | "atom_link_text" if item.link.is_none() => {
                                    item.link = Some(value);
                                }
                                "title" => item.title = Some(value),
                                "summary" if item.summary.is_none() => {
                                    item.summary = Some(value);
                                }
                                _ => {}
                            }
                        }
                        field_buf.clear();
                    } else if depth == item_depth {
                        if let Some(item) = current.take() {
                            raw_items.push(item);
                        }
                        in_item_depth = None;
                        current_field = None;
                        field_buf.clear();
                    }
                }
                depth = depth.saturating_sub(1);
            }
            Event::Eof => break,
            _ => {}
        }
    }

    if kind.is_none() {
        return Err(FeedError::NotAFeed);
    }

    // Resolve stable keys, deduplicate by key (first occurrence wins) and keep
    // canonical order via BTreeMap so feed reordering never causes diffs.
    let mut by_key: BTreeMap<String, FeedItem> = BTreeMap::new();
    for raw in raw_items {
        let title = raw.title.unwrap_or_default();
        let link = raw.link;
        let summary = raw.summary;
        let key = resolve_key(
            raw.id.as_deref(),
            link.as_deref(),
            &title,
            summary.as_deref(),
        );
        by_key.entry(key.clone()).or_insert(FeedItem {
            key,
            title,
            link,
            summary,
        });
    }
    Ok(by_key.into_values().collect())
}

/// Extract canonical text for diffing from an RSS or Atom feed.
pub fn extract(xml: &str) -> Result<String, FeedError> {
    let items = parse(xml)?;
    let mut out = String::new();
    for item in items {
        out.push_str(&format_item(&item));
        out.push('\n');
    }
    Ok(out)
}

fn format_item(item: &FeedItem) -> String {
    let mut parts = vec![item.key.as_str()];
    if !item.title.is_empty() {
        parts.push(item.title.as_str());
    }
    if let Some(link) = item.link.as_deref()
        && link != item.key
    {
        parts.push(link);
    }
    if parts.len() == 1
        && let Some(summary) = item.summary.as_deref()
    {
        let excerpt: String = summary.chars().take(MAX_SUMMARY_EXCERPT).collect();
        if !excerpt.is_empty() {
            return format!("{} | {excerpt}", item.key);
        }
    }
    parts.join(" | ")
}

fn resolve_key(id: Option<&str>, link: Option<&str>, title: &str, summary: Option<&str>) -> String {
    if let Some(id) = id.filter(|s| !s.is_empty()) {
        return id.to_owned();
    }
    if let Some(link) = link.filter(|s| !s.is_empty()) {
        return link.to_owned();
    }
    let mut hasher = Sha256::new();
    hasher.update(title.as_bytes());
    hasher.update(b"\0");
    if let Some(s) = summary {
        hasher.update(s.as_bytes());
    }
    let hex_digest = hex::encode(hasher.finalize());
    format!("hash:{}", &hex_digest[..16])
}

fn apply_atom_link(item: &mut RawItem, e: &BytesStart<'_>) {
    let mut href = None;
    let mut rel = None;
    for attr in e.attributes().flatten() {
        let key = local_name(attr.key.as_ref());
        let val = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .ok()
            .map(|v| collapse(&v));
        if key.eq_ignore_ascii_case("href") {
            href = val.filter(|s| !s.is_empty());
        } else if key.eq_ignore_ascii_case("rel") {
            rel = val;
        }
    }
    let Some(href) = href else {
        return;
    };
    let is_alternate = rel
        .as_deref()
        .is_none_or(|r| r.is_empty() || r.eq_ignore_ascii_case("alternate"));
    if item.link.is_none() || (is_alternate && !item.link_is_alternate) {
        item.link = Some(href);
        item.link_is_alternate = is_alternate;
    }
}

fn local_name(raw: &str) -> &str {
    raw.rsplit_once(':').map_or(raw, |(_, local)| local)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{content_hash, normalise, unified_diff};

    const RSS_BASE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>Example News</title>
    <lastBuildDate>Mon, 01 Jan 2026 00:00:00 GMT</lastBuildDate>
    <item>
      <guid>post-2</guid>
      <title>Second Post</title>
      <link>https://example.com/posts/2</link>
      <description>Summary two</description>
    </item>
    <item>
      <guid>post-1</guid>
      <title>First &amp; Best Post</title>
      <link>https://example.com/posts/1</link>
      <description><![CDATA[Summary one]]></description>
    </item>
  </channel>
</rss>"#;

    const ATOM_BASE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Example Atom</title>
  <updated>2026-01-01T00:00:00Z</updated>
  <entry>
    <id>urn:uuid:entry-a</id>
    <title>Release 1.0</title>
    <link rel="enclosure" href="https://example.com/download.tar.gz"/>
    <link rel="alternate" href="https://example.com/releases/1.0"/>
    <summary>Initial release</summary>
  </entry>
  <entry>
    <id>urn:uuid:entry-b</id>
    <title>Release 1.1</title>
    <link href="https://example.com/releases/1.1"/>
  </entry>
</feed>"#;

    #[test]
    fn rss_ignores_xml_noise_and_reordering_and_diffs_new_items() {
        let a = normalise(&extract(RSS_BASE).unwrap());
        // Reordered items, different build timestamp, extra whitespace/comments.
        let reordered = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>Example News</title>
    <!-- regenerated -->
    <lastBuildDate>Tue, 02 Jan 2026 12:34:56 GMT</lastBuildDate>
    <item>
      <guid>post-1</guid>
      <title>  First &amp; Best   Post  </title>
      <link>https://example.com/posts/1</link>
    </item>
    <item>
      <guid>post-2</guid>
      <title>Second Post</title>
      <link>https://example.com/posts/2</link>
    </item>
  </channel>
</rss>"#;
        let b = normalise(&extract(reordered).unwrap());
        assert_eq!(a, b);
        assert_eq!(content_hash(&a), content_hash(&b));

        // Adding a third item produces only one added line in the diff.
        let with_new = RSS_BASE.replace(
            "</channel>",
            "<item><guid>post-3</guid><title>Third Post</title><link>https://example.com/posts/3</link></item></channel>",
        );
        let c = normalise(&extract(&with_new).unwrap());
        let diff = unified_diff(&a, &c, "before", "after");
        assert_eq!((diff.added, diff.removed), (1, 0));
        assert!(
            diff.unified
                .contains("+post-3 | Third Post | https://example.com/posts/3")
        );
    }

    #[test]
    fn atom_prefers_alternate_link_and_diffs_cleanly() {
        let extracted = extract(ATOM_BASE).unwrap();
        assert!(
            extracted.contains("urn:uuid:entry-a | Release 1.0 | https://example.com/releases/1.0")
        );
        assert!(
            extracted.contains("urn:uuid:entry-b | Release 1.1 | https://example.com/releases/1.1")
        );

        let updated = ATOM_BASE.replace("2026-01-01T00:00:00Z", "2026-01-05T00:00:00Z");
        assert_eq!(extract(&updated).unwrap(), extracted);
    }

    #[test]
    fn missing_ids_fall_back_to_link_then_stable_hash_safely() {
        let feed = r#"<rss version="2.0"><channel>
          <item><title>Link Only</title><link>https://example.com/link-only</link></item>
          <item><title>Title Only</title><description>Body A</description></item>
          <item><description>Summary Only</description></item>
          <item><title>Title Only</title><description>Body A</description></item>
        </channel></rss>"#;
        let items = parse(feed).unwrap();
        assert_eq!(items.len(), 3, "duplicate id-less item should deduplicate");
        assert!(
            items
                .iter()
                .any(|i| i.key == "https://example.com/link-only")
        );
        let hashed: Vec<_> = items
            .iter()
            .filter(|i| i.key.starts_with("hash:"))
            .collect();
        assert_eq!(hashed.len(), 2);
        assert_ne!(hashed[0].key, hashed[1].key);
        let rendered = extract(feed).unwrap();
        assert!(rendered.contains("https://example.com/link-only | Link Only"));
        assert!(rendered.contains("| Title Only"));
        assert!(rendered.contains("| Summary Only"));
    }

    #[test]
    fn rejects_non_feeds_and_doctypes() {
        assert_eq!(
            extract("<html><body>Not a feed</body></html>"),
            Err(FeedError::NotAFeed)
        );
        assert_eq!(
            extract("<!DOCTYPE rss [<!ENTITY x 'y'>]><rss><channel/></rss>"),
            Err(FeedError::DocType)
        );
    }
}
