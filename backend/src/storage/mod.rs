//! Storage layer: zstd compression (#168), shared [`ObjectStore`] trait with
//! local disk and S3-compatible backends (#171, #98) and body/diff codecs.

pub mod body;
pub mod compression;
pub mod local;
pub mod object_store;
pub mod s3;

use std::path::PathBuf;
use std::sync::Arc;

pub use body::{
    BodyReadError, BodyStorage, CompressionBatchReport, DEFAULT_OFFLOAD_THRESHOLD_BYTES,
    PreparedBody, PreparedDiff, StoredBody, compress_plain_batch, decode_diff_limited,
    delete_objects, delete_objects_routed, drain_pending_deletes, drain_pending_deletes_routed,
};
pub use compression::{
    CompressionError, DEFAULT_MAX_DECOMPRESSED_BYTES, Encoding, MIN_COMPRESS_BYTES,
};
pub use local::LocalObjectStore;
pub use object_store::{
    BoxFuture, ObjectKey, ObjectNamespace, ObjectStore, ObjectStoreError, validate_key,
};
pub use s3::{S3Config, S3ObjectStore};

/// Configured object storage backend (none, local directory, or S3-compatible).
#[derive(Debug, Clone, Default)]
pub enum ObjectBackendConfig {
    #[default]
    None,
    Local {
        dir: PathBuf,
    },
    S3(S3Config),
}

/// Storage configuration loaded from environment variables.
#[derive(Debug, Clone)]
pub struct StorageConfig {
    pub compress_bodies: bool,
    pub offload_threshold_bytes: usize,
    pub max_decompressed_bytes: usize,
    pub backend: ObjectBackendConfig,
    /// Pre-built object store instance (initialised once at startup or injected
    /// by tests).
    pub object_store: Option<Arc<dyn ObjectStore>>,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            compress_bodies: true,
            offload_threshold_bytes: DEFAULT_OFFLOAD_THRESHOLD_BYTES,
            max_decompressed_bytes: DEFAULT_MAX_DECOMPRESSED_BYTES,
            backend: ObjectBackendConfig::None,
            object_store: None,
        }
    }
}

impl StorageConfig {
    /// Initialise the configured [`ObjectStore`] once so its HTTP pool (for S3)
    /// is shared across requests and checks.
    pub fn init(&mut self) -> Result<(), ObjectStoreError> {
        if self.object_store.is_some() {
            return Ok(());
        }
        self.object_store = match &self.backend {
            ObjectBackendConfig::None => None,
            ObjectBackendConfig::Local { dir } => Some(Arc::new(LocalObjectStore::new(dir))),
            ObjectBackendConfig::S3(cfg) => Some(Arc::new(S3ObjectStore::new(cfg.clone())?)),
        };
        Ok(())
    }

    /// Build a runtime [`BodyStorage`] view from this configuration.
    pub fn body_storage(&self) -> BodyStorage {
        let object_store = self.object_store.clone().or_else(|| match &self.backend {
            ObjectBackendConfig::None => None,
            ObjectBackendConfig::Local { dir } => Some(Arc::new(LocalObjectStore::new(dir))),
            ObjectBackendConfig::S3(cfg) => S3ObjectStore::new(cfg.clone())
                .map(|s| Arc::new(s) as Arc<dyn ObjectStore>)
                .ok(),
        });
        BodyStorage {
            compress_bodies: self.compress_bodies,
            offload_threshold_bytes: self.offload_threshold_bytes,
            max_decompressed_bytes: self.max_decompressed_bytes,
            object_store,
        }
    }
}
