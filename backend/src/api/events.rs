//! Server-sent events live change feed: `GET /api/v1/events` (#125).
//!
//! Streams new workspace changes as `event: change` frames carrying
//! [`crate::db::changes::ChangeSummary`] JSON and a strictly monotonic integer
//! `id:` (the `changes.seq` column) for `Last-Event-ID` resume.
//!
//! Low-latency delivery across separate `api` and `worker` processes uses
//! Postgres `LISTEN lookout_changes` (triggered on `INSERT INTO changes`) with
//! a lightweight periodic poll fallback. Active streams are bounded per caller
//! (API token, browser session, or open-auth workspace) and emit periodic SSE
//! heartbeat comments so proxies keep connections open.

use std::collections::HashMap;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::extract::{Extension, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::Stream;
use serde::Deserialize;
use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::sync::{Notify, mpsc};
use uuid::Uuid;

use super::AppState;
use super::access::{Access, Via};
use super::error::ApiError;
use super::extract::{Query, optional_uuid};
use crate::db::WorkspaceId;
use crate::db::changes;
use crate::signals::Severity;

pub static LAST_EVENT_ID: HeaderName = HeaderName::from_static("last-event-id");
pub static X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

const LISTEN_CHANNEL: &str = "lookout_changes";
const BATCH_SIZE: i64 = 100;

/// Shared SSE connection tracker and Postgres LISTEN/NOTIFY broadcaster.
#[derive(Clone)]
pub struct EventHub {
    pool: PgPool,
    max_per_caller: usize,
    heartbeat: Duration,
    poll_interval: Duration,
    active: Arc<Mutex<HashMap<String, usize>>>,
    notify: Arc<Notify>,
    listener_started: Arc<AtomicBool>,
}

impl EventHub {
    pub fn new(
        pool: PgPool,
        max_per_caller: usize,
        heartbeat: Duration,
        poll_interval: Duration,
    ) -> Self {
        Self {
            pool,
            max_per_caller,
            heartbeat,
            poll_interval,
            active: Arc::default(),
            notify: Arc::new(Notify::new()),
            listener_started: Arc::new(AtomicBool::new(false)),
        }
    }

    fn ensure_listener(&self) {
        if self.listener_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let pool = self.pool.clone();
        let notify: Weak<Notify> = Arc::downgrade(&self.notify);
        tokio::spawn(async move {
            run_pg_listener(pool, notify).await;
        });
    }

    /// Acquire one stream slot for `caller_key`, or `None` if at the limit.
    pub fn try_acquire(&self, caller_key: String) -> Option<ConnectionGuard> {
        if self.max_per_caller == 0 {
            return Some(ConnectionGuard {
                active: None,
                caller_key,
            });
        }
        let mut counts = self.active.lock().expect("sse active map");
        let count = counts.entry(caller_key.clone()).or_insert(0);
        if *count >= self.max_per_caller {
            return None;
        }
        *count += 1;
        Some(ConnectionGuard {
            active: Some(Arc::clone(&self.active)),
            caller_key,
        })
    }

    /// Current active stream count for `caller_key` (for diagnostics and tests).
    pub fn active_count(&self, caller_key: &str) -> usize {
        self.active
            .lock()
            .expect("sse active map")
            .get(caller_key)
            .copied()
            .unwrap_or(0)
    }
}

/// Releases a caller's SSE connection slot immediately when the stream drops.
pub struct ConnectionGuard {
    active: Option<Arc<Mutex<HashMap<String, usize>>>>,
    caller_key: String,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if let Some(active) = &self.active {
            let mut counts = active.lock().expect("sse active map");
            if let Some(count) = counts.get_mut(&self.caller_key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    counts.remove(&self.caller_key);
                }
            }
        }
    }
}

async fn run_pg_listener(pool: PgPool, notify: Weak<Notify>) {
    let mut backoff = Duration::from_millis(250);
    loop {
        if notify.strong_count() == 0 {
            return;
        }
        match PgListener::connect_with(&pool).await {
            Ok(mut listener) => {
                if let Err(err) = listener.listen(LISTEN_CHANNEL).await {
                    tracing::warn!(error = %err, "failed to LISTEN on {LISTEN_CHANNEL}");
                } else {
                    backoff = Duration::from_millis(250);
                    loop {
                        match tokio::time::timeout(Duration::from_secs(30), listener.recv()).await {
                            Ok(Ok(_)) => {
                                let Some(n) = notify.upgrade() else {
                                    return;
                                };
                                n.notify_waiters();
                            }
                            Ok(Err(err)) => {
                                tracing::warn!(error = %err, "PgListener error; reconnecting");
                                break;
                            }
                            Err(_) => {
                                // Periodic liveness check so dropped hubs exit promptly.
                                if notify.strong_count() == 0 {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, "could not start PgListener; using poll fallback");
            }
        }
        if notify.strong_count() == 0 {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

#[derive(Deserialize)]
pub struct EventParams {
    pub watch_id: Option<String>,
    pub severity: Option<String>,
    pub last_event_id: Option<String>,
}

fn caller_key(access: &Access) -> String {
    match access.via {
        Via::Token(id) => format!("token:{id}"),
        Via::Session(id) => format!("session:{id}"),
        Via::Open => format!("open:{}", access.workspace.0),
    }
}

fn parse_last_event_id(
    headers: &HeaderMap,
    query_fallback: Option<&str>,
) -> Result<Option<i64>, ApiError> {
    let raw = match headers.get(&LAST_EVENT_ID) {
        Some(v) => Some(
            v.to_str()
                .map_err(|_| {
                    ApiError::bad_request(
                        "invalid_header",
                        "Last-Event-ID must be a non-negative integer",
                    )
                })?
                .trim(),
        ),
        None => query_fallback.map(str::trim).filter(|s| !s.is_empty()),
    };
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = raw.parse::<i64>().ok().filter(|&n| n >= 0).ok_or_else(|| {
        ApiError::bad_request(
            "invalid_header",
            "Last-Event-ID must be a non-negative integer",
        )
    })?;
    Ok(Some(parsed))
}

struct GuardedStream {
    rx: mpsc::Receiver<Result<Event, Infallible>>,
    _guard: ConnectionGuard,
}

impl Stream for GuardedStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

/// `GET /api/v1/events`: live workspace change stream (Server-Sent Events).
pub async fn stream(
    State(state): State<AppState>,
    Extension(hub): Extension<EventHub>,
    access: Access,
    headers: HeaderMap,
    Query(params): Query<EventParams>,
) -> Result<Response, ApiError> {
    let watch_id = optional_uuid("watch_id", params.watch_id.as_deref())?;
    let severity = match params.severity.as_deref() {
        None | Some("") => None,
        Some(raw) => Some(
            Severity::parse(raw)
                .map(|s| s.as_str().to_owned())
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_query",
                        "severity must be one of none, low, medium, high, critical",
                    )
                })?,
        ),
    };
    let requested_seq = parse_last_event_id(&headers, params.last_event_id.as_deref())?;

    let key = caller_key(&access);
    let Some(guard) = hub.try_acquire(key) else {
        let mut resp = ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_streams",
            format!(
                "too many concurrent event streams (limit {})",
                hub.max_per_caller
            ),
        )
        .into_response();
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
        return Ok(resp);
    };

    let start_seq = match requested_seq {
        Some(seq) => seq,
        None => changes::latest_seq(&state.pool).await?,
    };

    hub.ensure_listener();
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    let pool = state.pool.clone();
    let ws = access.workspace;
    let notify = Arc::clone(&hub.notify);
    let poll_interval = hub.poll_interval;

    tokio::spawn(async move {
        let mut cursor = start_seq;
        let mut poll = tokio::time::interval(poll_interval);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate first tick so the loop only sleeps after the
        // initial catch-up drain.
        poll.tick().await;
        loop {
            match drain_changes(&pool, ws, &mut cursor, watch_id, severity.as_deref(), &tx).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(err) => {
                    tracing::warn!(error = %err, "SSE change feed query failed");
                }
            }
            let notified = notify.notified();
            tokio::select! {
                biased;
                () = tx.closed() => break,
                () = notified => {}
                _ = poll.tick() => {}
            }
        }
    });

    let sse = Sse::new(GuardedStream { rx, _guard: guard })
        .keep_alive(KeepAlive::new().interval(hub.heartbeat).text("heartbeat"));
    let mut response = sse.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
        .headers_mut()
        .insert(X_ACCEL_BUFFERING.clone(), HeaderValue::from_static("no"));
    Ok(response)
}

async fn drain_changes(
    pool: &PgPool,
    ws: WorkspaceId,
    cursor: &mut i64,
    watch_id: Option<Uuid>,
    severity: Option<&str>,
    tx: &mpsc::Sender<Result<Event, Infallible>>,
) -> sqlx::Result<bool> {
    loop {
        let rows =
            changes::list_after_seq(pool, ws, *cursor, watch_id, severity, BATCH_SIZE).await?;
        if rows.is_empty() {
            return Ok(true);
        }
        let batch_len = rows.len() as i64;
        for row in rows {
            let payload = match serde_json::to_string(&row.summary) {
                Ok(json) => json,
                Err(err) => {
                    tracing::error!(error = %err, change_id = %row.summary.id, "failed to serialise SSE change event");
                    continue;
                }
            };
            let event = Event::default()
                .id(row.seq.to_string())
                .event("change")
                .data(payload);
            if tx.send(Ok(event)).await.is_err() {
                return Ok(false);
            }
            *cursor = row.seq;
        }
        if batch_len < BATCH_SIZE {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_event_id_parsing() {
        let mut h = HeaderMap::new();
        assert_eq!(parse_last_event_id(&h, None).unwrap(), None);
        assert_eq!(parse_last_event_id(&h, Some("42")).unwrap(), Some(42));
        h.insert(LAST_EVENT_ID.clone(), HeaderValue::from_static("99"));
        // Header wins over query fallback.
        assert_eq!(parse_last_event_id(&h, Some("42")).unwrap(), Some(99));
        h.insert(LAST_EVENT_ID.clone(), HeaderValue::from_static("-1"));
        assert!(parse_last_event_id(&h, None).is_err());
        h.insert(LAST_EVENT_ID.clone(), HeaderValue::from_static("abc"));
        assert!(parse_last_event_id(&h, None).is_err());
    }

    #[tokio::test]
    async fn connection_limit_enforced_and_released_on_drop() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://nobody:nothing@127.0.0.1:1/none")
            .unwrap();
        let hub = EventHub::new(pool, 2, Duration::from_secs(15), Duration::from_secs(1));
        let g1 = hub.try_acquire("token:a".into()).unwrap();
        let g2 = hub.try_acquire("token:a".into()).unwrap();
        assert!(hub.try_acquire("token:a".into()).is_none());
        // Different token is independent.
        let _other = hub.try_acquire("token:b".into()).unwrap();
        assert_eq!(hub.active_count("token:a"), 2);
        drop(g1);
        assert_eq!(hub.active_count("token:a"), 1);
        let _g3 = hub.try_acquire("token:a".into()).unwrap();
        drop(g2);
        assert_eq!(hub.active_count("token:a"), 1);
    }
}
