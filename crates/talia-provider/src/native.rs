//! The seam of upstream's native provider log: what passes between the server
//! and an agent, for a report of a fault. `talia-provider-logs` keeps it.
//!
//! The session manager opens a session inside [`NativeLog::during`], and the
//! adapter takes its log with [`NativeLog::current`] there. A log that no
//! scope gave records nothing.
//!
//! What is recorded here is as the agent wrote it: the [`SessionLog`] takes
//! the secrets out before anything reaches a disk. Its calls never wait and
//! never fail, so neither does anything here.

use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Who keeps the logs.
pub trait NativeSink: Send + Sync {
    /// The log of one session that is opened.
    fn session(&self, provider: &str, session: &str, thread: &str) -> Arc<dyn SessionLog>;
    /// What `settings` holds that is secret never appears in a record from
    /// now on.
    fn hide(&self, settings: &Value);
}

/// The log of one session.
pub trait SessionLog: Send + Sync {
    /// One message of the agent's protocol. `decoded` is false for a line that
    /// is not JSON, which is then the whole `payload`.
    fn frame(&self, protocol: &str, outgoing: bool, decoded: bool, payload: Value);
    /// As [`NativeSink::hide`].
    fn hide(&self, value: &Value);
}

tokio::task_local! {
    static OPENING: NativeLog;
}

/// The log of one session, or nothing. Clones are the same log.
#[derive(Clone, Default)]
pub struct NativeLog(Option<Arc<dyn SessionLog>>);

/// The longest line that is taken apart; of a longer one only its size is
/// recorded.
const MAX_LINE: usize = 4 * 1024 * 1024;

impl NativeLog {
    #[must_use]
    pub fn new(log: Arc<dyn SessionLog>) -> Self {
        Self(Some(log))
    }

    /// Whether anything is kept, for who would have to build a message.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        self.0.is_some()
    }

    /// The log of the session that is being opened.
    #[must_use]
    pub fn current() -> Self {
        OPENING.try_with(Clone::clone).unwrap_or_default()
    }

    /// Runs `opening` with this as the current log. A task that it spawns has
    /// none, so take [`NativeLog::current`] before.
    pub fn during<F: Future>(self, opening: F) -> impl Future<Output = F::Output> {
        OPENING.scope(self, opening)
    }

    /// What the variables of the agent's process hold that is secret never
    /// appears in a record, should the agent print one.
    pub fn environment<'a>(
        &self,
        variables: impl IntoIterator<Item = (&'a OsString, &'a OsString)>,
    ) {
        if let Some(log) = &self.0 {
            let variables = variables.into_iter().filter_map(|(name, value)| {
                Some((name.to_str()?.to_owned(), value.to_str()?.into()))
            });
            let variables: serde_json::Map<_, _> = variables.collect();
            log.hide(&serde_json::json!({ "env": variables }));
        }
    }

    /// The server wrote `message`.
    pub fn sent(&self, protocol: &str, message: &Value) {
        if let Some(log) = &self.0 {
            log.frame(protocol, true, true, message.clone());
        }
    }

    /// The agent wrote `message`.
    pub fn received(&self, protocol: &str, message: &Value) {
        if let Some(log) = &self.0 {
            log.frame(protocol, false, true, message.clone());
        }
    }

    /// `output` of an agent, a JSON message a line, recorded as it is read.
    #[must_use]
    pub fn reader(
        &self,
        protocol: &'static str,
        output: Box<dyn AsyncRead + Send + Unpin>,
    ) -> Box<dyn AsyncRead + Send + Unpin> {
        match &self.0 {
            Some(log) => Box::new(Tee {
                inner: output,
                lines: Lines::new(Arc::clone(log), protocol, false),
            }),
            None => output,
        }
    }

    /// `input` of an agent, recorded as it is written.
    #[must_use]
    pub fn writer(
        &self,
        protocol: &'static str,
        input: Box<dyn AsyncWrite + Send + Unpin>,
    ) -> Box<dyn AsyncWrite + Send + Unpin> {
        match &self.0 {
            Some(log) => Box::new(Tee {
                inner: input,
                lines: Lines::new(Arc::clone(log), protocol, true),
            }),
            None => input,
        }
    }
}

/// The bytes of a stream put together into lines.
struct Lines {
    log: Arc<dyn SessionLog>,
    protocol: &'static str,
    outgoing: bool,
    held: Vec<u8>,
    /// The size of a line that is too long to be held.
    over: usize,
}

impl Lines {
    fn new(log: Arc<dyn SessionLog>, protocol: &'static str, outgoing: bool) -> Self {
        Self {
            log,
            protocol,
            outgoing,
            held: Vec::new(),
            over: 0,
        }
    }

    fn take(&mut self, mut bytes: &[u8]) {
        while let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
            self.hold(&bytes[..end]);
            self.end();
            bytes = &bytes[end + 1..];
        }
        self.hold(bytes);
    }

    fn hold(&mut self, bytes: &[u8]) {
        if self.over > 0 {
            self.over += bytes.len();
        } else if self.held.len() + bytes.len() > MAX_LINE {
            self.over = self.held.len() + bytes.len();
            self.held = Vec::new();
        } else {
            self.held.extend_from_slice(bytes);
        }
    }

    fn end(&mut self) {
        let line = std::mem::take(&mut self.held);
        let over = std::mem::take(&mut self.over);
        let (decoded, payload) = if over > 0 {
            (false, serde_json::json!({ "omittedBytes": over }))
        } else {
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.is_empty() {
                return;
            }
            match talia_json::parse(text) {
                Ok(message) => (true, message),
                Err(_) => (false, text.into()),
            }
        };
        self.log
            .frame(self.protocol, self.outgoing, decoded, payload);
    }
}

/// A stream that is recorded on its way through.
struct Tee<S: ?Sized> {
    lines: Lines,
    inner: Box<S>,
}

impl AsyncRead for Tee<dyn AsyncRead + Send + Unpin> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let room = buffer.remaining();
        let read = Pin::new(&mut *self.inner).poll_read(context, buffer);
        if matches!(read, Poll::Ready(Ok(()))) {
            let new = &buffer.filled()[before..];
            if new.is_empty() && room > 0 {
                // The end: what is left is a line too.
                self.lines.end();
            } else {
                self.lines.take(new);
            }
        }
        read
    }
}

impl AsyncWrite for Tee<dyn AsyncWrite + Send + Unpin> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut *self.inner).poll_write(context, bytes);
        if let Poll::Ready(Ok(count)) = written {
            self.lines.take(&bytes[..count]);
        }
        written
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.inner).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.inner).poll_shutdown(context)
    }
}
