//! Shared object storage abstraction for Epic 14 (large snapshot bodies, #171)
//! and Epic 8 (screenshots and visual diffs, #98).
//!
//! Keys are always randomly generated within a fixed namespace (`bodies/...` or
//! `screenshots/...`) and validated before every backend operation so no user
//! input can influence paths or traverse directories.

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use uuid::Uuid;

/// Object-safe boxed future used by [`ObjectStore`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Maximum allowed length of a stored object key.
pub const MAX_KEY_LEN: usize = 256;

/// Logical namespace separating object types sharing one store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectNamespace {
    /// Offloaded snapshot bodies (Epic 14, #171).
    Bodies,
    /// Rendered page screenshots and visual diffs (Epic 8, #98).
    Screenshots,
}

impl ObjectNamespace {
    pub fn prefix(self) -> &'static str {
        match self {
            ObjectNamespace::Bodies => "bodies",
            ObjectNamespace::Screenshots => "screenshots",
        }
    }
}

/// A validated, safe object key (`<namespace>/<shard1>/<shard2>/<uuid>.<ext>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectKey(String);

impl ObjectKey {
    /// Generate a fresh random key under `namespace` with extension `ext`
    /// (for example `"zst"`, `"txt"` or `"png"`). Never uses user-supplied data.
    pub fn generate(namespace: ObjectNamespace, ext: &str) -> Self {
        debug_assert!(
            !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()),
            "extension must be short ASCII alphanumeric"
        );
        let id = Uuid::new_v4();
        let hex = id.simple().to_string();
        let key = format!(
            "{}/{}/{}/{id}.{ext}",
            namespace.prefix(),
            &hex[0..2],
            &hex[2..4]
        );
        Self(key)
    }

    /// Validate an object key read from the database before passing it to a
    /// local filesystem or S3 backend.
    pub fn parse(raw: &str) -> Result<Self, ObjectStoreError> {
        validate_key(raw)?;
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ObjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Reject empty keys, path traversal, leading/trailing slashes, backslashes,
/// NUL/control characters and anything outside `[A-Za-z0-9/._-]`.
pub fn validate_key(key: &str) -> Result<(), ObjectStoreError> {
    if key.is_empty() || key.len() > MAX_KEY_LEN {
        return Err(ObjectStoreError::InvalidKey(format!(
            "key length must be 1..={MAX_KEY_LEN}"
        )));
    }
    if key.starts_with('/') || key.ends_with('/') || key.contains("//") {
        return Err(ObjectStoreError::InvalidKey(
            "key must be a normalised relative path".into(),
        ));
    }
    for segment in key.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ObjectStoreError::InvalidKey(
                "key must not contain empty, '.' or '..' segments".into(),
            ));
        }
        if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(ObjectStoreError::InvalidKey(
                "key contains disallowed characters".into(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ObjectStoreError {
    #[error("invalid object key: {0}")]
    InvalidKey(String),
    #[error("object exceeds maximum allowed size of {limit} bytes")]
    TooLarge { limit: usize },
    #[error("object store I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("object store HTTP error: {0}")]
    Http(String),
    #[error("object store returned HTTP {status}: {body}")]
    UnexpectedStatus { status: u16, body: String },
    #[error("object store configuration error: {0}")]
    Config(String),
}

/// Async object storage backend shared by Epic 14 (large bodies) and Epic 8
/// (screenshots).
pub trait ObjectStore: Send + Sync + fmt::Debug {
    /// Write `bytes` at `key` with MIME type `content_type`.
    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: Vec<u8>,
        content_type: &'a str,
    ) -> BoxFuture<'a, Result<(), ObjectStoreError>>;

    /// Read at most `max_bytes` from `key`. Returns `Ok(None)` when absent.
    fn get<'a>(
        &'a self,
        key: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, ObjectStoreError>>;

    /// Delete `key`. Must succeed idempotently if the object does not exist.
    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), ObjectStoreError>>;

    /// Whether `key` currently exists in the store.
    fn exists<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<bool, ObjectStoreError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_are_random_sharded_and_valid() {
        let a = ObjectKey::generate(ObjectNamespace::Bodies, "zst");
        let b = ObjectKey::generate(ObjectNamespace::Bodies, "zst");
        let s = ObjectKey::generate(ObjectNamespace::Screenshots, "png");
        assert_ne!(a, b);
        assert!(a.as_str().starts_with("bodies/"));
        assert!(a.as_str().ends_with(".zst"));
        assert!(s.as_str().starts_with("screenshots/"));
        assert!(s.as_str().ends_with(".png"));
        assert!(ObjectKey::parse(a.as_str()).is_ok());
        assert!(ObjectKey::parse(s.as_str()).is_ok());
    }

    #[test]
    fn invalid_keys_are_rejected() {
        for bad in [
            "",
            "/etc/passwd",
            "bodies/",
            "bodies//a.zst",
            "bodies/../secret",
            "../secret",
            "bodies/./a.zst",
            "bodies\\a.zst",
            "bodies/a b.zst",
            "bodies/a\0b.zst",
            &"a".repeat(MAX_KEY_LEN + 1),
        ] {
            assert!(
                validate_key(bad).is_err(),
                "expected invalid key to be rejected: {bad:?}"
            );
        }
    }
}
