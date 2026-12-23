//! One running `muse serve`: JSON-RPC 2.0, one message to a line, both ways
//! (`@muse-code/sdk`, `connection.js` and `spawn.js`). This file is all of talia
//! that starts or signals a Muse.
//!
//! Muse leads a process group of its own, and only that group is ever
//! signalled: while the leader is not reaped, and once more as it is, so that
//! nothing it left in the group stays.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::host::Env;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use serde_json::{Map, Value, json};
use talia_prims::{Clock, UuidSource, timeout};
use talia_provider::NativeLog;
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWriteExt as _, BufReader,
};
use tokio::sync::{mpsc, oneshot, watch};

/// How long a request is waited for unless the caller says otherwise.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The end of its input is given this long, then `SIGTERM`, then `SIGKILL`.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);
const TERM_GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(20);
/// How long the exit and the end of stdout wait for each other.
const DIAGNOSIS: Duration = Duration::from_millis(250);
const MAX_FRAME: usize = 10_485_760;
const STDERR_BYTES: usize = 8 * 1024;
const STDERR_LINES: usize = 100;
/// How often a command that Muse was too busy to take is sent again.
pub const RETRIES: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MspError {
    /// Muse refused the request.
    #[error("{message}")]
    Refused {
        code: i64,
        message: String,
        /// `sessionNotFound`, `overloaded`, ...
        kind: String,
    },
    /// What came does not follow the protocol, or the connection is gone.
    #[error("{0}")]
    Failed(String),
    #[error("timed out")]
    Timeout,
}

impl MspError {
    fn retryable(&self) -> bool {
        matches!(self, Self::Refused { code, kind, .. }
            if (*code == -32001 && kind == "overloaded")
                || (*code == -32031 && kind == "backpressured"))
    }
}

/// What a connection gives, in the order Muse wrote it.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    /// The connection is of no further use; the text is for the user.
    Failed(String),
}

type Sink = Box<dyn Fn(Incoming) + Send + Sync>;
type Waiting = oneshot::Sender<Result<Value, MspError>>;

#[derive(Default)]
struct Pending {
    waiting: HashMap<u64, Waiting>,
    down: Option<MspError>,
}

struct Shared {
    pending: Mutex<Pending>,
    sink: Sink,
    group: Option<Pid>,
    reaped: Mutex<bool>,
    /// Set by [`Connection::close`]: its end is not a failure then.
    closing: AtomicBool,
    stderr: Mutex<Tail>,
    lines: mpsc::UnboundedSender<Option<String>>,
}

/// The last words on stderr.
#[derive(Default)]
struct Tail {
    lines: VecDeque<String>,
    bytes: usize,
    partial: String,
}

impl Tail {
    fn push(&mut self, chunk: &str) {
        for part in chunk.split_inclusive('\n') {
            self.partial.push_str(part);
            if self.partial.ends_with('\n') || self.partial.len() > STDERR_BYTES {
                let line = std::mem::take(&mut self.partial);
                self.bytes += line.len();
                self.lines.push_back(line);
            }
            while self.lines.len() > STDERR_LINES || self.bytes > STDERR_BYTES {
                let Some(gone) = self.lines.pop_front() else {
                    break;
                };
                self.bytes -= gone.len();
            }
        }
    }

    fn last(&self) -> Option<String> {
        std::iter::once(&self.partial)
            .chain(self.lines.iter().rev())
            .map(|line| talia_prims::js::trim(line))
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    }
}

impl Shared {
    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fail_requests(&self, error: &MspError) {
        let waiting: Vec<Waiting> = {
            let mut pending = self.pending();
            pending.down.get_or_insert_with(|| error.clone());
            pending.waiting.drain().map(|(_, it)| it).collect()
        };
        for one in waiting {
            let _ = one.send(Err(error.clone()));
        }
    }

    fn report(&self, event: Incoming) {
        if !self.closing.load(Ordering::SeqCst) {
            (self.sink)(event);
        }
    }

    fn write(&self, frame: &Value) -> Result<(), MspError> {
        if let Some(down) = &self.pending().down {
            return Err(down.clone());
        }
        let mut line = talia_json::stringify(frame);
        line.push('\n');
        self.lines
            .send(Some(line))
            .map_err(|_| MspError::Failed("spawned MSP host stdin is closed".to_owned()))
    }

    fn signal(&self, signal: Signal) -> bool {
        let reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
        match (*reaped, self.group) {
            (false, Some(group)) => kill_process_group(group, signal).is_ok(),
            _ => false,
        }
    }

    fn sweep(&self) {
        let mut reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
        if let (false, Some(group)) = (*reaped, self.group) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        *reaped = true;
    }

    fn group_gone(&self) -> bool {
        match self.group {
            Some(group) => test_kill_process_group(group) == Err(rustix::io::Errno::SRCH),
            None => true,
        }
    }

    fn line(&self, line: &[u8]) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        let text = String::from_utf8_lossy(line);
        let Ok(frame) = talia_json::parse(&text) else {
            return self.report(Incoming::Failed(
                "inbound frame is not valid JSON".to_owned(),
            ));
        };
        if !frame.is_object() || frame["jsonrpc"] != "2.0" {
            return self.report(Incoming::Failed(
                "inbound frame is not a JSON-RPC 2.0 object".to_owned(),
            ));
        }
        if let Some(method) = frame["method"].as_str() {
            match &frame["id"] {
                Value::Null => self.report(Incoming::Notification {
                    method: method.to_owned(),
                    params: frame.get("params").cloned().unwrap_or(Value::Null),
                }),
                id => self.answer_request(method, id),
            }
            return;
        }
        self.response(&frame);
    }

    /// Muse asks only to hear that a question of its own was shown; the answer
    /// goes by a command of the session.
    fn answer_request(&self, method: &str, id: &Value) {
        if !id.as_u64().is_some_and(|id| id > 0) {
            return self.report(Incoming::Failed(
                "server request id must be a positive integer".to_owned(),
            ));
        }
        let frame = if matches!(method, "approval/request" | "userInput/request") {
            json!({ "jsonrpc": "2.0", "id": id, "result": {} })
        } else {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32603,
                    "message": format!("Unsupported Muse server request: {method}"),
                    "data": { "kind": "internal" },
                },
            })
        };
        let _ = self.write(&frame);
    }

    fn response(&self, frame: &Value) {
        let waiting = frame["id"]
            .as_u64()
            .and_then(|id| self.pending().waiting.remove(&id));
        let Some(waiting) = waiting else {
            return self.report(Incoming::Failed(
                "response for unknown request id".to_owned(),
            ));
        };
        let answer = match (frame.get("result"), frame.get("error")) {
            (Some(result), None) if result.is_object() => Ok(result.clone()),
            (Some(_), None) => Err(MspError::Failed(
                "response result must be an object".to_owned(),
            )),
            (None, Some(error)) => Err(refusal(error)),
            _ => Err(MspError::Failed(
                "response must carry exactly one of result or error".to_owned(),
            )),
        };
        let _ = waiting.send(answer);
    }
}

fn refusal(error: &Value) -> MspError {
    let (Some(code), Some(message)) = (error["code"].as_i64(), error["message"].as_str()) else {
        return MspError::Failed("error response has an invalid error object".to_owned());
    };
    let Some(kind) = error["data"]["kind"].as_str() else {
        return MspError::Failed("MSP error response has no data.kind".to_owned());
    };
    MspError::Refused {
        code,
        message: message.to_owned(),
        kind: kind.to_owned(),
    }
}

pub struct Command<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    /// All of it: nothing is inherited.
    pub env: &'a Env,
    pub cwd: Option<&'a Path>,
}

/// What `initialize` answers with that matters here.
#[derive(Clone, Debug, Default)]
pub struct Initialized {
    pub granted_capabilities: Vec<String>,
    pub muse_home: Option<String>,
}

pub struct Connection {
    shared: Arc<Shared>,
    exit: watch::Receiver<bool>,
    next_id: AtomicU64,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
}

impl Connection {
    pub fn spawn(
        command: &Command<'_>,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
        sink: impl Fn(Incoming) + Send + Sync + 'static,
    ) -> Result<Self, MspError> {
        let mut process = tokio::process::Command::new(command.program);
        process
            .args(command.args)
            .env_clear()
            .envs(command.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        if let Some(cwd) = command.cwd {
            process.current_dir(cwd);
        }
        let mut child = process.spawn().map_err(|error| {
            MspError::Failed(match error.kind() {
                io::ErrorKind::NotFound => format!("spawn {} ENOENT", command.program),
                _ => error.to_string(),
            })
        })?;
        talia_prims::descriptors::give_back(child.id());
        let (Some(stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(MspError::Failed("a pipe is missing".to_owned()));
        };
        let native = NativeLog::current();
        native.environment(command.env);
        let mut stdin = native.writer("muse.msp", Box::new(stdin));
        let stdout = native.reader("muse.msp", Box::new(stdout));
        // Never 1 or less: `kill(-1, …)` would reach every process.
        let group = child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
            .and_then(Pid::from_raw);
        let (lines, mut queued) = mpsc::unbounded_channel::<Option<String>>();
        let shared = Arc::new(Shared {
            pending: Mutex::default(),
            sink: Box::new(sink),
            group,
            reaped: Mutex::new(false),
            closing: AtomicBool::new(false),
            stderr: Mutex::default(),
            lines,
        });

        // `None` ends the input.
        tokio::spawn(async move {
            while let Some(Some(line)) = queued.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        let tail = Arc::clone(&shared);
        let heard = tokio::spawn(async move {
            let mut buffer = [0_u8; 4096];
            while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
                let chunk = String::from_utf8_lossy(&buffer[..read]).into_owned();
                tail.stderr
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(&chunk);
            }
        });

        let (read_tx, read_done) = oneshot::channel::<()>();
        let reading = Arc::clone(&shared);
        tokio::spawn(async move {
            read(stdout, &reading).await;
            let _ = read_tx.send(());
        });

        let (exited_tx, exit) = watch::channel(false);
        let ending = Arc::clone(&shared);
        let watching = Arc::clone(&clock);
        tokio::spawn(async move {
            let mut read_done = read_done;
            let mut wait = Box::pin(child.wait());
            // Whichever comes first, the other is given a moment.
            // As the SDK reports it: the end of stdout closes the connection,
            // and only an exit that leaves stdout open (something Muse started
            // holds it) is told by its code and last words.
            let (left_open, reaped) = tokio::select! {
                biased;
                _ = &mut read_done => {
                    (None, timeout(&*watching, DIAGNOSIS, &mut wait).await.is_some())
                }
                status = &mut wait => {
                    let read = timeout(&*watching, DIAGNOSIS, &mut read_done).await;
                    (read.is_none().then_some(status), true)
                }
            };
            let code = left_open.and_then(Result::ok).map(|it| how_it_ended(&it));
            let message = match code {
                Some(code) => {
                    let _ = timeout(&*watching, DIAGNOSIS, heard).await;
                    let said = ending
                        .stderr
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .last()
                        .map(|line| format!(": {line}"))
                        .unwrap_or_default();
                    format!("Muse exited unexpectedly ({code}){said}")
                }
                None => "Muse connection closed unexpectedly".to_owned(),
            };
            ending.fail_requests(&MspError::Failed("connection reached EOF".to_owned()));
            ending.report(Incoming::Failed(message));
            if !reaped {
                let _ = wait.await;
            }
            ending.sweep();
            let _ = exited_tx.send(true);
        });

        Ok(Self {
            shared,
            exit,
            next_id: AtomicU64::new(1),
            clock,
            uuids,
        })
    }

    /// The start of the conversation: nothing else is sent before it.
    pub async fn initialize(
        &self,
        params: Value,
        limit: Duration,
    ) -> Result<Initialized, MspError> {
        let result = self.request_within("initialize", params, limit).await;
        let result = result.map_err(|error| match error {
            MspError::Timeout => MspError::Failed("Muse SDK initialization timed out.".to_owned()),
            other => other,
        })?;
        if result["schema"]["fingerprint"].as_str().is_none() {
            return Err(MspError::Failed(
                "initialize result has no schema fingerprint".to_owned(),
            ));
        }
        self.shared
            .write(&json!({ "jsonrpc": "2.0", "method": "initialized" }))?;
        if result["schema"]["version"] != 1 {
            return Err(MspError::Failed(
                "Muse SDK returned an unsupported protocol envelope version.".to_owned(),
            ));
        }
        Ok(Initialized {
            granted_capabilities: result["grantedCapabilities"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|it| it.as_str().map(str::to_owned))
                .collect(),
            muse_home: result["museHome"].as_str().map(str::to_owned),
        })
    }

    /// A UUIDv7, which names a command, and the session or turn it starts.
    pub fn mint_command_id(&self) -> String {
        self.uuids.v7()
    }

    pub async fn request_within(
        &self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, MspError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, waiting) = oneshot::channel();
        {
            let mut pending = self.shared.pending();
            if let Some(down) = &pending.down {
                return Err(down.clone());
            }
            pending.waiting.insert(id, answer);
        }
        // Forgets the request when the caller gives up, too.
        let _forgotten = Forgotten(&self.shared, id);
        self.shared.write(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        match timeout(&*self.clock, limit, waiting).await {
            Some(Ok(answer)) => answer,
            Some(Err(_)) => Err(MspError::Failed("connection is closed".to_owned())),
            None => Err(MspError::Timeout),
        }
    }

    /// A request that changes something: it names itself, so that Muse takes it
    /// once however often it is sent. `limit` is for all the tries together.
    pub async fn command(
        &self,
        method: &str,
        params: Map<String, Value>,
        command_id: Option<String>,
        attempts: u32,
        limit: Duration,
    ) -> Result<Value, MspError> {
        let command_id = command_id.unwrap_or_else(|| self.mint_command_id());
        let mut params = params;
        params.insert("commandId".to_owned(), command_id.clone().into());
        let tries = async {
            let mut attempt = 1;
            loop {
                let params = Value::Object(params.clone());
                match self.request_within(method, params, limit).await {
                    Ok(ack) => {
                        if ack
                            .get("commandId")
                            .is_some_and(|it| it.as_str() != Some(&command_id))
                        {
                            return Err(MspError::Failed(format!(
                                "{method} ack commandId {} did not echo {command_id}",
                                ack["commandId"]
                            )));
                        }
                        return Ok(ack);
                    }
                    Err(error) if error.retryable() && attempt < attempts => {
                        let wait = 50_u64.saturating_mul(1 << (attempt - 1)).min(2_000);
                        self.clock.sleep(Duration::from_millis(wait)).await;
                        attempt += 1;
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        match timeout(&*self.clock, limit, tries).await {
            Some(answer) => answer,
            None => Err(MspError::Timeout),
        }
    }

    /// Completes once Muse has ended, also after this is dropped.
    pub fn gone(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut exit = self.exit.clone();
        async move {
            let _ = exit.wait_for(|exited| *exited).await;
        }
    }

    /// Ends Muse and what it started, and waits until it is reaped.
    pub async fn close(&self) {
        self.shared.closing.store(true, Ordering::SeqCst);
        let _ = self.shared.lines.send(None);
        let mut exit = self.exit.clone();
        let quit = exit.wait_for(|exited| *exited);
        if timeout(&*self.clock, SHUTDOWN_GRACE, quit).await.is_none() {
            self.shared.signal(Signal::TERM);
            let gone = async {
                while !self.shared.group_gone() {
                    self.clock.sleep(POLL).await;
                }
            };
            if timeout(&*self.clock, TERM_GRACE, gone).await.is_none() {
                self.shared.signal(Signal::KILL);
            }
            let mut exit = self.exit.clone();
            let _ = exit.wait_for(|exited| *exited).await;
        }
        self.shared
            .fail_requests(&MspError::Failed("connection is closed".to_owned()));
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::SeqCst);
        self.shared.signal(Signal::KILL);
    }
}

struct Forgotten<'a>(&'a Shared, u64);

impl Drop for Forgotten<'_> {
    fn drop(&mut self) {
        self.0.pending().waiting.remove(&self.1);
    }
}

/// `1`, or the name of the signal that ended it.
fn how_it_ended(status: &std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt as _;
    match (status.code(), status.signal()) {
        (Some(code), _) => code.to_string(),
        (None, Some(9)) => "SIGKILL".to_owned(),
        (None, Some(11)) => "SIGSEGV".to_owned(),
        (None, Some(15)) => "SIGTERM".to_owned(),
        (None, Some(signal)) => format!("signal {signal}"),
        (None, None) => "unknown".to_owned(),
    }
}

/// Reads stdout to its end. A line that is too long is dropped whole.
async fn read(stdout: Box<dyn AsyncRead + Send + Unpin>, shared: &Shared) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut dropping = false;
    loop {
        let (used, ended) = {
            let Ok(chunk) = reader.fill_buf().await else {
                break;
            };
            if chunk.is_empty() {
                break;
            }
            let newline = chunk.iter().position(|byte| *byte == b'\n');
            let part = &chunk[..newline.unwrap_or(chunk.len())];
            if !dropping {
                if line.len() + part.len() > MAX_FRAME {
                    shared.report(Incoming::Failed(format!(
                        "inbound frame exceeds {MAX_FRAME} bytes"
                    )));
                    line = Vec::new();
                    dropping = true;
                } else {
                    line.extend_from_slice(part);
                }
            }
            (newline.map_or(chunk.len(), |at| at + 1), newline.is_some())
        };
        reader.consume(used);
        if ended {
            if !std::mem::take(&mut dropping) {
                shared.line(&line);
            }
            line.clear();
        }
    }
    if !dropping && !line.is_empty() {
        shared.report(Incoming::Failed(
            "inbound frame ended without a newline".to_owned(),
        ));
    }
}
