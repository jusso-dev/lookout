//! Request rate limiting for `/api/v1`: a token bucket per client IP and,
//! when a bearer token is sent, per token. Over the limit the API answers
//! `429 rate_limited` with `Retry-After`.
//!
//! The client IP is the TCP peer, unless the peer is a trusted proxy
//! (`LOOKOUT_TRUSTED_PROXIES`); then the right-most `X-Forwarded-For`
//! address that is not itself a trusted proxy is used. A client cannot
//! spoof its address by sending its own `X-Forwarded-For`, because only
//! entries appended by trusted proxies are believed.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aws_lc_rs::digest;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use ipnet::IpNet;

use super::error::ApiError;
use crate::metrics::METRICS;

/// Buckets idle this long are forgotten (they would be full again anyway).
const IDLE: Duration = Duration::from_secs(600);
/// Sweep for idle buckets once the map holds this many.
const SWEEP_AT: usize = 10_000;

/// A token bucket: `burst` requests at once, refilled at `per_sec`.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: Instant,
}

#[derive(Debug)]
struct Buckets {
    per_sec: f64,
    burst: f64,
    map: Mutex<HashMap<String, Bucket>>,
}

impl Buckets {
    fn new(per_min: u32) -> Self {
        Self {
            per_sec: f64::from(per_min) / 60.0,
            burst: f64::from(per_min),
            map: Mutex::default(),
        }
    }

    /// Take one token for `key`, or say how long until one is free.
    fn take(&self, key: &str, now: Instant) -> Result<(), Duration> {
        let mut map = self.map.lock().expect("rate limit map");
        if map.len() >= SWEEP_AT {
            map.retain(|_, b| now.duration_since(b.at) < IDLE);
        }
        let bucket = map.entry(key.to_owned()).or_insert(Bucket {
            tokens: self.burst,
            at: now,
        });
        let elapsed = now.duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.per_sec).min(self.burst);
        bucket.at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            Err(Duration::from_secs_f64(
                (1.0 - bucket.tokens) / self.per_sec,
            ))
        }
    }
}

/// Shared limiter state for the middleware.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    buckets: Option<Arc<Buckets>>,
    trusted: Arc<Vec<IpNet>>,
}

impl RateLimiter {
    /// `per_min` of 0 turns limiting off.
    pub fn new(per_min: u32, trusted_proxies: Vec<IpNet>) -> Self {
        Self {
            buckets: (per_min > 0).then(|| Arc::new(Buckets::new(per_min))),
            trusted: Arc::new(trusted_proxies),
        }
    }

    /// The client address, honouring `X-Forwarded-For` only from trusted
    /// proxies.
    pub fn client_ip(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        client_ip(&self.trusted, peer, headers)
    }

    /// Check (and count) one request.
    fn check(&self, peer: IpAddr, headers: &HeaderMap) -> Result<(), Duration> {
        let Some(buckets) = &self.buckets else {
            return Ok(());
        };
        let now = Instant::now();
        let ip = self.client_ip(peer, headers);
        buckets.take(&format!("ip:{ip}"), now)?;
        if let Some(token) = bearer(headers) {
            // Keyed by a hash so tokens are not held in memory as-is.
            let hash = digest::digest(&digest::SHA256, token.as_bytes());
            buckets.take(&format!("token:{}", hex::encode(&hash.as_ref()[..16])), now)?;
        }
        Ok(())
    }
}

/// The client address: the TCP peer, or when the peer is a trusted proxy,
/// the right-most `X-Forwarded-For` hop that is not itself trusted. Also
/// used for sign-in lockout, so both agree on who the client is.
pub fn client_ip(trusted: &[IpNet], peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    let is_trusted = |ip: IpAddr| trusted.iter().any(|net| net.contains(&canonical(ip)));
    if !is_trusted(peer) {
        return canonical(peer);
    }
    let forwarded = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect::<Vec<_>>();
    let mut client = canonical(peer);
    for hop in forwarded.iter().rev() {
        match hop.parse::<IpAddr>() {
            Ok(ip) if is_trusted(ip) => client = canonical(ip),
            Ok(ip) => return canonical(ip),
            Err(_) => break,
        }
    }
    client
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

/// IPv4-mapped IPv6 addresses count as the IPv4 address.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

pub async fn middleware(
    State(limiter): State<RateLimiter>,
    request: Request,
    next: Next,
) -> Response {
    // Without connect info (in-process tests) every request shares one key.
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::from([0, 0, 0, 0]), |c| c.0.ip());
    match limiter.check(peer, request.headers()) {
        Ok(()) => next.run(request).await,
        Err(wait) => {
            METRICS.rate_limited.inc();
            let secs = wait.as_secs().max(1);
            let mut response = ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!("too many requests; try again in {secs} seconds"),
            )
            .into_response();
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs));
            response
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_refills_over_time() {
        let b = Buckets::new(60);
        let t0 = Instant::now();
        for _ in 0..60 {
            b.take("k", t0).unwrap();
        }
        let wait = b.take("k", t0).unwrap_err();
        assert!(
            wait <= Duration::from_secs(1) && wait > Duration::ZERO,
            "{wait:?}"
        );
        // One second later one more request fits, not two.
        let t1 = t0 + Duration::from_secs(1);
        b.take("k", t1).unwrap();
        assert!(b.take("k", t1).is_err());
        // Other keys are independent.
        b.take("other", t1).unwrap();
        // Never more than the burst, however long it was idle.
        let later = t0 + Duration::from_secs(3600);
        for _ in 0..60 {
            b.take("k", later).unwrap();
        }
        assert!(b.take("k", later).is_err());
    }

    fn headers(xff: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", HeaderValue::from_str(xff).unwrap());
        h
    }

    #[test]
    fn forwarded_for_is_trusted_only_from_proxies() {
        let none = RateLimiter::new(10, Vec::new());
        let peer: IpAddr = "203.0.113.9".parse().unwrap();
        assert_eq!(none.client_ip(peer, &headers("1.2.3.4")), peer);

        let proxied = RateLimiter::new(10, vec!["10.0.0.0/8".parse().unwrap()]);
        let proxy: IpAddr = "10.0.0.2".parse().unwrap();
        // Spoofed left-most entries are ignored; the proxy's view wins.
        assert_eq!(
            proxied.client_ip(proxy, &headers("6.6.6.6, 198.51.100.7")),
            "198.51.100.7".parse::<IpAddr>().unwrap()
        );
        // Chains of trusted proxies are walked.
        assert_eq!(
            proxied.client_ip(proxy, &headers("198.51.100.7, 10.0.0.3")),
            "198.51.100.7".parse::<IpAddr>().unwrap()
        );
        // Garbage stops the walk at the last good address.
        assert_eq!(proxied.client_ip(proxy, &headers("nope")), proxy);
        // An untrusted peer's header is ignored entirely.
        assert_eq!(proxied.client_ip(peer, &headers("1.2.3.4")), peer);
        // IPv4-mapped IPv6 peers match IPv4 proxy ranges.
        let mapped: IpAddr = "::ffff:10.0.0.2".parse().unwrap();
        assert_eq!(
            proxied.client_ip(mapped, &headers("198.51.100.7")),
            "198.51.100.7".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn tokens_get_their_own_bucket() {
        let limiter = RateLimiter::new(2, Vec::new());
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer lk_a"),
        );
        limiter.check(ip, &h).unwrap();
        // A second IP sharing the token still counts against the token.
        let other: IpAddr = "203.0.113.10".parse().unwrap();
        limiter.check(other, &h).unwrap();
        assert!(limiter.check("203.0.113.11".parse().unwrap(), &h).is_err());
        assert!(RateLimiter::new(0, Vec::new()).check(ip, &h).is_ok());
    }
}
