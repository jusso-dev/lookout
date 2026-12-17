//! Transparent body & diff storage layer combining zstd compression (#168) and
//! optional threshold-based object storage offloading (#171).

use std::sync::Arc;

use sqlx::PgPool;
use uuid::Uuid;

use super::compression::{
    self, CompressionError, DEFAULT_MAX_DECOMPRESSED_BYTES, Encoding, MIN_COMPRESS_BYTES,
};
use super::object_store::{ObjectKey, ObjectNamespace, ObjectStore, ObjectStoreError};

/// Default threshold above which snapshot bodies are offloaded to object
/// storage when an [`ObjectStore`] is configured (64 KiB).
pub const DEFAULT_OFFLOAD_THRESHOLD_BYTES: usize = 64 * 1024;

/// Runtime body & diff storage settings passed into API, worker and retention.
#[derive(Debug, Clone)]
pub struct BodyStorage {
    pub compress_bodies: bool,
    pub offload_threshold_bytes: usize,
    pub max_decompressed_bytes: usize,
    pub object_store: Option<Arc<dyn ObjectStore>>,
}

impl Default for BodyStorage {
    fn default() -> Self {
        Self {
            compress_bodies: true,
            offload_threshold_bytes: DEFAULT_OFFLOAD_THRESHOLD_BYTES,
            max_decompressed_bytes: DEFAULT_MAX_DECOMPRESSED_BYTES,
            object_store: None,
        }
    }
}

/// A prepared snapshot body ready to bind into `INSERT INTO snapshots`.
#[derive(Debug, Clone)]
pub struct PreparedBody {
    pub encoding: Encoding,
    pub plain: Option<String>,
    pub compressed: Option<Vec<u8>>,
    pub object_ref: Option<String>,
    pub object_ref_bytes: i32,
}

impl PreparedBody {
    pub fn plain(text: String) -> Self {
        Self {
            encoding: Encoding::Plain,
            plain: Some(text),
            compressed: None,
            object_ref: None,
            object_ref_bytes: 0,
        }
    }
}

/// Raw storage columns read back from `snapshots`.
#[derive(Debug, Clone)]
pub struct StoredBody {
    pub encoding: String,
    pub plain: Option<String>,
    pub compressed: Option<Vec<u8>>,
    pub object_ref: Option<String>,
}

/// A prepared change diff ready to bind into `INSERT INTO changes`.
#[derive(Debug, Clone)]
pub struct PreparedDiff {
    pub encoding: Encoding,
    pub plain: Option<String>,
    pub compressed: Option<Vec<u8>>,
}

impl PreparedDiff {
    pub fn plain(text: String) -> Self {
        Self {
            encoding: Encoding::Plain,
            plain: Some(text),
            compressed: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BodyReadError {
    #[error("{0}")]
    Compression(#[from] CompressionError),
    #[error("{0}")]
    ObjectStore(#[from] ObjectStoreError),
}

impl BodyStorage {
    /// Prepare a snapshot body for insertion: optionally compress with zstd and
    /// offload to object storage when `text.len() >= offload_threshold_bytes`.
    ///
    /// If object storage upload fails transiently, logs a warning and falls back
    /// to storing inline in Postgres so monitoring checks continue uninterrupted.
    pub async fn prepare_body(&self, text: &str) -> PreparedBody {
        let compressed = if self.compress_bodies {
            match compression::compress_if_smaller(text) {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "zstd body compression failed; storing plain");
                    None
                }
            }
        } else {
            None
        };

        if let Some(store) = &self.object_store
            && text.len() >= self.offload_threshold_bytes
        {
            let (encoding, bytes, ext, content_type) = match &compressed {
                Some(zst) => (Encoding::Zstd, zst.clone(), "zst", "application/zstd"),
                None => (
                    Encoding::Plain,
                    text.as_bytes().to_vec(),
                    "txt",
                    "text/plain; charset=utf-8",
                ),
            };
            let stored_len = i32::try_from(bytes.len()).unwrap_or(i32::MAX);
            let key = ObjectKey::generate(ObjectNamespace::Bodies, ext);
            match store.put(key.as_str(), bytes, content_type).await {
                Ok(()) => {
                    return PreparedBody {
                        encoding,
                        plain: None,
                        compressed: None,
                        object_ref: Some(key.as_str().to_owned()),
                        object_ref_bytes: stored_len,
                    };
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        key = %key,
                        "failed to offload snapshot body to object store; falling back to Postgres"
                    );
                }
            }
        }

        match compressed {
            Some(zst) => PreparedBody {
                encoding: Encoding::Zstd,
                plain: None,
                compressed: Some(zst),
                object_ref: None,
                object_ref_bytes: 0,
            },
            None => PreparedBody::plain(text.to_owned()),
        }
    }

    /// Clean up an offloaded object if the enclosing database transaction did
    /// not commit (for example when a worker loses its lease).
    pub async fn discard_prepared(&self, prepared: &PreparedBody) {
        if let (Some(store), Some(key)) = (&self.object_store, &prepared.object_ref)
            && let Err(e) = store.delete(key).await
        {
            tracing::warn!(error = %e, key, "failed to clean up uncommitted object");
        }
    }

    /// Resolve a snapshot body from inline plain text, inline zstd bytes or
    /// object storage.
    ///
    /// Returns `Ok(None)` when an offloaded object is missing from the store
    /// (or when no object store is configured for a referenced key) so callers
    /// can fall back safely without panicking.
    pub async fn resolve_body(
        &self,
        snapshot_id: Uuid,
        stored: StoredBody,
    ) -> Result<Option<String>, BodyReadError> {
        let encoding = Encoding::parse(&stored.encoding)?;
        if let Some(key) = stored.object_ref {
            let Some(store) = &self.object_store else {
                tracing::warn!(
                    %snapshot_id,
                    body_ref = %key,
                    "snapshot body is stored in object storage, but no object store is configured"
                );
                return Ok(None);
            };
            let max_raw = self.max_decompressed_bytes;
            let Some(bytes) = store.get(&key, max_raw).await? else {
                tracing::warn!(
                    %snapshot_id,
                    body_ref = %key,
                    "offloaded snapshot body is missing from object storage"
                );
                return Ok(None);
            };
            return match encoding {
                Encoding::Plain => {
                    let text = String::from_utf8(bytes).map_err(CompressionError::from)?;
                    Ok(Some(text))
                }
                Encoding::Zstd => {
                    let text = compression::decompress_string_limited(
                        &bytes,
                        self.max_decompressed_bytes,
                    )?;
                    Ok(Some(text))
                }
            };
        }

        match encoding {
            Encoding::Plain => Ok(stored.plain),
            Encoding::Zstd => match stored.compressed {
                Some(bytes) => Ok(Some(compression::decompress_string_limited(
                    &bytes,
                    self.max_decompressed_bytes,
                )?)),
                None => Ok(None),
            },
        }
    }

    /// Prepare a change diff for insertion, compressing with zstd when enabled
    /// and beneficial.
    pub fn prepare_diff(&self, diff: &str) -> PreparedDiff {
        if self.compress_bodies {
            match compression::compress_if_smaller(diff) {
                Ok(Some(zst)) => {
                    return PreparedDiff {
                        encoding: Encoding::Zstd,
                        plain: None,
                        compressed: Some(zst),
                    };
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "zstd diff compression failed; storing plain");
                }
            }
        }
        PreparedDiff::plain(diff.to_owned())
    }

    /// Decode a stored change diff transparently from `plain` or `zstd`.
    pub fn decode_diff(
        &self,
        encoding: &str,
        plain: Option<String>,
        compressed: Option<Vec<u8>>,
    ) -> Result<String, CompressionError> {
        decode_diff_limited(encoding, plain, compressed, self.max_decompressed_bytes)
    }
}

/// Decode a change diff using an explicit decompression size cap.
pub fn decode_diff_limited(
    encoding: &str,
    plain: Option<String>,
    compressed: Option<Vec<u8>>,
    max_bytes: usize,
) -> Result<String, CompressionError> {
    match Encoding::parse(encoding)? {
        Encoding::Plain => Ok(plain.unwrap_or_default()),
        Encoding::Zstd => match compressed {
            Some(bytes) => compression::decompress_string_limited(&bytes, max_bytes),
            None => Ok(String::new()),
        },
    }
}

/// Delete object keys from `object_store`. Any key that fails to delete (or
/// cannot be deleted because no store is configured) is recorded in
/// `pending_object_deletes` so the retention loop retries it later.
pub async fn delete_objects(
    pool: &PgPool,
    object_store: Option<&dyn ObjectStore>,
    keys: &[String],
) -> usize {
    delete_objects_routed(pool, object_store, None, keys).await
}

/// Delete object keys, routing `screenshots/...` keys to `screenshot_store`
/// (falling back to `body_store`) and `bodies/...` keys to `body_store` (#98).
pub async fn delete_objects_routed(
    pool: &PgPool,
    body_store: Option<&dyn ObjectStore>,
    screenshot_store: Option<&dyn ObjectStore>,
    keys: &[String],
) -> usize {
    let mut deleted = 0usize;
    for key in keys {
        let target = if key.starts_with("screenshots/") {
            screenshot_store.or(body_store)
        } else {
            body_store
        };
        match target {
            Some(store) => match store.delete(key).await {
                Ok(()) => deleted += 1,
                Err(e) => {
                    tracing::warn!(error = %e, key, "failed to delete object; queueing retry");
                    enqueue_pending_delete(pool, key, &e.to_string()).await;
                }
            },
            None => {
                tracing::warn!(
                    key,
                    "object delete requested with no object store configured; queueing retry"
                );
                enqueue_pending_delete(pool, key, "no object store configured").await;
            }
        }
    }
    deleted
}

async fn enqueue_pending_delete(pool: &PgPool, key: &str, err: &str) {
    let _ = sqlx::query(
        "INSERT INTO pending_object_deletes (key, attempts, last_error) \
         VALUES ($1, 1, $2) \
         ON CONFLICT (key) DO UPDATE SET \
             attempts = pending_object_deletes.attempts + 1, \
             last_error = EXCLUDED.last_error",
    )
    .bind(key)
    .bind(err)
    .execute(pool)
    .await;
}

/// Retry up to `batch` queued object deletions. Returns the number of keys
/// successfully removed.
pub async fn drain_pending_deletes(
    pool: &PgPool,
    object_store: Option<&dyn ObjectStore>,
    batch: i64,
) -> sqlx::Result<usize> {
    drain_pending_deletes_routed(pool, object_store, None, batch).await
}

/// Retry up to `batch` queued object deletions across both body and screenshot stores (#98).
pub async fn drain_pending_deletes_routed(
    pool: &PgPool,
    body_store: Option<&dyn ObjectStore>,
    screenshot_store: Option<&dyn ObjectStore>,
    batch: i64,
) -> sqlx::Result<usize> {
    if body_store.is_none() && screenshot_store.is_none() {
        return Ok(0);
    }
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT key FROM pending_object_deletes ORDER BY created_at LIMIT $1")
            .bind(batch.max(1))
            .fetch_all(pool)
            .await?;
    let mut removed = 0usize;
    for key in keys {
        let target = if key.starts_with("screenshots/") {
            screenshot_store.or(body_store)
        } else {
            body_store
        };
        let Some(store) = target else {
            continue;
        };
        match store.delete(&key).await {
            Ok(()) => {
                sqlx::query("DELETE FROM pending_object_deletes WHERE key = $1")
                    .bind(&key)
                    .execute(pool)
                    .await?;
                removed += 1;
            }
            Err(e) => {
                tracing::warn!(error = %e, key, "pending object delete retry failed");
                enqueue_pending_delete(pool, &key, &e.to_string()).await;
            }
        }
    }
    Ok(removed)
}

/// Result of one lazy compression migration batch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompressionBatchReport {
    pub snapshots_compressed: u64,
    pub changes_compressed: u64,
    pub bytes_saved: i64,
}

/// Lazily compress up to `batch` existing uncompressed (`body_encoding = 'plain'`)
/// snapshot rows and up to `batch` uncompressed (`diff_encoding = 'plain'`)
/// change rows. Uses `FOR UPDATE SKIP LOCKED` so active checks are never blocked.
pub async fn compress_plain_batch(
    pool: &PgPool,
    batch: i64,
) -> sqlx::Result<CompressionBatchReport> {
    let limit = batch.max(1);
    let min_len = MIN_COMPRESS_BYTES as i32;
    let mut report = CompressionBatchReport::default();

    // 1. Snapshots
    let mut tx = pool.begin().await?;
    let snap_rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, body FROM snapshots \
         WHERE body_encoding = 'plain' AND body IS NOT NULL AND body_ref IS NULL \
           AND octet_length(body) >= $1 \
         ORDER BY id \
         LIMIT $2 \
         FOR UPDATE SKIP LOCKED",
    )
    .bind(min_len)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;

    for (id, body) in snap_rows {
        if let Ok(Some(compressed)) = compression::compress_if_smaller(&body) {
            let saved = body.len().saturating_sub(compressed.len()) as i64;
            sqlx::query(
                "UPDATE snapshots SET body_encoding = 'zstd', body = NULL, body_compressed = $2 \
                 WHERE id = $1 AND body_encoding = 'plain' AND body_ref IS NULL",
            )
            .bind(id)
            .bind(&compressed)
            .execute(&mut *tx)
            .await?;
            report.snapshots_compressed += 1;
            report.bytes_saved += saved;
        }
    }
    tx.commit().await?;

    // 2. Changes
    let mut tx = pool.begin().await?;
    let diff_rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, diff FROM changes \
         WHERE diff_encoding = 'plain' AND diff IS NOT NULL \
           AND octet_length(diff) >= $1 \
         ORDER BY id \
         LIMIT $2 \
         FOR UPDATE SKIP LOCKED",
    )
    .bind(min_len)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;

    for (id, diff) in diff_rows {
        if let Ok(Some(compressed)) = compression::compress_if_smaller(&diff) {
            let saved = diff.len().saturating_sub(compressed.len()) as i64;
            sqlx::query(
                "UPDATE changes SET diff_encoding = 'zstd', diff = NULL, diff_compressed = $2 \
                 WHERE id = $1 AND diff_encoding = 'plain'",
            )
            .bind(id)
            .bind(&compressed)
            .execute(&mut *tx)
            .await?;
            report.changes_compressed += 1;
            report.bytes_saved += saved;
        }
    }
    tx.commit().await?;

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::local::LocalObjectStore;

    #[tokio::test]
    async fn threshold_offloads_large_bodies_and_missing_object_falls_back_safely() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ObjectStore> = Arc::new(LocalObjectStore::new(dir.path()));
        let storage = BodyStorage {
            compress_bodies: true,
            offload_threshold_bytes: 100,
            max_decompressed_bytes: 1024 * 1024,
            object_store: Some(store.clone()),
        };

        // Small body stays inline (plain under 64 bytes).
        let small = storage.prepare_body("tiny body").await;
        assert!(small.object_ref.is_none());
        assert_eq!(small.encoding, Encoding::Plain);

        // Large body is compressed and offloaded by random reference key.
        let large_text = "large page body line\n".repeat(40);
        let large = storage.prepare_body(&large_text).await;
        let key = large.object_ref.clone().expect("should offload");
        assert!(key.starts_with("bodies/"));
        assert!(key.ends_with(".zst"));
        assert!(large.plain.is_none() && large.compressed.is_none());
        assert!(large.object_ref_bytes > 0 && (large.object_ref_bytes as usize) < large_text.len());

        // Round-trip resolve succeeds.
        let resolved = storage
            .resolve_body(
                Uuid::new_v4(),
                StoredBody {
                    encoding: large.encoding.as_str().to_owned(),
                    plain: None,
                    compressed: None,
                    object_ref: Some(key.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(resolved.as_deref(), Some(large_text.as_str()));

        // Delete the underlying object to simulate missing object in S3/disk.
        store.delete(&key).await.unwrap();
        let fallback = storage
            .resolve_body(
                Uuid::new_v4(),
                StoredBody {
                    encoding: large.encoding.as_str().to_owned(),
                    plain: None,
                    compressed: None,
                    object_ref: Some(key),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            fallback, None,
            "missing object must fall back safely to None"
        );
    }
}
