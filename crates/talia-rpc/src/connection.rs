//! The protocol engine for one client: upstream's `RpcServer`, output window,
//! frame parts and heartbeat, without any I/O.
//!
//! [`Connection::receive`] takes each message from the client;
//! [`Outbound::next`] gives each message to send back.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Waker};
use std::time::Duration;

use futures_util::future::FutureExt;
use futures_util::stream::StreamExt;
use serde_json::{Value, json};
use talia_prims::{Clock, timeout};
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;

use crate::envelope::{self, Exit, Incoming, PONG, Request, RequestId};
use crate::frame_parts::{PART_BYTES, split_frame};
use crate::router::{Chunk, ConnectionContext, Failure, Handler, RequestContext, Router};
use crate::websocket::MAX_MESSAGE_BYTES;
use crate::window::{self, Kind, Window};

/// Upstream writes a `Pong` after this long without writing anything, so that
/// no proxy closes the socket as idle.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);

/// The close codes upstream's socket ends with.
pub mod close_code {
    /// The server is done with the connection, e.g. its session was revoked.
    pub const NORMAL: u16 = 1000;
    /// A request id that is still running was used again, or the client went
    /// on after its `Eof`. Also for a server that is shutting down.
    pub const GOING_AWAY: u16 = 1001;
    pub const PROTOCOL_ERROR: u16 = 1002;
    pub const INVALID_DATA: u16 = 1007;
    pub const TOO_LARGE: u16 = 1009;
    /// A message upstream's read loop crashes on.
    pub const INTERNAL: u16 = 1011;
}

/// How a connection was asked to behave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// How many chunks one `Ack` of the client stands for, 1 to 4.
    pub ack_window: usize,
    /// Whether long messages are sent in parts.
    pub frame_parts: bool,
    pub heartbeat: Duration,
    /// The longest message a client may send.
    pub max_message_bytes: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ack_window: 1,
            frame_parts: false,
            heartbeat: HEARTBEAT_INTERVAL,
            max_message_bytes: MAX_MESSAGE_BYTES,
        }
    }
}

impl Options {
    /// What the query of the upgrade request asks for: `ackWindow` and
    /// `frameParts`.
    #[must_use]
    pub fn from_query(query: &str) -> Self {
        let mut options = Self::default();
        let mut ack_window = None;
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match &*name {
                "ackWindow" if ack_window.is_none() => ack_window = Some(parse_ack_window(&value)),
                // Upstream looks only at whether it is there.
                "frameParts" => options.frame_parts = true,
                _ => {}
            }
        }
        options.ack_window = ack_window.unwrap_or(1);
        options
    }
}

/// Upstream's `parseSocketAckWindow`.
fn parse_ack_window(value: &str) -> usize {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return 1;
    }
    // Only digits, so the one way to fail is to be too large.
    value
        .parse::<usize>()
        .map_or(4, |window| window.clamp(1, 4))
}

/// Something to send to the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A text message.
    Text(String),
    /// The answer to a WebSocket ping.
    Pong(Vec<u8>),
    /// The close frame. Nothing follows it.
    Close { code: Option<u16>, reason: String },
}

/// The messages of a connection to its client, in order.
pub struct Outbound {
    frames: mpsc::UnboundedReceiver<Frame>,
    clock: Arc<dyn Clock>,
    heartbeat: Duration,
    /// When the last message had been written.
    written: Duration,
    handed_out: bool,
}

impl Outbound {
    /// The next message to send, a heartbeat when there has been none for a
    /// while, or `None` when the connection is over. Ask again only once the
    /// last one is written. Cancel safe.
    pub async fn next(&mut self) -> Option<Frame> {
        if std::mem::take(&mut self.handed_out) {
            self.written = self.clock.monotonic();
        }
        let idle = self.clock.monotonic().saturating_sub(self.written);
        let quiet = self.heartbeat.saturating_sub(idle);
        let frame = match timeout(&*self.clock, quiet, self.frames.recv()).await {
            Some(frame) => frame,
            None => Some(Frame::Text(PONG.to_owned())),
        };
        self.handed_out = frame.is_some();
        frame
    }

    pub(crate) fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.clock)
    }
}

/// A request that has a handler at work.
#[derive(Debug)]
struct Running {
    /// Tells this request from a later one with the same id.
    generation: u64,
    /// Whether the stream may produce its next chunk.
    open: bool,
    wake: Arc<Notify>,
    task: Option<AbortHandle>,
    /// Whether anything more may be sent about it.
    reply: bool,
}

/// Forgetting a request wakes a [`Sink`] that is waiting to send for it.
impl Drop for Running {
    fn drop(&mut self) {
        self.wake.notify_one();
    }
}

#[derive(Debug)]
struct State {
    /// `None` once the connection is over.
    out: Option<mpsc::UnboundedSender<Frame>>,
    running: HashMap<RequestId, Running>,
    windows: HashMap<RequestId, Window>,
    /// The client sent `Eof` while requests were running.
    ended: bool,
    counter: u64,
}

struct Shared {
    state: Mutex<State>,
    options: Options,
    /// Times the `Ack`s of a terminal.
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shared")
            .field("state", &self.state)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // No handler runs under the lock, and every change to the state is
        // whole, so a poisoned state is still good.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn parts(&self, text: String) -> Vec<String> {
        if self.options.frame_parts {
            split_frame(text, PART_BYTES)
        } else {
            vec![text]
        }
    }

    fn send(&self, text: String) {
        let parts = self.parts(text);
        self.lock().send(parts);
    }
}

impl State {
    fn queue(&self, frame: Frame) {
        if let Some(out) = &self.out {
            // The receiver is gone only when nothing will be written.
            let _ = out.send(frame);
        }
    }

    fn send(&self, parts: Vec<String>) {
        for part in parts {
            self.queue(Frame::Text(part));
        }
    }

    /// Sends the `Exit` of a request and forgets its window.
    fn reply(&mut self, id: &RequestId, exit: &Exit, shared: &Shared) {
        self.windows.remove(id);
        self.send(shared.parts(envelope::exit(id, exit)));
    }

    /// Once nothing runs any more, a client that had sent `Eof` starts afresh.
    fn settle(&mut self) {
        if self.running.is_empty() {
            self.ended = false;
        }
    }

    /// Sends the close frame and stops every handler.
    fn close(&mut self, code: Option<u16>, reason: String) {
        self.queue(Frame::Close { code, reason });
        self.abandon();
    }

    fn abandon(&mut self) {
        self.out = None;
        self.windows.clear();
        for (_, running) in self.running.drain() {
            if let Some(task) = &running.task {
                task.abort();
            }
        }
    }
}

/// Closes a connection, or answers its pings, from outside.
#[derive(Debug, Clone)]
pub struct ConnectionHandle(Arc<Shared>);

impl ConnectionHandle {
    /// Closes the connection with a code of [`close_code`].
    pub fn close(&self, code: u16) {
        self.0.lock().close(Some(code), String::new());
    }

    /// Answers the client's close frame with what it said.
    pub(crate) fn close_like(&self, close: Option<(u16, String)>) {
        let (code, reason) = match close {
            Some((code, reason)) => (Some(code), reason),
            None => (None, String::new()),
        };
        self.0.lock().close(code, reason);
    }

    pub(crate) fn pong(&self, payload: Vec<u8>) {
        self.0.lock().queue(Frame::Pong(payload));
    }
}

/// One client's connection. Dropping it stops every handler it started.
#[derive(Debug)]
pub struct Connection {
    router: Arc<Router>,
    context: Arc<ConnectionContext>,
    shared: Arc<Shared>,
}

impl Connection {
    /// A connection and the messages it will have for its client. `clock`
    /// times the heartbeat and the client's `Ack`s.
    #[must_use]
    pub fn new(
        router: Arc<Router>,
        context: ConnectionContext,
        options: Options,
        clock: Arc<dyn Clock>,
    ) -> (Self, Outbound) {
        let (out, frames) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                out: Some(out),
                running: HashMap::new(),
                windows: HashMap::new(),
                ended: false,
                counter: 0,
            }),
            options,
            clock: Arc::clone(&clock),
        });
        let outbound = Outbound {
            frames,
            heartbeat: options.heartbeat,
            written: clock.monotonic(),
            clock,
            handed_out: false,
        };
        let connection = Self {
            router,
            context: Arc::new(context),
            shared,
        };
        (connection, outbound)
    }

    #[must_use]
    pub fn options(&self) -> Options {
        self.shared.options
    }

    #[must_use]
    pub fn handle(&self) -> ConnectionHandle {
        ConnectionHandle(Arc::clone(&self.shared))
    }

    /// Whether the connection has closed itself or been closed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.shared.lock().out.is_none()
    }

    /// Takes one message of the client: an envelope or a batch of them.
    /// Handlers are spawned on the current tokio runtime.
    pub fn receive(&mut self, text: &str) {
        if self.is_closed() {
            return;
        }
        match talia_json::parse(text) {
            Ok(Value::Array(batch)) => {
                for message in batch {
                    if self.is_closed() {
                        break;
                    }
                    self.message(message);
                }
            }
            Ok(message) => self.message(message),
            Err(error) => {
                self.defect(&json!({ "name": "SyntaxError", "message": error.message() }));
            }
        }
    }

    /// Takes a binary message, which upstream reads as UTF-8 text.
    pub fn receive_binary(&mut self, bytes: &[u8]) {
        // What JavaScript's `TextDecoder` does with a byte order mark.
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        self.receive(&String::from_utf8_lossy(bytes));
    }

    fn message(&mut self, message: Value) {
        let Some(message) = Incoming::read(message) else {
            self.shared
                .lock()
                .close(Some(close_code::INTERNAL), String::new());
            return;
        };
        match message {
            Incoming::Request(request) => self.request(*request),
            Incoming::Ack(id) => self.ack(id.as_ref()),
            Incoming::Interrupt(id) => self.interrupt(id.as_ref()),
            Incoming::Eof => self.eof(),
            Incoming::Ping => self.shared.send(PONG.to_owned()),
            Incoming::Unknown(tag) => {
                self.defect(&Value::String(format!("Unknown request tag: {tag}")));
            }
        }
    }

    fn defect(&self, defect: &Value) {
        self.shared.send(envelope::defect(defect));
    }

    fn request(&mut self, request: Request) {
        let shared = Arc::clone(&self.shared);
        let mut state = shared.lock();
        // A handle may have closed the connection since `receive` looked.
        if state.out.is_none() {
            return;
        }
        // Upstream's output window is opened before the server has looked at
        // the request.
        let kind = request.tag.as_deref().ok().and_then(window::kind_of);
        if let (false, Ok(id), Some(kind)) = (request.notification, &request.id, kind) {
            state
                .windows
                .entry(id.clone())
                .or_insert_with(|| Window::new(kind));
        }
        state.counter += 1;
        let generation = state.counter;
        let id = match request.id {
            _ if request.notification => RequestId::Notification(generation),
            Ok(id) => id,
            Err(id) => {
                drop(state);
                self.defect(&Value::String(format!("Invalid request id: {id}")));
                return;
            }
        };
        let handler = request
            .tag
            .as_ref()
            .ok()
            .and_then(|method| Some((method, self.router.handler(method)?)));
        let rejection = match (&handler, &request.headers) {
            (None, _) => {
                let (Ok(tag) | Err(tag)) = &request.tag;
                Some(format!("Unknown request tag: {tag}"))
            }
            (Some(_), None) => Some("Invalid request headers".to_owned()),
            (Some(_), Some(_)) => None,
        };
        if let Some(rejection) = rejection {
            if !request.notification {
                let exit = Exit::Failure(Failure::Die(Value::String(rejection)));
                state.reply(&id, &exit, &shared);
            }
            return;
        }
        let (Some((method, handler)), Some(headers)) = (handler, request.headers) else {
            return;
        };
        if state.ended || state.running.contains_key(&id) {
            state.close(Some(close_code::GOING_AWAY), String::new());
            return;
        }
        let wake = Arc::new(Notify::new());
        state.running.insert(
            id.clone(),
            Running {
                generation,
                open: false,
                wake: Arc::clone(&wake),
                task: None,
                reply: !request.notification,
            },
        );
        drop(state);

        let context = RequestContext {
            connection: Arc::clone(&self.context),
            method: method.as_str().into(),
            id: id.clone(),
            headers,
            trace: request.trace,
        };
        let task = Task {
            router: Arc::clone(&self.router),
            feed: Feed {
                shared: Arc::clone(&self.shared),
                id: id.clone(),
                generation,
                wake,
                silent: request.discard || request.notification,
                unanswered: false,
            },
            discard: request.discard && !request.notification,
        };
        let mut future: Pin<Box<dyn Future<Output = ()> + Send>> =
            Box::pin(task.run(handler, request.payload, context));
        // As upstream's fiber does, the handler runs to its first wait before
        // the next message is read.
        if future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
        {
            let task = tokio::spawn(future).abort_handle();
            match self.shared.lock().running.get_mut(&id) {
                Some(running) if running.generation == generation => running.task = Some(task),
                // It is over already, or a handle closed the connection.
                _ => task.abort(),
            }
        }
    }

    fn ack(&mut self, id: Option<&RequestId>) {
        let mut state = self.shared.lock();
        if let Some(window) = id.and_then(|id| state.windows.get_mut(id)) {
            let was_full = window.is_full();
            window.acknowledge(
                self.shared.options.ack_window,
                self.shared.clock.monotonic(),
            );
            // Only an `Ack` that makes room reaches the stream.
            if !was_full || window.is_full() {
                return;
            }
        }
        if let Some(running) = id.and_then(|id| state.running.get_mut(id)) {
            running.open = true;
            running.wake.notify_one();
        } else if state.ended {
            state.close(Some(close_code::GOING_AWAY), String::new());
        }
    }

    fn interrupt(&mut self, id: Option<&RequestId>) {
        let mut state = self.shared.lock();
        if let Some(id) = id {
            state.windows.remove(id);
        }
        match id.and_then(|id| state.running.remove_entry(id)) {
            Some((id, running)) => {
                if let Some(task) = &running.task {
                    task.abort();
                }
                if running.reply {
                    let exit = Exit::Failure(Failure::Interrupt);
                    state.reply(&id, &exit, &self.shared);
                }
                state.settle();
            }
            None if state.ended => state.close(Some(close_code::GOING_AWAY), String::new()),
            None => {}
        }
    }

    fn eof(&mut self) {
        let mut state = self.shared.lock();
        if state.ended {
            state.close(Some(close_code::GOING_AWAY), String::new());
        } else {
            state.ended = true;
            state.settle();
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.lock().abandon();
    }
}

/// Where a handler of [`Router::push`] puts its stream's chunks.
#[derive(Debug)]
pub struct Sink(Feed);

impl Sink {
    /// Sends one chunk, whose values reach the client together, and returns
    /// once the client has room for the next. Cancelling it after it has
    /// started does not take the chunk back; the next `send` waits for that
    /// room before it sends.
    ///
    /// # Errors
    ///
    /// When the request is over: the client interrupted it or left. The
    /// handler is normally dropped then, so this is seen only by a sink that
    /// was moved to another task.
    pub async fn send(&mut self, values: impl Into<Chunk>) -> Result<(), Closed> {
        let Chunk(values) = values.into();
        self.0.send(&values).await
    }
}

/// The request a [`Sink`] belongs to is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the request is over")]
pub struct Closed;

impl From<Closed> for Failure {
    fn from(_: Closed) -> Self {
        Self::Interrupt
    }
}

/// A request's way to its client.
#[derive(Debug, Clone)]
struct Feed {
    shared: Arc<Shared>,
    id: RequestId,
    generation: u64,
    wake: Arc<Notify>,
    /// Nobody reads the values of its stream.
    silent: bool,
    /// A chunk was written and the wait for room after it given up.
    unanswered: bool,
}

impl Feed {
    async fn send(&mut self, values: &[Value]) -> Result<(), Closed> {
        if values.is_empty() || self.silent {
            // Nothing here waits for the client.
            tokio::task::consume_budget().await;
            return match self.running(&mut self.shared.lock()) {
                Some(_) => Ok(()),
                None => Err(Closed),
            };
        }
        if self.unanswered && !self.opened().await {
            return Err(Closed);
        }
        if !self.write(values) {
            return Err(Closed);
        }
        self.unanswered = true;
        if !self.opened().await {
            return Err(Closed);
        }
        self.unanswered = false;
        Ok(())
    }

    /// This request's entry, while it has one.
    fn running<'a>(&self, state: &'a mut State) -> Option<&'a mut Running> {
        state
            .running
            .get_mut(&self.id)
            .filter(|running| running.generation == self.generation)
    }

    /// Writes a chunk, unless the request is over.
    fn write(&self, values: &[Value]) -> bool {
        let parts = self.shared.parts(envelope::chunk(&self.id, values));
        let mut state = self.shared.lock();
        if self.running(&mut state).is_none() {
            return false;
        }
        state.send(parts);
        // A client that batches its acks gets a window on every stream.
        let window = if self.shared.options.ack_window > 1 {
            Some(
                state
                    .windows
                    .entry(self.id.clone())
                    .or_insert_with(|| Window::new(Kind::Count)),
            )
        } else {
            state.windows.get_mut(&self.id)
        };
        let open = window.is_some_and(|window| {
            window.push(window.charge(values), self.shared.clock.monotonic());
            !window.is_full()
        });
        if let Some(running) = self.running(&mut state) {
            running.open = open;
        }
        true
    }

    /// Waits until the stream may go on. False when the request is over.
    async fn opened(&self) -> bool {
        loop {
            match self.running(&mut self.shared.lock()) {
                Some(running) if running.open => return true,
                Some(_) => {}
                None => return false,
            }
            self.wake.notified().await;
        }
    }
}

/// What runs one request.
struct Task {
    router: Arc<Router>,
    feed: Feed,
    /// The client asked only to be told that the handler started.
    discard: bool,
}

impl Task {
    async fn run(self, handler: Arc<Handler>, payload: Value, request: RequestContext) {
        let method = Arc::clone(&request.method);
        let exit = AssertUnwindSafe(self.execute(&handler, payload, request))
            .catch_unwind()
            .await
            .unwrap_or_else(|panic| {
                let message = panic
                    .downcast_ref::<&str>()
                    .map(|message| (*message).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "the handler panicked".to_owned());
                Exit::Failure(Failure::error(message))
            });
        if let Exit::Failure(Failure::Die(defect)) = &exit {
            tracing::warn!(%method, %defect, "an RPC request ended with a defect");
        }
        self.finish(&exit);
    }

    async fn execute(&self, handler: &Handler, payload: Value, request: RequestContext) -> Exit {
        if let Err(failure) = self.router.check(&request, &payload) {
            return Exit::Failure(failure);
        }
        if self.discard {
            self.acknowledge();
        }
        match handler {
            Handler::Unary(handler) => match handler(payload, request).await {
                Ok(value) => Exit::Success(value),
                Err(failure) => Exit::Failure(failure),
            },
            Handler::Stream(handler) => {
                let mut stream = match handler(payload, request).await {
                    Ok(stream) => stream,
                    Err(failure) => return Exit::Failure(failure),
                };
                let mut feed = self.feed.clone();
                while let Some(item) = stream.next().await {
                    let values = match item {
                        Ok(Chunk(values)) => values,
                        Err(failure) => return Exit::Failure(failure),
                    };
                    if let Err(closed) = feed.send(&values).await {
                        return Exit::Failure(closed.into());
                    }
                }
                Exit::Success(Value::Null)
            }
            Handler::Push(handler) => {
                let sink = Sink(self.feed.clone());
                match handler(payload, request, sink).await {
                    Ok(()) => Exit::Success(Value::Null),
                    Err(failure) => Exit::Failure(failure),
                }
            }
        }
    }

    /// Answers a `discard` request, after which nothing is sent for it.
    fn acknowledge(&self) {
        let shared = &self.feed.shared;
        let mut state = shared.lock();
        if let Some(running) = self.feed.running(&mut state) {
            running.reply = false;
            state.reply(&self.feed.id, &Exit::Success(Value::Null), shared);
        }
    }

    fn finish(&self, exit: &Exit) {
        let shared = &self.feed.shared;
        let mut state = shared.lock();
        if self.feed.running(&mut state).is_none() {
            return;
        }
        if let Some(running) = state.running.remove(&self.feed.id)
            && running.reply
        {
            state.reply(&self.feed.id, exit, shared);
        }
        state.settle();
    }
}
