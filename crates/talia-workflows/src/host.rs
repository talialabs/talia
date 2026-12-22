//! The line protocol with the running host (`host/host.mjs`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value};
use talia_kernel::Env;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWriteExt as _, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::oneshot;

use crate::exec::{Exec, NODE_NEEDED};

#[derive(Debug, thiserror::Error)]
pub(crate) enum HostError {
    #[error("Workflows need {NODE_NEEDED} on PATH; `{program}` did not start: {source}")]
    Start {
        program: String,
        source: std::io::Error,
    },
    #[error("The workflow host stopped unexpectedly. The server's log says why.")]
    Gone,
    #[error("The workflow host did not answer within {0} seconds.")]
    Late(u64),
    #[error("{0}")]
    Failed(String),
}

type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>>;

/// One `node` process and what is asked of it.
struct Process {
    stdin: tokio::sync::Mutex<ChildStdin>,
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
}

impl Host {
    pub(crate) fn new(exec: Exec, env: Arc<Env>) -> Self {
        Self {
            exec,
            env,
            next: AtomicU64::new(1),
            process: tokio::sync::Mutex::new(None),
        }
    }

    async fn process(&self) -> Result<Arc<Process>, HostError> {
        let mut process = self.process.lock().await;
        if let Some(running) = process.as_ref()
            && locked(&running.waiting).is_some()
        {
            return Ok(running.clone());
        }
        let marker = format!("\u{1}WF{}", self.env.uuids.v4());
        let mut child = self
            .exec
            .start(&marker)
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
        tokio::spawn(async move {
            read(stdout, &marker, &answers).await;
            // Whoever still waits is told that nothing will come.
            locked(&answers).take();
            match child.wait().await {
                Ok(status) if status.success() => {}
                Ok(status) => tracing::warn!(%status, "the workflow host ended"),
                Err(error) => tracing::warn!(%error, "the workflow host could not be waited for"),
            }
        });
        let running = Arc::new(Process {
            stdin: tokio::sync::Mutex::new(stdin),
            waiting,
            group,
        });
        *process = Some(running.clone());
        Ok(running)
    }

    /// Asks for `op` with `fields` and waits for the answer, at most `limit`.
    pub(crate) async fn request(
        &self,
        op: &str,
        mut fields: Map<String, Value>,
        limit: Duration,
    ) -> Result<Value, HostError> {
        let process = self.process().await?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        fields.insert("id".into(), id.into());
        fields.insert("op".into(), op.into());
        let mut line = talia_json::stringify(&Value::Object(fields));
        line.push('\n');
        let (send, answer) = oneshot::channel();
        match locked(&process.waiting).as_mut() {
            Some(waiting) => waiting.insert(id, send),
            None => return Err(HostError::Gone),
        };
        {
            let mut stdin = process.stdin.lock().await;
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                return Err(HostError::Gone);
            }
        }
        let late = self.env.clock.sleep(limit);
        tokio::select! {
            answered = answer => answered
                .map_err(|_| HostError::Gone)?
                .map_err(HostError::Failed),
            () = late => {
                // A host that hangs holds everything after it: it is replaced.
                self.stop().await;
                Err(HostError::Late(limit.as_secs()))
            }
        }
    }

    /// Ends the host and everything it started.
    pub(crate) async fn stop(&self) {
        if let Some(process) = self.process.lock().await.take() {
            locked(&process.waiting).take();
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers from stdout; other lines are what a workflow printed.
async fn read(stdout: impl AsyncRead + Unpin, marker: &str, waiting: &Waiting) {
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
