//! The worker loop: claim due watches each tick and check them with bounded
//! concurrency overall and per host.

pub mod check;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use crate::config::{DataConfig, WorkerConfig};
use crate::db::watches::{self, Claimed};
use crate::fetch::Fetcher;
use crate::metrics::METRICS;
use check::Politeness;
use uuid::Uuid;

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
    /// Watches claimed and not yet finished (`watch_id -> lease_token`),
    /// released on shutdown.
    in_flight: Mutex<HashMap<Uuid, Uuid>>,
    /// Optional override for the per-check active execution budget (used by tests).
    deadline_override: Option<Duration>,
}

impl Worker {
    pub fn new(
        pool: PgPool,
        fetcher: Fetcher,
        config: WorkerConfig,
        context: impl Into<check::Context>,
    ) -> Self {
        Self {
            global: Arc::new(Semaphore::new(config.concurrency)),
            hosts: HostLimiter::new(config.per_host_concurrency),
            pool,
            fetcher,
            config,
            context: context.into(),
            in_flight: Mutex::default(),
            deadline_override: None,
        }
    }

    /// Override the per-check active execution deadline (tests use a short budget).
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline_override = Some(deadline);
        self
    }

    /// Prune old data every `data.prune_interval` until `shutdown`.
    pub async fn run_pruner(
        pool: PgPool,
        data: DataConfig,
        shutdown: impl std::future::Future<Output = ()>,
    ) {
        let storage = data.storage.body_storage();
        let screenshots = data.visual.screenshot_store(&data.storage).ok().flatten();
        METRICS.worker_start.set(chrono::Utc::now().timestamp());
        let mut ticker = tokio::time::interval(data.prune_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                () = &mut shutdown => break,
                _ = ticker.tick() => {
                    // Shutdown also interrupts a prune in progress. Each batch
                    // is its own statement, so finished batches stay done and
                    // the rest wait for the next run.
                    let prune = async {
                        let res = crate::retention::prune_with_stores(
                            &pool,
                            data.retention,
                            data.prune_batch,
                            false,
                            crate::db::audit::Actor::INSTANCE,
                            storage.object_store.as_deref(),
                            screenshots.as_ref().map(|s| s.object_store().as_ref()),
                        )
                        .await;
                        if res.is_ok() && storage.compress_bodies {
                            match crate::storage::compress_plain_batch(
                                &pool,
                                i64::from(data.prune_batch),
                            )
                            .await
                            {
                                Ok(r) if r.snapshots_compressed > 0 || r.changes_compressed > 0 => {
                                    tracing::info!(
                                        snapshots = r.snapshots_compressed,
                                        changes = r.changes_compressed,
                                        bytes_saved = r.bytes_saved,
                                        "compressed existing rows lazily"
                                    );
                                }
                                Ok(_) => {}
                                Err(e) => {
                                    tracing::warn!(error = %e, "lazy compression batch failed");
                                }
                            }
                        }
                        res
                    };
                    tokio::select! {
                        () = &mut shutdown => {
                            tracing::info!("prune interrupted by shutdown");
                            break;
                        }
                        result = prune => if let Err(e) = result {
                            METRICS.prune_failures.inc();
                            tracing::error!(error = %e, "prune failed");
                        },
                    }
                }
            }
        }
    }

    /// Run until `shutdown` resolves. Then no new watches are claimed,
    /// in-flight checks get `shutdown_grace` to finish, and the claims of
    /// any still running are released so they run again straight away.
    pub async fn run(self, shutdown: impl std::future::Future<Output = ()>) {
        let this = Arc::new(self);
        let mut tasks = JoinSet::new();
        let mut ticker = tokio::time::interval(this.config.tick);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        tracing::info!(
            tick_secs = this.config.tick.as_secs(),
            batch = this.config.batch,
            concurrency = this.config.concurrency,
            per_host_concurrency = this.config.per_host_concurrency,
            host_min_gap_ms = this.config.host_min_gap.as_millis() as u64,
            respect_robots = this.config.respect_robots,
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
        tracing::info!(
            in_flight = tasks.len(),
            grace_secs = this.config.shutdown_grace.as_secs(),
            "worker stopping"
        );
        let drained = tokio::time::timeout(this.config.shutdown_grace, async {
            while tasks.join_next().await.is_some() {}
        })
        .await;
        if drained.is_err() {
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
            let unfinished: Vec<(Uuid, Uuid)> =
                this.in_flight.lock().expect("in flight").drain().collect();
            match watches::release_claims(&this.pool, &unfinished).await {
                Ok(n) => tracing::warn!(released = n, "checks cut short; claims released"),
                Err(e) => {
                    tracing::error!(error = %e, "could not release claims; they expire with the lease")
                }
            }
        }
        tracing::info!("worker stopped");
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
        let claimed = match watches::claim_due_for(&self.pool, free as i64, self.config.lease).await
        {
            Ok(claimed) => claimed,
            Err(e) => {
                tracing::error!(error = %e, "failed to claim due watches");
                return;
            }
        };
        for watch in claimed {
            METRICS.queue_lag.observe(watch.lag_secs);
            self.in_flight
                .lock()
                .expect("in flight")
                .insert(watch.id, watch.lease_token);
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

    fn check_deadline(&self) -> Duration {
        self.deadline_override
            .unwrap_or_else(|| self.fetcher.max_check_duration().max(self.config.lease))
    }

    /// Upper bound on waiting for a per-host concurrency permit before giving
    /// up and releasing the claim. Sized for all local concurrency waves on
    /// one host so normal queueing never aborts admission.
    fn host_permit_wait_cap(&self, exec_budget: Duration) -> Duration {
        let per_host = self.config.per_host_concurrency.max(1);
        let waves = self.config.concurrency.div_ceil(per_host).max(1) as u32;
        let pacing_per_wave = self
            .config
            .host_min_gap
            .saturating_mul(self.fetcher.max_requests_per_check())
            .saturating_mul(self.config.concurrency.max(1) as u32);
        exec_budget
            .saturating_add(pacing_per_wave)
            .saturating_mul(waves)
    }

    async fn check(&self, watch: Claimed) {
        let exec_budget = self.check_deadline();
        let permit_wait_cap = self.host_permit_wait_cap(exec_budget);
        let (deadline_tx, deadline_rx) = watch::channel(Instant::now() + permit_wait_cap);
        let heartbeat = spawn_lease_heartbeat(
            self.pool.clone(),
            watch.id,
            watch.lease_token,
            self.config.lease,
            deadline_rx.clone(),
        );
        let host = url::Url::parse(&watch.config.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        // Acquire the per-host permit BEFORE starting the execution budget,
        // keeping the lease renewed while waiting in the host queue.
        let host_permit =
            match tokio::time::timeout(permit_wait_cap, self.hosts.acquire(&host)).await {
                Ok(permit) => permit,
                Err(_) => {
                    drop(heartbeat);
                    tracing::warn!(
                        watch_id = %watch.id,
                        wait_cap_secs = permit_wait_cap.as_secs(),
                        "check timed out waiting for host permit; releasing claim"
                    );
                    self.release_timed_out_claim(&watch).await;
                    return;
                }
            };

        // Start the active execution budget now that the host permit is held,
        // and extend both the deadline and heartbeat stop bound whenever a
        // queued per-origin pacing reservation requires waiting.
        let _ = deadline_tx.send(Instant::now() + exec_budget);
        let politeness = Politeness {
            min_gap: self.config.host_min_gap,
            respect_robots: self.config.respect_robots,
        };
        let on_pace = |wait: Duration| {
            deadline_tx.send_modify(|deadline| {
                *deadline += wait;
            });
        };
        let run = check::run_with_on_pace(
            &self.pool,
            &self.fetcher,
            &self.context,
            &politeness,
            &watch,
            &on_pace,
        );
        let timed_out = tokio::select! {
            result = run => {
                if let Err(e) = result {
                    // The lease expires and another tick retries the watch.
                    tracing::error!(watch_id = %watch.id, error = %e, "check could not be recorded");
                }
                false
            }
            () = wait_for_deadline(deadline_rx) => true,
        };
        drop(heartbeat);
        drop(host_permit);
        if timed_out {
            tracing::warn!(
                watch_id = %watch.id,
                deadline_secs = exec_budget.as_secs(),
                "check exceeded execution deadline; releasing claim"
            );
            self.release_timed_out_claim(&watch).await;
            return;
        }
        self.remove_in_flight(watch.id, watch.lease_token);
    }

    async fn release_timed_out_claim(&self, watch: &Claimed) {
        if let Err(e) = watches::release_claims(&self.pool, &[(watch.id, watch.lease_token)]).await
        {
            tracing::error!(
                watch_id = %watch.id,
                error = %e,
                "could not release timed-out claim; it will expire with the lease"
            );
        }
        self.remove_in_flight(watch.id, watch.lease_token);
    }

    fn remove_in_flight(&self, id: Uuid, lease_token: Uuid) {
        let mut in_flight = self.in_flight.lock().expect("in flight");
        if in_flight.get(&id) == Some(&lease_token) {
            in_flight.remove(&id);
        }
    }
}

/// Wait until the current deadline in `rx` elapses, re-arming whenever the
/// deadline is updated (for example after host-permit admission or a queued
/// per-origin pacing reservation).
async fn wait_for_deadline(mut rx: watch::Receiver<Instant>) {
    loop {
        let target = *rx.borrow_and_update();
        tokio::select! {
            () = tokio::time::sleep_until(target) => {
                if *rx.borrow() <= target {
                    return;
                }
            }
            changed = rx.changed() => {
                if changed.is_err() {
                    tokio::time::sleep_until(target).await;
                    return;
                }
            }
        }
    }
}

/// Aborts the lease heartbeat task as soon as the check finishes or is aborted.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Renew a watch's lease at a third of the lease period while a check is in
/// flight, bounded by the dynamic deadline in `stop_at`. Stops immediately if
/// the claim is lost.
fn spawn_lease_heartbeat(
    pool: PgPool,
    watch_id: Uuid,
    lease_token: Uuid,
    lease: Duration,
    stop_at: watch::Receiver<Instant>,
) -> AbortOnDrop {
    let renew_every = (lease / 3).max(Duration::from_millis(50));
    AbortOnDrop(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(renew_every);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The initial claim already holds a full lease; wait before the first renewal.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if Instant::now() >= *stop_at.borrow() {
                break;
            }
            match watches::renew_lease(&pool, watch_id, lease_token, lease).await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::warn!(%watch_id, "lease heartbeat stopped: claim no longer active");
                    break;
                }
                Err(e) => {
                    tracing::warn!(%watch_id, error = %e, "could not renew watch lease");
                }
            }
        }
    }))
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
