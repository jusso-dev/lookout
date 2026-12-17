//! Import and export (Epic 15). The format is documented in
//! `docs/export-format.md` with a JSON Schema in
//! `docs/export-format.schema.json`.

pub mod archive;
pub mod bulk;
pub mod changedetection;
pub mod changes_export;
pub mod export;
pub mod import;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Host, Url};

use crate::net::SsrfPolicy;

pub const FORMAT: &str = "lookout-export";
/// Bumped for changes an older Lookout could not read.
pub const SCHEMA_VERSION: u32 = 1;
/// Most watches one bulk add may create.
pub const MAX_ITEMS: usize = 5000;
/// Most watches one Lookout or changedetection.io import request may carry.
/// Larger instances export in chunks with `?offset=&limit=`.
pub const MAX_IMPORT_WATCHES: usize = 25_000;

/// One exported watch: its configuration as the watch API returns it,
/// minus run state, plus tag and channel names. Header values and request
/// bodies are never exported (`request.header_names` lists what to
/// re-enter).
pub type ExportedWatch = serde_json::Map<String, Value>;

/// One exported channel. The signing secret is never exported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedChannel {
    pub name: String,
    pub kind: String,
    pub config: Value,
    pub min_severity: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedTag {
    pub name: String,
    pub colour: String,
}

/// Check an imported or bulk-added URL against the SSRF policy before it is
/// stored. IP literals and `localhost` names are judged here; other names
/// are checked again on every fetch after DNS resolution.
pub fn check_url(policy: &SsrfPolicy, url: &str) -> Result<(), String> {
    let parsed = Url::parse(url).map_err(|e| format!("is not a valid URL: {e}"))?;
    policy.check_url(&parsed).map_err(|e| e.to_string())?;
    if let Some(Host::Domain(host)) = parsed.host() {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let local = host == "localhost" || host.ends_with(".localhost");
        if local && !policy.allow_private && !policy.allows_host(&host) {
            return Err(format!("blocked: {host} is a local name"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_policy() {
        let p = SsrfPolicy::default();
        assert!(check_url(&p, "https://example.com/").is_ok());
        for bad in [
            "http://127.0.0.1/",
            "http://169.254.169.254/latest",
            "http://[::1]/",
            "http://localhost:8080/",
            "http://api.localhost/",
            "http://10.1.2.3/",
        ] {
            assert!(check_url(&p, bad).unwrap_err().contains("blocked"), "{bad}");
        }
        assert!(check_url(&SsrfPolicy::local(), "http://localhost/").is_ok());
        let listed = SsrfPolicy {
            allow: vec!["localhost".parse().unwrap()],
            allow_private: false,
        };
        assert!(check_url(&listed, "http://localhost:9000/").is_ok());
        assert!(check_url(&listed, "http://api.localhost/").is_err());
    }
}
