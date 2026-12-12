//! Bulk add (#177): a pasted list of URLs, a CSV file or an OPML outline.
//! Parsers are strict about size and count and treat input as untrusted.
//! Each row becomes an import [`Candidate`]; the import engine validates
//! it, so `dry_run` gives the preview.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Map, Value, json};

use super::MAX_ITEMS;
use super::import::{Candidate, Parsed};

/// Largest bulk input, in bytes.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// OPML nesting limit.
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    List,
    Csv,
    Opml,
}

impl Format {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "list" => Ok(Self::List),
            "csv" => Ok(Self::Csv),
            "opml" => Ok(Self::Opml),
            _ => Err("format must be list, csv or opml".into()),
        }
    }
}

/// Defaults applied to every row unless the row sets its own.
#[derive(Debug, Clone, Default)]
pub struct Defaults {
    pub interval_secs: i64,
    pub tags: Vec<String>,
}

pub fn parse(format: Format, input: &str, defaults: &Defaults) -> Result<Parsed, String> {
    if input.len() > MAX_BYTES {
        return Err(format!("input must be at most {MAX_BYTES} bytes"));
    }
    let rows = match format {
        Format::List => list(input),
        Format::Csv => csv(input)?,
        Format::Opml => opml(input)?,
    };
    if rows.len() > MAX_ITEMS {
        return Err(format!("at most {MAX_ITEMS} URLs can be added at once"));
    }
    Ok(Parsed {
        watches: rows
            .into_iter()
            .map(|row| row.into_candidate(defaults))
            .collect(),
        ..Parsed::default()
    })
}

#[derive(Debug, Default, PartialEq)]
struct Row {
    url: String,
    name: Option<String>,
    interval: Option<String>,
    tags: Vec<String>,
}

impl Row {
    fn into_candidate(self, defaults: &Defaults) -> Candidate {
        let mut fields = Map::new();
        fields.insert("url".into(), json!(self.url));
        if let Some(name) = self.name.filter(|n| !n.trim().is_empty()) {
            fields.insert("name".into(), json!(name.trim()));
        }
        let mut notes = Vec::new();
        let interval = match self
            .interval
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => Value::from(defaults.interval_secs),
            Some(s) => match s.parse::<i64>() {
                Ok(n) => Value::from(n),
                Err(_) => {
                    notes.push(format!("interval {s:?} is not a number; using the default"));
                    Value::from(defaults.interval_secs)
                }
            },
        };
        fields.insert("interval_secs".into(), interval);
        let mut tags = defaults.tags.clone();
        tags.extend(self.tags);
        tags.dedup();
        Candidate {
            fields,
            tags,
            notes,
            ..Candidate::default()
        }
    }
}

/// One URL per line. Blank lines and `#` comments are skipped.
fn list(input: &str) -> Vec<Row> {
    input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|url| Row {
            url: url.to_owned(),
            ..Row::default()
        })
        .collect()
}

/// A header row with `url` and optionally `name`, `interval_secs` and
/// `tags` (separated by `;` or `|`), in any order. Without a recognised
/// header the first column is the URL.
fn csv(input: &str) -> Result<Vec<Row>, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(input.as_bytes());
    let mut records = reader.records();
    let Some(first) = records.next() else {
        return Ok(Vec::new());
    };
    let first = first.map_err(|e| format!("CSV is not valid: {e}"))?;
    let lower: Vec<String> = first.iter().map(str::to_ascii_lowercase).collect();
    let col = |names: &[&str]| lower.iter().position(|h| names.contains(&h.as_str()));
    let header = col(&["url", "link", "href"]);
    let (url_i, name_i, interval_i, tags_i) = match header {
        Some(u) => (
            u,
            col(&["name", "title"]),
            col(&["interval_secs", "interval"]),
            col(&["tags", "tag"]),
        ),
        None => (0, None, None, None),
    };
    let mut rows = Vec::new();
    let push = |rows: &mut Vec<Row>, record: &csv::StringRecord| {
        let get = |i: Option<usize>| i.and_then(|i| record.get(i)).map(str::to_owned);
        let Some(url) = get(Some(url_i)).filter(|u| !u.is_empty()) else {
            return;
        };
        rows.push(Row {
            url,
            name: get(name_i),
            interval: get(interval_i),
            tags: get(tags_i)
                .map(|t| {
                    t.split([';', '|'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        });
    };
    if header.is_none() {
        push(&mut rows, &first);
    }
    for (i, record) in records.enumerate() {
        let record = record.map_err(|e| format!("CSV row {} is not valid: {e}", i + 2))?;
        push(&mut rows, &record);
        if rows.len() > MAX_ITEMS {
            break;
        }
    }
    Ok(rows)
}

/// `<outline>` elements with an `xmlUrl` (feeds) or `htmlUrl`/`url`.
/// Nested outlines without a URL become tags for the ones inside them.
/// DOCTYPEs are refused, so no entity is ever expanded.
fn opml(input: &str) -> Result<Vec<Row>, String> {
    let mut reader = Reader::from_str(input);
    reader.config_mut().trim_text(true);
    let mut rows = Vec::new();
    // Folder names for the open outlines (None when it is a feed).
    let mut folders: Vec<Option<String>> = Vec::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("OPML is not valid XML: {e}"))?;
        match event {
            Event::DocType(_) => return Err("OPML must not contain a DOCTYPE".into()),
            Event::Start(ref e) | Event::Empty(ref e) if e.name().as_ref() == "outline" => {
                let attr = |name: &str| -> Option<String> {
                    e.attributes()
                        .flatten()
                        .find(|a| a.key.as_ref().eq_ignore_ascii_case(name))
                        .and_then(|a| {
                            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .ok()
                                .map(|v| v.into_owned())
                        })
                };
                let url = attr("htmlUrl")
                    .or_else(|| attr("url"))
                    .or_else(|| attr("xmlUrl"))
                    .map(|u| u.trim().to_owned())
                    .filter(|u| !u.is_empty());
                let title = attr("title").or_else(|| attr("text"));
                if let Some(url) = &url {
                    rows.push(Row {
                        url: url.clone(),
                        name: title.clone(),
                        interval: None,
                        tags: folders.iter().flatten().cloned().collect(),
                    });
                    if rows.len() > MAX_ITEMS {
                        break;
                    }
                }
                // Only a start tag opens a level; an empty one closes itself.
                if matches!(event, Event::Start(_)) {
                    if folders.len() >= MAX_DEPTH {
                        return Err(format!(
                            "OPML outlines are nested more than {MAX_DEPTH} deep"
                        ));
                    }
                    // Only a usable tag name becomes a folder tag; anything
                    // else is dropped here rather than copied into every row.
                    let folder = title.filter(|t| {
                        let t = t.trim();
                        !t.is_empty()
                            && t.chars().count() <= crate::api::tags::MAX_NAME_LEN
                            && !t.chars().any(char::is_control)
                    });
                    folders.push(if url.is_none() { folder } else { None });
                }
            }
            Event::End(e) if e.name().as_ref() == "outline" => {
                folders.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Defaults {
        Defaults {
            interval_secs: 3600,
            tags: vec!["bulk".into()],
        }
    }

    fn urls(p: &Parsed) -> Vec<&str> {
        p.watches
            .iter()
            .map(|c| c.fields["url"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn plain_list() {
        let p = parse(
            Format::List,
            "https://a.example/\n\n# comment\n  https://b.example/x  \n",
            &defaults(),
        )
        .unwrap();
        assert_eq!(urls(&p), ["https://a.example/", "https://b.example/x"]);
        assert_eq!(p.watches[0].fields["interval_secs"], 3600);
        assert_eq!(p.watches[0].tags, ["bulk"]);
    }

    #[test]
    fn csv_with_and_without_headers() {
        let p = parse(
            Format::Csv,
            "Name,URL,Tags,interval_secs\nHome,https://a.example/,prod;web,600\n\"Quoted, name\",https://b.example/,,\n,,\n",
            &defaults(),
        )
        .unwrap();
        assert_eq!(urls(&p), ["https://a.example/", "https://b.example/"]);
        assert_eq!(p.watches[0].fields["name"], "Home");
        assert_eq!(p.watches[0].fields["interval_secs"], 600);
        assert_eq!(p.watches[0].tags, ["bulk", "prod", "web"]);
        assert_eq!(p.watches[1].fields["name"], "Quoted, name");

        let p = parse(
            Format::Csv,
            "https://a.example/,x\nhttps://b.example/\n",
            &defaults(),
        )
        .unwrap();
        assert_eq!(urls(&p), ["https://a.example/", "https://b.example/"]);

        let p = parse(
            Format::Csv,
            "url,interval\nhttps://a.example/,soon\n",
            &defaults(),
        )
        .unwrap();
        assert_eq!(p.watches[0].fields["interval_secs"], 3600);
        assert!(p.watches[0].notes[0].contains("not a number"));
    }

    #[test]
    fn opml_outlines_and_folders() {
        let p = parse(
            Format::Opml,
            r#"<?xml version="1.0"?><opml version="2.0"><body>
                 <outline text="News">
                   <outline text="Site A" type="rss" xmlUrl="https://a.example/feed" htmlUrl="https://a.example/"/>
                   <outline text="Deeper"><outline title="B &amp; co" xmlUrl="https://b.example/rss"/></outline>
                 </outline>
                 <outline text="Loose" url="https://c.example/"/>
               </body></opml>"#,
            &defaults(),
        )
        .unwrap();
        assert_eq!(
            urls(&p),
            [
                "https://a.example/",
                "https://b.example/rss",
                "https://c.example/"
            ]
        );
        assert_eq!(p.watches[0].tags, ["bulk", "News"]);
        assert_eq!(p.watches[1].tags, ["bulk", "News", "Deeper"]);
        assert_eq!(p.watches[1].fields["name"], "B & co");
        assert_eq!(p.watches[2].tags, ["bulk"]);
    }

    #[test]
    fn hostile_input_is_refused() {
        let xxe = r#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY e SYSTEM "file:///etc/passwd">]>
                     <opml><body><outline text="&e;" url="https://a.example/"/></body></opml>"#;
        assert!(
            parse(Format::Opml, xxe, &defaults())
                .unwrap_err()
                .contains("DOCTYPE")
        );
        assert!(parse(Format::Opml, "<opml><body><outline", &defaults()).is_err());
        let deep = "<outline text=\"x\">".repeat(40) + &"</outline>".repeat(40);
        assert!(
            parse(
                Format::Opml,
                &format!("<opml><body>{deep}</body></opml>"),
                &defaults()
            )
            .unwrap_err()
            .contains("nested")
        );
        let big = "https://a.example/\n".repeat(MAX_BYTES / 10);
        assert!(
            parse(Format::List, &big, &defaults())
                .unwrap_err()
                .contains("at most")
        );
        let many = "https://a.example/\n".repeat(MAX_ITEMS + 1);
        assert!(
            parse(Format::List, &many, &defaults())
                .unwrap_err()
                .contains("at most")
        );
    }
}
