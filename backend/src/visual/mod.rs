//! Visual and screenshot comparison (Epic 8: #96-#104).
//!
//! - [`client::BrowserClient`] calls the optional headless Chromium sidecar's
//!   `POST /render` endpoint with bounded concurrency and records Prometheus
//!   render metrics.
//! - [`diff::compare_pngs`] decodes before/after PNGs, computes pixel change
//!   percentage (with per-channel anti-aliasing tolerance) plus a 64-bit
//!   perceptual dHash distance, and renders a highlighted diff PNG.
//! - [`store::ScreenshotStore`] persists screenshots and diff images under
//!   [`crate::storage::ObjectNamespace::Screenshots`] using random keys on the
//!   shared [`crate::storage::ObjectStore`] trait (local disk or S3).

pub mod client;
pub mod diff;
pub mod store;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use url::Url;

use crate::storage::{LocalObjectStore, ObjectStore, ObjectStoreError, StorageConfig};

pub use client::{BrowserClient, RenderError, RenderRequest, RenderResponse};
pub use diff::{DiffError, VisualDiff, compare_pngs, dhash_64, hamming_distance};
pub use store::{MAX_SCREENSHOT_BYTES, ScreenshotStore};

pub const RENDER_MODES: &[&str] = &["http", "browser"];
pub const WAIT_STRATEGIES: &[&str] = &["load", "domcontentloaded", "networkidle"];

pub const DEFAULT_VIEWPORT_WIDTH: i32 = 1280;
pub const DEFAULT_VIEWPORT_HEIGHT: i32 = 800;
pub const MIN_VIEWPORT_WIDTH: i32 = 320;
pub const MAX_VIEWPORT_WIDTH: i32 = 3840;
pub const MIN_VIEWPORT_HEIGHT: i32 = 240;
pub const MAX_VIEWPORT_HEIGHT: i32 = 2160;

pub const DEFAULT_RENDER_TIMEOUT_SECS: u64 = 45;
pub const DEFAULT_BROWSER_MAX_CONCURRENCY: usize = 2;
pub const DEFAULT_VISUAL_THRESHOLD_PCT: f32 = 1.0;

/// Browser rendering and visual comparison configuration loaded from env vars.
#[derive(Debug, Clone)]
pub struct VisualConfig {
    /// Base URL of the browser sidecar (e.g. `http://browser:3000`). Unset disables rendering.
    pub browser_url: Option<Url>,
    /// Optional dedicated local directory for screenshots (`LOOKOUT_SCREENSHOT_DIR`).
    /// When unset, falls back to the shared object store (`LOOKOUT_OBJECT_STORAGE_DIR` or `LOOKOUT_S3_*`).
    pub screenshot_dir: Option<PathBuf>,
    /// Per-render timeout (`LOOKOUT_RENDER_TIMEOUT_SECS`, default 45s).
    pub render_timeout: Duration,
    /// Maximum concurrent browser renders (`LOOKOUT_BROWSER_MAX_CONCURRENCY`, default 2).
    pub max_concurrency: usize,
    /// Default pixel diff threshold percentage for new watches (`LOOKOUT_VISUAL_DEFAULT_THRESHOLD_PCT`, default 1.0).
    pub default_threshold_pct: f32,
}

impl Default for VisualConfig {
    fn default() -> Self {
        Self {
            browser_url: None,
            screenshot_dir: None,
            render_timeout: Duration::from_secs(DEFAULT_RENDER_TIMEOUT_SECS),
            max_concurrency: DEFAULT_BROWSER_MAX_CONCURRENCY,
            default_threshold_pct: DEFAULT_VISUAL_THRESHOLD_PCT,
        }
    }
}

impl VisualConfig {
    /// Build a [`ScreenshotStore`] from `LOOKOUT_SCREENSHOT_DIR` or the shared
    /// [`StorageConfig`] object store (local disk or S3).
    pub fn screenshot_store(
        &self,
        storage: &StorageConfig,
    ) -> Result<Option<ScreenshotStore>, ObjectStoreError> {
        if let Some(dir) = &self.screenshot_dir {
            let store: Arc<dyn ObjectStore> = Arc::new(LocalObjectStore::new(dir));
            return Ok(Some(ScreenshotStore::new(store)));
        }
        let body_storage = storage.body_storage();
        Ok(body_storage.object_store.map(ScreenshotStore::new))
    }

    /// Build a [`BrowserClient`] when `LOOKOUT_BROWSER_URL` is configured.
    pub fn browser_client(&self) -> Result<Option<BrowserClient>, reqwest::Error> {
        match &self.browser_url {
            Some(url) => Ok(Some(BrowserClient::new(
                url.clone(),
                self.render_timeout,
                self.max_concurrency,
            )?)),
            None => Ok(None),
        }
    }
}
