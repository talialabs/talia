//! Runs one child process as upstream's `processRunner.ts` does: the child
//! leads its own process group, output is capped, and a timeout, a cancel or a
//! dropped future signals the whole group (SIGTERM, a second of grace, then
//! SIGKILL) so hooks and filters die with git.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

const FORCE_KILL_AFTER: Duration = Duration::from_secs(1);
const KILL_POLL: Duration = Duration::from_millis(10);

/// The variables a child gets. The process environment is injected, not read.
pub type Env = BTreeMap<OsString, OsString>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputMode {
    /// Fail the run once a stream passes the limit.
    Error,
    /// Keep the first bytes of each stream and drain the rest.
    Truncate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

impl std::fmt::Display for OutputStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        })
    }
}

/// Sees every chunk of a stream, including what the output limit drops.
pub type ChunkSink<'a> = &'a mut (dyn FnMut(&[u8]) + Send);

pub struct Spec<'a> {
    pub program: &'a std::path::Path,
    pub args: &'a [OsString],
    pub env: &'a Env,
    pub cwd: Option<&'a std::path::Path>,
    pub stdin: Option<&'a [u8]>,
    /// `None` runs without a time limit, as `git worktree add` does.
    pub timeout: Option<Duration>,
    pub max_output_bytes: usize,
    pub output_mode: OutputMode,
    pub truncated_marker: &'a str,
    /// With `Truncate`: end the child once stdout passes the limit, and call
    /// that a clean exit (upstream's `stopAtOutputLimit`).
    pub stop_at_limit: bool,
    pub cancel: &'a CancellationToken,
    pub on_stdout: Option<ChunkSink<'a>>,
    pub on_stderr: Option<ChunkSink<'a>>,
    pub on_spawn: Option<&'a mut (dyn FnMut() + Send)>,
}

#[derive(Debug, Default)]
pub struct Output {
    /// `None` when a signal ended the child.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub stdout_invalid_utf8: bool,
}

#[derive(Debug)]
pub enum RunError {
    Spawn(io::Error),
    Stdin {
        bytes: usize,
        source: io::Error,
    },
    Read {
        stream: Option<OutputStream>,
        source: io::Error,
    },
    OutputLimit {
        stream: OutputStream,
        max_bytes: usize,
        observed_bytes: usize,
    },
    Timeout(Duration),
    Cancelled,
}

/// Signals the group if the run is abandoned before the child was reaped.
struct GroupGuard(Option<Pid>);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        let Some(pid) = self.0.take() else { return };
        let _ = kill_process_group(pid, Signal::TERM);
        // Drop cannot wait, and the runtime may be shutting down.
        std::thread::spawn(move || {
            std::thread::sleep(FORCE_KILL_AFTER);
            let _ = kill_process_group(pid, Signal::KILL);
        });
    }
}

async fn wait_for_group(child: &mut Child, pid: Pid) -> bool {
    let deadline = tokio::time::Instant::now() + FORCE_KILL_AFTER;
    loop {
        // Reap the leader, or its zombie keeps the group alive.
        let reaped = matches!(child.try_wait(), Ok(Some(_)));
        if reaped && test_kill_process_group(pid).is_err() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(KILL_POLL).await;
    }
}

async fn terminate(child: &mut Child, pid: Pid) {
    let _ = kill_process_group(pid, Signal::TERM);
    if wait_for_group(child, pid).await {
        return;
    }
    let _ = kill_process_group(pid, Signal::KILL);
    wait_for_group(child, pid).await;
}

struct Collected {
    text: String,
    truncated: bool,
    invalid_utf8: bool,
}

/// Decodes as Node does, dropping a character the byte cap cut in half.
fn decode(bytes: Vec<u8>, truncated: bool) -> (String, bool) {
    match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(error) => {
            let cut = error.utf8_error();
            let bytes = error.into_bytes();
            if truncated && cut.error_len().is_none() {
                let kept = &bytes[..cut.valid_up_to()];
                (String::from_utf8_lossy(kept).into_owned(), false)
            } else {
                (String::from_utf8_lossy(&bytes).into_owned(), true)
            }
        }
    }
}

async fn collect(
    mut reader: impl AsyncRead + Unpin,
    stream: OutputStream,
    max_bytes: usize,
    mode: OutputMode,
    marker: &str,
    mut sink: Option<ChunkSink<'_>>,
    stop: Option<&Stop>,
) -> Result<Collected, RunError> {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let read = reader
            .read(&mut chunk)
            .await
            .map_err(|source| RunError::Read {
                stream: Some(stream),
                source,
            })?;
        if read == 0 {
            break;
        }
        let chunk = &chunk[..read];
        if let Some(sink) = sink.as_mut() {
            sink(chunk);
        }
        let remaining = max_bytes - kept.len();
        if read > remaining && mode == OutputMode::Error {
            return Err(RunError::OutputLimit {
                stream,
                max_bytes,
                observed_bytes: kept.len() + read,
            });
        }
        if !truncated {
            kept.extend_from_slice(&chunk[..read.min(remaining)]);
            truncated = read > remaining;
            if truncated && let Some(stop) = stop {
                stop.now();
            }
        }
    }
    let (mut text, invalid_utf8) = decode(kept, truncated);
    if truncated {
        text.push_str(marker);
    }
    Ok(Collected {
        text,
        truncated,
        invalid_utf8,
    })
}

/// Ends a child whose output is no longer wanted.
struct Stop {
    pid: Pid,
    done: AtomicBool,
}

impl Stop {
    fn now(&self) {
        self.done.store(true, Ordering::Relaxed);
        let _ = kill_process_group(self.pid, Signal::TERM);
    }
}

pub async fn run(spec: Spec<'_>) -> Result<Output, RunError> {
    if spec.cancel.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    let mut command = Command::new(spec.program);
    command
        .args(spec.args)
        .env_clear()
        .envs(spec.env)
        .process_group(0)
        .kill_on_drop(true)
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = spec.cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().map_err(RunError::Spawn)?;
    let pid = child
        .id()
        .and_then(|id| Pid::from_raw(i32::try_from(id).ok()?));
    let mut guard = GroupGuard(pid);
    if let Some(on_spawn) = spec.on_spawn {
        on_spawn();
    }

    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (stdin, Some(stdout), Some(stderr)) = pipes else {
        return Err(RunError::Spawn(io::Error::other("child has no pipes")));
    };

    let stop = pid.filter(|_| spec.stop_at_limit).map(|pid| Stop {
        pid,
        done: AtomicBool::new(false),
    });
    let finished = {
        let write = async {
            let (Some(mut pipe), Some(input)) = (stdin, spec.stdin) else {
                return Ok(());
            };
            // A child that exits early breaks the pipe; its status says why.
            match pipe.write_all(input).await {
                Err(source) if source.kind() != io::ErrorKind::BrokenPipe => Err(RunError::Stdin {
                    bytes: input.len(),
                    source,
                }),
                _ => Ok(()),
            }
        };
        let work = async {
            let (stdout, stderr, ()) = tokio::try_join!(
                collect(
                    stdout,
                    OutputStream::Stdout,
                    spec.max_output_bytes,
                    spec.output_mode,
                    spec.truncated_marker,
                    spec.on_stdout,
                    stop.as_ref(),
                ),
                collect(
                    stderr,
                    OutputStream::Stderr,
                    spec.max_output_bytes,
                    spec.output_mode,
                    spec.truncated_marker,
                    spec.on_stderr,
                    None,
                ),
                write,
            )?;
            let status = child.wait().await.map_err(|source| RunError::Read {
                stream: None,
                source,
            })?;
            let stopped = stop
                .as_ref()
                .is_some_and(|s| s.done.load(Ordering::Relaxed));
            Ok(Output {
                code: if stopped { Some(0) } else { status.code() },
                stdout: stdout.text,
                stderr: stderr.text,
                stdout_truncated: stdout.truncated,
                stderr_truncated: stderr.truncated,
                stdout_invalid_utf8: stdout.invalid_utf8,
            })
        };
        let limit = async {
            match spec.timeout {
                Some(limit) => {
                    tokio::time::sleep(limit).await;
                    limit
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = spec.cancel.cancelled() => Err(RunError::Cancelled),
            result = work => result,
            limit = limit => Err(RunError::Timeout(limit)),
        }
    };

    match (&finished, pid) {
        (Ok(_), _) => guard.0 = None,
        (Err(_), Some(pid)) => {
            terminate(&mut child, pid).await;
            guard.0 = None;
        }
        (Err(_), None) => {}
    }
    finished
}
