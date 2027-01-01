//! Runs an app-server. It leads a process group of its own, which `close` ends
//! with SIGTERM and, two seconds later, SIGKILL. The commands it runs lead groups
//! of their own, so what is left of them is found by a marker in their
//! environment. When talia itself is killed, a small shell in the group does the
//! same (`watch.sh`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin};
use tokio::sync::watch;

use crate::error::Error;
use crate::stderr;

pub type Env = BTreeMap<OsString, OsString>;

/// The environment variable that marks an app-server and everything it starts.
pub const PROCESS_MARKER: &str = "TALIA_CODEX_APP_SERVER";

/// What ends an app-server that talia can no longer end.
const WATCH: &str = include_str!("watch.sh");

/// `CODEX_APP_SERVER_FORCE_KILL_AFTER`
const KILL_AFTER: Duration = Duration::from_secs(2);
/// How often the watcher of one app-server is started again.
const WATCHER_RESTARTS: usize = 5;
/// How long after the exit its stderr may still bring something.
const STDERR_DRAIN: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    /// All of it: nothing is inherited.
    pub env: Env,
    /// Without one the app-server runs where talia does.
    pub cwd: Option<PathBuf>,
    /// The value of [`PROCESS_MARKER`], unique to this process.
    pub marker: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitStatus {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

/// The running side of an app-server.
#[async_trait]
pub trait Control: Send + Sync {
    fn pid(&self) -> Option<u32>;
    /// Waits for the exit. Callable any number of times.
    async fn wait(&self) -> ExitStatus;
    /// Completes when nothing is left of what the marker finds. Holds nothing,
    /// so that an app-server nobody has any more still ends.
    fn gone(&self) -> Pin<Box<dyn Future<Output = ()> + Send>>;
    /// Its last words. Waits a moment for them once the process has exited.
    async fn stderr_tail(&self) -> String;
    /// Ends the process and all it started, and waits until they are gone.
    async fn close(&self);
    /// SIGKILL to the process and its group, without waiting.
    fn kill(&self);
    /// Whether it has processes of its own beside it in its group, such as the
    /// git of a plugin marketplace.
    async fn busy(&self) -> bool {
        false
    }
}

/// A started app-server. A test makes one of a pair of pipes.
pub struct Connection {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub control: Arc<dyn Control>,
}

fn pid_of(raw: u32) -> Option<Pid> {
    i32::try_from(raw).ok().and_then(Pid::from_raw)
}

struct Watcher {
    process: Child,
    /// Kept apart: waiting for the process would close it, and it would act.
    pipe: ChildStdin,
}

/// Starts the shell that ends the group and what carries the marker once the pipe
/// to it closes without a line, as it does when talia is killed. It reads `/proc`,
/// or `ps` on a Mac, and does nothing elsewhere.
///
/// It is started after the app-server, whose group it joins. A talia that is
/// killed in between leaves an app-server that was asked for nothing yet, and
/// ends with its stdin.
fn watch(group: u32, path: Option<&OsStr>, marker: &str) -> Option<Watcher> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) || marker.is_empty() {
        return None;
    }
    let mut shell = tokio::process::Command::new("/bin/sh");
    shell
        .args(["-c", WATCH, "talia-codex-watch"])
        .arg(group.to_string())
        .arg(format!("{PROCESS_MARKER}={marker}"))
        // Not the marker itself: it would then be one of those it looks for.
        .env_clear()
        .envs(path.map(|path| ("PATH", path)))
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(i32::try_from(group).ok()?);
    let started = shell.spawn();
    let mut process = started
        .inspect_err(|error| tracing::warn!(%error, "Codex would outlive a crash of the server"))
        .ok()?;
    let pipe = process.stdin.take()?;
    Some(Watcher { process, pipe })
}

/// Starts the command.
pub fn spawn(command: &Command) -> Result<Connection, Error> {
    // Of the arguments only the first: the others can name what is not to be shown.
    let failed = |error: io::Error| Error::Spawn {
        command: { std::iter::once(&command.program).chain(command.args.first()) }
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        cause: Arc::new(error),
    };
    let mut process = tokio::process::Command::new(&command.program);
    process
        .args(&command.args)
        .env_clear()
        .envs(&command.env)
        .env(PROCESS_MARKER, &command.marker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    if let Some(cwd) = &command.cwd {
        process.current_dir(cwd);
    }
    let mut child = process.spawn().map_err(failed)?;
    let pid = child.id();
    talia_prims::descriptors::give_back(pid);
    let (Some(stdin), Some(stdout), Some(errors)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failed(io::Error::other("a pipe is missing")));
    };
    // The app-server was not waited for, so its number is still its own.
    let marker = command.marker.clone();
    let path = command.env.get(OsStr::new("PATH")).cloned();
    let mut watcher = pid.and_then(|pid| watch(pid, path.as_deref(), &marker));

    let tail = Arc::new(Mutex::new(String::new()));
    let (drained_tx, drained) = watch::channel(false);
    let kept = Arc::clone(&tail);
    tokio::spawn(async move {
        read_stderr(errors, &kept).await;
        let _ = drained_tx.send(true);
    });

    let (exit_tx, exit) = watch::channel(None);
    let (swept_tx, swept) = watch::channel(false);
    let reaped = Arc::new(Mutex::new(false));
    let exited = Arc::clone(&reaped);
    let killed = Arc::new(AtomicBool::new(false));
    let was_killed = Arc::clone(&killed);
    tokio::spawn(async move {
        let mut restarts = 0;
        let ended = loop {
            let Some(watching) = &mut watcher else {
                break child.wait().await;
            };
            tokio::select! {
                biased;
                ended = child.wait() => break ended,
                _ = watching.process.wait() => {}
            }
            // Somebody killed it, unless the group is being killed here. The
            // app-server was not waited for yet, so its number is still its own.
            let is_ours = was_killed.load(Ordering::Relaxed);
            watcher = None;
            if restarts == WATCHER_RESTARTS {
                tracing::warn!(
                    "Codex would outlive a crash of the server: its watcher keeps ending"
                );
            } else {
                if !is_ours {
                    tracing::warn!("The watcher of a Codex app-server ended; starting it again");
                }
                restarts += 1;
                watcher = pid.and_then(|pid| watch(pid, path.as_deref(), &marker));
            }
        };
        let status = ended.map_or(
            ExitStatus {
                code: None,
                signal: None,
            },
            |status| ExitStatus {
                code: status.code(),
                signal: status.signal(),
            },
        );
        {
            // Nobody may signal the group once its id can be someone else's.
            let mut exited = exited.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(group) = pid.and_then(pid_of) {
                let _ = kill_process_group(group, Signal::KILL);
            }
            *exited = true;
        }
        let _ = exit_tx.send(Some(status));
        let left = tokio::task::spawn_blocking(move || kill_marked(&marker)).await;
        let _ = swept_tx.send(true);
        // It was killed with the group, unless that failed. Then it still looks
        // if nobody did here.
        if let Some(Watcher {
            mut process,
            mut pipe,
        }) = watcher
        {
            if left.is_ok() {
                let _ = pipe.write_all(b"done\n").await;
            }
            drop(pipe);
            let _ = process.wait().await;
        }
    });

    Ok(Connection {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        control: Arc::new(Running {
            pid,
            reaped,
            killed,
            exit,
            swept,
            tail,
            drained,
        }),
    })
}

async fn read_stderr(mut pipe: ChildStderr, tail: &Mutex<String>) {
    let mut buffer = [0_u8; 4096];
    let mut pending = Vec::new();
    while let Ok(read @ 1..) = pipe.read(&mut buffer).await {
        pending.extend_from_slice(&buffer[..read]);
        // Holds back a character that the read cut in two.
        let complete = match std::str::from_utf8(&pending) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => pending.len(),
        };
        let chunk = String::from_utf8_lossy(&pending[..complete]).into_owned();
        pending.drain(..complete);
        stderr::append(
            &mut tail.lock().unwrap_or_else(PoisonError::into_inner),
            &chunk,
        );
    }
}

/// Whether the environment of the process in this folder of `/proc` has the line. While a process
/// makes way for another program (`exec`) its environment is empty for a moment.
fn carries(process: &Path, line: &[u8]) -> bool {
    let (mut last, mut same) = (None, 0);
    for _ in 0..1000 {
        let Ok(environ) = std::fs::read(process.join("environ")) else {
            return false;
        };
        if !environ.is_empty() {
            return environ.split(|byte| *byte == 0).any(|held| held == line);
        }
        // One that has ended has no program any more.
        if std::fs::read_link(process.join("exe")).is_err() {
            return false;
        }
        // One that was started with none stays as it is. One that is being made is, for a
        // moment, the same to look at.
        let now = empty_at(process);
        same = if now.is_some() && now == last {
            same + 1
        } else {
            0
        };
        if same == 20 {
            return false;
        }
        last = now;
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

/// Where the environment of a process is, when there is nothing in it.
fn empty_at(process: &Path) -> Option<String> {
    let stat = std::fs::read(process.join("stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // `env_start` and `env_end` are the 50th and 51st, the name in brackets the 2nd.
    let mut fields = stat.rsplit(')').next()?.split(' ');
    let (start, end) = (fields.nth(48)?, fields.next()?);
    (start != "0" && start == end).then(|| start.to_owned())
}

/// Kills every process whose environment carries the marker.
fn kill_marked(marker: &str) {
    let line = format!("{PROCESS_MARKER}={marker}");
    if cfg!(target_os = "macos") {
        // But an app that the agent opened, as upstream has it.
        talia_mac::end_marked(&line);
        return;
    }
    let wanted = line.into_bytes();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|name| name.parse::<u32>().ok());
        let Some(pid) = pid.filter(|pid| *pid != std::process::id()) else {
            continue;
        };
        if carries(&entry.path(), &wanted)
            && let Some(pid) = pid_of(pid)
        {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

struct Running {
    pid: Option<u32>,
    reaped: Arc<Mutex<bool>>,
    /// The whole group got SIGKILL, and the watcher with it.
    killed: Arc<AtomicBool>,
    exit: watch::Receiver<Option<ExitStatus>>,
    /// True once nothing it started is left.
    swept: watch::Receiver<bool>,
    tail: Arc<Mutex<String>>,
    drained: watch::Receiver<bool>,
}

impl Running {
    fn signal(&self, signal: Signal) {
        let reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
        if !*reaped && let Some(group) = self.pid.and_then(pid_of) {
            if signal == Signal::KILL {
                self.killed.store(true, Ordering::Relaxed);
            }
            let _ = kill_process_group(group, signal);
        }
    }
}

/// Whether the group that `leader` leads has a member that this process did
/// not start. The watcher is one it did.
fn has_company(leader: u32) -> bool {
    if cfg!(target_os = "macos") {
        return has_company_on_mac(leader);
    }
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return false;
    };
    let (group, ours) = (leader.to_string(), std::process::id().to_string());
    processes.flatten().any(|process| {
        if process.file_name().to_str() == Some(group.as_str()) {
            return false;
        }
        let stat = std::fs::read(process.path().join("stat")).unwrap_or_default();
        let stat = String::from_utf8_lossy(&stat);
        // After the name, which can hold anything: state, parent, group.
        let Some((_, rest)) = stat.rsplit_once(')') else {
            return false;
        };
        let mut fields = rest.split_ascii_whitespace();
        let (state, parent) = (fields.next(), fields.next());
        fields.next() == Some(group.as_str())
            && !matches!(state, Some("Z" | "X"))
            && parent != Some(ours.as_str())
    })
}

/// [`has_company`] on a Mac. When that cannot be told, there is company: what
/// is idle gets closed.
fn has_company_on_mac(leader: u32) -> bool {
    let (Some(all), Ok(group), Ok(ours)) = (
        talia_mac::processes(),
        i32::try_from(leader),
        i32::try_from(std::process::id()),
    ) else {
        return true;
    };
    all.iter().any(|process| {
        process.group == group && process.pid != group && process.parent != ours && !process.zombie
    })
}

#[async_trait]
impl Control for Running {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    async fn busy(&self) -> bool {
        let reaped = *self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(group) = self.pid.filter(|_| !reaped) else {
            return false;
        };
        let looked = tokio::task::spawn_blocking(move || has_company(group));
        looked.await.unwrap_or(false)
    }

    async fn wait(&self) -> ExitStatus {
        let mut exit = self.exit.clone();
        let status = exit.wait_for(Option::is_some).await;
        status
            .ok()
            .and_then(|status| *status)
            .unwrap_or(ExitStatus {
                code: None,
                signal: None,
            })
    }

    fn gone(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let mut swept = self.swept.clone();
        Box::pin(async move {
            let _ = swept.wait_for(|swept| *swept).await;
        })
    }

    async fn stderr_tail(&self) -> String {
        let mut drained = self.drained.clone();
        let _ = tokio::time::timeout(STDERR_DRAIN, drained.wait_for(|done| *done)).await;
        let tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        tail.clone()
    }

    async fn close(&self) {
        self.signal(Signal::TERM);
        if tokio::time::timeout(KILL_AFTER, self.wait()).await.is_err() {
            self.signal(Signal::KILL);
        }
        let mut swept = self.swept.clone();
        let _ = swept.wait_for(|swept| *swept).await;
    }

    fn kill(&self) {
        self.signal(Signal::KILL);
    }
}

impl Drop for Running {
    /// An app-server nobody closed does not outlive its session.
    fn drop(&mut self) {
        self.kill();
    }
}

/// A Mac numbers these three otherwise.
const SIGBUS: i32 = if cfg!(target_os = "macos") { 10 } else { 7 };
const SIGUSR1: i32 = if cfg!(target_os = "macos") { 30 } else { 10 };
const SIGUSR2: i32 = if cfg!(target_os = "macos") { 31 } else { 12 };

/// The name Node gives a signal.
pub(crate) fn signal_name(signal: i32) -> String {
    let name = match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        SIGBUS => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        SIGUSR1 => "SIGUSR1",
        11 => "SIGSEGV",
        SIGUSR2 => "SIGUSR2",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        other => return other.to_string(),
    };
    name.to_owned()
}
