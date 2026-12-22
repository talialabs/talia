//! JSON-RPC over an app-server's pipes, one message a line (`protocol.ts` and
//! the dispatch of `client.ts`).
//!
//! One task reads. It hands each notification to the [`Handler`] and waits for
//! it, so whatever follows on the wire, answers included, is seen after it.
//! Requests of the app-server run as tasks of their own.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::error::{Error, RequestError, TransportOperation, codes};
use crate::process::{Connection, Control, signal_name};
use crate::stderr;

/// `MAX_INCOMING_MESSAGE_BYTES`, without the line's end.
const MAX_MESSAGE: u64 = 128 * 1024 * 1024;
/// `MAX_CONSECUTIVE_STRAY_LINES`
pub(crate) const MAX_STRAY_LINES: u32 = 100;
/// `MAX_BUFFERED_RAW_MESSAGES`: requests answered at the same time.
const MAX_REQUESTS: usize = 32;
/// A crashed process closes its pipes before its exit is known; it can also
/// close them and go on running.
const EXIT_STATUS_GRACE: Duration = Duration::from_millis(250);

/// The params of a message; `None` when it has none.
pub type Params = Option<Value>;

/// The id of an app-server's request.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RequestId {
    /// As written, since JavaScript's numbers and ours differ.
    Number(String),
    Text(String),
}

impl RequestId {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => Some(Self::Number(number.to_string())),
            Value::String(text) => Some(Self::Text(text.clone())),
            _ => None,
        }
    }
}

/// Who is told what the app-server says.
#[async_trait]
pub trait Handler: Send + Sync {
    /// The reader waits for this. It must not wait for an answer of the
    /// app-server, which only the reader could bring.
    async fn notification(&self, method: &str, params: Value);
    /// Answers a request. Dropped when Codex settles the request itself
    /// (`serverRequest/resolved`) or ends.
    async fn request(&self, method: &str, params: Value) -> Result<Value, Error>;
    /// The app-server is gone; every request has been failed with this.
    async fn terminated(&self, error: &Error);
}

#[derive(Default)]
struct State {
    next: u64,
    pending: HashMap<String, (String, oneshot::Sender<Result<Value, Error>>)>,
    /// `None` once the app-server is gone.
    outgoing: Option<mpsc::UnboundedSender<String>>,
    ended: Option<Error>,
    /// Tells two requests with the same id apart.
    tickets: u64,
    /// The requests being answered.
    answering: HashMap<RequestId, (u64, AbortHandle)>,
    stray: u32,
}

struct Shared {
    state: Mutex<State>,
    ended: watch::Sender<bool>,
    control: Arc<dyn Control>,
}

/// The way to one app-server. Copies share it.
#[derive(Clone)]
pub struct Client(Arc<Shared>);

fn message(id: Option<Value>, rest: impl IntoIterator<Item = (&'static str, Value)>) -> String {
    let mut out = Map::new();
    if let Some(id) = id {
        out.insert("id".to_owned(), id);
    }
    out.extend(rest.into_iter().map(|(key, value)| (key.to_owned(), value)));
    format!("{}\n", talia_json::stringify(&Value::Object(out)))
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, line: String) -> Result<(), Error> {
        let state = self.state();
        if let Some(error) = &state.ended {
            return Err(error.clone());
        }
        let sent = state.outgoing.as_ref().map(|out| out.send(line));
        match sent {
            Some(Ok(())) => Ok(()),
            _ => Err(Error::InputEnded),
        }
    }
}

impl Client {
    /// Starts reading and writing.
    pub fn open(connection: Connection, handler: Arc<dyn Handler>) -> Self {
        let (outgoing, lines) = mpsc::unbounded_channel();
        let client = Self(Arc::new(Shared {
            state: Mutex::new(State {
                next: 1,
                outgoing: Some(outgoing),
                ..State::default()
            }),
            ended: watch::Sender::new(false),
            control: connection.control,
        }));
        tokio::spawn(client.clone().read(connection.stdout, Arc::clone(&handler)));
        tokio::spawn(client.clone().write(connection.stdin, lines, handler));
        client
    }

    pub fn control(&self) -> &Arc<dyn Control> {
        &self.0.control
    }

    /// Asks and waits for the answer. Dropping the future forgets the request;
    /// Codex still handles it.
    pub async fn request(&self, method: &str, params: Params) -> Result<Value, Error> {
        let (answer, answered) = oneshot::channel();
        let id = {
            let mut state = self.0.state();
            if let Some(error) = &state.ended {
                return Err(error.clone());
            }
            let id = state.next;
            state.next += 1;
            state
                .pending
                .insert(id.to_string(), (method.to_owned(), answer));
            id
        };
        let forget = Forget(&self.0, id.to_string());
        let named = [("method", Value::from(method))];
        let params = params.map(|params| ("params", params));
        self.0
            .send(message(Some(id.into()), named.into_iter().chain(params)))?;
        let answer = answered.await;
        drop(forget);
        answer.unwrap_or(Err(Error::InputEnded))
    }

    pub fn notify(&self, method: &str, params: Params) -> Result<(), Error> {
        let named = [("method", Value::from(method))];
        let params = params.map(|params| ("params", params));
        self.0.send(message(None, named.into_iter().chain(params)))
    }

    /// Whether the app-server is gone.
    pub fn is_ended(&self) -> bool {
        self.0.state().ended.is_some()
    }

    /// Waits until the app-server is gone and says how it went.
    pub async fn ended(&self) -> Error {
        let mut ended = self.0.ended.subscribe();
        let _ = ended.wait_for(|ended| *ended).await;
        let error = self.0.state().ended.clone();
        error.unwrap_or(Error::InputEnded)
    }

    /// Ends the process and all it started.
    pub async fn close(&self) {
        self.0.control.close().await;
    }

    async fn write(
        self,
        mut stdin: Box<dyn AsyncWrite + Send + Unpin>,
        mut lines: mpsc::UnboundedReceiver<String>,
        handler: Arc<dyn Handler>,
    ) {
        while let Some(line) = lines.recv().await {
            let written = async {
                stdin.write_all(line.as_bytes()).await?;
                stdin.flush().await
            };
            if let Err(error) = written.await {
                let fallback = Error::Transport {
                    operation: TransportOperation::WriteOutput,
                    cause: Arc::new(error),
                };
                let error = self.exit_or(fallback).await;
                self.end(error, &*handler).await;
                return;
            }
        }
    }

    async fn read(self, stdout: Box<dyn AsyncRead + Send + Unpin>, handler: Arc<dyn Handler>) {
        let mut stdout = BufReader::new(stdout);
        let mut line = Vec::new();
        let error = loop {
            line.clear();
            let read = (&mut stdout)
                .take(MAX_MESSAGE + 1)
                .read_until(b'\n', &mut line)
                .await;
            match read {
                Err(error) => {
                    break Error::Transport {
                        operation: TransportOperation::ReadInput,
                        cause: Arc::new(error),
                    };
                }
                Ok(0) => break self.exit_or(Error::InputEnded).await,
                Ok(_) => {}
            }
            let whole = line.pop_if(|last| *last == b'\n').is_some();
            if line.len() as u64 > MAX_MESSAGE {
                break Error::Transport {
                    operation: TransportOperation::ReadInput,
                    cause: Arc::new(io::Error::other(format!(
                        "Incoming message exceeded {MAX_MESSAGE} bytes."
                    ))),
                };
            }
            if whole {
                line.pop_if(|last| *last == b'\r');
            }
            if let Err(error) = self.line(&line, &handler).await {
                break error;
            }
        };
        self.end(error, &*handler).await;
    }

    /// The process's exit, if it comes to one in a moment.
    async fn exit_or(&self, fallback: Error) -> Error {
        let control = &self.0.control;
        let Ok(status) = tokio::time::timeout(EXIT_STATUS_GRACE, control.wait()).await else {
            return fallback;
        };
        let tail = control.stderr_tail().await;
        if status.code.is_none() && status.signal.is_none() {
            return Error::Transport {
                operation: TransportOperation::ReadExitStatus,
                cause: Arc::new(io::Error::other("the exit status is not known")),
            };
        }
        Error::Exited {
            code: status.code,
            signal: status.signal.map(signal_name),
            stderr: stderr::excerpt(&tail),
        }
    }

    /// Only the first end counts.
    async fn end(&self, error: Error, handler: &dyn Handler) {
        let (pending, answering) = {
            let mut state = self.0.state();
            if state.ended.is_some() {
                return;
            }
            state.ended = Some(error.clone());
            state.outgoing = None;
            (
                std::mem::take(&mut state.pending),
                std::mem::take(&mut state.answering),
            )
        };
        for (_, answer) in pending.into_values() {
            let _ = answer.send(Err(error.clone()));
        }
        for (_, task) in answering.into_values() {
            task.abort();
        }
        self.0.ended.send_replace(true);
        handler.terminated(&error).await;
    }

    async fn line(&self, line: &[u8], handler: &Arc<dyn Handler>) -> Result<(), Error> {
        let text = String::from_utf8_lossy(line);
        if talia_prims::js::trim(&text).is_empty() {
            return Ok(());
        }
        if self.0.state().ended.is_some() {
            return Ok(());
        }
        let parsed: Option<Value> = serde_json::from_str(&text).ok();
        let Some(parsed) = parsed else {
            return self.stray("decode-wire-message");
        };
        let Value::Object(mut fields) = parsed else {
            return self.stray("route-wire-message");
        };
        let id = fields.get("id").map(RequestId::read);
        let method = fields.get("method").and_then(Value::as_str);
        match (method.map(str::to_owned), id) {
            (Some(method), None) => {
                self.0.state().stray = 0;
                let params = fields.remove("params").unwrap_or(Value::Null);
                if method == "serverRequest/resolved" {
                    self.settled(&params["requestId"]);
                }
                handler.notification(&method, params).await;
            }
            (Some(method), Some(Some(id))) => {
                self.0.state().stray = 0;
                let raw = fields.remove("id").unwrap_or(Value::Null);
                let params = fields.remove("params").unwrap_or(Value::Null);
                self.asked(id, raw, method, params, handler);
            }
            (None, Some(Some(RequestId::Number(id) | RequestId::Text(id)))) => {
                let error = match fields.get("error") {
                    None => None,
                    Some(error) => match read_error(error) {
                        Some(error) => Some(error),
                        None => return self.stray("route-wire-message"),
                    },
                };
                self.0.state().stray = 0;
                let result = fields.remove("result").unwrap_or(Value::Null);
                self.answered(&id, error, result);
            }
            _ => return self.stray("route-wire-message"),
        }
        Ok(())
    }

    /// A line that is no message costs only that line, as every thread shares
    /// the app-server. Nothing but such lines ends it.
    fn stray(&self, operation: &'static str) -> Result<(), Error> {
        let mut state = self.0.state();
        state.stray += 1;
        if state.stray > MAX_STRAY_LINES {
            return Err(Error::Parse { operation });
        }
        tracing::warn!(
            operation,
            "skipped a line of the Codex app-server that is not JSON-RPC"
        );
        Ok(())
    }

    fn answered(&self, id: &str, error: Option<RequestError>, result: Value) {
        let Some((method, answer)) = self.0.state().pending.remove(id) else {
            return;
        };
        let _ = answer.send(match error {
            Some(error) => Err(Error::from(RequestError {
                method: Some(method),
                ..error
            })),
            None => Ok(result),
        });
    }

    fn settled(&self, id: &Value) {
        let Some(id) = RequestId::read(id) else {
            return;
        };
        let settled = self.0.state().answering.remove(&id);
        if let Some((_, task)) = settled {
            task.abort();
        }
    }

    fn respond(&self, id: Value, answer: Result<Value, RequestError>) -> Result<(), Error> {
        self.0.send(match answer {
            Ok(result) => message(Some(id), [("result", result)]),
            Err(error) => {
                let mut shape = Map::new();
                shape.insert("code".to_owned(), error.code.into());
                shape.insert("message".to_owned(), error.message.into());
                if let Some(data) = error.data {
                    shape.insert("data".to_owned(), data);
                }
                message(Some(id), [("error", Value::Object(shape))])
            }
        })
    }

    fn asked(
        &self,
        id: RequestId,
        raw: Value,
        method: String,
        params: Value,
        handler: &Arc<dyn Handler>,
    ) {
        let mut state = self.0.state();
        if state.ended.is_some() {
            return;
        }
        if state.answering.len() >= MAX_REQUESTS {
            drop(state);
            let error = RequestError::new(
                codes::OVERLOADED,
                "Too many Codex requests are already active.",
            );
            let _ = self.respond(raw, Err(error));
            return;
        }
        let ticket = state.tickets;
        state.tickets += 1;
        let (client, handler, key) = (self.clone(), Arc::clone(handler), id.clone());
        // The lock is held until the task is in the list it takes itself off.
        let task = tokio::spawn(async move {
            let answer = handler.request(&method, params).await;
            {
                let mut state = client.0.state();
                if state
                    .answering
                    .get(&key)
                    .is_some_and(|(of, _)| *of == ticket)
                {
                    state.answering.remove(&key);
                }
            }
            let answer = answer.map_err(|error| match error {
                Error::Request(error) => *error,
                _ => RequestError::internal(format!(
                    "Codex App Server request handler failed for method '{method}'"
                )),
            });
            let _ = client.respond(raw, answer);
        });
        let earlier = state.answering.insert(id, (ticket, task.abort_handle()));
        drop(state);
        if let Some((_, earlier)) = earlier {
            earlier.abort();
        }
    }
}

/// Takes a request off the list when its asker stops waiting.
struct Forget<'a>(&'a Shared, String);

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.0.state().pending.remove(&self.1);
    }
}

fn read_error(error: &Value) -> Option<RequestError> {
    let code = &error["code"];
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a code with a fraction is nobody's"
    )]
    let code = code
        .as_i64()
        .or_else(|| code.as_f64().map(|code| code as i64))?;
    Some(RequestError {
        code,
        message: error["message"].as_str()?.to_owned(),
        data: error.get("data").cloned(),
        method: None,
    })
}
