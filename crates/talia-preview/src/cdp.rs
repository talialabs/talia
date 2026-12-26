//! The Chrome DevTools Protocol over the two pipes of
//! `--remote-debugging-pipe`: JSON messages, each ended by a NUL byte. Whoever
//! holds the pipes controls the browser, and only this process holds them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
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
    /// The session that was told, which a listener of several reads.
    pub session: String,
    pub method: String,
    pub params: Value,
}

type Reply = Result<Value, CdpError>;

/// Bytes in base64, which a message can hold as they are. Cloning shares them.
#[derive(Clone)]
pub struct Encoded(Arc<str>);

impl Encoded {
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(STANDARD.encode(bytes).into())
    }
}

/// What waits to be written to the browser.
enum Outgoing {
    Whole(Vec<u8>),
    /// A message around a long string, which every message with it shares.
    Around {
        head: Vec<u8>,
        body: Encoded,
        tail: &'static [u8],
    },
}

impl Outgoing {
    /// The message without the NUL that ends it.
    fn into_text(self) -> String {
        let mut bytes = match self {
            Self::Whole(bytes) => bytes,
            Self::Around {
                mut head,
                body,
                tail,
            } => {
                head.extend_from_slice(body.0.as_bytes());
                head.extend_from_slice(tail);
                head
            }
        };
        bytes.pop();
        // It was written as text.
        String::from_utf8(bytes).unwrap_or_default()
    }
}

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
    /// The calls on their way: method, session and who waits.
    pending: HashMap<u64, (String, String, oneshot::Sender<Reply>)>,
    listeners: HashMap<String, mpsc::UnboundedSender<Event>>,
    /// The calls whose answer is read only up to a length.
    capped: HashMap<u64, usize>,
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    outbox: mpsc::UnboundedSender<Outgoing>,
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
        for (_, (_, _, reply)) in pending {
            let _ = reply.send(Err(CdpError::Closed));
        }
        self.closed.cancel();
    }

    /// Fails the call of an answer that is longer than the call allows, before it is read.
    fn too_long(&self, message: &[u8]) -> bool {
        let Some(id) = answered(message) else {
            return false;
        };
        let waiting = {
            let mut state = self.lock();
            match state.capped.remove(&id) {
                Some(most) if message.len() > most => state.pending.remove(&id),
                _ => return false,
            }
        };
        if let Some((method, _, reply)) = waiting {
            let _ = reply.send(Err(CdpError::Refused {
                method,
                message: "an answer that is too long".to_owned(),
            }));
        }
        true
    }

    fn receive(&self, message: &[u8]) {
        if self.too_long(message) {
            return;
        }
        let Ok(mut message) = serde_json::from_slice::<Value>(message) else {
            tracing::warn!("the browser sent a message that is no JSON");
            // Half a character in a page's text is one: who waits for the answer must hear.
            let waiting = answered(message).and_then(|id| self.lock().pending.remove(&id));
            if let Some((method, _, reply)) = waiting {
                let _ = reply.send(Err(CdpError::Refused {
                    method,
                    message: "an answer that cannot be read".to_owned(),
                }));
            }
            return;
        };
        if let Some(id) = message["id"].as_u64() {
            let Some((method, _, reply)) = self.lock().pending.remove(&id) else {
                return;
            };
            let outcome = match message.get("error") {
                Some(error) => Err(CdpError::Refused {
                    method,
                    message: error["message"].as_str().unwrap_or("failed").to_owned(),
                }),
                None => Ok(message["result"].take()),
            };
            let _ = reply.send(outcome);
            return;
        }
        let Some(method) = message["method"].as_str().map(str::to_owned) else {
            return;
        };
        let params = message["params"].take();
        let session = message["sessionId"].as_str().unwrap_or(BROWSER);
        let mut state = self.lock();
        // Noted here, so that it is known to whoever reads what follows.
        if method == "Page.frameAttached"
            && let Some(frame) = params["frameId"].as_str()
        {
            state.frames.see(frame, session);
        }
        if let Some(listener) = state.listeners.get(session) {
            let _ = listener.send(Event {
                session: session.to_owned(),
                method,
                params,
            });
        }
    }
}

/// The call a message answers, read from its start, where Chrome writes it.
fn answered(message: &[u8]) -> Option<u64> {
    let digits = message.strip_prefix(b"{\"id\":")?;
    let end = digits.iter().position(|byte| !byte.is_ascii_digit())?;
    std::str::from_utf8(&digits[..end]).ok()?.parse().ok()
}

/// One browser. Cloning shares it.
#[derive(Clone)]
pub struct Connection(Arc<Shared>);

impl Connection {
    /// Starts reading and writing. Both halves end when the browser closes its
    /// end or [`Connection::close`] is called.
    pub fn start(
        reader: impl AsyncRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
    ) -> Self {
        Self::start_limited(reader, writer, u64::MAX)
    }

    /// The same, giving the browser up when one of its messages is longer than
    /// `longest` bytes: what a page says reaches this process in one message.
    pub fn start_limited(
        reader: impl AsyncRead + Send + Unpin + 'static,
        mut writer: impl AsyncWrite + Send + Unpin + 'static,
        longest: u64,
    ) -> Self {
        let (outbox, mut messages) = mpsc::unbounded_channel::<Outgoing>();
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
                let mut limited = (&mut reader).take(longest);
                let read = tokio::select! {
                    read = limited.read_until(0, &mut message) => read,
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
                let written = async {
                    match &message {
                        Outgoing::Whole(bytes) => writer.write_all(bytes).await,
                        Outgoing::Around { head, body, tail } => {
                            writer.write_all(head).await?;
                            writer.write_all(body.0.as_bytes()).await?;
                            writer.write_all(tail).await
                        }
                    }
                };
                if written.await.is_err() {
                    break;
                }
            }
            writing.close();
            // Dropping the writer is the end of file that ends the browser.
        });
        Self(shared)
    }

    /// The same over messages that somebody else carries, without the NUL.
    /// Ends when `incoming` does or [`Connection::close`] is called.
    pub fn over(
        mut incoming: mpsc::UnboundedReceiver<String>,
        send: impl Fn(String) + Send + 'static,
    ) -> Self {
        let (outbox, mut messages) = mpsc::unbounded_channel::<Outgoing>();
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            outbox,
            closed: CancellationToken::new(),
        });
        let carrying = Arc::clone(&shared);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = carrying.closed.cancelled() => break,
                    message = incoming.recv() => match message {
                        Some(message) => carrying.receive(message.as_bytes()),
                        None => break,
                    },
                    message = messages.recv() => match message {
                        Some(message) => send(message.into_text()),
                        None => break,
                    },
                }
            }
            carrying.close();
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
        reply(self.queue(session, method, |id| {
            let mut bytes = envelope(id, session, method, params).into_bytes();
            bytes.push(0);
            Outgoing::Whole(bytes)
        }))
    }

    /// [`Connection::send`], for an answer whose length a page decides: one longer than `most`
    /// bytes is not read, and the call fails.
    pub fn send_capped(
        &self,
        session: &str,
        method: &str,
        params: Value,
        most: usize,
    ) -> impl Future<Output = Reply> + Send + use<> {
        reply(self.queue_capped(session, method, Some(most), |id| {
            let mut bytes = envelope(id, session, method, params).into_bytes();
            bytes.push(0);
            Outgoing::Whole(bytes)
        }))
    }

    /// [`Connection::send`] with one more parameter, `key`, which holds `body`.
    /// The body is not copied for the message, however many of them wait.
    pub fn send_sharing(
        &self,
        session: &str,
        method: &str,
        params: Value,
        key: &str,
        body: &Encoded,
    ) -> impl Future<Output = Reply> + Send + use<> {
        reply(self.queue(session, method, |id| {
            // The message with `params` as its last member, open again.
            let mut head = envelope(id, session, method, params);
            head.truncate(head.len() - 2);
            if !head.ends_with('{') {
                head.push(',');
            }
            head.push_str(&Value::from(key).to_string());
            head.push_str(":\"");
            Outgoing::Around {
                head: head.into_bytes(),
                body: body.clone(),
                tail: b"\"}}\0",
            }
        }))
    }

    /// Puts a call on its way. `None` when the browser is gone.
    fn queue(
        &self,
        session: &str,
        method: &str,
        message: impl FnOnce(u64) -> Outgoing,
    ) -> Option<oneshot::Receiver<Reply>> {
        self.queue_capped(session, method, None, message)
    }

    fn queue_capped(
        &self,
        session: &str,
        method: &str,
        most: Option<usize>,
        message: impl FnOnce(u64) -> Outgoing,
    ) -> Option<oneshot::Receiver<Reply>> {
        let (reply, answer) = oneshot::channel();
        let mut state = self.0.lock();
        if state.closed {
            return None;
        }
        state.next_id += 1;
        let id = state.next_id;
        let call = (method.to_owned(), session.to_owned(), reply);
        state.pending.insert(id, call);
        state.capped.extend(most.map(|most| (id, most)));
        // Under the lock, so messages leave in the order of their ids.
        self.0.outbox.send(message(id)).ok()?;
        Some(answer)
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

    /// From now on the events of `session` come where those of `into` do.
    pub(crate) fn join_events(&self, session: &str, into: &str) {
        let mut state = self.0.lock();
        if let Some(listener) = state.listeners.get(into).cloned() {
            state.listeners.insert(session.to_owned(), listener);
        }
    }

    /// Forgets a session that the browser has ended, failing the calls to it
    /// that it will not answer.
    pub(crate) fn end_session(&self, session: &str) {
        self.forget(session);
        let pending: Vec<_> = {
            let mut state = self.0.lock();
            let ids: Vec<u64> = state
                .pending
                .iter()
                .filter(|(_, (_, of, _))| of == session)
                .map(|(id, _)| *id)
                .collect();
            for id in &ids {
                state.capped.remove(id);
            }
            ids.iter()
                .filter_map(|id| state.pending.remove(id))
                .collect()
        };
        for (method, _, reply) in pending {
            let _ = reply.send(Err(CdpError::Refused {
                method,
                message: "Session with given id not found.".to_owned(),
            }));
        }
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

/// The answer to a call that is on its way.
async fn reply(answer: Option<oneshot::Receiver<Reply>>) -> Reply {
    match answer {
        Some(answer) => answer.await.unwrap_or(Err(CdpError::Closed)),
        None => Err(CdpError::Closed),
    }
}

/// The message of a call. `params`, an object, is written last, so that
/// [`Connection::send_sharing`] can add to it.
fn envelope(id: u64, session: &str, method: &str, params: Value) -> String {
    let session = match session {
        BROWSER => String::new(),
        session => format!(",\"sessionId\":{}", Value::from(session)),
    };
    let method = Value::from(method);
    format!("{{\"id\":{id},\"method\":{method}{session},\"params\":{params}}}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn a_shared_body_reads_as_a_parameter_like_any_other() -> std::io::Result<()> {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(ours);
        let connection = Connection::start(reader, writer);
        let body = Encoded::of(b"<p>page</p>");
        drop(connection.send_sharing("s", "M", json!({ "a": [1] }), "body", &body));
        drop(connection.send_sharing(BROWSER, "N", json!({}), "body", &body));
        let mut read = Vec::new();
        while read.iter().filter(|byte| **byte == 0).count() < 2 {
            let mut some = [0; 512];
            let count = theirs.read(&mut some).await?;
            read.extend_from_slice(&some[..count]);
        }
        let messages: Vec<Value> = read
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(serde_json::from_slice)
            .collect::<Result<_, _>>()?;
        let body = STANDARD.encode("<p>page</p>");
        assert_eq!(
            messages,
            [
                json!({ "id": 1, "sessionId": "s", "method": "M",
                        "params": { "a": [1], "body": body } }),
                json!({ "id": 2, "method": "N", "params": { "body": body } }),
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_answer_longer_than_its_call_allows_is_not_read() -> std::io::Result<()> {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(ours);
        let connection = Connection::start(reader, writer);
        let capped = connection.send_capped("s", "M", json!({}), 64);
        let free = connection.send("s", "M", json!({}));
        let long = "x".repeat(100);
        for id in [1, 2] {
            let answer = format!("{{\"id\":{id},\"result\":\"{long}\"}}\0");
            tokio::io::AsyncWriteExt::write_all(&mut theirs, answer.as_bytes()).await?;
        }
        assert!(matches!(capped.await, Err(CdpError::Refused { .. })));
        assert!(free.await.is_ok_and(|result| result == long.as_str()));
        Ok(())
    }

    #[tokio::test]
    async fn a_message_over_the_limit_ends_the_connection() -> std::io::Result<()> {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(ours);
        let connection = Connection::start_limited(reader, writer, 100);
        let mut events = connection.events("s");
        let short = json!({ "method": "M", "sessionId": "s" }).to_string();
        theirs.write_all(short.as_bytes()).await?;
        theirs.write_all(&[0]).await?;
        assert_eq!(
            events.recv().await.map(|event| event.method),
            Some("M".to_owned())
        );
        // No end of it in sight.
        theirs.write_all(&[b'x'; 200]).await?;
        connection.closed().cancelled().await;
        assert!(events.recv().await.is_none());
        Ok(())
    }
}

#[cfg(test)]
mod unreadable_tests {
    use super::answered;

    #[test]
    fn an_answer_that_is_no_json_still_names_its_call() {
        assert_eq!(
            answered(br#"{"id":42,"result":{"value":"\ud800"}}"#),
            Some(42)
        );
        assert_eq!(answered(br#"{"method":"Page.frameAttached"}"#), None);
    }
}
