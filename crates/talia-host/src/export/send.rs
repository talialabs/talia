//! Sends one signal to its collector, as effect's `OtlpExporter.js` does:
//! batches at an interval, three more tries after a passing failure, and a
//! minute's pause when a batch is lost.
//!
//! **This is the only file that sends an exporter's address and headers, which
//! can hold secrets.** Neither is ever logged or kept anywhere else.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::{CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER, USER_AGENT};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;
use talia_prims::{Clock, meter, timeout};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::environment::{Endpoint, Protocol};
use super::metrics::Metrics;
use super::proto;

const BATCH: usize = 1000;
const QUEUE: usize = 2048;
const RETRIES: u32 = 3;
const PAUSE: Duration = Duration::from_secs(60);
const ATTEMPT: Duration = Duration::from_secs(30);
/// For what is still queued when the server stops.
const LAST: Duration = Duration::from_secs(3);
/// Batches of the web app's spans on their way at once; more are not passed on,
/// so that a collector that does not answer keeps no more than these.
const FORWARDS: usize = 4;

type Pool = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// Follows no redirect. Nothing if this machine has no TLS roots.
#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
pub(super) fn client() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

/// One request's body from a batch.
pub(super) type Wrap = Box<dyn Fn(&[Value]) -> Value + Send + Sync>;
/// The items of one request of a signal that is read at each interval
/// instead of queued.
pub(super) type Snapshot = Box<dyn Fn() -> Vec<Value> + Send + Sync>;

/// What a signal's sender is built from, besides where it sends.
pub(super) struct With {
    pub clock: Arc<dyn Clock>,
    pub wrap: Wrap,
    /// Read at each interval, for a signal that is not queued.
    pub snapshot: Option<Snapshot>,
    /// Counts the failed attempts.
    pub metrics: Arc<Mutex<Metrics>>,
}

/// Where the requests of one endpoint go.
struct Target {
    client: Pool,
    url: String,
    headers: Vec<(HeaderName, HeaderValue)>,
    protocol: Protocol,
}

impl Target {
    /// Nothing for an address or header that upstream's `fetch` refuses, an
    /// address with a user name among them.
    fn new(client: Pool, endpoint: &Endpoint, version: &str) -> Option<Self> {
        let mut url = Url::parse(&endpoint.url).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        url.set_fragment(None);
        let mut agent = format!("OTel-OTLP-Exporter-talia/{version}");
        let mut headers = Vec::new();
        for (name, value) in &endpoint.headers {
            let name = HeaderName::try_from(name.as_str()).ok()?;
            if name == USER_AGENT {
                agent = format!("{value} {agent}");
                continue;
            }
            let mut value = HeaderValue::try_from(value.as_str()).ok()?;
            value.set_sensitive(true);
            headers.push((name, value));
        }
        headers.push((USER_AGENT, HeaderValue::try_from(agent).ok()?));
        Some(Self {
            client,
            url: url.into(),
            headers,
            protocol: endpoint.protocol,
        })
    }

    fn body(&self, data: &Value) -> Bytes {
        match self.protocol {
            Protocol::Json => talia_json::stringify(data).into(),
            Protocol::Protobuf => proto::encode(data).into(),
        }
    }

    fn request(&self, body: Bytes) -> Option<hyper::Request<Full<Bytes>>> {
        let kind = match self.protocol {
            Protocol::Json => "application/json",
            Protocol::Protobuf => "application/x-protobuf",
        };
        let mut request = hyper::Request::post(self.url.as_str());
        if let Some(headers) = request.headers_mut() {
            for (name, value) in &self.headers {
                headers.insert(name.clone(), value.clone());
            }
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
        }
        request.body(Full::new(body)).ok()
    }
}

/// Why an attempt failed, for the failure counter and the log. No address.
enum Failed {
    Status(u16, Option<Duration>),
    Transport,
}

impl Failed {
    /// How long to wait before the next try, if there is one.
    fn again(&self) -> Option<Duration> {
        match self {
            Self::Transport => Some(Duration::from_secs(1)),
            Self::Status(429, after) => Some(after.unwrap_or(Duration::from_secs(5))),
            Self::Status(408 | 500 | 502 | 503 | 504, _) => Some(Duration::from_secs(1)),
            Self::Status(..) => None,
        }
    }

    fn reason(&self) -> String {
        match self {
            Self::Status(status, _) => format!("status_{status}"),
            Self::Transport => "transport".to_owned(),
        }
    }
}

struct Queue {
    items: VecDeque<Value>,
    paused_until: Option<Duration>,
}

/// The sender of one signal.
pub(super) struct Exporter {
    signal: &'static str,
    target: Target,
    interval: Duration,
    clock: Arc<dyn Clock>,
    wrap: Wrap,
    snapshot: Option<Snapshot>,
    /// Counts the failed attempts.
    metrics: Arc<Mutex<Metrics>>,
    queue: Mutex<Queue>,
    some: Notify,
    full: Notify,
    forwards: Arc<Semaphore>,
}

impl Exporter {
    pub(super) fn new(
        signal: &'static str,
        endpoint: &Endpoint,
        version: &str,
        client: Pool,
        with: With,
    ) -> Option<Arc<Self>> {
        let With {
            clock,
            wrap,
            snapshot,
            metrics,
        } = with;
        Some(Arc::new(Self {
            signal,
            target: Target::new(client, endpoint, version)?,
            interval: Duration::from_millis(endpoint.interval_ms),
            clock,
            wrap,
            snapshot,
            metrics,
            queue: Mutex::new(Queue {
                items: VecDeque::new(),
                paused_until: None,
            }),
            some: Notify::new(),
            full: Notify::new(),
            forwards: Arc::new(Semaphore::new(FORWARDS)),
        }))
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn paused(&self) -> Option<Duration> {
        self.queue().paused_until
    }

    /// Queues one item. Dropped during a pause and when the queue is full.
    pub(super) fn push(&self, item: Value) {
        let mut queue = self.queue();
        if let Some(until) = queue.paused_until {
            if self.clock.monotonic() < until {
                return;
            }
            queue.paused_until = None;
        }
        if queue.items.len() >= QUEUE {
            return;
        }
        queue.items.push_back(item);
        let length = queue.items.len();
        drop(queue);
        self.some.notify_one();
        if length >= BATCH {
            self.full.notify_one();
        }
    }

    /// Sends until `stop`.
    pub(super) async fn run(self: Arc<Self>, stop: CancellationToken) {
        let rounds = async {
            if let Some(snapshot) = &self.snapshot {
                loop {
                    self.clock.sleep(self.interval).await;
                    if !self.pausing() {
                        self.deliver(&snapshot()).await;
                    }
                }
            }
            loop {
                while self.queue().items.is_empty() {
                    self.some.notified().await;
                }
                tokio::select! {
                    () = self.clock.sleep(self.interval) => {}
                    () = self.full.notified() => {}
                }
                self.drain().await;
            }
        };
        tokio::select! {
            () = stop.cancelled() => {}
            () = rounds => {}
        }
    }

    /// Sends what is queued, for as long as a stopping server waits.
    pub(super) async fn flush(&self) {
        let last = async {
            match &self.snapshot {
                Some(snapshot) if !self.pausing() => self.deliver(&snapshot()).await,
                Some(_) => {}
                None => self.drain().await,
            }
        };
        let _ = timeout(&*self.clock, LAST, last).await;
    }

    async fn drain(&self) {
        loop {
            let batch: Vec<Value> = {
                let mut queue = self.queue();
                let length = queue.items.len().min(BATCH);
                queue.items.drain(..length).collect()
            };
            if batch.is_empty() {
                return;
            }
            self.deliver(&batch).await;
        }
    }

    fn pausing(&self) -> bool {
        let until = self.queue().paused_until;
        until.is_some_and(|until| self.clock.monotonic() < until)
    }

    /// One request. When it is lost, so is what is queued, and nothing more
    /// is sent for a minute.
    async fn deliver(&self, items: &[Value]) {
        let body = self.target.body(&(self.wrap)(items));
        if let Err(failed) = self.send(body).await {
            let mut queue = self.queue();
            queue.items.clear();
            queue.paused_until = Some(self.clock.monotonic() + PAUSE);
            drop(queue);
            tracing::warn!(
                signal = self.signal,
                reason = failed.reason(),
                "Disabling exporter for 60 seconds"
            );
        }
    }

    /// Passes on spans somebody else made, once and without waiting: they are
    /// in the trace file whatever the collector says, and upstream neither
    /// tries again nor pauses for them.
    /// How many batches of the web app's spans are on their way.
    #[cfg(test)]
    pub(super) fn forwarding(&self) -> usize {
        FORWARDS - self.forwards.available_permits()
    }

    pub(super) fn forward(self: &Arc<Self>, data: &Value) {
        let Ok(turn) = Arc::clone(&self.forwards).try_acquire_owned() else {
            tracing::warn!("Failed to export browser OTLP traces: the collector is not keeping up");
            return;
        };
        let body = self.target.body(data);
        let exporter = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(failed) = exporter.attempt(body).await {
                tracing::warn!(
                    reason = failed.reason(),
                    "Failed to export browser OTLP traces"
                );
            }
            drop(turn);
        });
    }

    async fn send(&self, body: Bytes) -> Result<(), Failed> {
        let mut tries = 0;
        loop {
            let failed = match self.attempt(body.clone()).await {
                Ok(()) => return Ok(()),
                Err(failed) => failed,
            };
            self.metrics
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .count(
                    &meter::EXPORT_FAILURES,
                    &[("signal", self.signal), ("reason", &failed.reason())],
                );
            match failed.again() {
                Some(wait) if tries < RETRIES => self.clock.sleep(wait).await,
                _ => return Err(failed),
            }
            tries += 1;
        }
    }

    async fn attempt(&self, body: Bytes) -> Result<(), Failed> {
        let request = self.target.request(body).ok_or(Failed::Transport)?;
        let answer = self.target.client.request(request);
        let Some(Ok(response)) = timeout(&*self.clock, ATTEMPT, answer).await else {
            return Err(Failed::Transport);
        };
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok()?.trim().parse().ok())
            .map(Duration::from_secs);
        Err(Failed::Status(status.as_u16(), after))
    }
}
