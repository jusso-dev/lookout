//! The one constructor for outbound HTTP clients.
//!
//! Every outbound request (page fetches, health checks, webhooks and AI
//! provider calls) must use [`GuardedClient`], so the SSRF guard applies in
//! one place: before the request, on each redirect, and on every resolved
//! address.

use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Method, RequestBuilder, redirect};
use url::Url;

use super::ssrf::{Blocked, SsrfPolicy};

/// Resolves a host name to addresses. Swappable so tests can fake DNS.
pub type Lookup = Arc<dyn Fn(String) -> BoxFuture<'static, io::Result<Vec<IpAddr>>> + Send + Sync>;

#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub timeout: Duration,
    pub max_redirects: usize,
    pub user_agent: String,
}

/// A redirect to another origin when the request carries credentials.
#[derive(Debug, thiserror::Error)]
#[error("redirect to another site refused: the request has custom headers or a body")]
pub struct CrossOriginRedirect;

#[derive(Debug, thiserror::Error)]
#[error("too many redirects (limit {0})")]
pub struct TooManyRedirects(pub usize);

#[derive(Clone)]
pub struct GuardedClient {
    inner: reqwest::Client,
    policy: Arc<SsrfPolicy>,
}

impl fmt::Debug for GuardedClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedClient").finish_non_exhaustive()
    }
}

impl GuardedClient {
    pub fn new(options: &ClientOptions, policy: SsrfPolicy) -> reqwest::Result<Self> {
        Self::build(options, policy, system_lookup(), false)
    }

    /// A client that only follows redirects within the original origin, for
    /// requests with custom headers or a body: reqwest strips only the
    /// standard credential headers on a cross-origin redirect.
    pub fn same_origin(options: &ClientOptions, policy: SsrfPolicy) -> reqwest::Result<Self> {
        Self::build(options, policy, system_lookup(), true)
    }

    pub fn with_lookup(
        options: &ClientOptions,
        policy: SsrfPolicy,
        lookup: Lookup,
    ) -> reqwest::Result<Self> {
        Self::build(options, policy, lookup, false)
    }

    fn build(
        options: &ClientOptions,
        policy: SsrfPolicy,
        lookup: Lookup,
        same_origin: bool,
    ) -> reqwest::Result<Self> {
        let policy = Arc::new(policy);
        let inner = reqwest::Client::builder()
            // A proxy would resolve names itself and bypass the guard.
            .no_proxy()
            .dns_resolver(GuardedResolver {
                policy: policy.clone(),
                lookup,
            })
            .redirect(redirect_policy(
                policy.clone(),
                options.max_redirects,
                same_origin,
            ))
            .referer(false)
            .timeout(options.timeout)
            .connect_timeout(options.timeout.min(Duration::from_secs(10)))
            .user_agent(options.user_agent.clone())
            .build()?;
        Ok(Self { inner, policy })
    }

    /// Start a request after checking the URL against the guard.
    pub fn request(&self, method: Method, url: Url) -> Result<RequestBuilder, Blocked> {
        self.policy.check_url(&url)?;
        Ok(self.inner.request(method, url))
    }

    pub fn get(&self, url: Url) -> Result<RequestBuilder, Blocked> {
        self.request(Method::GET, url)
    }
}

/// Find a guard refusal anywhere in an error's source chain.
pub fn find_blocked<'a>(err: &'a (dyn StdError + 'static)) -> Option<&'a Blocked> {
    find_in_chain(err)
}

pub fn find_cross_origin<'a>(err: &'a (dyn StdError + 'static)) -> Option<&'a CrossOriginRedirect> {
    find_in_chain(err)
}

pub fn find_too_many_redirects<'a>(
    err: &'a (dyn StdError + 'static),
) -> Option<&'a TooManyRedirects> {
    find_in_chain(err)
}

fn find_in_chain<'a, T: StdError + 'static>(err: &'a (dyn StdError + 'static)) -> Option<&'a T> {
    let mut current = Some(err);
    while let Some(e) = current {
        if let Some(found) = e.downcast_ref::<T>() {
            return Some(found);
        }
        current = e.source();
    }
    None
}

fn redirect_policy(policy: Arc<SsrfPolicy>, max: usize, same_origin: bool) -> redirect::Policy {
    redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > max {
            return attempt.error(TooManyRedirects(max));
        }
        if same_origin
            && attempt
                .previous()
                .first()
                .is_some_and(|first| first.origin() != attempt.url().origin())
        {
            return attempt.error(CrossOriginRedirect);
        }
        match policy.check_url(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(blocked) => attempt.error(blocked),
        }
    })
}

fn system_lookup() -> Lookup {
    Arc::new(|host: String| {
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0)).await?;
            Ok(addrs.map(|a| a.ip()).collect())
        })
    })
}

/// Resolver that refuses the whole name if any address is blocked, so a
/// mixed public/private answer cannot be used to reach the private one.
struct GuardedResolver {
    policy: Arc<SsrfPolicy>,
    lookup: Lookup,
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let policy = self.policy.clone();
        let host = name.as_str().to_owned();
        let lookup = (self.lookup)(host.clone());
        Box::pin(async move {
            let ips = lookup.await?;
            if ips.is_empty() {
                return Err(Blocked::NoAddresses(host).into());
            }
            for ip in &ips {
                policy.check_ip(Some(&host), *ip)?;
            }
            let addrs: Addrs = Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn resolver(policy: SsrfPolicy, answers: Vec<Vec<&'static str>>) -> GuardedResolver {
        let calls = Arc::new(AtomicUsize::new(0));
        let answers: Vec<Vec<IpAddr>> = answers
            .into_iter()
            .map(|a| a.into_iter().map(|s| s.parse().unwrap()).collect())
            .collect();
        GuardedResolver {
            policy: Arc::new(policy),
            lookup: Arc::new(move |_host| {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                let ips = answers[n.min(answers.len() - 1)].clone();
                Box::pin(async move { Ok(ips) })
            }),
        }
    }

    async fn resolve(r: &GuardedResolver, host: &str) -> Result<Vec<IpAddr>, String> {
        r.resolve(host.parse().unwrap())
            .await
            .map(|addrs| addrs.map(|a| a.ip()).collect())
            .map_err(|e| e.to_string())
    }

    #[tokio::test]
    async fn rebinding_is_caught_on_each_resolution() {
        let r = resolver(
            SsrfPolicy::default(),
            vec![vec!["93.184.215.14"], vec!["127.0.0.1"]],
        );
        assert!(resolve(&r, "rebind.example").await.is_ok());
        let err = resolve(&r, "rebind.example").await.unwrap_err();
        assert!(err.contains("private address"), "{err}");
    }

    #[tokio::test]
    async fn mixed_answers_are_refused() {
        let r = resolver(
            SsrfPolicy::default(),
            vec![vec!["93.184.215.14", "10.0.0.5"]],
        );
        assert!(resolve(&r, "mixed.example").await.is_err());
    }

    #[tokio::test]
    async fn metadata_refused_even_when_private_allowed() {
        let r = resolver(SsrfPolicy::local(), vec![vec!["169.254.169.254"]]);
        let err = resolve(&r, "meta.example").await.unwrap_err();
        assert!(err.contains("metadata"), "{err}");
    }

    #[tokio::test]
    async fn empty_answer_is_refused() {
        let r = resolver(SsrfPolicy::default(), vec![vec![]]);
        assert!(resolve(&r, "empty.example").await.is_err());
    }
}
