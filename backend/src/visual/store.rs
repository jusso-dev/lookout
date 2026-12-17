//! Screenshot & visual diff storage helper (#98).
//!
//! Reuses the shared [`ObjectStore`] trait (`LocalObjectStore` / `S3ObjectStore`)
//! under [`ObjectNamespace::Screenshots`] with random UUID keys so no user
//! input ever controls paths.

use std::sync::Arc;

use crate::storage::{ObjectKey, ObjectNamespace, ObjectStore, ObjectStoreError};

/// Maximum PNG size stored or served (20 MiB).
pub const MAX_SCREENSHOT_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ScreenshotStore {
    inner: Arc<dyn ObjectStore>,
}

impl ScreenshotStore {
    pub fn new(inner: Arc<dyn ObjectStore>) -> Self {
        Self { inner }
    }

    pub fn object_store(&self) -> &Arc<dyn ObjectStore> {
        &self.inner
    }

    /// Store a PNG screenshot or diff image under a fresh random key in
    /// `screenshots/...`. Returns `(key, byte_len)`.
    pub async fn put_png(&self, bytes: Vec<u8>) -> Result<(ObjectKey, i32), ObjectStoreError> {
        if bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err(ObjectStoreError::TooLarge {
                limit: MAX_SCREENSHOT_BYTES,
            });
        }
        let len = i32::try_from(bytes.len()).unwrap_or(i32::MAX);
        let key = ObjectKey::generate(ObjectNamespace::Screenshots, "png");
        self.inner.put(key.as_str(), bytes, "image/png").await?;
        Ok((key, len))
    }

    /// Read a stored PNG by validated object key. Returns `Ok(None)` when absent.
    pub async fn get_png(&self, key: &str) -> Result<Option<Vec<u8>>, ObjectStoreError> {
        let valid = ObjectKey::parse(key)?;
        self.inner.get(valid.as_str(), MAX_SCREENSHOT_BYTES).await
    }

    /// Delete a stored PNG idempotently.
    pub async fn delete(&self, key: &str) -> Result<(), ObjectStoreError> {
        let valid = ObjectKey::parse(key)?;
        self.inner.delete(valid.as_str()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::LocalObjectStore;

    #[tokio::test]
    async fn put_get_delete_uses_random_screenshot_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScreenshotStore::new(Arc::new(LocalObjectStore::new(dir.path())));
        let png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3];
        let (k1, len1) = store.put_png(png.clone()).await.unwrap();
        let (k2, _) = store.put_png(png.clone()).await.unwrap();
        assert_ne!(k1, k2);
        assert!(k1.as_str().starts_with("screenshots/"));
        assert!(k1.as_str().ends_with(".png"));
        assert_eq!(len1 as usize, png.len());

        let loaded = store.get_png(k1.as_str()).await.unwrap().unwrap();
        assert_eq!(loaded, png);

        store.delete(k1.as_str()).await.unwrap();
        assert_eq!(store.get_png(k1.as_str()).await.unwrap(), None);
        // Reject traversal keys.
        assert!(store.get_png("../secret.png").await.is_err());
    }
}
