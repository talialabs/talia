//! Runs one child process as upstream's `processRunner.ts` does: the child
//! leads its own process group, output is capped, and a timeout, a cancel or a
//! dropped future signals the whole group (SIGTERM, a second of grace, then
//! SIGKILL) so hooks and filters die with git, and git can remove its lock
//! files first.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use crate::git_text;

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

/// The child of a run, and what ends its group if the run is abandoned.
struct Running {
    /// `None` once the run is over.
    child: Option<Child>,
    pid: Option<Pid>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let Some(pid) = self.pid else {
            let _ = child.start_kill();
            return;
        };
        // git removes its lock files on SIGTERM, and cannot on SIGKILL.
        let _ = kill_process_group(pid, Signal::TERM);
        let ending = Abandoned::new(child, pid);
        // A thread of its own, as the runtime may be ending. Where none starts,
        // `ending` is dropped at once, which does the same here.
        let _ = std::thread::Builder::new()
            .name("talia-git-end".to_owned())
            .spawn(move || drop(ending));
    }
}

/// How many [`Abandoned`] children are not gone yet.
static ABANDONED: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// A child nobody waits for. Dropping it sits the grace out, ends what is left
/// of the group and reaps the child.
struct Abandoned {
    child: Child,
    pid: Pid,
}

impl Abandoned {
    fn new(child: Child, pid: Pid) -> Self {
        *ABANDONED.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self { child, pid }
    }
}

impl Drop for Abandoned {
    fn drop(&mut self) {
        // While the child is not reaped, its id is nobody else's, so it is not
        // waited for before the last signal. A run given up in `terminate` may
        // have reaped it: then only what is left of the group holds the id.
        let reaped = self.child.id().is_none();
        let gone = || reaped && test_kill_process_group(self.pid).is_err();
        for _ in 0..polls(FORCE_KILL_AFTER) {
            if gone() {
                break;
            }
            std::thread::sleep(KILL_POLL);
        }
        if !gone() {
            let _ = kill_process_group(self.pid, Signal::KILL);
        }
        // One stuck in the kernel is left to tokio, which reaps it later.
        for _ in 0..polls(FORCE_KILL_AFTER) {
            if !matches!(self.child.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(KILL_POLL);
        }
        let (count, changed) = &ABANDONED;
        *count.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        changed.notify_all();
    }
}

fn polls(time: Duration) -> u128 {
    time.as_millis() / KILL_POLL.as_millis()
}

/// Blocks until the children of abandoned runs are gone, at most `limit`, and
/// says whether they are. A process about to exit calls this: SIGKILL reaches a
/// child that ignores SIGTERM only while this process lives.
pub fn wait_for_abandoned(limit: Duration) -> bool {
    let (count, changed) = &ABANDONED;
    let count = count.lock().unwrap_or_else(PoisonError::into_inner);
    let (count, _) = changed
        .wait_timeout_while(count, limit, |count| *count > 0)
        .unwrap_or_else(PoisonError::into_inner);
    *count == 0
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

/// The text of the output, and whether any of it was not UTF-8. A character the
/// byte cap cut in half does not count.
fn decode(bytes: &[u8], truncated: bool) -> (String, bool) {
    let invalid = match std::str::from_utf8(bytes) {
        Ok(_) => false,
        Err(error) => !truncated || error.error_len().is_some(),
    };
    (git_text::decode(bytes, truncated), invalid)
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
    let (mut text, invalid_utf8) = decode(&kept, truncated);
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

/// `program` as a path, found in the child's own `PATH`.
///
/// A program named without a path, started under an environment of its own,
/// is started by Rust with `fork`, which copies the page tables of this whole
/// server each time: a fifth of its processor time under load, and more the
/// more it holds. A named path is started with `posix_spawn`, which copies
/// nothing. A `PATH` entry that depends on the working directory leaves the
/// search to the start itself.
fn located<'a>(program: &'a Path, env: &Env) -> Cow<'a, Path> {
    let bare = program.components().count() == 1 && !program.has_root();
    let Some(path) = env.get(OsStr::new("PATH")).filter(|_| bare) else {
        return Cow::Borrowed(program);
    };
    for folder in std::env::split_paths(path) {
        if !folder.is_absolute() {
            break;
        }
        let found = folder.join(program);
        let runs = std::fs::metadata(&found)
            .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0);
        if runs {
            return Cow::Owned(found);
        }
    }
    Cow::Borrowed(program)
}

pub async fn run(spec: Spec<'_>) -> Result<Output, RunError> {
    run_and(spec, false).await
}

/// [`run`], which also after a good end ends what the child started and left
/// running, before it returns.
pub async fn run_with_all_it_starts(spec: Spec<'_>) -> Result<Output, RunError> {
    run_and(spec, true).await
}

async fn run_and(spec: Spec<'_>, ends_group: bool) -> Result<Output, RunError> {
    if spec.cancel.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    let mut command = Command::new(located(spec.program, spec.env).as_os_str());
    // The name it was asked for stays what it sees as its own.
    command
        .arg0(spec.program)
        .args(spec.args)
        .env_clear()
        .envs(spec.env)
        .process_group(0)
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
    let child = command.spawn().map_err(RunError::Spawn)?;
    // For the hooks it runs.
    talia_prims::descriptors::give_back(child.id());
    let pid = child
        .id()
        .and_then(|id| Pid::from_raw(i32::try_from(id).ok()?));
    let mut running = Running {
        child: Some(child),
        pid,
    };
    let Some(child) = running.child.as_mut() else {
        return Err(RunError::Spawn(io::Error::other("no child")));
    };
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
        (Ok(_), _) if !ends_group => running.child = None,
        (_, Some(pid)) => {
            terminate(child, pid).await;
            running.child = None;
        }
        (_, None) => {}
    }
    finished
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a path, `run` would copy this whole process to start `git`.
    #[test]
    fn a_program_is_started_by_its_path() {
        let env = Env::from([(
            OsString::from("PATH"),
            OsString::from("/nowhere:/usr/bin:/bin"),
        )]);
        let found = located(Path::new("sh"), &env);
        assert!(found.is_absolute(), "{found:?}");
        assert!(found.ends_with("sh"));
        // What is not there, what has a path already and a `PATH` that depends
        // on the folder are left as they are.
        let as_named = |program: &str, env: &Env| {
            assert_eq!(located(Path::new(program), env), Path::new(program));
        };
        as_named("no-such-program", &env);
        as_named("./sh", &env);
        let relative = Env::from([(OsString::from("PATH"), OsString::from("bin:/usr/bin"))]);
        as_named("sh", &relative);
        as_named("sh", &Env::new());
    }
}
