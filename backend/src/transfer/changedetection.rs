//! changedetection.io importer (#175): reads `url-watches.json`, or a backup
//! zip that contains it, and maps each watch to Lookout's fields. The
//! mapping table is in `docs/import-export.md`. Anything without an
//! equivalent is listed in the report rather than dropped silently.
//!
//! Only configuration is imported; snapshot history is not.

use serde_json::{Map, Value, json};

use super::archive::{self, ArchiveError, Limits, SafeArchive};
use super::import::{Candidate, Parsed};
use crate::api::watches::{MAX_INTERVAL_SECS, MIN_INTERVAL_SECS};

const FILE: &str = "url-watches.json";
const DAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CdError {
    #[error("{0}")]
    Archive(#[from] ArchiveError),
    #[error("the archive has no url-watches.json")]
    NoWatchFile,
    #[error("url-watches.json is not valid JSON: {0}")]
    Json(String),
    #[error("url-watches.json has no \"watching\" object")]
    NoWatching,
    #[error("at most {0} watches can be imported at once")]
    TooMany(usize),
}

/// Parse an upload: a backup zip or `url-watches.json` itself.
pub fn parse_upload(bytes: Vec<u8>, limits: Limits) -> Result<Parsed, CdError> {
    let json = if archive::is_zip(&bytes) {
        let mut zip = SafeArchive::open(bytes, limits)?;
        // The shallowest url-watches.json (backups put it at the root).
        let name = zip
            .names()
            .iter()
            .filter(|n| n.rsplit('/').next() == Some(FILE))
            .min_by_key(|n| n.matches('/').count())
            .cloned()
            .ok_or(CdError::NoWatchFile)?;
        zip.read(&name)?.ok_or(CdError::NoWatchFile)?
    } else {
        bytes
    };
    let doc: Value = serde_json::from_slice(&json).map_err(|e| CdError::Json(e.to_string()))?;
    parse(&doc)
}

/// Map a parsed `url-watches.json`.
pub fn parse(doc: &Value) -> Result<Parsed, CdError> {
    let watching = doc
        .get("watching")
        .and_then(Value::as_object)
        .ok_or(CdError::NoWatching)?;
    if watching.len() > super::MAX_IMPORT_WATCHES {
        return Err(CdError::TooMany(super::MAX_IMPORT_WATCHES));
    }
    let settings = doc.get("settings");
    // Tags live in settings.application.tags in newer versions.
    let tag_titles: Map<String, Value> = settings
        .and_then(|s| s.pointer("/application/tags"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let default_interval = settings
        .and_then(|s| s.pointer("/requests/time_between_check"))
        .and_then(interval_secs);
    let mut parsed = Parsed::default();
    for watch in watching.values() {
        parsed
            .watches
            .push(map_watch(watch, &tag_titles, default_interval));
    }
    Ok(parsed)
}

fn map_watch(
    w: &Value,
    tag_titles: &Map<String, Value>,
    default_interval: Option<i64>,
) -> Candidate {
    let mut c = Candidate::default();
    let mut f = Map::new();
    let s = |key: &str| {
        w.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let list = |key: &str| -> Vec<String> {
        w.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let truthy = |key: &str| w.get(key).and_then(Value::as_bool).unwrap_or(false);

    let Some(url) = s("url") else {
        c.skip = Some("has no url".into());
        return c;
    };
    f.insert("url".into(), json!(url));
    if let Some(title) = s("title") {
        f.insert(
            "name".into(),
            json!(title.chars().take(200).collect::<String>()),
        );
    }
    f.insert("enabled".into(), json!(!truthy("paused")));

    // Processor: only text/JSON diffing has an equivalent.
    if let Some(p) = s("processor")
        && p != "text_json_diff"
    {
        c.skip = Some(format!(
            "the \"{p}\" processor (for example restock detection) is not supported"
        ));
        c.fields = f;
        return c;
    }

    // Interval.
    let use_default = w
        .get("time_between_check_use_default")
        .and_then(Value::as_bool);
    let interval = match use_default {
        Some(true) => default_interval,
        _ => w
            .get("time_between_check")
            .and_then(interval_secs)
            .or(default_interval),
    };
    let interval = match interval {
        Some(secs) if secs < MIN_INTERVAL_SECS => {
            c.notes.push(format!(
                "check interval of {secs}s raised to the minimum of {MIN_INTERVAL_SECS}s"
            ));
            MIN_INTERVAL_SECS
        }
        Some(secs) if secs > MAX_INTERVAL_SECS => {
            c.notes
                .push("check interval lowered to the maximum of one week".into());
            MAX_INTERVAL_SECS
        }
        Some(secs) => secs,
        None => {
            c.notes.push("no check interval set; using 3 hours".into());
            10_800
        }
    };
    f.insert("interval_secs".into(), json!(interval));

    // Filters: CSS and XPath (changedetection prefixes XPath with `xpath:`
    // or `xpath1:`, or starts it with `/`).
    let selectors = |key: &str, c: &mut Candidate| -> Vec<String> {
        list(key)
            .into_iter()
            .filter_map(|sel| {
                let mapped = sel
                    .strip_prefix("xpath1:")
                    .map(|x| format!("xpath:{x}"))
                    .unwrap_or(sel.clone());
                if let Some(jq) = mapped.strip_prefix("json:") {
                    c.notes
                        .push(format!("JSON filter \"{jq}\" mapped to extract_mode json"));
                    return None;
                }
                if mapped.starts_with("jq:") || mapped.starts_with("jqraw:") {
                    c.notes
                        .push(format!("jq filter \"{sel}\" is not supported"));
                    return None;
                }
                Some(mapped)
            })
            .collect()
    };
    let include = selectors("include_filters", &mut c);
    let mut json_paths: Vec<String> = list("include_filters")
        .into_iter()
        .filter_map(|s| s.strip_prefix("json:").map(str::to_owned))
        .collect();
    if !include.is_empty() {
        f.insert("include_selectors".into(), json!(include));
    }
    let exclude = selectors("subtractive_selectors", &mut c);
    if !exclude.is_empty() {
        f.insert("exclude_selectors".into(), json!(exclude));
    }
    if !json_paths.is_empty() {
        if json_paths.len() > 1 {
            c.notes.push("only the first JSON filter was kept".into());
        }
        f.insert("extract_mode".into(), json!("json"));
        f.insert("json_path".into(), json!(json_paths.swap_remove(0)));
    } else if truthy("is_source_type_url") || url.starts_with("source:") {
        f.insert("extract_mode".into(), json!("html"));
    } else {
        // changedetection compares visible text by default.
        f.insert("extract_mode".into(), json!("text"));
    }

    // Ignore text removes whole matching lines in changedetection.io:
    // `/pattern/flags` is a regex, anything else is case-insensitive text.
    let ignore: Vec<String> = list("ignore_text")
        .iter()
        .map(|line| match as_regex(line) {
            // In verbose (`x`) mode a trailing `#` comment would swallow the
            // closing group, so end it with a newline, which verbose mode
            // ignores as whitespace.
            Some(re) if is_verbose(line) => format!(".*(?:{re}\n).*"),
            Some(re) => format!(".*(?:{re}).*"),
            None => format!("(?i).*{}.*", regex::escape(line)),
        })
        .collect();
    if !ignore.is_empty() {
        f.insert("ignore_regex".into(), json!(ignore));
    }

    // Triggers.
    let mut triggers = Map::new();
    let (mut appears, mut regex) = (Vec::new(), Vec::new());
    for line in list("trigger_text") {
        match as_regex(&line) {
            Some(re) => regex.push(re),
            None => appears.push(line),
        }
    }
    if !appears.is_empty() {
        triggers.insert("appears".into(), json!(appears));
    }
    if !regex.is_empty() {
        triggers.insert("regex".into(), json!(regex));
    }
    let gone = list("text_should_not_be_present");
    if !gone.is_empty() {
        c.notes
            .push("\"text should not be present\" mapped to an appears trigger".into());
        let appears = triggers.entry("appears").or_insert_with(|| json!([]));
        if let Some(a) = appears.as_array_mut() {
            a.extend(gone.into_iter().map(Value::String));
        }
    }
    if !triggers.is_empty() {
        f.insert("trigger_rules".into(), Value::Object(triggers));
    }

    // Request.
    let mut request = Map::new();
    if let Some(method) = s("method") {
        request.insert("method".into(), json!(method.to_ascii_uppercase()));
    }
    if let Some(body) = s("body") {
        request.insert("body".into(), json!(body));
    }
    if let Some(headers) = w
        .get("headers")
        .and_then(Value::as_object)
        .filter(|h| !h.is_empty())
    {
        let mut h = headers.clone();
        if let Some(ua) = h.remove("User-Agent").or_else(|| h.remove("user-agent")) {
            request.insert("user_agent".into(), ua);
        }
        if !h.is_empty() {
            request.insert("headers".into(), Value::Object(h));
        }
    }
    if !request.is_empty() {
        f.insert("request".into(), Value::Object(request));
    }

    // Schedule: changedetection's weekly time limit maps to active hours
    // when every enabled day shares the same window.
    if let Some(limit) = w
        .get("time_schedule_limit")
        .filter(|l| l.get("enabled").and_then(Value::as_bool).unwrap_or(false))
    {
        match active_hours(limit) {
            Ok(schedule) => {
                f.insert("schedule".into(), schedule);
            }
            Err(reason) => c.notes.push(reason),
        }
    }

    // Tags: newer versions list tag ids, older ones a comma-separated string.
    let mut tags = Vec::new();
    for id in list("tags") {
        let title = tag_titles
            .get(&id)
            .and_then(|t| t.get("title"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or(id);
        tags.push(title);
    }
    if let Some(old) = s("tag") {
        tags.extend(
            old.split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned),
        );
    }
    tags.retain(|t| t.chars().count() <= crate::api::tags::MAX_NAME_LEN);
    tags.dedup();
    c.tags = tags;

    // Features with no equivalent.
    if w.get("browser_steps")
        .and_then(Value::as_array)
        .is_some_and(|s| {
            s.iter().any(|step| {
                step.get("operation")
                    .and_then(Value::as_str)
                    .is_some_and(|o| o != "Choose one")
            })
        })
    {
        c.notes.push("browser steps are not supported".into());
    }
    if s("fetch_backend").is_some_and(|b| b != "system" && b != "html_requests") {
        c.notes.push("browser (JavaScript) fetching is not supported yet; the page is fetched without rendering".into());
    }
    if s("webdriver_js_execute_code").is_some() {
        c.notes.push("custom JavaScript is not supported".into());
    }
    if !list("notification_urls").is_empty() {
        c.notes
            .push("notification URLs were not imported; map the watch to an alert channel".into());
    }
    if w.get("conditions")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        c.notes.push("conditions are not supported".into());
    }
    if !list("extract_text").is_empty() {
        c.notes.push("extract text is not supported".into());
    }
    if truthy("check_unique_lines") {
        c.notes
            .push("\"only unique lines\" is not supported".into());
    }
    c.fields = f;
    c
}

/// `/pattern/flags` to a `regex` pattern with inline flags.
fn as_regex(line: &str) -> Option<String> {
    let rest = line.strip_prefix('/')?;
    let end = rest.rfind('/')?;
    let (pattern, flags) = (&rest[..end], &rest[end + 1..]);
    if pattern.is_empty() || !flags.chars().all(|f| "imsx".contains(f)) {
        return None;
    }
    Some(if flags.is_empty() {
        pattern.to_owned()
    } else {
        format!("(?{flags}){pattern}")
    })
}

/// Whether a `/pattern/flags` line sets the verbose flag.
fn is_verbose(line: &str) -> bool {
    line.rsplit_once('/')
        .is_some_and(|(_, flags)| flags.contains('x'))
}

/// `{weeks, days, hours, minutes, seconds}` to seconds.
fn interval_secs(v: &Value) -> Option<i64> {
    let part = |k: &str| {
        v.get(k).and_then(|n| {
            n.as_i64()
                .or_else(|| n.as_str().and_then(|s| s.parse().ok()))
        })
    };
    let total = [
        ("weeks", 604_800),
        ("days", 86_400),
        ("hours", 3600),
        ("minutes", 60),
        ("seconds", 1),
    ]
    .into_iter()
    .try_fold(0i64, |sum, (key, unit)| {
        sum.checked_add(part(key).unwrap_or(0).checked_mul(unit)?)
    })
    // Absurd values clamp to the maximum later on.
    .unwrap_or(i64::MAX);
    (total > 0).then_some(total)
}

fn active_hours(limit: &Value) -> Result<Value, String> {
    let mut window: Option<(String, i64)> = None;
    let mut days = Vec::new();
    for (i, name) in DAYS.iter().enumerate() {
        let Some(day) = limit
            .get(name)
            .filter(|d| d.get("enabled").and_then(Value::as_bool) == Some(true))
        else {
            continue;
        };
        let start = day
            .get("start_time")
            .and_then(Value::as_str)
            .unwrap_or("00:00")
            .to_owned();
        let duration = day.get("duration").map_or(0, |d| {
            let n = |k| {
                d.get(k)
                    .and_then(|v: &Value| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    .unwrap_or(0)
            };
            n("hours").saturating_mul(60).saturating_add(n("minutes"))
        });
        match &window {
            Some(w) if *w != (start.clone(), duration) => {
                return Err("the weekly time limit uses different hours on different days; it was not imported".into());
            }
            _ => window = Some((start, duration)),
        }
        days.push(i + 1);
    }
    let Some((start, minutes)) = window else {
        return Err("the weekly time limit has no enabled days; it was not imported".into());
    };
    if minutes <= 0 || minutes >= 24 * 60 {
        return Err("the weekly time limit covers whole days; it was not imported".into());
    }
    let parsed = chrono::NaiveTime::parse_from_str(&start, "%H:%M")
        .map_err(|_| format!("time limit start {start:?} is not a time; it was not imported"))?;
    let end = parsed + chrono::Duration::minutes(minutes);
    let mut schedule = json!({
        "active_hours": {
            "start": parsed.format("%H:%M").to_string(),
            "end": end.format("%H:%M").to_string(),
            "days": days,
        }
    });
    if let Some(tz) = limit
        .get("timezone")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        schedule["timezone"] = json!(tz);
    }
    Ok(schedule)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic `url-watches.json` covering the mapped fields.
    pub fn sample() -> Value {
        json!({
            "settings": {
                "application": {"tags": {"t-1": {"title": "Shop"}, "t-2": {"title": "Gov"}}},
                "requests": {"time_between_check": {"hours": 3}}
            },
            "watching": {
                "a": {
                    "url": "https://shop.example/product",
                    "title": "Product page",
                    "tags": ["t-1"],
                    "time_between_check": {"minutes": 30},
                    "time_between_check_use_default": false,
                    "include_filters": ["#price", "xpath://div[@class='stock']"],
                    "subtractive_selectors": [".ads"],
                    "ignore_text": ["Last updated", "/\\d+ views/i"],
                    "trigger_text": ["In stock"],
                    "headers": {"User-Agent": "Mozilla/5.0", "Cookie": "session=abc"},
                    "method": "GET",
                    "paused": true,
                    "fetch_backend": "html_webdriver",
                    "browser_steps": [{"operation": "Click element", "selector": "#ok"}],
                    "notification_urls": ["mailto://x"],
                    "time_schedule_limit": {
                        "enabled": true, "timezone": "Australia/Sydney",
                        "monday": {"enabled": true, "start_time": "09:00", "duration": {"hours": "08", "minutes": "00"}},
                        "tuesday": {"enabled": true, "start_time": "09:00", "duration": {"hours": "08", "minutes": "00"}},
                        "wednesday": {"enabled": false}
                    }
                },
                "b": {
                    "url": "https://api.example/v1/status",
                    "tag": "Gov, Status",
                    "time_between_check_use_default": true,
                    "include_filters": ["json:$.status"],
                    "time_between_check": {"seconds": 5}
                },
                "c": {"url": "https://shop.example/x", "processor": "restock_diff"},
                "d": {"title": "no url"},
                "e": {"url": "https://fast.example/", "time_between_check": {"seconds": 10},
                      "time_between_check_use_default": false}
            }
        })
    }

    fn by_url<'a>(p: &'a Parsed, url: &str) -> &'a Candidate {
        p.watches
            .iter()
            .find(|c| c.fields.get("url").and_then(Value::as_str) == Some(url))
            .unwrap()
    }

    #[test]
    fn maps_the_documented_fields() {
        let p = parse(&sample()).unwrap();
        assert_eq!(p.watches.len(), 5);
        let a = by_url(&p, "https://shop.example/product");
        assert_eq!(a.fields["name"], "Product page");
        assert_eq!(a.fields["enabled"], false);
        assert_eq!(a.fields["interval_secs"], 1800);
        assert_eq!(
            a.fields["include_selectors"],
            json!(["#price", "xpath://div[@class='stock']"])
        );
        assert_eq!(a.fields["exclude_selectors"], json!([".ads"]));
        assert_eq!(a.fields["extract_mode"], "text");
        assert_eq!(
            a.fields["ignore_regex"],
            json!(["(?i).*Last updated.*", ".*(?:(?i)\\d+ views).*"])
        );
        assert_eq!(a.fields["trigger_rules"], json!({"appears": ["In stock"]}));
        assert_eq!(a.fields["request"]["user_agent"], "Mozilla/5.0");
        assert_eq!(
            a.fields["request"]["headers"],
            json!({"Cookie": "session=abc"})
        );
        assert_eq!(
            a.fields["schedule"],
            json!({"timezone": "Australia/Sydney",
                   "active_hours": {"start": "09:00", "end": "17:00", "days": [1, 2]}})
        );
        assert_eq!(a.tags, ["Shop"]);
        for note in ["browser steps", "JavaScript", "notification URLs"] {
            assert!(
                a.notes.iter().any(|n| n.contains(note)),
                "{note}: {:?}",
                a.notes
            );
        }

        let b = by_url(&p, "https://api.example/v1/status");
        assert_eq!(b.fields["extract_mode"], "json");
        assert_eq!(b.fields["json_path"], "$.status");
        assert_eq!(b.fields["interval_secs"], 10_800, "global default");
        assert_eq!(b.tags, ["Gov", "Status"]);

        let c = by_url(&p, "https://shop.example/x");
        assert!(c.skip.as_deref().unwrap().contains("restock"));
        assert!(
            p.watches
                .iter()
                .any(|w| w.skip.as_deref() == Some("has no url"))
        );
        let e = by_url(&p, "https://fast.example/");
        assert_eq!(e.fields["interval_secs"], 60);
        assert!(e.notes[0].contains("raised to the minimum"));
    }

    #[test]
    fn reads_backup_zips_and_rejects_bad_ones() {
        let json = serde_json::to_vec(&sample()).unwrap();
        let zip = archive::tests::build(&[
            ("a/url-watches.json", b"{}"),
            ("url-watches.json", &json),
            ("a/history.txt", b"x"),
        ]);
        let p = parse_upload(zip, Limits::default()).unwrap();
        assert_eq!(p.watches.len(), 5);
        assert_eq!(
            parse_upload(json, Limits::default()).unwrap().watches.len(),
            5
        );

        let none = archive::tests::build(&[("other.json", b"{}")]);
        assert_eq!(
            parse_upload(none, Limits::default()).unwrap_err(),
            CdError::NoWatchFile
        );
        let evil = archive::tests::build(&[("../url-watches.json", b"{}")]);
        assert!(matches!(
            parse_upload(evil, Limits::default()).unwrap_err(),
            CdError::Archive(ArchiveError::UnsafePath(_))
        ));
        assert_eq!(
            parse_upload(b"{}".to_vec(), Limits::default()).unwrap_err(),
            CdError::NoWatching
        );
    }

    #[test]
    fn regex_and_schedule_helpers() {
        assert_eq!(as_regex("/a+b/").as_deref(), Some("a+b"));
        assert_eq!(as_regex("/x/i").as_deref(), Some("(?i)x"));
        assert_eq!(as_regex("plain"), None);
        assert_eq!(as_regex("/path/to/page"), None);
        // A verbose pattern with a trailing comment still compiles once
        // wrapped, and grouping keeps alternatives inside the wildcards.
        let p = json!({"watching": {"w": {"url": "https://e.example/",
            "ignore_text": ["/foo #comment/x", "/foo|bar/"]}}});
        let parsed = parse(&p).unwrap();
        let ignore = parsed.watches[0].fields["ignore_regex"].as_array().unwrap();
        for re in ignore {
            crate::pattern::compile(re.as_str().unwrap()).unwrap();
        }
        let alt = crate::pattern::compile(ignore[1].as_str().unwrap()).unwrap();
        assert_eq!(alt.replace_all("foo baz", ""), "");
        let mixed = json!({"enabled": true,
            "monday": {"enabled": true, "start_time": "09:00", "duration": {"hours": 8}},
            "tuesday": {"enabled": true, "start_time": "10:00", "duration": {"hours": 8}}});
        assert!(
            active_hours(&mixed)
                .unwrap_err()
                .contains("different hours")
        );
    }
}
