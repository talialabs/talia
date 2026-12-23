//! One running `pi --mode rpc` (`rpc.ts`): JSON objects, one to a line, both
//! ways. This file is all of talia that starts or signals a Pi.
//!
//! Pi leads a process group of its own, and that group is signalled while the
//! leader is not reaped, and once more as it is. Pi starts each command in a
//! group of its own and forgets it, so what a command left running is found by
//! the mark in its environment once Pi is gone, and killed too.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use serde_json::{Value, json};
use talia_claude_cli::{PROCESS_MARKER, kill_marked};
use talia_prims::{Clock, js, timeout};
use talia_provider::NativeLog;
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWriteExt as _, BufReader,
};
use tokio::sync::{mpsc, oneshot, watch};

use crate::launch::Env;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const TERMINATION_GRACE: Duration = Duration::from_secs(1);
const TERMINATION_POLL: Duration = Duration::from_millis(20);
/// How long the exit is waited for once stdout has ended.
const EXIT_DIAGNOSIS: Duration = Duration::from_millis(250);
/// Pictures come twice in a tool's result, so a line may be long.
const MAX_LINE: usize = 64 * 1024 * 1024;
const ERROR_DETAIL: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RpcError {
    #[error("Pi RPC {operation} failed{}.", .detail.as_ref().map(|it| format!(": {it}")).unwrap_or_default())]
    Failed {
        operation: String,
        detail: Option<String>,
    },
    #[error("Pi RPC {operation} failed: timed out after {timeout_ms}ms.")]
    Timeout { operation: String, timeout_ms: u128 },
}

impl RpcError {
    pub fn new(operation: &str, detail: impl Into<String>) -> Self {
        Self::Failed {
            operation: operation.to_owned(),
            detail: Some(detail.into()),
        }
    }

    pub fn operation(&self) -> &str {
        match self {
            Self::Failed { operation, .. } | Self::Timeout { operation, .. } => operation,
        }
    }
}

/// What a connection gives, in the order Pi wrote it.
pub type Events = mpsc::UnboundedReceiver<Result<Value, RpcError>>;

type Waiting = oneshot::Sender<Result<Value, RpcError>>;

#[derive(Default)]
struct Pending {
    waiting: HashMap<String, Waiting>,
    /// Why nothing is sent or answered any more.
    down: Option<RpcError>,
}

struct Shared {
    pending: Mutex<Pending>,
    events: mpsc::UnboundedSender<Result<Value, RpcError>>,
    group: Option<Pid>,
    reaped: Mutex<bool>,
}

impl Shared {
    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fail(&self, error: RpcError) {
        let waiting: Vec<Waiting> = {
            let mut pending = self.pending();
            if pending.down.is_some() {
                return;
            }
            pending.down = Some(error.clone());
            pending
                .waiting
                .drain()
                .map(|(_, waiting)| waiting)
                .collect()
        };
        for one in waiting {
            let _ = one.send(Err(error.clone()));
        }
        let _ = self.events.send(Err(error));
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

    /// True when no member of the group is left.
    fn group_gone(&self) -> bool {
        match self.group {
            Some(group) => test_kill_process_group(group) == Err(rustix::io::Errno::SRCH),
            None => true,
        }
    }
}

pub struct Command<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    /// All of it: nothing is inherited.
    pub env: &'a Env,
    pub cwd: Option<&'a Path>,
    /// Set in Pi's environment, so that all that comes of this Pi can be
    /// found. No two processes may share it.
    pub marker: String,
}

pub struct Connection {
    shared: Arc<Shared>,
    lines: mpsc::UnboundedSender<String>,
    exit: watch::Receiver<bool>,
    next_id: AtomicU64,
    clock: Arc<dyn Clock>,
}

impl Connection {
    pub fn spawn(command: &Command<'_>, clock: Arc<dyn Clock>) -> Result<(Self, Events), RpcError> {
        let mut process = tokio::process::Command::new(command.program);
        process
            .args(command.args)
            .env_clear()
            .envs(command.env)
            .env(PROCESS_MARKER, &command.marker)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        if let Some(cwd) = command.cwd {
            process.current_dir(cwd);
        }
        let mut child = process.spawn().map_err(|error| {
            let detail = match error.kind() {
                io::ErrorKind::NotFound => format!("spawn {} ENOENT", command.program),
                _ => error.to_string(),
            };
            RpcError::new("spawn", detail)
        })?;
        talia_prims::descriptors::give_back(child.id());
        let (Some(stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(RpcError::new("spawn", "a pipe is missing"));
        };
        let native = NativeLog::current();
        native.environment(command.env);
        let mut stdin = native.writer("pi.rpc", Box::new(stdin));
        let stdout = native.reader("pi.rpc", Box::new(stdout));
        let (events, received) = mpsc::unbounded_channel();
        // Never 1 or less: `kill(-1, …)` would reach every process.
        let group = child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
            .and_then(Pid::from_raw);
        let shared = Arc::new(Shared {
            pending: Mutex::default(),
            events,
            group,
            reaped: Mutex::new(false),
        });

        let (exited_tx, exit) = watch::channel(false);
        let (code_tx, code) = oneshot::channel();
        let reaping = Arc::clone(&shared);
        let marker = command.marker.clone();
        tokio::spawn(async move {
            let status = child.wait().await;
            reaping.sweep();
            // Before the sweep: the reader waits only a moment for the code.
            let _ = code_tx.send(status.ok().and_then(|status| status.code()));
            let _ = tokio::task::spawn_blocking(move || kill_marked(&marker)).await;
            let _ = exited_tx.send(true);
        });

        // Its words may hold credentials or prompts: they are read and dropped.
        tokio::spawn(async move {
            let mut buffer = [0_u8; 4096];
            while let Ok(1..) = stderr.read(&mut buffer).await {}
        });

        let reading = Arc::clone(&shared);
        let diagnosis = Arc::clone(&clock);
        tokio::spawn(async move {
            read(stdout, &reading).await;
            let code = timeout(&*diagnosis, EXIT_DIAGNOSIS, code).await;
            let detail = match code.and_then(Result::ok).flatten() {
                Some(code) => format!("pi process exited with code {code}"),
                None => "pi process closed stdout".to_owned(),
            };
            reading.fail(RpcError::new("read", detail));
        });

        let (lines, mut queued) = mpsc::unbounded_channel::<String>();
        let mut ending = exit.clone();
        tokio::spawn(async move {
            while let Some(line) = queued.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    // The reader says more about why.
                    break;
                }
            }
            // Pi quits on the end of its input without its SIGTERM handler,
            // so the pipe stays open until Pi is gone.
            let _ = ending.wait_for(|exited| *exited).await;
            drop(stdin);
        });

        Ok((
            Self {
                shared,
                lines,
                exit,
                next_id: AtomicU64::new(0),
                clock,
            },
            received,
        ))
    }

    /// Completes when Pi has ended and what carries its mark is killed.
    pub fn gone(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut exit = self.exit.clone();
        async move {
            let _ = exit.wait_for(|exited| *exited).await;
        }
    }

    /// Writes one record.
    pub fn send(&self, record: &Value) -> Result<(), RpcError> {
        if let Some(down) = &self.shared.pending().down {
            return Err(down.clone());
        }
        let mut line = talia_json::stringify(record);
        line.push('\n');
        self.lines
            .send(line)
            .map_err(|_| RpcError::new("write", "pi process closed stdin"))
    }

    /// Sends a command and waits for its response's `data`.
    pub async fn request(&self, record: Value) -> Result<Value, RpcError> {
        self.request_within(record, REQUEST_TIMEOUT).await
    }

    pub async fn request_within(
        &self,
        mut record: Value,
        limit: Duration,
    ) -> Result<Value, RpcError> {
        let id = format!("t3-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let operation = record["type"].as_str().unwrap_or("request").to_owned();
        record["id"] = json!(id);
        let (answer, waiting) = oneshot::channel();
        {
            let mut pending = self.shared.pending();
            if let Some(down) = &pending.down {
                return Err(down.clone());
            }
            pending.waiting.insert(id.clone(), answer);
        }
        // Forgets the request when the caller gives up, too.
        let _forgotten = Forgotten(&self.shared, id);
        self.send(&record)?;
        match timeout(&*self.clock, limit, waiting).await {
            Some(Ok(answer)) => answer,
            Some(Err(_)) => Err(RpcError::new(&operation, "pi process was stopped")),
            None => Err(RpcError::Timeout {
                operation,
                timeout_ms: limit.as_millis(),
            }),
        }
    }

    /// Puts a record of this server's own behind what Pi has written so far.
    pub fn inject(&self, record: Value) {
        let _ = self.shared.events.send(Ok(record));
    }

    /// A handle for [`Self::inject`] that does not keep the connection.
    pub fn injector(&self) -> impl Fn(Value) + Send + Sync + 'static {
        let events = self.shared.events.downgrade();
        move |record| {
            if let Some(events) = events.upgrade() {
                let _ = events.send(Ok(record));
            }
        }
    }

    /// Ends Pi and what it started, and waits until both are done.
    pub async fn terminate(&self) {
        self.shared
            .fail(RpcError::new("terminate", "pi process was stopped"));
        if self.shared.signal(Signal::TERM) {
            let gone = async {
                while !self.shared.group_gone() {
                    self.clock.sleep(TERMINATION_POLL).await;
                }
            };
            if timeout(&*self.clock, TERMINATION_GRACE, gone)
                .await
                .is_none()
            {
                self.shared.signal(Signal::KILL);
            }
        }
        let mut exit = self.exit.clone();
        let _ = exit.wait_for(|exited| *exited).await;
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.signal(Signal::KILL);
    }
}

struct Forgotten<'a>(&'a Shared, String);

impl Drop for Forgotten<'_> {
    fn drop(&mut self) {
        self.0.pending().waiting.remove(&self.1);
    }
}

/// Reads stdout to its end. Pi's lines end with LF alone: other line ends
/// stand inside its strings.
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
                if line.len() + part.len() > MAX_LINE {
                    tracing::warn!("dropped a record of pi that is too large");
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
                route(&line, shared);
            }
            line.clear();
        }
    }
    if !dropping {
        route(&line, shared);
    }
}

fn route(line: &[u8], shared: &Shared) {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(line);
    let record = match talia_json::parse(&text) {
        Ok(record) if record.is_object() => record,
        _ => {
            tracing::debug!(
                length = line.len(),
                "dropped a line of pi that is no record"
            );
            return;
        }
    };
    if record["type"] == "response"
        && let Some(id) = record["id"].as_str()
    {
        let waiting = shared.pending().waiting.remove(id);
        if let Some(waiting) = waiting {
            let answer = if record["success"] == true {
                Ok(record.get("data").cloned().unwrap_or(Value::Null))
            } else {
                Err(refusal(&record))
            };
            let _ = waiting.send(answer);
            return;
        }
    }
    let _ = shared.events.send(Ok(record));
}

fn refusal(record: &Value) -> RpcError {
    let detail = match record.get("error") {
        None => "unknown error".to_owned(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => talia_json::stringify(other),
    };
    let detail = if js::utf16_len(&detail) > ERROR_DETAIL {
        format!("{}…", js::slice(&detail, 0, Some(200)))
    } else {
        detail
    };
    RpcError::Failed {
        operation: record["command"].as_str().unwrap_or("request").to_owned(),
        detail: Some(detail),
    }
}

/// What a command that ran to its end said.
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Ends what a command that was given up started: its group, and what carries
/// its mark.
struct Group {
    id: Option<Pid>,
    marker: Option<String>,
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.id {
            let _ = kill_process_group(group, Signal::KILL);
        }
        if let Some(marker) = self.marker.take() {
            // A thread of its own: a drop cannot wait, and this reads `/proc`.
            let swept = std::thread::Builder::new().spawn(move || kill_marked(&marker));
            if let Err(error) = swept {
                tracing::warn!(%error, "could not end what a command left running");
            }
        }
    }
}

/// Runs one command to its end (`pi --version`). Dropping the future kills its
/// group and what it left running.
pub async fn run(command: &Command<'_>) -> io::Result<Output> {
    let mut process = tokio::process::Command::new(command.program);
    process
        .args(command.args)
        .env_clear()
        .envs(command.env)
        .env(PROCESS_MARKER, &command.marker)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if let Some(cwd) = command.cwd {
        process.current_dir(cwd);
    }
    let child = process.spawn()?;
    let mut group = Group {
        id: child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
            .and_then(Pid::from_raw),
        marker: Some(command.marker.clone()),
    };
    let output = child.wait_with_output().await?;
    if let Some(group) = group.id.take() {
        let _ = kill_process_group(group, Signal::KILL);
    }
    if let Some(marker) = group.marker.take() {
        let _ = tokio::task::spawn_blocking(move || kill_marked(&marker)).await;
    }
    Ok(Output {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}
