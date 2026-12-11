//! Retry policy: which failures retry, how long to wait, and `Retry-After`.

use std::time::{Duration, SystemTime};

use reqwest::StatusCode;

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Total attempts, including the first.
    pub attempts: u32,
    /// Delay before the second attempt; doubles each time.
    pub base: Duration,
    /// Most time spent waiting between attempts in one check.
    pub budget: Duration,
}

impl RetryPolicy {
    pub fn new(attempts: u32) -> Self {
        Self {
            attempts,
            base: Duration::from_millis(500),
            budget: Duration::from_secs(30),
        }
    }

    /// Exponential backoff with "equal jitter": half fixed, half random, so
    /// workers that failed together do not retry together.
    pub fn backoff(&self, failed_attempt: u32) -> Duration {
        let exp = self
            .base
            .saturating_mul(2u32.saturating_pow(failed_attempt.saturating_sub(1)))
            .min(self.budget);
        let half = exp / 2;
        let jitter_ms = rand::random_range(0..=half.as_millis() as u64);
        half + Duration::from_millis(jitter_ms)
    }

    /// How long to wait before the next attempt, or `None` to give up.
    ///
    /// `waited` is the time already spent waiting in this check. A
    /// `Retry-After` longer than the remaining budget means give up rather
    /// than retry early.
    pub fn next_delay(
        &self,
        failed_attempt: u32,
        retry_after: Option<Duration>,
        waited: Duration,
    ) -> Option<Duration> {
        if failed_attempt >= self.attempts {
            return None;
        }
        let remaining = self.budget.checked_sub(waited)?;
        match retry_after {
            Some(d) if d > remaining => None,
            Some(d) => Some(d),
            None => Some(self.backoff(failed_attempt).min(remaining)),
        }
    }
}

/// 5xx, 408 and 429 are worth another try; other statuses are final.
pub fn is_retryable_status(status: StatusCode) -> bool {
    status.is_server_error()
        || status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
}

/// Parse `Retry-After` as delay-seconds or an HTTP-date.
pub fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = httpdate::parse_http_date(value).ok()?;
    Some(at.duration_since(now).unwrap_or(Duration::ZERO))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_policy_table() {
        for (code, retry) in [
            (200, false),
            (301, false),
            (400, false),
            (401, false),
            (403, false),
            (404, false),
            (408, true),
            (410, false),
            (429, true),
            (500, true),
            (502, true),
            (503, true),
            (504, true),
        ] {
            assert_eq!(
                is_retryable_status(StatusCode::from_u16(code).unwrap()),
                retry,
                "{code}"
            );
        }
    }

    #[test]
    fn backoff_grows_and_stays_in_bounds() {
        let p = RetryPolicy::new(5);
        for attempt in 1..=5u32 {
            let full = Duration::from_millis(500) * 2u32.pow(attempt - 1);
            for _ in 0..50 {
                let d = p.backoff(attempt);
                assert!(d >= full / 2 && d <= full, "attempt {attempt}: {d:?}");
            }
        }
        // Never more than the budget, however many attempts.
        assert!(p.backoff(30) <= p.budget);
    }

    #[test]
    fn gives_up_after_last_attempt() {
        let p = RetryPolicy::new(3);
        assert!(p.next_delay(1, None, Duration::ZERO).is_some());
        assert!(p.next_delay(2, None, Duration::ZERO).is_some());
        assert!(p.next_delay(3, None, Duration::ZERO).is_none());
    }

    #[test]
    fn total_wait_is_capped() {
        let p = RetryPolicy::new(10);
        let d = p.next_delay(9, None, Duration::from_secs(29)).unwrap();
        assert!(d <= Duration::from_secs(1));
        assert!(p.next_delay(2, None, Duration::from_secs(31)).is_none());
    }

    #[test]
    fn retry_after_is_honoured_up_to_the_cap() {
        let p = RetryPolicy::new(3);
        assert_eq!(
            p.next_delay(1, Some(Duration::from_secs(7)), Duration::ZERO),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            p.next_delay(1, Some(Duration::from_secs(25)), Duration::from_secs(10)),
            None
        );
    }

    #[test]
    fn parses_retry_after_forms() {
        let now = httpdate::parse_http_date("Wed, 21 Oct 2026 07:28:00 GMT").unwrap();
        assert_eq!(
            parse_retry_after("120", now),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            parse_retry_after("Wed, 21 Oct 2026 07:28:30 GMT", now),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            parse_retry_after("Wed, 21 Oct 2026 07:00:00 GMT", now),
            Some(Duration::ZERO)
        );
        assert_eq!(parse_retry_after("soon", now), None);
        assert_eq!(parse_retry_after("-5", now), None);
    }
}
