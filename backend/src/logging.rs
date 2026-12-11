//! Structured logging. JSON lines by default (what containers want), plain
//! text for local development via `LOOKOUT_LOG_FORMAT=text`. Filter with
//! `RUST_LOG`.
//!
//! Never log request headers, response bodies or secrets. Log ids, hosts,
//! statuses, durations, hashes and outcomes.

use std::io;
use std::sync::{Arc, Mutex};

use tracing::Dispatch;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

use crate::config::LogFormat;

const DEFAULT_FILTER: &str = "info,sqlx=warn,hyper=warn,reqwest=warn";

pub fn init(format: LogFormat) {
    let _ = tracing::dispatcher::set_global_default(dispatch(format, io::stdout));
}

/// Build a subscriber for `format` that writes to `writer`.
pub fn dispatch<W>(format: LogFormat, writer: W) -> Dispatch
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer);
    match format {
        LogFormat::Json => Dispatch::new(
            builder
                .json()
                .flatten_event(true)
                .with_current_span(true)
                .with_span_list(false)
                .finish(),
        ),
        LogFormat::Text => Dispatch::new(builder.finish()),
    }
}

thread_local! {
    static CAPTURE: std::cell::RefCell<Option<Arc<Mutex<Vec<u8>>>>> = const { std::cell::RefCell::new(None) };
}

/// Test sink: writes go to the buffer of the capture active on this thread,
/// or nowhere.
struct ThreadSink;

impl io::Write for ThreadSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        CAPTURE.with_borrow(|c| {
            if let Some(buffer) = c {
                buffer.lock().expect("log buffer").extend_from_slice(buf);
            }
        });
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Test helper: run `f` with JSON logs captured; returns the log text and
/// `f`'s result. Only events emitted on the calling thread are captured.
///
/// Installs a process-wide JSON subscriber on first use. A global subscriber
/// (rather than a scoped one) avoids tracing's callsite interest cache
/// racing between parallel tests.
pub fn capture<T>(f: impl FnOnce() -> T) -> (String, T) {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let _ = tracing::dispatcher::set_global_default(dispatch(LogFormat::Json, || ThreadSink));
    });
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let previous = CAPTURE.replace(Some(buffer.clone()));
    let out = f();
    CAPTURE.set(previous);
    let text = String::from_utf8_lossy(&buffer.lock().expect("log buffer")).into_owned();
    (text, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_lines_with_fields() {
        let (logs, ()) = capture(|| {
            let span = tracing::info_span!("request", request_id = "req-1");
            let _g = span.enter();
            tracing::info!(watch_id = "w-1", outcome = "changed", "check finished");
        });
        let line: serde_json::Value = serde_json::from_str(logs.lines().next().unwrap()).unwrap();
        assert_eq!(line["message"], "check finished");
        assert_eq!(line["watch_id"], "w-1");
        assert_eq!(line["outcome"], "changed");
        assert_eq!(line["level"], "INFO");
        assert_eq!(line["span"]["request_id"], "req-1");
    }
}
