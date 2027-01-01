//! The line protocol with the running host (`host/host.mjs`): what the server
//! asks of it, and what a running workflow asks of the server.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;

use serde_json::{Map, Value};
use talia_kernel::Env;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWriteExt as _, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot};

use crate::exec::{Exec, NODE_NEEDED, Unfit};

/// How long `node` may take to say what it is.
const CHECK_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub(crate) enum HostError {
    #[error("Workflows need {NODE_NEEDED} on PATH; `{program}` did not start: {source}")]
    Start {
        program: String,
        source: std::io::Error,
    },
    #[error("Workflows need {NODE_NEEDED} on PATH; `{program}` is {version}.")]
    Old { program: String, version: String },
    #[error("The workflow host stopped unexpectedly. The server's log says why.")]
    Gone,
    #[error("The workflow host did not answer within {0} seconds.")]
    Late(u64),
    #[error("Workflows are being turned off.")]
    Closed,
    #[error("{0}")]
    Failed(String),
}

/// The host's answer to a `run` whose definition it does not hold, which is so
/// after it was started again.
pub(crate) const UNKNOWN_LOAD: &str = "unknown load";

pub(crate) type Answer = Result<Value, String>;

/// Who answers what a running workflow asks.
pub(crate) trait Calls: Send + Sync {
    fn call(
        self: Arc<Self>,
        run: String,
        op: String,
        fields: Map<String, Value>,
    ) -> BoxFuture<'static, Answer>;
}

/// The lines waiting to be written to the host. Whoever asks never waits on the
/// pipe, which a host inside a step that does not return leaves full.
type Lines = mpsc::UnboundedSender<String>;
type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Answer>>>>>;

/// One `node` process and what is asked of it.
struct Process {
    lines: Lines,
    /// `None` once the process has ended.
    waiting: Waiting,
    group: Option<rustix::process::Pid>,
}

impl Drop for Process {
    fn drop(&mut self) {
        // What the workflows started ends with their host.
        if let Some(group) = self.group {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

/// The host, started when first asked and again after it has ended.
pub(crate) struct Host {
    exec: Exec,
    env: Arc<Env>,
    next: AtomicU64,
    process: tokio::sync::Mutex<Option<Arc<Process>>>,
    calls: Arc<OnceLock<Weak<dyn Calls>>>,
    /// How many processes were started.
    starts: AtomicU64,
    closed: AtomicBool,
}

impl Host {
    pub(crate) fn new(exec: Exec, env: Arc<Env>) -> Self {
        Self {
            exec,
            env,
            next: AtomicU64::new(1),
            process: tokio::sync::Mutex::new(None),
            calls: Arc::default(),
            starts: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    /// How many processes were started: a new one holds no definitions.
    pub(crate) fn started(&self) -> u64 {
        self.starts.load(Ordering::Acquire)
    }

    /// Who answers the calls of running workflows.
    pub(crate) fn answer_with(&self, calls: Weak<dyn Calls>) {
        // One engine per host.
        let _ = self.calls.set(calls);
    }

    /// Whether the host runs, or could be started.
    pub(crate) async fn usable(&self) -> Result<(), HostError> {
        let running = self
            .process
            .lock()
            .await
            .as_ref()
            .is_some_and(|process| locked(&process.waiting).is_some());
        if self.closed.load(Ordering::Acquire) {
            return Err(HostError::Closed);
        }
        if running {
            return Ok(());
        }
        self.check().await
    }

    async fn check(&self) -> Result<(), HostError> {
        let checked = tokio::select! {
            checked = self.exec.check() => checked,
            () = self.env.clock.sleep(CHECK_LIMIT) => {
                return Err(HostError::Late(CHECK_LIMIT.as_secs()));
            }
        };
        checked.map_err(|unfit| {
            let program = self.exec.program();
            match unfit {
                Unfit::Absent(source) => HostError::Start { program, source },
                Unfit::Old(version) => HostError::Old { program, version },
            }
        })
    }

    async fn process(&self) -> Result<Arc<Process>, HostError> {
        let mut process = self.process.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(HostError::Closed);
        }
        if let Some(running) = process.as_ref()
            && locked(&running.waiting).is_some()
        {
            return Ok(running.clone());
        }
        self.check().await?;
        // A server that died may have left its host inside a step.
        if self.started() == 0 {
            self.exec.end_left().await;
        }
        let mark = self.env.uuids.v4();
        let marker = format!("\u{1}WF{mark}");
        let mut child = self
            .exec
            .start(&marker, &mark)
            .map_err(|source| HostError::Start {
                program: self.exec.program(),
                source,
            })?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(HostError::Gone);
        };
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw);
        tokio::spawn(logged(stderr));
        let answers = waiting.clone();
        let (lines, queued) = mpsc::unbounded_channel();
        tokio::spawn(written(stdin, queued));
        let asked = Asked {
            lines: lines.clone(),
            calls: self.calls.clone(),
        };
        tokio::spawn(async move {
            read(stdout, &marker, &answers, &asked).await;
            // Whoever still waits is told that nothing will come.
            locked(&answers).take();
            match child.wait().await {
                Ok(status) if status.success() => {}
                Ok(status) => tracing::warn!(%status, "the workflow host ended"),
                Err(error) => tracing::warn!(%error, "the workflow host could not be waited for"),
            }
        });
        let running = Arc::new(Process {
            lines,
            waiting,
            group,
        });
        self.starts.fetch_add(1, Ordering::Release);
        *process = Some(running.clone());
        Ok(running)
    }

    /// Asks for `op` with `fields` and waits for the answer, at most `limit`;
    /// a run takes as long as it takes.
    pub(crate) async fn request(
        &self,
        op: &str,
        mut fields: Map<String, Value>,
        limit: Option<Duration>,
    ) -> Result<Value, HostError> {
        let process = self.process().await?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        fields.insert("id".into(), id.into());
        fields.insert("op".into(), op.into());
        let (send, answer) = oneshot::channel();
        match locked(&process.waiting).as_mut() {
            Some(waiting) => waiting.insert(id, send),
            None => return Err(HostError::Gone),
        };
        if !send_line(&process.lines, fields) {
            return Err(HostError::Gone);
        }
        let answered = |answered: Result<Answer, oneshot::error::RecvError>| {
            answered
                .map_err(|_| HostError::Gone)?
                .map_err(HostError::Failed)
        };
        let Some(limit) = limit else {
            return answered(answer.await);
        };
        let late = self.env.clock.sleep(limit);
        tokio::select! {
            held = answer => answered(held),
            () = late => {
                // Only this caller is refused. A host that is late is as a
                // rule inside a step, which ending it would run a second time.
                if let Some(waiting) = locked(&process.waiting).as_mut() {
                    waiting.remove(&id);
                }
                Err(HostError::Late(limit.as_secs()))
            }
        }
    }

    /// Ends the host and everything it started, for good: what still asks,
    /// after workflows were turned off, starts no other.
    pub(crate) async fn close(&self) {
        let mut process = self.process.lock().await;
        self.closed.store(true, Ordering::Release);
        if let Some(process) = process.take() {
            locked(&process.waiting).take();
        }
    }

    /// Writes `line` to the running host as it is, as a fault in what is sent
    /// would.
    #[cfg(test)]
    pub(crate) async fn write(&self, line: &str) {
        let process = self.process.lock().await;
        let lines = &process.as_ref().expect("a host").lines;
        lines.send(format!("{line}\n")).expect("a host that reads");
    }

    /// The process ends, as one that crashed does.
    #[cfg(test)]
    pub(crate) async fn crash(&self) {
        if let Some(process) = self.process.lock().await.take() {
            locked(&process.waiting).take();
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn send_line(lines: &Lines, message: Map<String, Value>) -> bool {
    // `JSON.stringify` writes these two as they are, and some readers of lines
    // end one there. They only stand inside strings, where the escape is the same.
    let mut line = talia_json::stringify(&Value::Object(message))
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    line.push('\n');
    lines.send(line).is_ok()
}

/// Writes the lines in the order they were sent, until the host is gone.
async fn written(mut stdin: ChildStdin, mut lines: mpsc::UnboundedReceiver<String>) {
    while let Some(line) = lines.recv().await {
        if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
            break;
        }
    }
}

/// What it takes to answer a call of the host.
struct Asked {
    lines: Lines,
    calls: Arc<OnceLock<Weak<dyn Calls>>>,
}

impl Asked {
    fn call(&self, number: u64, mut fields: Map<String, Value>) {
        let text = |fields: &mut Map<String, Value>, name: &str| {
            fields
                .remove(name)
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        };
        let run = text(&mut fields, "run");
        let op = text(&mut fields, "op");
        let calls = self.calls.get().and_then(Weak::upgrade);
        let lines = self.lines.clone();
        tokio::spawn(async move {
            let answer = match calls {
                Some(calls) => calls.call(run, op, fields).await,
                None => Err("Workflows are being turned off.".to_owned()),
            };
            let (field, value) = match answer {
                Ok(value) => ("ok", value),
                Err(error) => ("error", error.into()),
            };
            let reply = Map::from_iter([
                ("reply".to_owned(), number.into()),
                (field.to_owned(), value),
            ]);
            // A host that is gone waits for nothing.
            send_line(&lines, reply);
        });
    }
}

/// Answers and calls from stdout; other lines are what a workflow printed.
async fn read(stdout: impl AsyncRead + Unpin, marker: &str, waiting: &Waiting, asked: &Asked) {
    let mut lines = BufReader::new(stdout).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        let line = String::from_utf8_lossy(&line);
        let Some(message) = line.strip_prefix(marker) else {
            if !line.trim().is_empty() {
                tracing::info!(target: "workflows", "{line}");
            }
            continue;
        };
        let Ok(Value::Object(mut message)) = talia_json::parse(message) else {
            tracing::warn!("the workflow host sent a line that is not an answer");
            continue;
        };
        if let Some(number) = message.get("call").and_then(Value::as_u64) {
            asked.call(number, message);
            continue;
        }
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let answer = match message.remove("error") {
            Some(error) => Err(error.as_str().unwrap_or("unknown error").to_owned()),
            None => Ok(message.remove("ok").unwrap_or(Value::Null)),
        };
        if let Some(send) = locked(waiting).as_mut().and_then(|held| held.remove(&id)) {
            let _ = send.send(answer);
        }
    }
}

async fn logged(stderr: impl AsyncRead + Unpin) {
    let mut lines = BufReader::new(stderr).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        tracing::info!(target: "workflows", "{}", String::from_utf8_lossy(&line));
    }
}
