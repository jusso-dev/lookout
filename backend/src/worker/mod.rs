//! The worker loop: claim due watches each tick and check them with bounded
//! concurrency overall and per host.

pub mod check;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sqlx::PgPool;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

use crate::config::{DataConfig, WorkerConfig};
use crate::db::watches::{self, Claimed};
use crate::fetch::Fetcher;

/// Hands out per-host permits so one site is never hit by more than
/// `per_host` checks at once.
#[derive(Clone)]
pub struct HostLimiter {
    per_host: usize,
    hosts: Arc<Mutex<HashMap<String, Arc<Semaphore>>>>,
}

impl HostLimiter {
    pub fn new(per_host: usize) -> Self {
        Self {
            per_host,
            hosts: Arc::default(),
        }
    }

    pub async fn acquire(&self, host: &str) -> OwnedSemaphorePermit {
        let semaphore = {
            let mut hosts = self.hosts.lock().expect("host map");
            // Drop idle entries so the map does not grow with every host seen.
            hosts.retain(|_, s| Arc::strong_count(s) > 1);
            hosts
                .entry(host.to_ascii_lowercase())
                .or_insert_with(|| Arc::new(Semaphore::new(self.per_host)))
                .clone()
        };
        semaphore.acquire_owned().await.expect("never closed")
    }
}

pub struct Worker {
    pool: PgPool,
    fetcher: Fetcher,
    config: WorkerConfig,
    context: check::Context,
    global: Arc<Semaphore>,
    hosts: HostLimiter,
}

impl Worker {
    pub fn new(
        pool: PgPool,
        fetcher: Fetcher,
        config: WorkerConfig,
        context: check::Context,
    ) -> Self {
        Self {
            global: Arc::new(Semaphore::new(config.concurrency)),
            hosts: HostLimiter::new(config.per_host_concurrency),
            pool,
            fetcher,
            config,
            context,
        }
    }

    /// Prune old data every `data.prune_interval` until `shutdown`.
    pub async fn run_pruner(
        pool: PgPool,
        data: DataConfig,
        shutdown: impl std::future::Future<Output = ()>,
    ) {
        let mut ticker = tokio::time::interval(data.prune_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                () = &mut shutdown => break,
                _ = ticker.tick() => {
                    if let Err(e) = crate::retention::prune(&pool, data.retention, data.prune_batch, false).await {
                        tracing::error!(error = %e, "prune failed");
                    }
                }
            }
        }
    }

    /// Run until `shutdown` resolves, then let in-flight checks finish.
    pub async fn run(self, shutdown: impl std::future::Future<Output = ()>) {
        let this = Arc::new(self);
        let mut tasks = JoinSet::new();
        let mut ticker = tokio::time::interval(this.config.tick);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        tracing::info!(
            tick_secs = this.config.tick.as_secs(),
            concurrency = this.config.concurrency,
            "worker started"
        );
        loop {
            tokio::select! {
                () = &mut shutdown => break,
                _ = ticker.tick() => {
                    while tasks.try_join_next().is_some() {}
                    this.clone().tick(&mut tasks).await;
                }
            }
        }
        tracing::info!(in_flight = tasks.len(), "worker stopping");
        while tasks.join_next().await.is_some() {}
    }

    /// Claim at most as many watches as there are free slots, so claimed
    /// watches do not sit in memory while their leases run down.
    async fn tick(self: Arc<Self>, tasks: &mut JoinSet<()>) {
        let free = self
            .global
            .available_permits()
            .min(self.config.batch as usize);
        if free == 0 {
            return;
        }
        let claimed =
            match watches::claim_due(&self.pool, free as i64, self.config.lease.as_secs() as i64)
                .await
            {
                Ok(claimed) => claimed,
                Err(e) => {
                    tracing::error!(error = %e, "failed to claim due watches");
                    return;
                }
            };
        for watch in claimed {
            let permit = self
                .global
                .clone()
                .acquire_owned()
                .await
                .expect("never closed");
            let this = self.clone();
            tasks.spawn(async move {
                this.check(watch).await;
                drop(permit);
            });
        }
    }

    async fn check(&self, watch: Claimed) {
        let host = url::Url::parse(&watch.config.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let _host_permit = self.hosts.acquire(&host).await;
        if let Err(e) = check::run(&self.pool, &self.fetcher, &self.context, &watch).await {
            // The lease expires and another tick retries the watch.
            tracing::error!(watch_id = %watch.id, error = %e, "check could not be recorded");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn host_limiter_caps_concurrency_per_host() {
        let limiter = HostLimiter::new(2);
        let a1 = limiter.acquire("a.example").await;
        let _a2 = limiter.acquire("A.example").await;
        // A different host is not affected.
        let _b1 = limiter.acquire("b.example").await;
        // A third permit for the same host waits...
        let blocked = tokio::time::timeout(Duration::from_millis(50), limiter.acquire("a.example"));
        assert!(blocked.await.is_err());
        // ...until one is released.
        drop(a1);
        let got = tokio::time::timeout(Duration::from_millis(50), limiter.acquire("a.example"));
        assert!(got.await.is_ok());
    }

    #[tokio::test]
    async fn idle_hosts_are_forgotten() {
        let limiter = HostLimiter::new(1);
        drop(limiter.acquire("a.example").await);
        drop(limiter.acquire("b.example").await);
        assert_eq!(limiter.hosts.lock().unwrap().len(), 1);
    }
}
