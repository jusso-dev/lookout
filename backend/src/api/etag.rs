//! Strong `ETag` generation and `If-Match` optimistic concurrency checks (#124).

use aws_lc_rs::digest;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::error::ApiError;

/// Strong quoted ETag for a watch, derived from its id and `updated_at`.
pub fn watch(id: Uuid, updated_at: DateTime<Utc>) -> String {
    strong_etag(&format!("watch:{id}:{}", updated_at.timestamp_micros()))
}

/// Strong quoted ETag for an alert channel, derived from its id and `updated_at`.
pub fn channel(id: Uuid, updated_at: DateTime<Utc>) -> String {
    strong_etag(&format!("channel:{id}:{}", updated_at.timestamp_micros()))
}

/// Strong quoted ETag for a tag, derived from its id, name and colour.
pub fn tag(id: Uuid, name: &str, colour: &str) -> String {
    strong_etag(&format!("tag:{id}:{name}\0{colour}"))
}

fn strong_etag(material: &str) -> String {
    let hash = digest::digest(&digest::SHA256, material.as_bytes());
    format!("\"{}\"", hex::encode(&hash.as_ref()[..16]))
}

pub fn header_value(etag: &str) -> HeaderValue {
    HeaderValue::from_str(etag).expect("ETag is valid ASCII")
}

/// Enforce RFC 9110 §13.1.1 `If-Match` strong comparison when the header is
/// present. If the header is absent, the update proceeds unconditionally.
pub fn check_if_match(headers: &HeaderMap, current_etag: &str) -> Result<(), ApiError> {
    let mut values = headers.get_all(header::IF_MATCH).iter().peekable();
    if values.peek().is_none() {
        return Ok(());
    }
    for value in values {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        if matches_if_match_value(raw, current_etag) {
            return Ok(());
        }
    }
    Err(ApiError::new(
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
        "resource ETag does not match If-Match; fetch the latest version and retry",
    ))
}

/// Parse one `If-Match` header value (either `*` or a comma-separated list of
/// entity-tags) and apply RFC 9110 strong comparison against `current_etag`.
fn matches_if_match_value(raw: &str, current_etag: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed == "*" {
        return true;
    }
    // Split on commas outside quoted strings.
    let mut in_quotes = false;
    let mut start = 0usize;
    let bytes = trimmed.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            in_quotes = !in_quotes;
        } else if b == b',' && !in_quotes {
            if strong_matches(&trimmed[start..i], current_etag) {
                return true;
            }
            start = i + 1;
        }
    }
    strong_matches(&trimmed[start..], current_etag)
}

fn strong_matches(candidate: &str, current_etag: &str) -> bool {
    let c = candidate.trim();
    // Strong comparison (RFC 9110 §8.8.3.2): neither entity-tag may be weak,
    // and both opaque-tags must match character-by-character.
    if c.starts_with("W/") || c.starts_with("w/") {
        return false;
    }
    c.len() >= 2 && c.starts_with('"') && c.ends_with('"') && c == current_etag
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn headers(values: &[&str]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for v in values {
            map.append(header::IF_MATCH, HeaderValue::from_str(v).unwrap());
        }
        map
    }

    #[test]
    fn etag_changes_when_updated_at_advances() {
        let id = Uuid::new_v4();
        let t1 = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let t2 = t1 + chrono::Duration::microseconds(1);
        let e1 = watch(id, t1);
        let e2 = watch(id, t2);
        assert!(e1.starts_with('"') && e1.ends_with('"'));
        assert_ne!(e1, e2);
    }

    #[test]
    fn if_match_strong_comparison() {
        let current = "\"0123456789abcdef0123456789abcdef\"";
        // Absent header is allowed.
        assert!(check_if_match(&HeaderMap::new(), current).is_ok());
        // Exact match succeeds.
        assert!(check_if_match(&headers(&[current]), current).is_ok());
        // Wildcard succeeds.
        assert!(check_if_match(&headers(&["*"]), current).is_ok());
        // Comma-separated list with match succeeds.
        assert!(
            check_if_match(
                &headers(&["\"other\", \"0123456789abcdef0123456789abcdef\""]),
                current
            )
            .is_ok()
        );
        // Multiple header lines succeed if any matches.
        assert!(check_if_match(&headers(&["\"nope\"", current]), current).is_ok());
        // Mismatch returns 412.
        let err = check_if_match(&headers(&["\"stale\""]), current).unwrap_err();
        assert_eq!(err.status, StatusCode::PRECONDITION_FAILED);
        assert_eq!(err.code, "precondition_failed");
        // Weak ETag fails strong comparison.
        let weak = format!("W/{current}");
        assert_eq!(
            check_if_match(&headers(&[&weak]), current)
                .unwrap_err()
                .status,
            StatusCode::PRECONDITION_FAILED
        );
        // Unquoted value fails.
        assert_eq!(
            check_if_match(&headers(&["0123456789abcdef0123456789abcdef"]), current)
                .unwrap_err()
                .status,
            StatusCode::PRECONDITION_FAILED
        );
    }
}
