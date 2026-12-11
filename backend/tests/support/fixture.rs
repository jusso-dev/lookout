//! Scripted HTTP fixture server for deterministic fetch tests.
//!
//! Each path gets a script: a list of steps served in order, one per request.
//! After the last step the final one repeats. Unscripted paths return 404.
//!
//! ```ignore
//! let server = FixtureServer::start().await;
//! server.script("/page", [Step::html("A"), Step::status(500), Step::html("B")]);
//! let url = server.url("/page");
//! ```

use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use futures_util::stream;

#[derive(Clone, Debug)]
pub struct Step {
    status: StatusCode,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Vec<u8>,
    /// Wait before sending headers.
    delay: Duration,
    /// Send the body in chunks of this size with `chunk_delay` between them.
    chunk: Option<(usize, Duration)>,
}

impl Step {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: StatusCode::from_u16(status).expect("valid status"),
            headers: vec![(
                header::CONTENT_TYPE,
                HeaderValue::from_str(content_type).unwrap(),
            )],
            body: body.into(),
            delay: Duration::ZERO,
            chunk: None,
        }
    }

    pub fn html(body: &str) -> Self {
        Self::new(200, "text/html; charset=utf-8", body)
    }

    pub fn status(status: u16) -> Self {
        Self::new(status, "text/plain", format!("status {status}"))
    }

    pub fn redirect(location: &str) -> Self {
        Self::new(302, "text/plain", "").header("location", location)
    }

    /// `bytes` of filler HTML, streamed in 16 KiB chunks.
    pub fn oversized(bytes: usize) -> Self {
        let mut s = Self::new(200, "text/html", "x".repeat(bytes));
        s.chunk = Some((16 * 1024, Duration::ZERO));
        s
    }

    /// Body compressed with gzip and `Content-Encoding: gzip`.
    pub fn gzip(body: &str) -> Self {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(body.as_bytes()).unwrap();
        Self::new(200, "text/html; charset=utf-8", encoder.finish().unwrap())
            .header("content-encoding", "gzip")
    }

    /// ISO-8859-1 bytes labelled as such (decodes correctly).
    pub fn latin1(body: &str) -> Self {
        let bytes: Vec<u8> = body
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect();
        Self::new(200, "text/html; charset=iso-8859-1", bytes)
    }

    /// Invalid UTF-8 bytes labelled as UTF-8.
    pub fn bad_charset() -> Self {
        Self::new(
            200,
            "text/html; charset=utf-8",
            b"bad \xff\xfe bytes".to_vec(),
        )
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        let name = HeaderName::from_bytes(name.as_bytes()).unwrap();
        self.headers.retain(|(n, _)| *n != name);
        self.headers
            .push((name, HeaderValue::from_str(value).unwrap()));
        self
    }

    /// Wait before responding (simulates a slow server).
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Dribble the body out slowly.
    pub fn slow_body(mut self, chunk: usize, every: Duration) -> Self {
        self.chunk = Some((chunk.max(1), every));
        self
    }
}

/// A request the server received (for webhook receiver tests).
#[derive(Clone, Debug)]
pub struct Received {
    pub method: String,
    pub headers: axum::http::HeaderMap,
    pub body: Bytes,
}

#[derive(Default)]
struct Scripts {
    steps: HashMap<String, Vec<Step>>,
    hits: HashMap<String, usize>,
    received: HashMap<String, Vec<Received>>,
    /// Requests being answered now, and the most at once, per path.
    in_flight: HashMap<String, (usize, usize)>,
}

#[derive(Clone)]
pub struct FixtureServer {
    addr: SocketAddr,
    scripts: Arc<Mutex<Scripts>>,
}

impl FixtureServer {
    pub async fn start() -> Self {
        let scripts = Arc::new(Mutex::new(Scripts::default()));
        let app = Router::new().fallback(serve).with_state(scripts.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self { addr, scripts }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn url(&self, path: &str) -> url::Url {
        url::Url::parse(&format!("http://{}{path}", self.addr)).unwrap()
    }

    /// Replace the script for `path` and reset its position.
    pub fn script(&self, path: &str, steps: impl IntoIterator<Item = Step>) {
        let mut s = self.scripts.lock().unwrap();
        s.steps.insert(path.to_owned(), steps.into_iter().collect());
        s.hits.insert(path.to_owned(), 0);
        s.received.remove(path);
    }

    /// Requests received for `path` since it was last scripted, oldest first.
    pub fn received(&self, path: &str) -> Vec<Received> {
        self.scripts
            .lock()
            .unwrap()
            .received
            .get(path)
            .cloned()
            .unwrap_or_default()
    }

    /// The most requests for `path` that were being answered at once.
    pub fn max_in_flight(&self, path: &str) -> usize {
        self.scripts
            .lock()
            .unwrap()
            .in_flight
            .get(path)
            .map_or(0, |(_, max)| *max)
    }

    /// Requests received for `path` since it was last scripted.
    pub fn hits(&self, path: &str) -> usize {
        self.scripts
            .lock()
            .unwrap()
            .hits
            .get(path)
            .copied()
            .unwrap_or(0)
    }
}

async fn serve(State(scripts): State<Arc<Mutex<Scripts>>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, 1024 * 1024)
        .await
        .unwrap_or_default();
    let step = {
        let mut s = scripts.lock().unwrap();
        let n = s.hits.entry(path.clone()).or_default();
        let index = *n;
        *n += 1;
        s.received.entry(path.clone()).or_default().push(Received {
            method: parts.method.to_string(),
            headers: parts.headers,
            body,
        });
        let (now, max) = s.in_flight.entry(path.clone()).or_default();
        *now += 1;
        *max = (*max).max(*now);
        s.steps
            .get(&path)
            .and_then(|steps| steps.get(index).or(steps.last()))
            .cloned()
    };
    // Counted until the response headers are sent (after the delay).
    let done = InFlight(scripts.clone(), path.clone());
    let Some(step) = step else {
        drop(done);
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("not scripted"))
            .unwrap();
    };
    tokio::time::sleep(step.delay).await;
    drop(done);

    let body = match step.chunk {
        None => Body::from(step.body),
        Some((size, every)) => {
            let chunks: Vec<Bytes> = step.body.chunks(size).map(Bytes::copy_from_slice).collect();
            Body::from_stream(stream::unfold(
                chunks.into_iter(),
                move |mut it| async move {
                    let chunk = it.next()?;
                    tokio::time::sleep(every).await;
                    Some((Ok::<_, std::io::Error>(chunk), it))
                },
            ))
        }
    };
    let mut response = Response::builder().status(step.status);
    for (name, value) in step.headers {
        response = response.header(name, value);
    }
    response.body(body).unwrap()
}

struct InFlight(Arc<Mutex<Scripts>>, String);

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Some((now, _)) = self.0.lock().unwrap().in_flight.get_mut(&self.1) {
            *now -= 1;
        }
    }
}
