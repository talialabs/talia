//! JSON-RPC over an agent's standard streams, one message per line.
//!
//! One task reads. It hands requests and notifications of the agent to the
//! [`Peer`] and resolves answers itself, so whatever the agent said before an
//! answer has been handled when the answer is seen.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_claude_cli::transport::{Connection, ProcessControl};
use talia_claude_cli::{Command, Spawner};
use talia_prims::Clock;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::error::{AcpError, INTERNAL_ERROR};

/// The longest line an agent may write, its end included
/// (`maxStdoutLineBytes`).
const LINE_LIMIT: usize = 16 * 1024 * 1024;

/// How long the output of an agent that has exited is still read. Something it
/// started may hold the pipe for good.
const LEFT_OPEN: Duration = Duration::from_secs(2);

/// What a listener does before the agent's next message is read. It may not
/// wait for the agent.
pub type Later = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Who hears the agent. Both are called from the reading task, in the order in
/// which the agent wrote; neither may wait.
pub trait Peer: Send + Sync {
    fn notification(&self, method: &str, params: Value) -> Option<Later>;
    /// The answer goes to [`Wire::respond`], now or later.
    fn request(&self, id: Value, method: &str, params: Value);
    /// The agent is gone. No more calls follow.
    fn closed(&self, error: &AcpError);
}

type Waiting = HashMap<i64, oneshot::Sender<Result<Value, AcpError>>>;

struct Pending {
    waiting: Waiting,
    /// Why no request can be sent any more.
    closed: Option<AcpError>,
}

/// A request that is not written yet.
pub struct Unsent {
    wire: Wire,
    id: i64,
    message: Option<Value>,
    answer: oneshot::Receiver<Result<Value, AcpError>>,
    closed: Option<AcpError>,
}

impl Unsent {
    /// Writes the request before this returns; the future is only the answer.
    pub fn send(mut self) -> impl Future<Output = Result<Value, AcpError>> + Send + use<> {
        if let Some(message) = self.message.take() {
            self.wire.send(message);
        }
        let closed = self.closed.take();
        let (_, mut none) = oneshot::channel();
        std::mem::swap(&mut none, &mut self.answer);
        async move {
            match closed {
                Some(error) => Err(error),
                None => none.await.unwrap_or(Err(AcpError::Ended)),
            }
        }
    }
}

impl Drop for Unsent {
    fn drop(&mut self) {
        if self.message.is_some() {
            lock(&self.wire.inner.pending).waiting.remove(&self.id);
        }
    }
}

/// The running agent.
#[derive(Clone)]
pub struct Wire {
    inner: Arc<Inner>,
}

struct Inner {
    out: Mutex<Option<mpsc::UnboundedSender<Value>>>,
    pending: Mutex<Pending>,
    next: AtomicI64,
    control: Arc<dyn ProcessControl>,
    gone: CancellationToken,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts an agent.
pub fn start(
    spawner: &dyn Spawner,
    command: &Command,
    clock: Arc<dyn Clock>,
    peer: impl FnOnce(Wire) -> Arc<dyn Peer>,
) -> Result<Wire, AcpError> {
    let connection = spawner
        .spawn(command, None)
        .map_err(|error| AcpError::Spawn {
            command: command.program.clone(),
            detail: error.to_string(),
        })?;
    let Connection {
        mut stdin,
        stdout,
        control,
    } = connection;
    let (out, mut lines) = mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        while let Some(message) = lines.recv().await {
            let mut line = talia_json::stringify(&message);
            line.push('\n');
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    let wire = Wire {
        inner: Arc::new(Inner {
            out: Mutex::new(Some(out)),
            pending: Mutex::new(Pending {
                waiting: HashMap::new(),
                closed: None,
            }),
            next: AtomicI64::new(1),
            control,
            gone: CancellationToken::new(),
        }),
    };
    let peer = peer(wire.clone());
    let reading = wire.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout);
        let mut line = Vec::new();
        let mut too_long = false;
        let control = Arc::clone(&reading.inner.control);
        let left_open = async {
            control.wait().await;
            clock.sleep(LEFT_OPEN).await;
        };
        tokio::pin!(left_open);
        loop {
            line.clear();
            // One byte more than may be, to see that there is more.
            let mut bounded = (&mut lines).take(LINE_LIMIT as u64 + 1);
            let read = tokio::select! {
                read = bounded.read_until(b'\n', &mut line) => read,
                () = &mut left_open => break,
            };
            match read {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if line.len() > LINE_LIMIT {
                too_long = true;
                reading.kill();
                break;
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match talia_json::from_slice::<Value>(&line) {
                Ok(message) => {
                    if let Some(later) = reading.receive(&*peer, message) {
                        later.await;
                    }
                }
                // Agents print other things too.
                Err(error) => tracing::debug!(%error, "an ACP agent wrote a line that is no JSON"),
            }
        }
        let ended = reading.ended().await;
        let error = if too_long {
            AcpError::LineTooLong
        } else {
            ended
        };
        reading.fail(&error);
        peer.closed(&error);
        reading.inner.gone.cancel();
    });
    Ok(wire)
}

impl Wire {
    fn receive(&self, peer: &dyn Peer, message: Value) -> Option<Later> {
        let Value::Object(mut message) = message else {
            return None;
        };
        let id = message.shift_remove("id").filter(|id| !id.is_null());
        let method = message.shift_remove("method");
        let params = message.shift_remove("params").unwrap_or_else(|| json!({}));
        match (method, id) {
            (Some(Value::String(method)), Some(id)) => peer.request(id, &method, params),
            (Some(Value::String(method)), None) => return peer.notification(&method, params),
            (_, Some(id)) => {
                let id = id.as_i64().or_else(|| id.as_str()?.parse().ok())?;
                let answer = lock(&self.inner.pending).waiting.remove(&id)?;
                let result = match message
                    .shift_remove("error")
                    .filter(|error| !error.is_null())
                {
                    Some(error) => Err(AcpError::Request {
                        code: error["code"].as_i64().unwrap_or(INTERNAL_ERROR),
                        message: error["message"]
                            .as_str()
                            .unwrap_or("Internal error")
                            .to_owned(),
                        data: error.get("data").cloned(),
                    }),
                    None => Ok(message.shift_remove("result").unwrap_or(Value::Null)),
                };
                let _ = answer.send(result);
            }
            _ => {}
        }
        None
    }

    /// Why the agent's output ended.
    async fn ended(&self) -> AcpError {
        // Its output can end before it does; then it is of no more use.
        self.inner.control.terminate();
        let status = self.inner.control.wait().await;
        let stderr = self.inner.control.stderr_tail().await;
        let how = match (status.code, status.signal) {
            (Some(code), _) => format!(" with code {code}"),
            (None, Some(signal)) => format!(" after signal {signal}"),
            (None, None) => String::new(),
        };
        let stderr = stderr.trim();
        let stderr = if stderr.is_empty() {
            String::new()
        } else {
            format!(": {stderr}")
        };
        AcpError::Exited { how, stderr }
    }

    fn fail(&self, error: &AcpError) {
        let waiting = {
            let mut pending = lock(&self.inner.pending);
            pending.closed = Some(error.clone());
            std::mem::take(&mut pending.waiting)
        };
        for (_, answer) in waiting {
            let _ = answer.send(Err(error.clone()));
        }
        lock(&self.inner.out).take();
    }

    fn send(&self, message: Value) {
        if let Some(out) = &*lock(&self.inner.out) {
            let _ = out.send(message);
        }
    }

    /// Asks the agent. The request is written before this returns; the future
    /// is only the answer.
    pub fn request(
        &self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, AcpError>> + Send + use<> {
        self.numbered(method, params).1
    }

    /// Whether the agent still has to answer this request.
    pub fn waits_for(&self, id: i64) -> bool {
        lock(&self.inner.pending).waiting.contains_key(&id)
    }

    /// A request, and its number.
    pub fn numbered(
        &self,
        method: &str,
        params: Value,
    ) -> (
        i64,
        impl Future<Output = Result<Value, AcpError>> + Send + use<>,
    ) {
        let (id, unsent) = self.reserve(method, params);
        (id, unsent.send())
    }

    /// A request that has its number and is waited for, but is written only by
    /// [`Unsent::send`]. One that is dropped before that never goes out.
    pub fn reserve(&self, method: &str, params: Value) -> (i64, Unsent) {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let (sender, answer) = oneshot::channel();
        let closed = {
            let mut pending = lock(&self.inner.pending);
            if pending.closed.is_none() {
                pending.waiting.insert(id, sender);
            }
            pending.closed.clone()
        };
        let message = closed
            .is_none()
            .then(|| json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let unsent = Unsent {
            wire: self.clone(),
            id,
            message,
            answer,
            closed,
        };
        (id, unsent)
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// Answers a request of the agent.
    pub fn respond(&self, id: Value, answer: Result<Value, AcpError>) {
        self.send(match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => {
                let code = error.code().unwrap_or(INTERNAL_ERROR);
                let mut body = json!({"code": code, "message": error.to_string()});
                if let AcpError::Request {
                    data: Some(data), ..
                } = error
                {
                    body["data"] = data;
                }
                json!({"jsonrpc": "2.0", "id": id, "error": body})
            }
        });
    }

    /// `SIGTERM` to the agent, which may have something to write first.
    pub fn terminate(&self) {
        self.inner.control.terminate();
    }

    /// Closes the agent's input and ends it with everything it started.
    pub fn kill(&self) {
        lock(&self.inner.out).take();
        self.inner.control.kill();
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        lock(&self.inner.pending).closed.is_some()
    }

    /// Waits until the agent is gone and the [`Peer`] has heard of it.
    pub async fn gone(&self) {
        self.inner.gone.cancelled().await;
    }

    /// [`Wire::gone`] for a task that does not hold the wire.
    pub fn until_gone(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        let gone = self.inner.gone.clone();
        async move { gone.cancelled().await }
    }
}
