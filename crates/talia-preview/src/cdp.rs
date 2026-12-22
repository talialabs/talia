//! The Chrome DevTools Protocol over the two pipes of
//! `--remote-debugging-pipe`: JSON messages, each ended by a NUL byte. Whoever
//! holds the pipes controls the browser, and only this process holds them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// The browser's own session, which has no id.
pub const BROWSER: &str = "";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CdpError {
    /// The browser refused the call.
    #[error("{method}: {message}")]
    Refused { method: String, message: String },
    #[error("the browser is gone")]
    Closed,
}

/// Something the browser told a session.
#[derive(Clone, Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
}

type Reply = Result<Value, CdpError>;

/// How many frames are remembered; a page may make them without end.
const MOST_FRAMES: usize = 4096;

/// Which session each frame was seen in, for sessions that ask to be followed.
#[derive(Default)]
struct Frames {
    followed: HashSet<String>,
    sessions: HashMap<String, String>,
    /// The oldest first.
    order: VecDeque<String>,
}

impl Frames {
    fn see(&mut self, frame: &str, session: &str) {
        if !self.followed.contains(session) {
            return;
        }
        if self
            .sessions
            .insert(frame.to_owned(), session.to_owned())
            .is_none()
        {
            self.order.push_back(frame.to_owned());
        }
        while self.order.len() > MOST_FRAMES {
            if let Some(oldest) = self.order.pop_front() {
                self.sessions.remove(&oldest);
            }
        }
    }

    fn forget(&mut self, session: &str) {
        self.followed.remove(session);
        self.sessions.retain(|_, seen| seen != session);
        self.order.retain(|frame| self.sessions.contains_key(frame));
    }
}

#[derive(Default)]
struct State {
    frames: Frames,
    next_id: u64,
    pending: HashMap<u64, (String, oneshot::Sender<Reply>)>,
    listeners: HashMap<String, mpsc::UnboundedSender<Event>>,
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    outbox: mpsc::UnboundedSender<Vec<u8>>,
    closed: CancellationToken,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fails everything that waits and ends every event stream.
    fn close(&self) {
        let pending = {
            let mut state = self.lock();
            state.closed = true;
            state.listeners.clear();
            std::mem::take(&mut state.pending)
        };
        for (_, (_, reply)) in pending {
            let _ = reply.send(Err(CdpError::Closed));
        }
        self.closed.cancel();
    }

    fn receive(&self, message: &[u8]) {
        let Ok(message) = serde_json::from_slice::<Value>(message) else {
            tracing::warn!("the browser sent a message that is no JSON");
            return;
        };
        if let Some(id) = message["id"].as_u64() {
            let Some((method, reply)) = self.lock().pending.remove(&id) else {
                return;
            };
            let outcome = match message.get("error") {
                Some(error) => Err(CdpError::Refused {
                    method,
                    message: error["message"].as_str().unwrap_or("failed").to_owned(),
                }),
                None => Ok(message["result"].clone()),
            };
            let _ = reply.send(outcome);
            return;
        }
        let Some(method) = message["method"].as_str() else {
            return;
        };
        let session = message["sessionId"].as_str().unwrap_or(BROWSER);
        let mut state = self.lock();
        // Noted here, so that it is known to whoever reads what follows.
        if method == "Page.frameAttached"
            && let Some(frame) = message["params"]["frameId"].as_str()
        {
            state.frames.see(frame, session);
        }
        if let Some(listener) = state.listeners.get(session) {
            let _ = listener.send(Event {
                method: method.to_owned(),
                params: message["params"].clone(),
            });
        }
    }
}

/// One browser. Cloning shares it.
#[derive(Clone)]
pub struct Connection(Arc<Shared>);

impl Connection {
    /// Starts reading and writing. Both halves end when the browser closes its
    /// end or [`Connection::close`] is called.
    pub fn start(
        reader: impl AsyncRead + Send + Unpin + 'static,
        mut writer: impl AsyncWrite + Send + Unpin + 'static,
    ) -> Self {
        let (outbox, mut messages) = mpsc::unbounded_channel::<Vec<u8>>();
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            outbox,
            closed: CancellationToken::new(),
        });
        let reading = Arc::clone(&shared);
        tokio::spawn(async move {
            let mut reader = BufReader::new(reader);
            let mut message = Vec::new();
            loop {
                message.clear();
                let read = tokio::select! {
                    read = reader.read_until(0, &mut message) => read,
                    () = reading.closed.cancelled() => break,
                };
                if !matches!(read, Ok(n) if n > 0) || message.pop() != Some(0) {
                    break;
                }
                reading.receive(&message);
            }
            reading.close();
        });
        let writing = Arc::clone(&shared);
        tokio::spawn(async move {
            loop {
                let message = tokio::select! {
                    message = messages.recv() => message,
                    () = writing.closed.cancelled() => None,
                };
                let Some(message) = message else { break };
                if writer.write_all(&message).await.is_err() {
                    break;
                }
            }
            writing.close();
            // Dropping the writer is the end of file that ends the browser.
        });
        Self(shared)
    }

    pub fn close(&self) {
        self.0.close();
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.0.closed.is_cancelled()
    }

    /// Cancelled once the browser is gone.
    #[must_use]
    pub fn closed(&self) -> CancellationToken {
        self.0.closed.clone()
    }

    /// One call to a session ([`BROWSER`] for the browser's own). The message
    /// is on its way when this returns; the future is the answer.
    pub fn send(
        &self,
        session: &str,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Reply> + Send + use<> {
        let (reply, answer) = oneshot::channel();
        let sent = {
            let mut state = self.0.lock();
            if state.closed {
                false
            } else {
                state.next_id += 1;
                let id = state.next_id;
                let mut message = json!({ "id": id, "method": method, "params": params });
                if !session.is_empty() {
                    message["sessionId"] = session.into();
                }
                state.pending.insert(id, (method.to_owned(), reply));
                let mut bytes = message.to_string().into_bytes();
                bytes.push(0);
                // Under the lock, so messages leave in the order of their ids.
                self.0.outbox.send(bytes).is_ok()
            }
        };
        async move {
            if !sent {
                return Err(CdpError::Closed);
            }
            answer.await.unwrap_or(Err(CdpError::Closed))
        }
    }

    /// Everything the browser tells a session from now on. A second call for
    /// the same session takes the events over.
    #[must_use]
    pub fn events(&self, session: &str) -> mpsc::UnboundedReceiver<Event> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut state = self.0.lock();
        if !state.closed {
            state.listeners.insert(session.to_owned(), sender);
        }
        receiver
    }

    /// Ends the events of a session.
    pub fn forget(&self, session: &str) {
        let mut state = self.0.lock();
        state.listeners.remove(session);
        state.frames.forget(session);
    }

    /// Has the frames of a session remembered, which `session_of` then tells.
    pub(crate) fn follow_frames(&self, session: &str) {
        self.0.lock().frames.followed.insert(session.to_owned());
    }

    /// A frame that was there before the session was told of new ones.
    pub(crate) fn saw_frame(&self, frame: &str, session: &str) {
        self.0.lock().frames.see(frame, session);
    }

    /// The followed session a frame was seen in, also once it has gone: a
    /// download it began goes on.
    pub(crate) fn session_of(&self, frame: &str) -> Option<String> {
        self.0.lock().frames.sessions.get(frame).cloned()
    }
}
