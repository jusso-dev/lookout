//! When a watch runs (#208): every `interval_secs` or on a cron expression,
//! in a time zone, optionally only inside active hours.
//!
//! Stored as JSON in `watches.schedule`; `{}` means "every interval, any
//! time". Cron uses five fields (minute to day of week) and runs in the
//! watch's time zone, so `0 9 * * 1-5` stays at 09:00 local across daylight
//! saving changes. A local time skipped by a spring-forward gap runs at the
//! first valid instant after it; a time repeated by a fall-back runs once.

use chrono::{DateTime, Utc};
use croner::Cron;
use croner::parser::{CronParser, Seconds, Year};
use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

/// Searches for an instant inside active hours give up after this many
/// cron occurrences, so a cron that never fits the window cannot spin.
const MAX_FIT_ATTEMPTS: usize = 500;
pub const MAX_CRON_LEN: usize = 200;

/// The stored and API form.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScheduleSpec {
    /// `interval` (default) or `cron`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// IANA name, for example `Australia/Sydney`. Defaults to
    /// `LOOKOUT_DEFAULT_TZ` when the schedule is saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_hours: Option<ActiveHoursSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveHoursSpec {
    /// `HH:MM`, local time.
    pub start: String,
    /// `HH:MM`, local time. Earlier than `start` means the window runs past
    /// midnight.
    pub end: String,
    /// ISO weekdays the window opens on (1 = Monday ... 7 = Sunday).
    #[serde(default = "all_days")]
    pub days: Vec<u8>,
}

fn all_days() -> Vec<u8> {
    (1..=7).collect()
}

/// A compiled schedule.
#[derive(Debug, Clone)]
pub struct Schedule {
    cron: Option<Cron>,
    tz: TimeZone,
    active: Option<ActiveHours>,
}

#[derive(Debug, Clone)]
struct ActiveHours {
    start: Time,
    end: Time,
    days: [bool; 7],
}

/// Look up an IANA time zone in the bundled database.
pub fn zone(name: &str) -> Result<TimeZone, String> {
    TimeZone::get(name).map_err(|_| format!("\"{name}\" is not a known IANA time zone"))
}

fn to_jiff(t: DateTime<Utc>) -> Timestamp {
    Timestamp::from_microsecond(t.timestamp_micros()).unwrap_or(Timestamp::MAX)
}

fn to_chrono(t: Timestamp) -> DateTime<Utc> {
    DateTime::from_timestamp_micros(t.as_microsecond()).unwrap_or(DateTime::<Utc>::MAX_UTC)
}

impl ScheduleSpec {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Schedule {
    /// Compile and validate a spec. Errors are field messages.
    pub fn compile(spec: &ScheduleSpec, default_tz: &TimeZone) -> Result<Self, String> {
        let tz = match &spec.timezone {
            None => default_tz.clone(),
            Some(name) => zone(name).map_err(|e| format!("timezone {e}"))?,
        };
        let cron = match (spec.kind.as_deref().unwrap_or("interval"), &spec.cron) {
            ("interval", None) => None,
            ("interval", Some(_)) => return Err("cron is only used when kind is cron".into()),
            ("cron", None) => return Err("cron is required when kind is cron".into()),
            ("cron", Some(expr)) => Some(parse_cron(expr)?),
            (other, _) => return Err(format!("kind \"{other}\" must be interval or cron")),
        };
        let active = spec.active_hours.as_ref().map(compile_hours).transpose()?;
        let schedule = Self { cron, tz, active };
        // A cron that never matches (`0 0 30 2 *`) or never falls inside the
        // active hours would never run.
        if schedule.cron.is_some() {
            schedule
                .try_next(Utc::now(), chrono::Duration::zero())
                .ok_or("cron never runs (no date matches it)")?;
        }
        if schedule.cron.is_some() && schedule.active.is_some() {
            let mut at = Utc::now();
            for _ in 0..5 {
                at = schedule
                    .try_next(at, chrono::Duration::zero())
                    .ok_or("cron never runs inside the active hours")?;
            }
        }
        Ok(schedule)
    }

    /// The spec with the time zone filled in, as stored.
    /// Active hours are stored as zero-padded `HH:MM` (`9:00` becomes
    /// `09:00`), so exports match the documented format.
    pub fn normalise(spec: &ScheduleSpec, default_tz: &TimeZone) -> Result<ScheduleSpec, String> {
        let compiled = Self::compile(spec, default_tz)?;
        if spec.is_default() {
            return Ok(ScheduleSpec::default());
        }
        let active_hours = match (&spec.active_hours, &compiled.active) {
            (Some(given), Some(active)) => Some(ActiveHoursSpec {
                start: active.start.strftime("%H:%M").to_string(),
                end: active.end.strftime("%H:%M").to_string(),
                days: given.days.clone(),
            }),
            _ => None,
        };
        Ok(ScheduleSpec {
            timezone: Some(
                spec.timezone
                    .clone()
                    .unwrap_or_else(|| default_tz.iana_name().unwrap_or("UTC").to_owned()),
            ),
            active_hours,
            ..spec.clone()
        })
    }

    /// The next run strictly after `after`.
    pub fn next_after(&self, after: DateTime<Utc>, interval: chrono::Duration) -> DateTime<Utc> {
        self.try_next(after, interval)
            .unwrap_or_else(|| after + interval.max(chrono::Duration::minutes(1)))
    }

    /// The next `n` runs after `after`, for previews.
    pub fn upcoming(
        &self,
        after: DateTime<Utc>,
        interval: chrono::Duration,
        n: usize,
    ) -> Vec<DateTime<Utc>> {
        std::iter::successors(Some(after), |at| Some(self.next_after(*at, interval)))
            .skip(1)
            .take(n)
            .collect()
    }

    /// The first run for a new or rescheduled watch: now if an interval
    /// schedule is inside its active hours, else the next run.
    pub fn first_run(&self, now: DateTime<Utc>, interval: chrono::Duration) -> DateTime<Utc> {
        match (&self.cron, &self.active) {
            (None, None) => now,
            (None, Some(active)) => active.fit(now, &self.tz).unwrap_or(now),
            (Some(_), _) => self.next_after(now, interval),
        }
    }

    /// Human-readable summary, for example "At 09:00 on Monday through Friday".
    pub fn describe(&self) -> Option<String> {
        self.cron.as_ref().map(Cron::describe)
    }

    fn try_next(&self, after: DateTime<Utc>, interval: chrono::Duration) -> Option<DateTime<Utc>> {
        let Some(cron) = &self.cron else {
            let next = after + interval;
            return match &self.active {
                None => Some(next),
                Some(active) => active.fit(next, &self.tz),
            };
        };
        let mut from = to_jiff(after).to_zoned_datetime(self.tz.clone());
        let mut inclusive = false;
        for _ in 0..MAX_FIT_ATTEMPTS {
            let next = cron.find_next_occurrence(&from, inclusive).ok()?;
            let next_utc = to_chrono(next.timestamp());
            let Some(active) = &self.active else {
                return Some(next_utc);
            };
            let fitted = active.fit(next_utc, &self.tz)?;
            if fitted == next_utc {
                return Some(next_utc);
            }
            // Outside the window: look for the first occurrence from its start.
            from = to_jiff(fitted).to_zoned_datetime(self.tz.clone());
            inclusive = true;
        }
        None
    }
}

fn parse_cron(expr: &str) -> Result<Cron, String> {
    let expr = expr.trim();
    if expr.is_empty() || expr.len() > MAX_CRON_LEN {
        return Err(format!("cron must be 1 to {MAX_CRON_LEN} characters"));
    }
    if expr.split_whitespace().count() != 5 {
        return Err(
            "cron must have five fields: minute hour day-of-month month day-of-week".into(),
        );
    }
    CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .build()
        .parse(expr)
        .map_err(|e| format!("cron \"{expr}\" is not valid: {e}"))
}

fn compile_hours(spec: &ActiveHoursSpec) -> Result<ActiveHours, String> {
    let time = |field: &str, value: &str| {
        Time::strptime("%H:%M", value)
            .map_err(|_| format!("active_hours.{field} must be a time like 09:00"))
    };
    let (start, end) = (time("start", &spec.start)?, time("end", &spec.end)?);
    if start == end {
        return Err("active_hours start and end must differ".into());
    }
    if spec.days.is_empty() {
        return Err("active_hours.days must list at least one day".into());
    }
    let mut days = [false; 7];
    for &d in &spec.days {
        if !(1..=7).contains(&d) {
            return Err("active_hours.days must be 1 (Monday) to 7 (Sunday)".into());
        }
        days[usize::from(d - 1)] = true;
    }
    Ok(ActiveHours { start, end, days })
}

impl ActiveHours {
    /// The earliest instant at or after `at` inside a window.
    fn fit(&self, at: DateTime<Utc>, tz: &TimeZone) -> Option<DateTime<Utc>> {
        let today = to_jiff(at).to_zoned_datetime(tz.clone()).date();
        let mut best: Option<DateTime<Utc>> = None;
        // Yesterday's window may run past midnight into today.
        let mut day = today.yesterday().ok()?;
        for _ in 0..10 {
            if self.days[day.weekday().to_monday_one_offset() as usize - 1] {
                let end_day = if self.start < self.end {
                    day
                } else {
                    day.tomorrow().ok()?
                };
                let (start, end) = (
                    resolve(tz, day, self.start)?,
                    resolve(tz, end_day, self.end)?,
                );
                // A window that a daylight saving gap swallows never opens
                // that day: either both ends fall in the same gap (they
                // shift to the same side of it, still ordered), or the
                // shifted start lands at or after the end.
                if start >= end || in_same_gap(tz, day, self.start, end_day, self.end) {
                    day = day.tomorrow().ok()?;
                    continue;
                }
                if start <= at && at < end {
                    return Some(at);
                }
                if start > at && best.is_none_or(|b| start < b) {
                    best = Some(start);
                }
            }
            day = day.tomorrow().ok()?;
        }
        best
    }
}

/// Whether both local times are skipped by one daylight saving gap.
fn in_same_gap(tz: &TimeZone, day: Date, start: Time, end_day: Date, end: Time) -> bool {
    use jiff::tz::AmbiguousOffset;
    let gap = |d: Date, t: Time| match tz.to_ambiguous_timestamp(d.to_datetime(t)).offset() {
        AmbiguousOffset::Gap { before, after } => Some((before, after)),
        _ => None,
    };
    match (gap(day, start), gap(end_day, end)) {
        // Same gap: same day, same offsets on either side.
        (Some(a), Some(b)) => day == end_day && a == b,
        _ => false,
    }
}

/// A local time as an instant. Skipped times (spring forward) move past the
/// gap; repeated times use the first one.
fn resolve(tz: &TimeZone, day: Date, time: Time) -> Option<DateTime<Utc>> {
    tz.to_ambiguous_timestamp(day.to_datetime(time))
        .compatible()
        .ok()
        .map(to_chrono)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn spec(json: serde_json::Value) -> ScheduleSpec {
        serde_json::from_value(json).unwrap()
    }

    fn compile(json: serde_json::Value) -> Schedule {
        Schedule::compile(&spec(json), &TimeZone::UTC).unwrap()
    }

    const HOUR: chrono::Duration = chrono::Duration::hours(1);

    #[test]
    fn default_is_a_plain_interval() {
        let s = compile(serde_json::json!({}));
        let now = utc("2026-03-01T10:00:00Z");
        assert_eq!(s.next_after(now, HOUR), utc("2026-03-01T11:00:00Z"));
        assert_eq!(s.first_run(now, HOUR), now);
        assert!(s.describe().is_none());
    }

    #[test]
    fn cron_runs_in_the_time_zone() {
        let s = compile(serde_json::json!({
            "kind": "cron", "cron": "0 9 * * 1-5", "timezone": "Australia/Sydney"
        }));
        // Friday 2026-04-03 10:00 Sydney (AEDT, UTC+11) -> Monday 09:00.
        let runs = s.upcoming(utc("2026-04-02T23:00:00Z"), HOUR, 3);
        assert_eq!(
            runs,
            [
                // Sydney leaves daylight saving on 5 April: AEST is UTC+10.
                utc("2026-04-05T23:00:00Z"),
                utc("2026-04-06T23:00:00Z"),
                utc("2026-04-07T23:00:00Z"),
            ]
        );
        assert!(
            s.describe().unwrap().contains("09:00"),
            "{:?}",
            s.describe()
        );
    }

    #[test]
    fn spring_forward_gap_and_fall_back_overlap() {
        // New York skips 02:00-03:00 on 2026-03-08 and repeats 01:00-02:00
        // on 2026-11-01.
        let s = compile(serde_json::json!({
            "kind": "cron", "cron": "30 2 * * *", "timezone": "America/New_York"
        }));
        let runs = s.upcoming(utc("2026-03-07T12:00:00Z"), HOUR, 2);
        // The skipped 02:30 still runs once on the 8th, just after the gap
        // (03:00 EDT is 07:00Z).
        assert!(
            utc("2026-03-08T07:00:00Z") <= runs[0] && runs[0] < utc("2026-03-08T08:00:00Z"),
            "{runs:?}"
        );
        assert_eq!(runs[1], utc("2026-03-09T06:30:00Z"));

        let s = compile(serde_json::json!({
            "kind": "cron", "cron": "30 1 * * *", "timezone": "America/New_York"
        }));
        let runs = s.upcoming(utc("2026-10-31T12:00:00Z"), HOUR, 2);
        // 01:30 happens twice on 1 November; it runs once.
        assert_eq!(runs[0], utc("2026-11-01T05:30:00Z"));
        assert_eq!(runs[1], utc("2026-11-02T06:30:00Z"));
    }

    #[test]
    fn active_hours_hold_interval_checks_until_the_window_opens() {
        let s = compile(serde_json::json!({
            "timezone": "Australia/Sydney",
            "active_hours": {"start": "09:00", "end": "17:00", "days": [1, 2, 3, 4, 5]}
        }));
        // Friday 16:30 Sydney (UTC+11): next hour is 17:30, outside, so
        // Monday 09:00.
        let fri = utc("2026-02-27T05:30:00Z");
        assert_eq!(s.next_after(fri, HOUR), utc("2026-03-01T22:00:00Z"));
        // Inside the window it is a plain interval.
        assert_eq!(
            s.next_after(utc("2026-03-02T00:00:00Z"), HOUR),
            utc("2026-03-02T01:00:00Z")
        );
        // A new watch created on Saturday waits for Monday.
        assert_eq!(
            s.first_run(utc("2026-02-28T01:00:00Z"), HOUR),
            utc("2026-03-01T22:00:00Z")
        );
    }

    #[test]
    fn window_inside_a_dst_gap_is_skipped() {
        // New York has no 02:00-03:00 on 2026-03-08, so that day's window
        // never opens; the next opening is 9 March 02:30 EDT (06:30Z).
        let s = compile(serde_json::json!({
            "timezone": "America/New_York",
            "active_hours": {"start": "02:30", "end": "03:00"}
        }));
        assert_eq!(
            s.first_run(utc("2026-03-08T06:00:00Z"), HOUR),
            utc("2026-03-09T06:30:00Z")
        );
    }

    #[test]
    fn window_wholly_inside_a_dst_gap_is_skipped() {
        // 02:10-02:50 does not exist in New York on 2026-03-08; jiff would
        // shift both ends to 03:10-03:50, outside the window. The next real
        // opening is 9 March 02:10 EDT (06:10Z).
        let s = compile(serde_json::json!({
            "timezone": "America/New_York",
            "active_hours": {"start": "02:10", "end": "02:50"}
        }));
        assert_eq!(
            s.first_run(utc("2026-03-08T06:00:00Z"), HOUR),
            utc("2026-03-09T06:10:00Z")
        );
        // An ordinary day is unaffected.
        assert_eq!(
            s.first_run(utc("2026-03-10T06:20:00Z"), HOUR),
            utc("2026-03-10T06:20:00Z")
        );
    }

    #[test]
    fn overnight_window() {
        let s = compile(serde_json::json!({
            "active_hours": {"start": "22:00", "end": "06:00"}
        }));
        assert_eq!(
            s.next_after(utc("2026-01-01T03:00:00Z"), HOUR),
            utc("2026-01-01T04:00:00Z")
        );
        assert_eq!(
            s.next_after(utc("2026-01-01T05:30:00Z"), HOUR),
            utc("2026-01-01T22:00:00Z")
        );
    }

    #[test]
    fn cron_combined_with_active_hours() {
        let s = compile(serde_json::json!({
            "kind": "cron", "cron": "*/30 * * * *",
            "active_hours": {"start": "09:00", "end": "10:00"}
        }));
        let runs = s.upcoming(utc("2026-01-01T09:45:00Z"), HOUR, 3);
        assert_eq!(
            runs,
            [
                utc("2026-01-02T09:00:00Z"),
                utc("2026-01-02T09:30:00Z"),
                utc("2026-01-03T09:00:00Z")
            ]
        );
        let never = Schedule::compile(
            &spec(serde_json::json!({
                "kind": "cron", "cron": "0 3 * * *",
                "active_hours": {"start": "09:00", "end": "17:00"}
            })),
            &TimeZone::UTC,
        );
        assert!(never.unwrap_err().contains("never runs"));
    }

    #[test]
    fn validation_messages() {
        for (json, msg) in [
            (serde_json::json!({"kind": "cron"}), "cron is required"),
            (
                serde_json::json!({"cron": "* * * * *"}),
                "only used when kind is cron",
            ),
            (serde_json::json!({"kind": "weekly"}), "interval or cron"),
            (
                serde_json::json!({"kind": "cron", "cron": "* * * * * *"}),
                "five fields",
            ),
            (
                serde_json::json!({"kind": "cron", "cron": "61 * * * *"}),
                "not valid",
            ),
            (serde_json::json!({"timezone": "Mars/Base"}), "IANA"),
            (
                serde_json::json!({"kind": "cron", "cron": "0 0 30 2 *"}),
                "never runs",
            ),
            (
                serde_json::json!({"active_hours": {"start": "9am", "end": "17:00"}}),
                "09:00",
            ),
            (
                serde_json::json!({"active_hours": {"start": "09:00", "end": "09:00"}}),
                "differ",
            ),
            (
                serde_json::json!({"active_hours": {"start": "09:00", "end": "10:00", "days": [8]}}),
                "1 (Monday)",
            ),
        ] {
            let err = Schedule::compile(&spec(json.clone()), &TimeZone::UTC).unwrap_err();
            assert!(err.contains(msg), "{json}: {err}");
        }
    }

    #[test]
    fn normalise_fills_the_default_zone() {
        let tz = zone("Europe/London").unwrap();
        assert!(
            Schedule::normalise(&ScheduleSpec::default(), &tz)
                .unwrap()
                .is_default()
        );
        let s = Schedule::normalise(
            &spec(serde_json::json!({"kind": "cron", "cron": "0 * * * *"})),
            &tz,
        )
        .unwrap();
        assert_eq!(s.timezone.as_deref(), Some("Europe/London"));
        // Unpadded times are accepted and stored zero-padded.
        let s = Schedule::normalise(
            &spec(serde_json::json!({"active_hours": {"start": "9:00", "end": "17:5"}})),
            &tz,
        )
        .unwrap();
        let hours = s.active_hours.unwrap();
        assert_eq!(
            (hours.start.as_str(), hours.end.as_str()),
            ("09:00", "17:05")
        );
    }
}
