//! The import engine (#174, #176), shared by Lookout imports, the
//! changedetection.io importer and bulk add.
//!
//! A source is parsed into [`Parsed`] candidates. Each watch is validated
//! exactly like `POST /api/v1/watches`, its URL is checked against the
//! SSRF policy, and conflicts (a watch with the same URL, or an earlier
//! entry in the same file) follow the conflict policy. A dry run performs
//! the whole import inside a transaction and rolls it back, so its report
//! is exactly what a real import would do. Every run, dry or not, is
//! stored in `import_jobs` with its report.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use super::{ExportedChannel, ExportedTag, check_url};
use crate::api::watches::{Rules, WatchBody, first_run, validate_new, validate_url};
use crate::db::audit::Actor;
use crate::db::{WorkspaceId, audit, tags, watches};
use crate::retention;

/// What to do when an imported watch's URL is already watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Keep the existing watch; skip the imported one.
    Skip,
    /// Import it as a second watch named "<name> (imported)".
    Rename,
    /// Replace the existing watch's configuration, keeping its history.
    Overwrite,
}

impl ConflictPolicy {
    pub fn parse(s: Option<&str>) -> Result<Self, String> {
        match s.unwrap_or("skip") {
            "" | "skip" => Ok(Self::Skip),
            "rename" => Ok(Self::Rename),
            "overwrite" => Ok(Self::Overwrite),
            _ => Err("conflict_policy must be skip, rename or overwrite".into()),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Rename => "rename",
            Self::Overwrite => "overwrite",
        }
    }
}

/// One watch to import, in the watch API's field names.
#[derive(Debug, Clone, Default)]
pub struct Candidate {
    pub fields: Map<String, Value>,
    pub tags: Vec<String>,
    pub channels: Vec<String>,
    /// Things that did not carry over exactly.
    pub notes: Vec<String>,
    /// Set when the parser already knows the entry cannot be imported.
    pub skip: Option<String>,
}

/// A parsed source.
#[derive(Debug, Clone, Default)]
pub struct Parsed {
    pub watches: Vec<Candidate>,
    pub channels: Vec<ExportedChannel>,
    pub tags: Vec<ExportedTag>,
    pub settings: Map<String, Value>,
    /// File-level notes, for example unknown sections.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Mapped,
    MappedWithChanges,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Create,
    Overwrite,
    None,
}

/// One line of an import report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    /// `watch`, `channel`, `tag` or `settings`.
    pub kind: String,
    /// Position in the source's list for that kind, from 0.
    pub index: usize,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub status: Status,
    pub action: Action,
    /// Why it was skipped, or what changed on the way in.
    pub reasons: Vec<String>,
    /// The created or updated row (not set for dry runs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub total: usize,
    pub mapped: usize,
    pub mapped_with_changes: usize,
    pub skipped: usize,
    pub created: usize,
    pub overwritten: usize,
}

/// A stored import run.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Report {
    pub id: Uuid,
    pub source: String,
    pub dry_run: bool,
    pub conflict_policy: String,
    pub created_at: DateTime<Utc>,
    pub summary: Json<Summary>,
    pub report: Json<ReportBody>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReportBody {
    pub warnings: Vec<String>,
    pub items: Vec<Item>,
}

/// Run an import (or a dry run) and store its report.
/// Run an import (or a dry run) into the actor's workspace and store its
/// report there. Instance settings are only written by an instance admin
/// (`settings`); otherwise they are reported as skipped.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    pool: &PgPool,
    actor: Actor,
    settings: bool,
    rules: Rules<'_>,
    source: &str,
    parsed: Parsed,
    policy: ConflictPolicy,
    dry_run: bool,
) -> sqlx::Result<Report> {
    let ws = actor.workspace.ok_or(sqlx::Error::RowNotFound)?;
    let mut tx = pool.begin().await?;
    // Acquire all sorted URL-bucket advisory locks before any tag or watch
    // writes so concurrent imports with disjoint URLs in the same bucket and
    // overlapping tags cannot deadlock.
    let candidate_urls = collect_candidate_urls(&parsed.watches);
    lock_url_buckets(&mut tx, &candidate_urls).await?;
    let mut items = Vec::new();
    let channel_ids = import_channels(&mut tx, ws, rules, &parsed.channels, &mut items).await?;
    import_tags(&mut tx, ws, &parsed.tags, &mut items).await?;
    import_settings(&mut tx, settings, &parsed.settings, policy, &mut items).await?;
    import_watches(
        &mut tx,
        ws,
        rules,
        &parsed.watches,
        &candidate_urls,
        &channel_ids,
        policy,
        &mut items,
    )
    .await?;

    let mut summary = Summary {
        total: items.len(),
        ..Summary::default()
    };
    for item in &mut items {
        match item.status {
            Status::Mapped => summary.mapped += 1,
            Status::MappedWithChanges => summary.mapped_with_changes += 1,
            Status::Skipped => summary.skipped += 1,
        }
        match item.action {
            Action::Create => summary.created += 1,
            Action::Overwrite => summary.overwritten += 1,
            Action::None => {}
        }
        if dry_run {
            item.id = None;
        }
    }
    // Every string that reaches the jsonb report is made storable here,
    // once, so no field can abort the import with a NUL.
    for item in &mut items {
        item.name = storable(&item.name);
        item.url = item.url.as_deref().map(storable);
        for reason in &mut item.reasons {
            *reason = storable(reason);
        }
    }
    let body = ReportBody {
        warnings: parsed.warnings.iter().map(|w| storable(w)).collect(),
        items,
    };
    let report = if dry_run {
        tx.rollback().await?;
        insert_report(pool, ws, source, true, policy, &summary, &body).await?
    } else {
        audit::record(
            &mut *tx,
            actor,
            "import.completed",
            "workspace",
            None,
            &json!({ "source": source, "conflict_policy": policy.as_str(), "summary": summary }),
        )
        .await?;
        // The report commits with the import, so a stored import always has
        // its report and a failed report write leaves nothing behind.
        let report = insert_report(&mut *tx, ws, source, false, policy, &summary, &body).await?;
        tx.commit().await?;
        report
    };
    tracing::info!(
        source,
        dry_run,
        created = summary.created,
        overwritten = summary.overwritten,
        skipped = summary.skipped,
        "import finished"
    );
    Ok(report)
}

async fn insert_report(
    db: impl sqlx::PgExecutor<'_>,
    ws: WorkspaceId,
    source: &str,
    dry_run: bool,
    policy: ConflictPolicy,
    summary: &Summary,
    body: &ReportBody,
) -> sqlx::Result<Report> {
    sqlx::query_as(
        "INSERT INTO import_jobs (id, source, dry_run, conflict_policy, summary, report, \
             workspace_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING id, source, dry_run, conflict_policy, created_at, summary, report",
    )
    .bind(Uuid::new_v4())
    .bind(source)
    .bind(dry_run)
    .bind(policy.as_str())
    .bind(Json(summary))
    .bind(Json(body))
    .bind(ws)
    .fetch_one(db)
    .await
}

/// Text from an uploaded file made safe to store: Postgres text and jsonb
/// cannot hold NUL, and other control characters are shown escaped.
pub fn storable(text: &str) -> String {
    if !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && !matches!(c, '\n' | '\t') {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

fn item(kind: &str, index: usize, name: &str) -> Item {
    Item {
        kind: kind.into(),
        index,
        name: name.into(),
        url: None,
        status: Status::Mapped,
        action: Action::None,
        reasons: Vec::new(),
        id: None,
    }
}

fn skipped(mut item: Item, reasons: Vec<String>) -> Item {
    item.status = Status::Skipped;
    item.reasons = reasons;
    item
}

/// Map a URL to one of 512 deterministic advisory-lock buckets so even a
/// 25,000-watch import stays well under PostgreSQL's `max_locks_per_transaction`
/// while concurrent imports of the same URL still serialise without deadlocks.
fn url_lock_bucket(url: &str) -> i32 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash & 511) as i32
}

fn collect_candidate_urls(candidates: &[Candidate]) -> Vec<String> {
    let mut urls: Vec<String> = candidates
        .iter()
        .filter(|c| c.skip.is_none())
        .filter_map(|c| c.fields.get("url").and_then(|u| validate_url(u).ok()))
        .collect();
    urls.sort();
    urls.dedup();
    urls
}

async fn lock_url_buckets(tx: &mut PgConnection, urls: &[String]) -> sqlx::Result<()> {
    if urls.is_empty() {
        return Ok(());
    }
    let mut buckets: Vec<i32> = urls.iter().map(|u| url_lock_bucket(u)).collect();
    buckets.sort_unstable();
    buckets.dedup();
    // `unnest` scans the sorted array in order and `pg_advisory_xact_lock`
    // is parallel-unsafe, so locks are always acquired in ascending order.
    sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM ( \
             SELECT pg_advisory_xact_lock(7, b) FROM unnest($1::int4[]) AS b \
         ) s",
    )
    .bind(&buckets)
    .fetch_one(&mut *tx)
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn import_watches(
    tx: &mut PgConnection,
    ws: WorkspaceId,
    rules: Rules<'_>,
    candidates: &[Candidate],
    urls: &[String],
    channel_ids: &HashMap<String, Uuid>,
    policy: ConflictPolicy,
    items: &mut Vec<Item>,
) -> sqlx::Result<()> {
    // Look up existing watches for all candidate URLs in one query rather than
    // scanning per watch.
    let existing_by_url: HashMap<String, Uuid> = if urls.is_empty() {
        HashMap::new()
    } else {
        let rows: Vec<(String, Uuid)> = sqlx::query_as(
            "SELECT DISTINCT ON (url) url, id \
             FROM watches \
             WHERE workspace_id = $1 AND url = ANY($2) \
             ORDER BY url, created_at",
        )
        .bind(ws)
        .bind(urls)
        .fetch_all(&mut *tx)
        .await?;
        rows.into_iter().collect()
    };

    let mut seen = HashSet::with_capacity(urls.len());
    let mut new_watches: Vec<(Uuid, watches::WatchConfig, DateTime<Utc>)> = Vec::new();
    let mut new_watch_tags: Vec<(Uuid, String)> = Vec::new();
    let mut new_watch_channels: Vec<(Uuid, Uuid)> = Vec::new();

    for (index, candidate) in candidates.iter().enumerate() {
        let url = candidate
            .fields
            .get("url")
            .and_then(|u| validate_url(u).ok());
        let label = candidate
            .fields
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| url.clone())
            .unwrap_or_else(|| format!("entry {}", index + 1));
        let mut it = item("watch", index, &label);
        it.url = url.clone();
        if let Some(reason) = &candidate.skip {
            items.push(skipped(it, vec![reason.clone()]));
            continue;
        }
        let cached_existing = url.as_ref().and_then(|u| existing_by_url.get(u).copied());
        // Only entries that import count, so an invalid first entry does
        // not block a valid one for the same URL.
        let duplicate_in_file = url.as_ref().is_some_and(|u| seen.contains(u));
        // Under READ COMMITTED a concurrent DELETE (or URL change) may have
        // removed the cached watch after the bulk lookup; recheck before
        // skipping or renaming so a deleted row falls through to create.
        let existing = match (cached_existing, duplicate_in_file, policy) {
            (Some(_), false, ConflictPolicy::Skip | ConflictPolicy::Rename) => {
                let u = url.as_deref().expect("existing requires url");
                sqlx::query_scalar(
                    "SELECT id FROM watches \
                     WHERE workspace_id = $1 AND url = $2 \
                     ORDER BY created_at LIMIT 1 FOR SHARE",
                )
                .bind(ws)
                .bind(u)
                .fetch_optional(&mut *tx)
                .await?
            }
            (existing, _, _) => existing,
        };
        let mut fields = candidate.fields.clone();
        let mut notes = candidate.notes.clone();
        let target = match (existing, duplicate_in_file, policy) {
            (_, true, ConflictPolicy::Skip | ConflictPolicy::Overwrite) => {
                items.push(skipped(
                    it,
                    vec!["duplicates an earlier entry in this file".into()],
                ));
                continue;
            }
            (Some(_), false, ConflictPolicy::Skip) => {
                items.push(skipped(
                    it,
                    vec!["a watch for this URL already exists".into()],
                ));
                continue;
            }
            (Some(id), false, ConflictPolicy::Overwrite) => Some(id),
            (None, false, _) => None,
            (_, _, ConflictPolicy::Rename) => {
                const SUFFIX: &str = " (imported)";
                let base: String = label.chars().take(200 - SUFFIX.len()).collect();
                let name = format!("{base}{SUFFIX}");
                notes.push(format!(
                    "renamed to \"{name}\" because the URL is already watched"
                ));
                fields.insert("name".into(), Value::String(name.clone()));
                it.name = name;
                None
            }
        };
        let tag_names = match clean_tags(&candidate.tags) {
            Ok(names) => names,
            Err(reason) => {
                items.push(skipped(it, vec![reason]));
                continue;
            }
        };
        let id = target.unwrap_or_else(Uuid::new_v4);
        let mut config = match serde_json::from_value::<WatchBody>(Value::Object(fields))
            .map_err(|e| vec![e.to_string()])
            .and_then(|body| validate_new(&body, id, rules).map_err(|e| e.messages()))
            .and_then(|config| {
                check_url(&rules.data.ssrf, &config.url)
                    .map(|()| config)
                    .map_err(|e| vec![format!("url: {e}")])
            }) {
            Ok(config) => config,
            Err(reasons) => {
                items.push(skipped(it, reasons));
                continue;
            }
        };
        let cap = candidate.channels.len().min(channel_ids.len());
        let mut resolved_channels: Vec<Uuid> = Vec::with_capacity(cap);
        let mut seen_channels: HashSet<Uuid> = HashSet::with_capacity(cap);
        for name in &candidate.channels {
            match channel_ids.get(name.trim()) {
                Some(channel) => {
                    if seen_channels.insert(*channel) {
                        resolved_channels.push(*channel);
                    }
                }
                None => notes.push(format!(
                    "alert channel \"{name}\" was not found or is ambiguous"
                )),
            }
        }
        match target {
            Some(id) => {
                let Some(stored) = watches::lock_config(tx, ws, id).await? else {
                    items.push(skipped(
                        it,
                        vec!["the existing watch was deleted during the import".into()],
                    ));
                    continue;
                };
                // The watch may have moved since the unlocked lookup; its
                // stored credentials then belong to another site.
                if stored.config.url != config.url {
                    items.push(skipped(
                        it,
                        vec!["the existing watch's URL changed during the import".into()],
                    ));
                    continue;
                }
                // Exports never carry header values or bodies, so keep the
                // stored ones unless the import set new ones, and only when
                // they still fit the imported request.
                if config.request_secret.is_none() && stored.config.request_secret.is_some() {
                    let keeps_body = stored.config.request.body_set;
                    if keeps_body && config.request.method != "POST" {
                        items.push(skipped(
                            it,
                            vec![format!(
                                "the existing watch sends a request body, which {} cannot carry; \
                                 clear its request first",
                                config.request.method
                            )],
                        ));
                        continue;
                    }
                    config.request.header_names = stored.config.request.header_names.clone();
                    config.request.body_set = keeps_body;
                    config.request_secret = stored.config.request_secret.clone();
                    notes.retain(|n| !n.contains("re-enter"));
                    notes.push("kept the existing watch's request headers and body".into());
                }
                // New timing applies now, as it does for a PATCH.
                let rescheduled = config.interval_secs != stored.config.interval_secs
                    || config.schedule != stored.config.schedule;
                let next = rescheduled
                    .then(|| first_run(&config, &rules.data.default_tz, stored.last_checked_at));
                watches::write_config(&mut *tx, ws, id, &config, next).await?;
                notes.push(
                    "replaced the existing watch's configuration; its history is kept".into(),
                );
                it.action = Action::Overwrite;

                let resolved_tags =
                    resolve_and_lock_tags(tx, ws, tag_names.iter().map(String::as_str)).await?;
                let mut tag_ids = Vec::with_capacity(tag_names.len());
                let mut seen_tag_ids = HashSet::with_capacity(tag_names.len());
                for name in &tag_names {
                    if let Some(tid) = resolved_tags.get(name)
                        && seen_tag_ids.insert(*tid)
                    {
                        tag_ids.push(*tid);
                    }
                }
                sqlx::query("DELETE FROM watch_tags WHERE watch_id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                if !tag_ids.is_empty() {
                    sqlx::query(
                        "INSERT INTO watch_tags (watch_id, tag_id) SELECT $1, unnest($2::uuid[]) \
                         ON CONFLICT DO NOTHING",
                    )
                    .bind(id)
                    .bind(&tag_ids)
                    .execute(&mut *tx)
                    .await?;
                }
                // The imported list replaces the watch's channels (also on overwrite).
                sqlx::query("DELETE FROM watch_channels WHERE watch_id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                if !resolved_channels.is_empty() {
                    sqlx::query(
                        "INSERT INTO watch_channels (watch_id, channel_id) \
                         SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING",
                    )
                    .bind(id)
                    .bind(&resolved_channels)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            None => {
                let next = first_run(&config, &rules.data.default_tz, None);
                new_watches.push((id, config, next));
                for name in tag_names {
                    new_watch_tags.push((id, name));
                }
                for channel in resolved_channels {
                    new_watch_channels.push((id, channel));
                }
                it.action = Action::Create;
            }
        }
        seen.extend(url);
        it.status = if notes.is_empty() {
            Status::Mapped
        } else {
            Status::MappedWithChanges
        };
        it.reasons = notes;
        it.id = Some(id);
        items.push(it);
    }

    // Flush newly created watches and their tag/channel mappings in bulk.
    if !new_watches.is_empty() {
        watches::create_batch(tx, ws, &new_watches).await?;
    }
    if !new_watch_tags.is_empty() {
        let resolved_tags =
            resolve_and_lock_tags(tx, ws, new_watch_tags.iter().map(|(_, n)| n.as_str())).await?;
        const PAIR_CHUNK: usize = 5000;
        for chunk in new_watch_tags.chunks(PAIR_CHUNK) {
            let mut w_ids = Vec::with_capacity(chunk.len());
            let mut t_ids = Vec::with_capacity(chunk.len());
            for (wid, name) in chunk {
                if let Some(tid) = resolved_tags.get(name) {
                    w_ids.push(*wid);
                    t_ids.push(*tid);
                }
            }
            if !w_ids.is_empty() {
                sqlx::query(
                    "INSERT INTO watch_tags (watch_id, tag_id) \
                     SELECT * FROM unnest($1::uuid[], $2::uuid[]) \
                     ON CONFLICT DO NOTHING",
                )
                .bind(&w_ids)
                .bind(&t_ids)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    if !new_watch_channels.is_empty() {
        const PAIR_CHUNK: usize = 5000;
        for chunk in new_watch_channels.chunks(PAIR_CHUNK) {
            let w_ids: Vec<Uuid> = chunk.iter().map(|(w, _)| *w).collect();
            let c_ids: Vec<Uuid> = chunk.iter().map(|(_, c)| *c).collect();
            sqlx::query(
                "INSERT INTO watch_channels (watch_id, channel_id) \
                 SELECT * FROM unnest($1::uuid[], $2::uuid[]) \
                 ON CONFLICT DO NOTHING",
            )
            .bind(&w_ids)
            .bind(&c_ids)
            .execute(&mut *tx)
            .await?;
        }
    }
    Ok(())
}

/// Bulk-resolve requested tag names in `ws`, creating any missing ones and
/// locking all resolved `tags` rows `FOR SHARE` until commit so concurrent
/// renames or deletions cannot mis-map or trigger FK violations. Uses
/// PostgreSQL's `lower()` exclusively so matching is always consistent with
/// `tags_workspace_name_idx` under any database collation (including `C`).
async fn resolve_and_lock_tags<'a>(
    tx: &mut PgConnection,
    ws: WorkspaceId,
    names: impl IntoIterator<Item = &'a str>,
) -> sqlx::Result<HashMap<String, Uuid>> {
    let mut unique: Vec<&str> = names.into_iter().collect();
    unique.sort_unstable();
    unique.dedup();
    if unique.is_empty() {
        return Ok(HashMap::new());
    }

    let mut resolved: HashMap<String, Uuid> = HashMap::with_capacity(unique.len());
    for _ in 0..8 {
        let remaining: Vec<&str> = unique
            .iter()
            .copied()
            .filter(|n| !resolved.contains_key(*n))
            .collect();
        if remaining.is_empty() {
            break;
        }
        let rows: Vec<(String, Uuid)> = sqlx::query_as(
            "SELECT req.name, t.id \
             FROM unnest($2::text[]) AS req(name) \
             JOIN tags t ON t.workspace_id = $1 AND lower(t.name) = lower(req.name) \
             ORDER BY t.id \
             FOR SHARE OF t",
        )
        .bind(ws)
        .bind(&remaining)
        .fetch_all(&mut *tx)
        .await?;
        for (name, id) in rows {
            resolved.insert(name, id);
        }
        let missing: Vec<&str> = remaining
            .into_iter()
            .filter(|n| !resolved.contains_key(*n))
            .collect();
        if missing.is_empty() {
            break;
        }
        let ids: Vec<Uuid> = (0..missing.len()).map(|_| Uuid::new_v4()).collect();
        sqlx::query(
            "INSERT INTO tags (id, name, colour, workspace_id) \
             SELECT id, name, $3, $4 FROM unnest($1::uuid[], $2::text[]) AS t(id, name) \
             ON CONFLICT DO NOTHING",
        )
        .bind(&ids)
        .bind(&missing)
        .bind(tags::PALETTE[0].1)
        .bind(ws)
        .execute(&mut *tx)
        .await?;
    }
    Ok(resolved)
}

/// Trimmed, de-duplicated tag names, or why they cannot be used.
fn clean_tags(names: &[String]) -> Result<Vec<String>, String> {
    let max_len = crate::api::tags::MAX_NAME_LEN;
    let mut out: Vec<String> = Vec::new();
    for name in names.iter().map(|n| n.trim()) {
        if name.is_empty() || name.chars().count() > max_len || name.chars().any(char::is_control) {
            return Err(format!(
                "tag names must be 1 to {max_len} printable characters"
            ));
        }
        if !out.iter().any(|t| t.eq_ignore_ascii_case(name)) {
            if out.len() == crate::api::watches::MAX_TAGS_PER_WATCH {
                return Err(format!(
                    "a watch can have at most {} tags",
                    crate::api::watches::MAX_TAGS_PER_WATCH
                ));
            }
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

/// Create channels that do not exist by name, disabled and without a
/// signing secret (secrets are never exported). Returns every channel id by
/// name, for mapping watches.
async fn import_channels(
    tx: &mut PgConnection,
    ws: WorkspaceId,
    rules: Rules<'_>,
    channels: &[ExportedChannel],
    items: &mut Vec<Item>,
) -> sqlx::Result<HashMap<String, Uuid>> {
    // Names map watches to channels. A name used by more than one channel
    // (here or in the file) is ambiguous and maps nothing.
    let mut ids: HashMap<String, Uuid> = HashMap::new();
    let mut ambiguous: HashSet<String> = HashSet::new();
    let existing: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT name, id FROM alert_channels WHERE workspace_id = $1 ORDER BY created_at",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    for (name, id) in existing {
        if ids.insert(name.clone(), id).is_some() {
            ambiguous.insert(name);
        }
    }
    let mut in_file: HashSet<String> = HashSet::new();
    for channel in channels {
        let name = channel.name.trim().to_owned();
        if !in_file.insert(name.clone()) {
            ambiguous.insert(name);
        }
    }
    for (index, channel) in channels.iter().enumerate() {
        let mut it = item("channel", index, &channel.name);
        let key = channel.name.trim();
        if ambiguous.contains(key) {
            items.push(skipped(
                it,
                vec![
                    "more than one channel has this name, so watches cannot be mapped to it; \
                      rename them and map watches by hand"
                        .into(),
                ],
            ));
            continue;
        }
        if let Some(id) = ids.get(key) {
            it.reasons = vec!["a channel with this name exists; watches are mapped to it".into()];
            it.id = Some(*id);
            items.push(it);
            continue;
        }
        let url = channel.config.get("url").cloned().unwrap_or(Value::Null);
        let checked = (channel.kind == "webhook")
            .then_some(())
            .ok_or_else(|| format!("{} channels are not supported", channel.kind))
            .and_then(|()| validate_url(&url).map_err(|e| format!("url {e}")))
            .and_then(|u| {
                check_url(&rules.data.ssrf, &u)
                    .map(|()| u)
                    .map_err(|e| format!("url: {e}"))
            });
        let url = match checked {
            Ok(url) => url,
            Err(reason) => {
                items.push(skipped(it, vec![reason]));
                continue;
            }
        };
        let name: String = key.chars().take(200).collect();
        if name.is_empty() || name.chars().any(char::is_control) {
            items.push(skipped(it, vec!["name is empty".into()]));
            continue;
        }
        let severity = crate::signals::Severity::parse(&channel.min_severity)
            .unwrap_or(crate::signals::Severity::None);
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO alert_channels (id, kind, name, config, min_severity, enabled, \
                 workspace_id) \
             VALUES ($1, 'webhook', $2, $3, $4, false, $5)",
        )
        .bind(id)
        .bind(&name)
        .bind(json!({ "url": url }))
        .bind(severity.as_str())
        .bind(ws)
        .execute(&mut *tx)
        .await?;
        ids.insert(key.to_owned(), id);
        it.status = Status::MappedWithChanges;
        it.action = Action::Create;
        it.reasons = vec![
            "signing secrets are never exported: set a new secret, then enable the channel".into(),
        ];
        it.id = Some(id);
        items.push(it);
    }
    for name in &ambiguous {
        ids.remove(name);
    }
    Ok(ids)
}

async fn import_tags(
    tx: &mut PgConnection,
    ws: WorkspaceId,
    exported: &[ExportedTag],
    items: &mut Vec<Item>,
) -> sqlx::Result<()> {
    for (index, tag) in exported.iter().enumerate() {
        let mut it = item("tag", index, &tag.name);
        let name = tag.name.trim();
        if name.is_empty()
            || name.chars().count() > crate::api::tags::MAX_NAME_LEN
            || name.chars().any(char::is_control)
        {
            items.push(skipped(
                it,
                vec!["name must be 1 to 50 printable characters".into()],
            ));
            continue;
        }
        let colour = tags::PALETTE
            .iter()
            .find(|(_, hex)| hex.eq_ignore_ascii_case(&tag.colour))
            .map(|(_, hex)| *hex);
        if colour.is_none() {
            it.reasons.push(format!(
                "colour {} is not in the palette; using slate",
                tag.colour
            ));
            it.status = Status::MappedWithChanges;
        }
        let inserted: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO tags (id, name, colour, workspace_id) VALUES ($1, $2, $3, $4) \
             ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(Uuid::new_v4())
        .bind(name)
        .bind(colour.unwrap_or(tags::PALETTE[0].1))
        .bind(ws)
        .fetch_optional(&mut *tx)
        .await?;
        if inserted.is_some() {
            it.action = Action::Create;
            it.id = inserted;
        } else {
            it.reasons.push("a tag with this name exists".into());
        }
        items.push(it);
    }
    Ok(())
}

async fn import_settings(
    tx: &mut PgConnection,
    allowed: bool,
    imported: &Map<String, Value>,
    policy: ConflictPolicy,
    items: &mut Vec<Item>,
) -> sqlx::Result<()> {
    for (index, (key, value)) in imported.iter().enumerate() {
        let it = item("settings", index, key);
        if !allowed {
            items.push(skipped(
                it,
                vec!["instance settings can only be imported by an instance admin".into()],
            ));
            continue;
        }
        if key != retention::SETTINGS_KEY {
            items.push(skipped(it, vec!["unknown setting".into()]));
            continue;
        }
        let overrides = match retention::Overrides::validate(value) {
            Ok(o) => o,
            Err(e) => {
                items.push(skipped(it, vec![e]));
                continue;
            }
        };
        let value = serde_json::to_value(overrides).expect("json");
        // Decided by the write itself, so a setting saved meanwhile is kept
        // unless the policy is overwrite.
        let inserted: Option<bool> = sqlx::query_scalar(
            "INSERT INTO settings (key, value) VALUES ($1, $2) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now() \
                 WHERE $3 \
             RETURNING (xmax = 0)",
        )
        .bind(key)
        .bind(&value)
        .bind(policy == ConflictPolicy::Overwrite)
        .fetch_optional(&mut *tx)
        .await?;
        match inserted {
            None => items.push(skipped(
                it,
                vec!["kept this instance's setting; import with conflict_policy=overwrite to replace it".into()],
            )),
            Some(created) => items.push(Item {
                action: if created {
                    Action::Create
                } else {
                    Action::Overwrite
                },
                ..it
            }),
        }
    }
    Ok(())
}

/// Stored reports, newest first, without their items.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct JobSummary {
    pub id: Uuid,
    pub source: String,
    pub dry_run: bool,
    pub conflict_policy: String,
    pub created_at: DateTime<Utc>,
    pub summary: Json<Summary>,
}

pub async fn list_jobs(
    pool: &PgPool,
    ws: WorkspaceId,
    limit: i64,
) -> sqlx::Result<Vec<JobSummary>> {
    sqlx::query_as(
        "SELECT id, source, dry_run, conflict_policy, created_at, summary FROM import_jobs \
         WHERE workspace_id = $2 ORDER BY created_at DESC, id DESC LIMIT $1",
    )
    .bind(limit)
    .bind(ws)
    .fetch_all(pool)
    .await
}

pub async fn get_job(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<Option<Report>> {
    sqlx::query_as(
        "SELECT id, source, dry_run, conflict_policy, created_at, summary, report \
         FROM import_jobs WHERE id = $1 AND workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(pool)
    .await
}

/// Watch fields a Lookout export may carry. Others are reported and
/// dropped, so a newer export still imports.
pub const WATCH_FIELDS: &[&str] = &[
    "name",
    "url",
    "interval_secs",
    "enabled",
    "include_selectors",
    "exclude_selectors",
    "ignore_selectors",
    "severity_overrides",
    "script_allowlist",
    "ignore_robots",
    "alert_min_severity",
    "ai_enabled",
    "extract_mode",
    "json_path",
    "ignore_text",
    "ignore_regex",
    "ignore_whitespace",
    "ignore_case",
    "trigger_rules",
    "request",
    "schedule",
    "retention_days",
    "retention_snapshots",
    "render_mode",
    "viewport_width",
    "viewport_height",
    "wait_until",
    "visual_threshold_pct",
    "mask_selectors",
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    #[error("not a Lookout export: \"format\" must be \"{}\"", super::FORMAT)]
    NotLookout,
    #[error(
        "schema_version {0} is newer than this Lookout supports ({max}); upgrade Lookout first",
        max = super::SCHEMA_VERSION
    )]
    TooNew(u64),
    #[error("{0}")]
    Invalid(String),
}

/// Parse a `lookout-export` document.
pub fn parse_lookout(doc: Value) -> Result<Parsed, FormatError> {
    let Value::Object(mut doc) = doc else {
        return Err(FormatError::NotLookout);
    };
    if doc.get("format").and_then(Value::as_str) != Some(super::FORMAT) {
        return Err(FormatError::NotLookout);
    }
    let version = doc
        .get("schema_version")
        .and_then(Value::as_u64)
        .filter(|v| *v >= 1)
        .ok_or_else(|| FormatError::Invalid("schema_version must be a positive integer".into()))?;
    if version > u64::from(super::SCHEMA_VERSION) {
        return Err(FormatError::TooNew(version));
    }
    let mut parsed = Parsed::default();
    for key in doc.keys() {
        if !matches!(
            key.as_str(),
            "format"
                | "schema_version"
                | "exported_at"
                | "lookout_version"
                | "watches"
                | "channels"
                | "tags"
                | "settings"
                | "history"
        ) {
            parsed
                .warnings
                .push(format!("unknown section \"{key}\" was ignored"));
        }
    }
    if doc
        .get("history")
        .is_some_and(|h| h.as_array().is_some_and(|a| !a.is_empty()))
    {
        parsed
            .warnings
            .push("change history is kept in the file but not imported".into());
    }
    let list = |doc: &mut Map<String, Value>, key: &str| -> Result<Vec<Value>, FormatError> {
        match doc.remove(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => Ok(items),
            Some(_) => Err(FormatError::Invalid(format!("{key} must be an array"))),
        }
    };
    let watches = list(&mut doc, "watches")?;
    if watches.len() > super::MAX_IMPORT_WATCHES {
        return Err(FormatError::Invalid(format!(
            "at most {} watches can be imported at once; export in chunks with ?offset=&limit=",
            super::MAX_IMPORT_WATCHES
        )));
    }
    for (i, w) in watches.into_iter().enumerate() {
        parsed
            .watches
            .push(lookout_watch(w).unwrap_or_else(|reason| Candidate {
                skip: Some(format!("watches[{i}]: {reason}")),
                ..Candidate::default()
            }));
    }
    for (i, c) in list(&mut doc, "channels")?.into_iter().enumerate() {
        let channel = serde_json::from_value(c)
            .map_err(|e| FormatError::Invalid(format!("channels[{i}]: {e}")))?;
        parsed.channels.push(channel);
    }
    for (i, t) in list(&mut doc, "tags")?.into_iter().enumerate() {
        let tag = serde_json::from_value(t)
            .map_err(|e| FormatError::Invalid(format!("tags[{i}]: {e}")))?;
        parsed.tags.push(tag);
    }
    match doc.remove("settings") {
        None | Some(Value::Null) => {}
        Some(Value::Object(s)) => parsed.settings = s,
        Some(_) => return Err(FormatError::Invalid("settings must be an object".into())),
    }
    Ok(parsed)
}

fn lookout_watch(value: Value) -> Result<Candidate, String> {
    let Value::Object(mut fields) = value else {
        return Err("must be an object".into());
    };
    let mut candidate = Candidate::default();
    // An omitted list is empty; a list of the wrong shape is an error, not
    // silently dropped.
    let strings = |key: &str, v: Option<Value>| -> Result<Vec<String>, String> {
        match v {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(v) => {
                serde_json::from_value(v).map_err(|_| format!("{key} must be an array of names"))
            }
        }
    };
    candidate.tags = strings("tags", fields.remove("tags"))?;
    candidate.channels = strings("channels", fields.remove("channels"))?;
    let unknown: Vec<String> = fields
        .keys()
        .filter(|k| !WATCH_FIELDS.contains(&k.as_str()))
        .cloned()
        .collect();
    for key in unknown {
        fields.remove(&key);
        candidate
            .notes
            .push(format!("unknown field \"{key}\" was ignored"));
    }
    // Header values and bodies are never exported: keep the method,
    // user agent and timeout, and list what must be re-entered.
    if let Some(Value::Object(request)) = fields.get_mut("request") {
        let names: Vec<String> =
            strings("header_names", request.remove("header_names")).unwrap_or_default();
        if !names.is_empty() {
            candidate.notes.push(format!(
                "header values are not exported; re-enter: {}",
                names.join(", ")
            ));
        }
        if request.remove("body_set") == Some(Value::Bool(true)) {
            candidate
                .notes
                .push("the request body is not exported; re-enter it".into());
        }
    }
    candidate.fields = fields;
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookout_format_checks() {
        assert_eq!(
            parse_lookout(json!([])).unwrap_err(),
            FormatError::NotLookout
        );
        assert_eq!(
            parse_lookout(json!({"format": "lookout-export", "schema_version": 99})).unwrap_err(),
            FormatError::TooNew(99)
        );
        let parsed = parse_lookout(json!({
            "format": "lookout-export", "schema_version": 1, "extra": {},
            "watches": [
                {"url": "https://a.example/", "interval_secs": 60, "future_field": 1,
                 "tags": ["prod"], "request": {"method": "GET", "header_names": ["authorization"]}},
                "not an object"
            ]
        }))
        .unwrap();
        assert_eq!(parsed.warnings, ["unknown section \"extra\" was ignored"]);
        let w = &parsed.watches[0];
        assert_eq!(w.tags, ["prod"]);
        assert!(!w.fields.contains_key("future_field"));
        assert!(
            w.notes
                .iter()
                .any(|n| n.contains("re-enter: authorization"))
        );
        assert_eq!(w.fields["request"], json!({"method": "GET"}));
        assert!(parsed.watches[1].skip.is_some());
        assert!(ConflictPolicy::parse(Some("merge")).is_err());
    }

    #[test]
    fn tag_names_are_checked() {
        assert_eq!(
            clean_tags(&[" Prod ".into(), "prod".into(), "Web".into()]).unwrap(),
            ["Prod", "Web"]
        );
        assert!(clean_tags(&["".into()]).is_err());
        assert!(clean_tags(&["x".repeat(51)]).is_err());
        let many: Vec<String> = (0..21).map(|i| format!("t{i}")).collect();
        assert!(clean_tags(&many).is_err());
    }
}
