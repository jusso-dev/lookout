//! Fetcher and SSRF guard against the scripted fixture server.

mod support;

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use lookout::config::{FetchConfig, default_user_agent};
use lookout::fetch::retry::RetryPolicy;
use lookout::fetch::{FetchErrorKind, Fetcher};
use lookout::net::client::find_blocked;
use lookout::net::{ClientOptions, GuardedClient, SsrfPolicy};
use support::fixture::{FixtureServer, Step};

fn config() -> FetchConfig {
    FetchConfig {
        timeout: Duration::from_millis(800),
        max_body_bytes: 64 * 1024,
        max_redirects: 5,
        attempts: 3,
        user_agent: default_user_agent(),
    }
}

/// The fixture server is on loopback, so tests allow exactly that address.
fn loopback_only() -> SsrfPolicy {
    SsrfPolicy {
        allow: vec!["127.0.0.1/32".parse().unwrap()],
        allow_private: false,
    }
}

fn fetcher() -> Fetcher {
    Fetcher::new(&config(), loopback_only())
        .unwrap()
        .with_retry(RetryPolicy {
            attempts: 3,
            base: Duration::from_millis(10),
            budget: Duration::from_secs(5),
        })
}

#[tokio::test]
async fn success_returns_decoded_text_and_final_url() {
    let server = FixtureServer::start().await;
    server.script("/ok", [Step::html("<h1>Hello</h1>")]);
    let result = fetcher().fetch(&server.url("/ok")).await;
    let page = result.outcome.unwrap();
    assert_eq!(page.status, 200);
    assert_eq!(page.text, "<h1>Hello</h1>");
    assert_eq!(page.final_url, server.url("/ok").as_str());
    assert!(!page.truncated);
    assert_eq!(result.attempts, 1);
}

#[tokio::test]
async fn redirects_are_followed_and_final_url_recorded() {
    let server = FixtureServer::start().await;
    server.script("/old", [Step::redirect("/new")]);
    server.script("/new", [Step::html("moved")]);
    let page = fetcher().fetch(&server.url("/old")).await.outcome.unwrap();
    assert_eq!(page.text, "moved");
    assert_eq!(page.final_url, server.url("/new").as_str());
}

#[tokio::test]
async fn redirect_loop_is_capped() {
    let server = FixtureServer::start().await;
    server.script("/a", [Step::redirect("/b")]);
    server.script("/b", [Step::redirect("/a")]);
    let result = fetcher().fetch(&server.url("/a")).await;
    let err = result.outcome.unwrap_err();
    assert_eq!(err.kind, FetchErrorKind::TooManyRedirects);
    assert_eq!(result.attempts, 1, "redirect loops are not retried");
    assert!(server.hits("/a") + server.hits("/b") <= 6 + 1);
}

#[tokio::test]
async fn redirect_to_private_address_is_blocked() {
    let server = FixtureServer::start().await;
    server.script(
        "/to-meta",
        [Step::redirect("http://169.254.169.254/latest/meta-data/")],
    );
    server.script("/to-lan", [Step::redirect("http://10.0.0.1/")]);
    let meta = fetcher()
        .fetch(&server.url("/to-meta"))
        .await
        .outcome
        .unwrap_err();
    assert!(
        matches!(&meta.kind, FetchErrorKind::Blocked(m) if m.contains("metadata")),
        "{:?}",
        meta.kind
    );
    let lan = fetcher()
        .fetch(&server.url("/to-lan"))
        .await
        .outcome
        .unwrap_err();
    assert!(
        matches!(&lan.kind, FetchErrorKind::Blocked(m) if m.contains("private")),
        "{:?}",
        lan.kind
    );
}

#[tokio::test]
async fn loopback_is_blocked_by_default() {
    let server = FixtureServer::start().await;
    server.script("/ok", [Step::html("x")]);
    let strict = Fetcher::new(&config(), SsrfPolicy::default()).unwrap();
    let err = strict.fetch(&server.url("/ok")).await.outcome.unwrap_err();
    assert!(
        matches!(err.kind, FetchErrorKind::Blocked(_)),
        "{:?}",
        err.kind
    );
    assert_eq!(server.hits("/ok"), 0, "no request may leave the process");
}

#[tokio::test]
async fn not_found_is_not_retried() {
    let server = FixtureServer::start().await;
    server.script("/missing", [Step::status(404)]);
    let result = fetcher().fetch(&server.url("/missing")).await;
    let err = result.outcome.unwrap_err();
    assert_eq!(err.kind, FetchErrorKind::Status(404));
    assert_eq!(err.status, Some(404));
    assert_eq!(result.attempts, 1);
    assert_eq!(server.hits("/missing"), 1);
}

#[tokio::test]
async fn server_error_then_success_is_retried() {
    let server = FixtureServer::start().await;
    server.script(
        "/flaky",
        [Step::status(500), Step::status(503), Step::html("ok")],
    );
    let result = fetcher().fetch(&server.url("/flaky")).await;
    assert_eq!(result.outcome.unwrap().text, "ok");
    assert_eq!(result.attempts, 3);
}

#[tokio::test]
async fn persistent_server_error_gives_up_after_three_attempts() {
    let server = FixtureServer::start().await;
    server.script("/down", [Step::status(502)]);
    let result = fetcher().fetch(&server.url("/down")).await;
    assert_eq!(
        result.outcome.unwrap_err().kind,
        FetchErrorKind::Status(502)
    );
    assert_eq!(result.attempts, 3);
    assert_eq!(server.hits("/down"), 3);
}

#[tokio::test]
async fn retry_after_is_honoured() {
    let server = FixtureServer::start().await;
    server.script(
        "/busy",
        [
            Step::status(429).header("retry-after", "1"),
            Step::html("ok"),
        ],
    );
    let result = fetcher().fetch(&server.url("/busy")).await;
    assert!(result.outcome.is_ok());
    assert!(
        result.duration >= Duration::from_secs(1),
        "{:?}",
        result.duration
    );
}

#[tokio::test]
async fn retry_after_beyond_budget_gives_up() {
    let server = FixtureServer::start().await;
    server.script("/later", [Step::status(503).header("retry-after", "3600")]);
    let result = fetcher().fetch(&server.url("/later")).await;
    assert_eq!(
        result.outcome.unwrap_err().kind,
        FetchErrorKind::Status(503)
    );
    assert_eq!(result.attempts, 1);
}

#[tokio::test]
async fn slow_response_times_out() {
    let server = FixtureServer::start().await;
    server.script("/slow", [Step::html("late").delay(Duration::from_secs(3))]);
    let result = fetcher().fetch(&server.url("/slow")).await;
    assert_eq!(result.outcome.unwrap_err().kind, FetchErrorKind::Timeout);
    assert_eq!(result.attempts, 3, "timeouts are retried");
}

#[tokio::test]
async fn slow_body_times_out() {
    let server = FixtureServer::start().await;
    server.script(
        "/drip",
        [Step::html(&"y".repeat(100)).slow_body(10, Duration::from_millis(200))],
    );
    let err = fetcher()
        .fetch(&server.url("/drip"))
        .await
        .outcome
        .unwrap_err();
    assert!(
        matches!(
            err.kind,
            FetchErrorKind::Timeout | FetchErrorKind::Connect(_)
        ),
        "{:?}",
        err.kind
    );
}

#[tokio::test]
async fn oversized_body_is_cut_off_and_marked_truncated() {
    let server = FixtureServer::start().await;
    server.script("/big", [Step::oversized(1024 * 1024)]);
    let page = fetcher().fetch(&server.url("/big")).await.outcome.unwrap();
    assert!(page.truncated);
    assert_eq!(page.text.len(), 64 * 1024);
}

#[tokio::test]
async fn gzip_body_is_decompressed_and_limited_after_decoding() {
    let server = FixtureServer::start().await;
    server.script("/gz", [Step::gzip("<p>compressed</p>")]);
    let page = fetcher().fetch(&server.url("/gz")).await.outcome.unwrap();
    assert_eq!(page.text, "<p>compressed</p>");

    // 1 MiB of zeros compresses to ~1 KiB but must still be cut at 64 KiB.
    server.script("/bomb", [Step::gzip(&"0".repeat(1024 * 1024))]);
    let bomb = fetcher().fetch(&server.url("/bomb")).await.outcome.unwrap();
    assert!(bomb.truncated);
    assert_eq!(bomb.text.len(), 64 * 1024);
}

#[tokio::test]
async fn charsets_are_decoded() {
    let server = FixtureServer::start().await;
    server.script("/latin1", [Step::latin1("café")]);
    server.script("/bad", [Step::bad_charset()]);
    let latin1 = fetcher()
        .fetch(&server.url("/latin1"))
        .await
        .outcome
        .unwrap();
    assert_eq!(latin1.text, "café");
    let bad = fetcher().fetch(&server.url("/bad")).await.outcome.unwrap();
    assert_eq!(bad.text, "bad \u{fffd}\u{fffd} bytes");
}

#[tokio::test]
async fn unsupported_content_type_is_rejected() {
    let server = FixtureServer::start().await;
    server.script(
        "/img",
        [Step::new(200, "image/png", vec![0x89, b'P', b'N', b'G'])],
    );
    let err = fetcher()
        .fetch(&server.url("/img"))
        .await
        .outcome
        .unwrap_err();
    assert_eq!(
        err.kind,
        FetchErrorKind::UnsupportedContentType("image/png".into())
    );
    assert_eq!(err.status, Some(200));
}

#[tokio::test]
async fn json_is_accepted() {
    let server = FixtureServer::start().await;
    server.script("/api", [Step::new(200, "application/json", r#"{"a":1}"#)]);
    let page = fetcher().fetch(&server.url("/api")).await.outcome.unwrap();
    assert_eq!(page.text, r#"{"a":1}"#);
}

#[tokio::test]
async fn connection_refused_is_a_connect_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let url = url::Url::parse(&format!("http://{addr}/")).unwrap();
    let result = fetcher().fetch(&url).await;
    assert!(matches!(
        result.outcome.unwrap_err().kind,
        FetchErrorKind::Connect(_)
    ),);
    assert_eq!(result.attempts, 3);
}

/// A name that first resolves to the allowed fixture address and then to a
/// private one must be refused on the second lookup (DNS rebinding).
#[tokio::test]
async fn dns_rebinding_is_blocked_at_connect_time() {
    let server = FixtureServer::start().await;
    server.script("/r", [Step::html("ok").header("connection", "close")]);
    let calls = Arc::new(AtomicUsize::new(0));
    let lookup_calls = calls.clone();
    let lookup: lookout::net::client::Lookup = Arc::new(move |_host| {
        let n = lookup_calls.fetch_add(1, Ordering::SeqCst);
        let ip: IpAddr = if n == 0 { "127.0.0.1" } else { "10.1.2.3" }
            .parse()
            .unwrap();
        Box::pin(async move { Ok(vec![ip]) })
    });
    let options = ClientOptions {
        timeout: Duration::from_secs(2),
        max_redirects: 0,
        user_agent: default_user_agent(),
    };
    let client = GuardedClient::with_lookup(&options, loopback_only(), lookup).unwrap();
    let url = url::Url::parse(&format!("http://rebind.test:{}/r", server.addr().port())).unwrap();

    let first = client.get(url.clone()).unwrap().send().await.unwrap();
    assert_eq!(first.status(), 200);
    first.bytes().await.unwrap();

    let err = client.get(url).unwrap().send().await.unwrap_err();
    let blocked = find_blocked(&err).expect("guard refusal in error chain");
    assert!(blocked.to_string().contains("private address"), "{blocked}");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
