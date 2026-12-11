// Verify a Lookout webhook in Rust. Uses `aws-lc-rs` (or `ring`, which has the
// same `hmac` API) and `hex`. Pass the raw header values and the raw body
// bytes, before any JSON parsing; `now` is the current Unix time in seconds.
use aws_lc_rs::hmac;

const TOLERANCE_SECS: u64 = 300;

pub fn verify_lookout_webhook(
    secret: &[u8],
    timestamp: &str,
    signature: &str,
    body: &[u8],
    now: i64,
) -> bool {
    let Ok(ts) = timestamp.parse::<i64>() else {
        return false;
    };
    if now.abs_diff(ts) > TOLERANCE_SECS {
        return false; // too old or too far in the future: possible replay
    }
    let Some(tag) = signature
        .strip_prefix("v1=")
        .and_then(|h| hex::decode(h).ok())
    else {
        return false;
    };
    let mut message = Vec::with_capacity(timestamp.len() + 1 + body.len());
    message.extend_from_slice(timestamp.as_bytes());
    message.push(b'.');
    message.extend_from_slice(body);
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    // Constant-time comparison.
    hmac::verify(&key, &message, &tag).is_ok()
}
