//! Local filesystem [`ObjectStore`] implementation.
//!
//! Writes atomically via a sibling temporary file and `rename`, enforces strict
//! key validation (no path traversal) and caps reads at `max_bytes`.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use tokio::fs;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use super::object_store::{BoxFuture, ObjectStore, ObjectStoreError, validate_key};

#[derive(Debug, Clone)]
pub struct LocalObjectStore {
    root: PathBuf,
}

impl LocalObjectStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve(&self, key: &str) -> Result<PathBuf, ObjectStoreError> {
        validate_key(key)?;
        let mut path = self.root.clone();
        for segment in key.split('/') {
            path.push(segment);
        }
        Ok(path)
    }
}

impl ObjectStore for LocalObjectStore {
    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: Vec<u8>,
        _content_type: &'a str,
    ) -> BoxFuture<'a, Result<(), ObjectStoreError>> {
        Box::pin(async move {
            let target = self.resolve(key)?;
            let parent = target
                .parent()
                .ok_or_else(|| ObjectStoreError::InvalidKey("key has no parent".into()))?;
            fs::create_dir_all(parent).await?;
            let tmp_name = format!(
                ".{}.{}.tmp",
                target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("object"),
                Uuid::new_v4().simple()
            );
            let tmp_path = parent.join(tmp_name);
            if let Err(e) = fs::write(&tmp_path, &bytes).await {
                let _ = fs::remove_file(&tmp_path).await;
                return Err(e.into());
            }
            if let Err(e) = fs::rename(&tmp_path, &target).await {
                let _ = fs::remove_file(&tmp_path).await;
                return Err(e.into());
            }
            Ok(())
        })
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, ObjectStoreError>> {
        Box::pin(async move {
            let target = self.resolve(key)?;
            let file = match fs::File::open(&target).await {
                Ok(f) => f,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let mut buf = Vec::new();
            let mut limited = file.take((max_bytes as u64).saturating_add(1));
            limited.read_to_end(&mut buf).await?;
            if buf.len() > max_bytes {
                return Err(ObjectStoreError::TooLarge { limit: max_bytes });
            }
            Ok(Some(buf))
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), ObjectStoreError>> {
        Box::pin(async move {
            let target = self.resolve(key)?;
            match fs::remove_file(&target).await {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            }
        })
    }

    fn exists<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<bool, ObjectStoreError>> {
        Box::pin(async move {
            let target = self.resolve(key)?;
            match fs::metadata(&target).await {
                Ok(meta) => Ok(meta.is_file()),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e.into()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::object_store::{ObjectKey, ObjectNamespace};

    #[tokio::test]
    async fn put_get_exists_delete_and_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalObjectStore::new(dir.path());
        let key = ObjectKey::generate(ObjectNamespace::Bodies, "zst");
        assert!(!store.exists(key.as_str()).await.unwrap());
        assert!(store.get(key.as_str(), 1024).await.unwrap().is_none());

        store
            .put(key.as_str(), b"hello world".to_vec(), "application/zstd")
            .await
            .unwrap();
        assert!(store.exists(key.as_str()).await.unwrap());
        assert_eq!(
            store.get(key.as_str(), 1024).await.unwrap(),
            Some(b"hello world".to_vec())
        );
        assert!(matches!(
            store.get(key.as_str(), 5).await,
            Err(ObjectStoreError::TooLarge { limit: 5 })
        ));

        store.delete(key.as_str()).await.unwrap();
        // Deleting a missing key is idempotent.
        store.delete(key.as_str()).await.unwrap();
        assert!(!store.exists(key.as_str()).await.unwrap());
        assert!(store.get(key.as_str(), 1024).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn traversal_keys_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalObjectStore::new(dir.path());
        assert!(matches!(
            store.put("../escape.txt", vec![1], "text/plain").await,
            Err(ObjectStoreError::InvalidKey(_))
        ));
        assert!(matches!(
            store.get("../escape.txt", 1024).await,
            Err(ObjectStoreError::InvalidKey(_))
        ));
    }
}
