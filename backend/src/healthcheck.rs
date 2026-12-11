//! `lookout healthcheck`: GET a URL and exit 0 on 2xx, 1 otherwise. Lets
//! container images run health checks without curl.

use std::time::Duration;

use url::Url;

use crate::config::default_user_agent;
use crate::net::{ClientOptions, GuardedClient, SsrfPolicy};

pub const DEFAULT_URL: &str = "http://127.0.0.1:8080/healthz";

/// Returns true when the URL answered with a 2xx status.
pub async fn check(url: &str, timeout: Duration) -> Result<bool, String> {
    let url = Url::parse(url).map_err(|e| format!("invalid URL {url:?}: {e}"))?;
    let options = ClientOptions {
        timeout,
        max_redirects: 0,
        user_agent: default_user_agent(),
    };
    // Health checks target the local process, so private addresses are fine.
    let client = GuardedClient::new(&options, SsrfPolicy::local()).map_err(|e| e.to_string())?;
    let request = client.get(url).map_err(|e| e.to_string())?;
    match request.send().await {
        Ok(response) => Ok(response.status().is_success()),
        Err(e) => Err(e.without_url().to_string()),
    }
}
