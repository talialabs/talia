//! `GET /api/preview-stream/ws`: a tab's pictures to a viewer, and its input
//! back (`preview/ServerBrowserStream.ts`). Who may watch a tab and who may
//! drive it is decided here: a socket needs a session that may read, and its
//! input is taken only from a session that may operate the preview.

mod files;
mod setup;
pub mod window;

pub(crate) use files::{download, upload};

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request};
use axum::http::{StatusCode, header, request::Parts};
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitStream;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_auth::{Connection, TicketUse};
use talia_prims::{Clock, timeout};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use self::window::{Acked, Window};
use crate::browser::tab::Tab;
use crate::browser::viewer::{Ask, Attachment, Output, Viewer};
use crate::browser::{ServerBrowser, TabError};
use crate::chrome::BrowserError;
use crate::feature::Services;

const TAB_GONE: u16 = 4404;
/// `Service Restart`: the web app connects again.
const RECONNECT: u16 = 1012;
const UNAVAILABLE: u16 = 4500;
/// A close reason holds no more than 123 bytes.
const LONGEST_REASON: usize = 123;
const MOST_QUEUED_BYTES: usize = 8 * 1024 * 1024;
const MOST_WIDTH: u32 = 7680;
const MOST_HEIGHT: u32 = 4320;
const FRAME_CAP_SUPPORTED: &str = r#"{"type":"frameCapSupported"}"#;
/// How long a socket that is told to close may take.
const CLOSING: Duration = Duration::from_secs(2);

/// A query or message number: a positive one, rounded and capped.
fn int_value(raw: Option<f64>, fallback: u32, most: u32) -> u32 {
    match raw {
        Some(value) if value.is_finite() && value > 0.0 => {
            let value = (value + 0.5).floor().min(f64::from(most));
            // Between 0 and `most`.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let value = value as u32;
            value
        }
        _ => fallback,
    }
}

/// `Number(value)`.
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

/// Upstream's `EnvironmentScopeRequiredError` for reading.
fn may_not_read(trace_id: &str) -> Response {
    let body = json!({
        "_tag": "EnvironmentScopeRequiredError",
        "code": "insufficient_scope",
        "requiredScope": "orchestration:read",
        "requiredPermission": "orchestration:read",
        "traceId": trace_id,
    });
    (
        StatusCode::FORBIDDEN,
        [(header::CONTENT_TYPE, "application/json")],
        talia_json::stringify(&body),
    )
        .into_response()
}

/// What the query asks for. The first of a name counts.
fn query(parts: &Parts) -> HashMap<String, String> {
    let mut query = HashMap::new();
    for (name, value) in url::form_urlencoded::parse(parts.uri.query().unwrap_or("").as_bytes()) {
        query
            .entry(name.into_owned())
            .or_insert_with(|| value.into_owned());
    }
    query
}

enum Attached {
    Gone,
    HostSetup { need: &'static str, command: String },
    Unavailable(String),
    Watching(Attachment, mpsc::UnboundedReceiver<Output>),
}

async fn attach(
    browser: &ServerBrowser,
    thread_id: &str,
    tab_id: &str,
    ask: Ask,
) -> Result<Attached, String> {
    let tab = match browser.find(thread_id, tab_id).await {
        Ok(tab) => tab,
        Err(TabError::NotFound { .. }) => return Ok(Attached::Gone),
        Err(TabError::Browser(BrowserError::Failed(error))) => return Err(error),
        Err(TabError::Browser(BrowserError::Sandbox { command })) => {
            return Ok(Attached::HostSetup {
                need: "sandbox",
                command,
            });
        }
        Err(TabError::Browser(BrowserError::Libraries { command, .. })) => {
            return Ok(Attached::HostSetup {
                need: "libraries",
                command,
            });
        }
        // The reason says what to do about it.
        Err(TabError::Browser(error)) => return Ok(Attached::Unavailable(error.to_string())),
    };
    let (attachment, outputs) = Viewer::attach(&tab, ask)
        .await
        .map_err(|error| error.to_string())?;
    Ok(Attached::Watching(attachment, outputs))
}

pub(crate) async fn serve(services: &Services, request: Request) -> Response {
    let (mut parts, _) = request.into_parts();
    let upgrading = parts
        .headers
        .get(header::UPGRADE)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"));
    if !upgrading {
        return not_found();
    }
    let session = match services
        .auth
        .authenticate_upgrade(&parts, TicketUse::Media)
        .await
    {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    if !session.has_scope("orchestration:read") {
        return may_not_read(&services.uuids.v4().replace('-', ""));
    }
    let query = query(&parts);
    let value = |name: &str| query.get(name).map(String::as_str);
    let count = |name: &str, fallback, most| {
        int_value(
            value(name).and_then(|raw| raw.trim().parse().ok()),
            fallback,
            most,
        )
    };
    let (thread_id, tab_id) = (
        value("threadId").unwrap_or_default().to_owned(),
        value("tabId").unwrap_or_default().to_owned(),
    );
    if thread_id.is_empty() || tab_id.is_empty() {
        return not_found();
    }
    let ask = Ask {
        max_width: count("maxWidth", 1280, MOST_WIDTH),
        max_height: count("maxHeight", 800, MOST_HEIGHT),
        quality: count("quality", 70, 100),
        can_operate: session.has_scope("preview:operate") && value("interactive") != Some("false"),
        paused: value("paused") == Some("true"),
    };
    let connection = services.auth.watched(&session).await;
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade.max_message_size(1 << 20),
        Err(refusal) => return refusal.into_response(),
    };
    let attached = match attach(&services.browser, &thread_id, &tab_id, ask).await {
        Ok(attached) => attached,
        Err(error) => {
            tracing::warn!(%error, "server preview browser failed to start");
            return (StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable").into_response();
        }
    };
    let watch = Watch {
        browser: Arc::clone(&services.browser),
        clock: Arc::clone(&services.clock),
        stopping: services.stopping.clone(),
        connection,
        can_operate: ask.can_operate,
        paused: ask.paused,
    };
    upgrade.on_upgrade(move |socket| watch.run(socket, attached))
}

/// Writes to the socket in the background, so that a slow link does not keep
/// the viewer's messages from being read.
struct Writer {
    queue: mpsc::UnboundedSender<Message>,
    queued: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

fn size(message: &Message) -> usize {
    14 + match message {
        Message::Binary(data) => data.len(),
        Message::Text(text) => text.len(),
        _ => 0,
    }
}

impl Writer {
    fn start(mut sink: impl futures_util::Sink<Message> + Send + Unpin + 'static) -> Self {
        let (queue, mut messages) = mpsc::unbounded_channel::<Message>();
        let queued = Arc::new(AtomicUsize::new(0));
        let written = Arc::clone(&queued);
        let task = tokio::spawn(async move {
            while let Some(message) = messages.recv().await {
                let size = size(&message);
                if sink.send(message).await.is_err() {
                    return;
                }
                written.fetch_sub(size, Ordering::Relaxed);
            }
        });
        Self {
            queue,
            queued,
            task,
        }
    }

    /// Queues the messages with nothing in between. `false` when the link is
    /// gone, or too far behind to keep.
    fn send(&self, messages: impl IntoIterator<Item = Message>) -> bool {
        let messages: Vec<Message> = messages.into_iter().collect();
        let bytes: usize = messages.iter().map(size).sum();
        if self.queued.fetch_add(bytes, Ordering::Relaxed) + bytes > MOST_QUEUED_BYTES {
            return false;
        }
        messages
            .into_iter()
            .all(|message| self.queue.send(message).is_ok())
    }

    fn text(&self, value: &Value) -> bool {
        self.send([Message::text(talia_json::stringify(value))])
    }

    /// Says why, and waits for what is queued to be written.
    async fn close(self, clock: &dyn Clock, code: u16, reason: &str) {
        let frame = CloseFrame {
            code,
            reason: reason.to_owned().into(),
        };
        self.send([Message::Close(Some(frame))]);
        drop(self.queue);
        let mut task = self.task;
        if timeout(clock, CLOSING, &mut task).await.is_none() {
            task.abort();
        }
    }

    fn abort(self) {
        self.task.abort();
    }
}

/// Reads until the viewer closes its side, so that the close is seen.
async fn drain(clock: &dyn Clock, mut incoming: SplitStream<WebSocket>) {
    let rest = async { while let Some(Ok(_)) = incoming.next().await {} };
    let _ = timeout(clock, CLOSING, rest).await;
}

/// Starts `run` at once, so that what queues does so in the order of the
/// messages, and leaves it to end on its own.
async fn start(run: impl Future<Output = ()> + Send + 'static) {
    let mut run = Box::pin(run);
    if futures_util::poll!(run.as_mut()).is_pending() {
        tokio::spawn(run);
    }
}

struct Watch {
    browser: Arc<ServerBrowser>,
    clock: Arc<dyn Clock>,
    stopping: CancellationToken,
    connection: Connection,
    can_operate: bool,
    paused: bool,
}

/// How a viewer's socket ends.
enum End {
    TabGone,
    /// The tab has a new page.
    Reconnect,
    Closed,
    /// Too slow to keep.
    Dropped,
}

/// The pictures of one viewer's socket and what it has not answered.
struct Pictures {
    tab: Arc<Tab>,
    viewer: Arc<Viewer>,
    window: Window,
    paused: bool,
    /// The newest picture, while the link has no room for it.
    pending: Option<(Vec<u8>, Option<i64>)>,
    /// Chromium's number for each unanswered picture, or none once it has had
    /// its answer.
    held: VecDeque<Option<i64>>,
}

impl Pictures {
    fn ack(&self, ack: Option<i64>) {
        self.viewer.ack(&self.tab, ack);
    }

    fn send(
        &mut self,
        writer: &Writer,
        clock: &dyn Clock,
        data: Vec<u8>,
        ack: Option<i64>,
    ) -> bool {
        let now = clock.monotonic();
        // Viewers answer every binary message and cannot decode an empty one,
        // so it paints nothing and its answer times the link without an image.
        let probing = self.window.idle();
        if probing {
            self.window.sent(now, true);
        }
        self.window.sent(now, false);
        // On a fast link Chromium is released at once: waiting for the viewer
        // would cap capture at what it leaves unanswered per round trip.
        let release = self.window.fast();
        self.held.push_back(if release { None } else { ack });
        let messages = probing
            .then(|| Message::Binary(Bytes::new()))
            .into_iter()
            .chain([Message::Binary(data.into())]);
        let sent = writer.send(messages);
        if release {
            self.ack(ack);
        }
        sent
    }

    /// A new picture from the page.
    fn frame(
        &mut self,
        writer: &Writer,
        clock: &dyn Clock,
        data: Vec<u8>,
        ack: Option<i64>,
    ) -> bool {
        if self.paused {
            self.ack(ack);
            return true;
        }
        // A waiting picture is older, so a newer one replaces it.
        let superseded = self.pending.take();
        let sent = if self.window.can_send(clock.monotonic()) {
            self.send(writer, clock, data, ack)
        } else {
            self.pending = Some((data, ack));
            true
        };
        // Never sent, but Chromium still waits to hear of it.
        if let Some((_, ack)) = superseded {
            self.ack(ack);
        }
        sent
    }

    /// The viewer answered a binary message.
    fn answered(&mut self, writer: &Writer, clock: &dyn Clock) -> bool {
        let now = clock.monotonic();
        let ack = match self.window.acked(now) {
            Some(Acked::Frame) => self.held.pop_front().flatten(),
            _ => None,
        };
        self.ack(ack);
        if !self.paused
            && self.window.can_send(now)
            && let Some((data, ack)) = self.pending.take()
        {
            return self.send(writer, clock, data, ack);
        }
        true
    }
}

impl Watch {
    async fn run(self, socket: WebSocket, attached: Attached) {
        let (sink, incoming) = socket.split();
        let writer = Writer::start(sink);
        let clock = Arc::clone(&self.clock);
        match attached {
            // A refused upgrade reads as a failure to sign in, so a tab that
            // is gone is a close code the viewer stops on.
            Attached::Gone => {
                writer.close(&*clock, TAB_GONE, "tab closed").await;
                drain(&*clock, incoming).await;
            }
            Attached::HostSetup { need, command } => {
                writer.text(&setup::message(need, &command));
                let reason = setup::reason(need, &command);
                writer.close(&*clock, setup::CLOSE_CODE, &reason).await;
                drain(&*clock, incoming).await;
            }
            Attached::Unavailable(message) => {
                writer.text(&json!({ "type": "unavailable", "message": message }));
                let reason = if message.len() <= LONGEST_REASON {
                    message.as_str()
                } else {
                    "T3's headless browser is not available."
                };
                writer.close(&*clock, UNAVAILABLE, reason).await;
                drain(&*clock, incoming).await;
            }
            Attached::Watching(attachment, outputs) => {
                self.watch(writer, incoming, attachment, outputs).await;
            }
        }
    }

    async fn watch(
        self,
        writer: Writer,
        mut incoming: SplitStream<WebSocket>,
        attachment: Attachment,
        mut outputs: mpsc::UnboundedReceiver<Output>,
    ) {
        let (tab, viewer) = (&attachment.tab, &attachment.viewer);
        let clock = Arc::clone(&self.clock);
        let mut pictures = Pictures {
            tab: Arc::clone(tab),
            viewer: Arc::clone(viewer),
            window: Window::default(),
            paused: self.paused,
            pending: None,
            held: VecDeque::new(),
        };
        // Viewers of servers that never said this reconnect to change the cap.
        writer.send([Message::text(FRAME_CAP_SUPPORTED)]);
        let end = loop {
            let kept = tokio::select! {
                () = self.connection.ended.cancelled() => break End::Closed,
                () = self.stopping.cancelled() => break End::Closed,
                output = outputs.recv() => match output {
                    None => break End::Closed,
                    Some(Output::Gone) => break End::TabGone,
                    Some(Output::Reconnect) => break End::Reconnect,
                    Some(Output::Message(value)) => writer.text(&value),
                    Some(Output::Frame { data, ack }) => {
                        pictures.frame(&writer, &*clock, data, ack)
                    }
                },
                message = incoming.next() => {
                    let text = match &message {
                        Some(Ok(Message::Text(text))) => text.as_bytes(),
                        Some(Ok(Message::Binary(data))) => data,
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        _ => break End::Closed,
                    };
                    let message = serde_json::from_slice(text).unwrap_or(Value::Null);
                    self.receive(&writer, &mut pictures, message).await
                }
            };
            if !kept {
                break End::Dropped;
            }
        };
        match end {
            End::TabGone => {
                writer.close(&*clock, TAB_GONE, "tab closed").await;
                drain(&*clock, incoming).await;
            }
            End::Reconnect => {
                writer.close(&*clock, RECONNECT, "reconnect").await;
                drain(&*clock, incoming).await;
            }
            End::Closed => {
                writer.close(&*clock, 1000, "").await;
                drain(&*clock, incoming).await;
            }
            End::Dropped => writer.abort(),
        }
    }

    /// One message of the viewer. `false` when the socket cannot be written to.
    async fn receive(&self, writer: &Writer, pictures: &mut Pictures, message: Value) -> bool {
        let (tab, viewer) = (Arc::clone(&pictures.tab), Arc::clone(&pictures.viewer));
        match message["type"].as_str() {
            Some("ack") => return pictures.answered(writer, &*self.clock),
            Some(kind @ ("pause" | "resume")) => {
                let paused = kind == "pause";
                pictures.paused = paused;
                if paused && let Some((_, ack)) = pictures.pending.take() {
                    pictures.ack(ack);
                }
                start(async move { viewer.set_paused(&tab, paused).await }).await;
            }
            Some("frameCap")
                if message.get("maxWidth").is_some() && message.get("maxHeight").is_some() =>
            {
                let width = int_value(number(&message["maxWidth"]), 0, MOST_WIDTH);
                let height = int_value(number(&message["maxHeight"]), 0, MOST_HEIGHT);
                if width > 0 && height > 0 {
                    start(async move { viewer.set_frame_cap(&tab, width, height).await }).await;
                }
            }
            _ => {
                if self.can_operate {
                    let sessions = Arc::clone(self.browser.sessions());
                    start(async move { viewer.input(&tab, &sessions, &message).await }).await;
                }
            }
        }
        true
    }
}
