//! Runs `opencode` and ends it (`startOpenCodeServerProcess` and
//! `runOpenCodeCommand` of `OpenCodeRuntime.ts`). This file, `ledger.rs` and,
//! for the user's registered service, `v2/service/client.rs` are all of talia
//! that signals an OpenCode process.
//!
//! Every process started here leads a group of its own, and only that group is
//! ever signalled: while the leader is not reaped, and once more as it is, so
//! that nothing it left in the group stays.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use talia_prims::{Clock, timeout};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::sync::{oneshot, watch};

pub(crate) type Env = BTreeMap<OsString, OsString>;

/// `OPENCODE_SERVER_TERMINATE_GRACE`
const TERMINATE_GRACE: Duration = Duration::from_secs(1);
/// `OPENCODE_SERVER_EXIT_DRAIN_TIMEOUT`
const EXIT_DRAIN: Duration = Duration::from_millis(500);
/// `OPENCODE_SERVER_STARTUP_MAX_OUTPUT_CHARS`
const KEPT_OUTPUT: usize = 64 * 1024;

/// A process group, signalled only while it is known to be ours.
struct Group {
    id: Option<Pid>,
    reaped: Mutex<bool>,
}

impl Group {
    fn new(leader: Option<u32>) -> Self {
        // Never 1 or less: `kill(-1, …)` would reach every process.
        let id = leader
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
            .and_then(Pid::from_raw);
        Self {
            id,
            reaped: Mutex::new(false),
        }
    }

    fn signal(&self, signal: Signal) {
        let reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
        if let (false, Some(group)) = (*reaped, self.id) {
            let _ = kill_process_group(group, signal);
        }
    }

    /// Ends what is left of it; nothing is signalled afterwards.
    fn sweep(&self) {
        let mut reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
        if let (false, Some(group)) = (*reaped, self.id) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        *reaped = true;
    }
}

/// Kills its group when dropped, unless that was swept before.
struct Killed(Arc<Group>);

impl Drop for Killed {
    fn drop(&mut self) {
        self.0.signal(Signal::KILL);
    }
}

fn command(program: &str, args: &[String], env: &Env) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    command
}

/// As Node words a program that cannot be started, which what follows reads.
fn spawn_error(program: &str, error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => format!("spawn {program} ENOENT"),
        io::ErrorKind::PermissionDenied => format!("spawn {program} EACCES"),
        _ => error.to_string(),
    }
}

/// Runs one command to its end and gives what it printed. Dropping the future
/// kills its group. The error is upstream's `detail`.
pub(crate) async fn run(program: &str, args: &[&str], env: &Env) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let failed =
        |detail: String| format!("Failed to execute '{program} {}': {detail}", args.join(" "));
    let mut command = command(program, &args, env);
    // Nothing it says there is read.
    command.stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|error| failed(spawn_error(program, &error)))?;
    let group = Killed(Arc::new(Group::new(child.id())));
    let pipe = child.stdout.take();
    let read = async {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut bytes).await?;
        }
        io::Result::Ok(bytes)
    };
    let (out, status) = tokio::join!(read, child.wait());
    group.0.sweep();
    status.map_err(|error| failed(error.to_string()))?;
    let out = out.map_err(|error| failed(error.to_string()))?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// What a `serve` printed before it listened.
#[derive(Default)]
struct Startup {
    stdout: String,
    stderr: String,
    listening: bool,
}

/// Why a server did not come up.
#[derive(Debug)]
pub(crate) struct StartError {
    pub detail: String,
    /// Another process held OpenCode's database: worth another try.
    pub busy: bool,
}

impl StartError {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            busy: false,
        }
    }
}

fn listening_url(output: &str) -> Option<String> {
    regex!(LISTENING, r"(?i)server listening on\s+(https?://[^\s]+)");
    let complete = &output[..output.rfind('\n')?];
    LISTENING
        .captures(complete)
        .map(|found| found[1].to_owned())
}

/// Keeps the last [`KEPT_OUTPUT`] bytes.
fn keep(text: &mut String, more: &str) {
    text.push_str(more);
    if text.len() > KEPT_OUTPUT {
        let mut cut = text.len() - KEPT_OUTPUT;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text.drain(..cut);
    }
}

/// Reads a pipe to its end, so that the server never blocks on a full one.
async fn drain(
    pipe: Option<impl AsyncRead + Unpin>,
    startup: Arc<Mutex<Startup>>,
    errors: bool,
    mut ready: Option<oneshot::Sender<String>>,
) {
    let Some(mut pipe) = pipe else { return };
    let mut buffer = [0_u8; 4096];
    while let Ok(read @ 1..) = pipe.read(&mut buffer).await {
        let chunk = String::from_utf8_lossy(&buffer[..read]);
        let mut startup = startup.lock().unwrap_or_else(PoisonError::into_inner);
        if startup.listening {
            continue;
        }
        if errors {
            keep(&mut startup.stderr, &chunk);
            continue;
        }
        keep(&mut startup.stdout, &chunk);
        if let Some(url) = listening_url(&startup.stdout)
            && let Some(ready) = ready.take()
        {
            let _ = ready.send(url);
        }
    }
}

/// A running `opencode serve`. Dropping it kills its group.
pub(crate) struct Serving {
    pub url: String,
    group: Killed,
    /// `Some` once it has exited, with its code if it has one.
    exit: watch::Receiver<Option<Option<i32>>>,
}

impl Serving {
    /// The exit code, once it has exited.
    pub fn exited(&self) -> Option<Option<i32>> {
        *self.exit.borrow()
    }

    /// Resolves when it exits.
    pub fn exit(&self) -> impl Future<Output = Option<i32>> + Send + use<> {
        wait_for(self.exit.clone())
    }

    /// SIGTERM to the group, SIGKILL if it outlasts the grace, and waits for it.
    pub async fn close(&self, clock: &dyn Clock) {
        self.group.0.signal(Signal::TERM);
        if timeout(clock, TERMINATE_GRACE, self.exit()).await.is_none() {
            self.group.0.signal(Signal::KILL);
            self.exit().await;
        }
    }
}

async fn wait_for(mut exit: watch::Receiver<Option<Option<i32>>>) -> Option<i32> {
    match exit.wait_for(Option::is_some).await {
        Ok(code) => code.flatten(),
        Err(_) => None,
    }
}

/// A process that was spawned and has not said yet where it listens.
pub(crate) struct Starting {
    pub pid: u32,
    group: Killed,
    exit: watch::Receiver<Option<Option<i32>>>,
    ready: oneshot::Receiver<String>,
    startup: Arc<Mutex<Startup>>,
    drains: tokio::task::JoinHandle<()>,
}

/// Spawns `<program> serve`.
pub(crate) fn spawn(program: &str, args: &[String], env: &Env) -> Result<Starting, StartError> {
    let mut child = command(program, args, env).spawn().map_err(|error| {
        StartError::new(format!(
            "Failed to spawn OpenCode server process: {}",
            spawn_error(program, &error)
        ))
    })?;
    talia_prims::descriptors::give_back(child.id());
    let pid = child.id().unwrap_or_default();
    let group = Arc::new(Group::new(child.id()));
    let startup = Arc::new(Mutex::new(Startup::default()));
    let (ready_tx, ready) = oneshot::channel();
    let out = drain(
        child.stdout.take(),
        Arc::clone(&startup),
        false,
        Some(ready_tx),
    );
    let errors = drain(child.stderr.take(), Arc::clone(&startup), true, None);
    let drains = tokio::spawn(async move {
        tokio::join!(out, errors);
    });
    let (exit_tx, exit) = watch::channel(None);
    let reaped = Arc::clone(&group);
    tokio::spawn(async move {
        let code = child.wait().await.ok().and_then(|status| status.code());
        reaped.sweep();
        let _ = exit_tx.send(Some(code));
    });
    Ok(Starting {
        pid,
        group: Killed(group),
        exit,
        ready,
        startup,
        drains,
    })
}

impl Starting {
    /// Completes when the server has ended and what it left in its group is
    /// killed.
    pub fn gone(&self) -> impl Future<Output = ()> + Send + use<> {
        let exit = wait_for(self.exit.clone());
        async move {
            exit.await;
        }
    }

    /// Waits until it says where it listens.
    pub async fn listening(
        mut self,
        clock: &dyn Clock,
        limit: Duration,
    ) -> Result<Serving, StartError> {
        let exit = wait_for(self.exit.clone());
        let ready = async {
            tokio::select! {
                biased;
                Ok(url) = &mut self.ready => Ok(url),
                code = exit => Err(code),
            }
        };
        match timeout(clock, limit, ready).await {
            Some(Ok(url)) => {
                let mut startup = self.startup.lock().unwrap_or_else(PoisonError::into_inner);
                *startup = Startup {
                    listening: true,
                    ..Startup::default()
                };
                drop(startup);
                Ok(Serving {
                    url,
                    group: self.group,
                    exit: self.exit,
                })
            }
            Some(Err(code)) => {
                // What it left may still hold the pipes open.
                timeout(clock, EXIT_DRAIN, &mut self.drains).await;
                let startup = self.startup.lock().unwrap_or_else(PoisonError::into_inner);
                Err(exited(code, &startup.stdout, &startup.stderr))
            }
            None => {
                self.group.0.signal(Signal::TERM);
                if timeout(clock, TERMINATE_GRACE, wait_for(self.exit.clone()))
                    .await
                    .is_none()
                {
                    self.group.0.signal(Signal::KILL);
                }
                Err(StartError::new(format!(
                    "Timed out waiting for OpenCode server start after {}ms.",
                    limit.as_millis()
                )))
            }
        }
    }
}

fn exited(code: Option<i32>, stdout: &str, stderr: &str) -> StartError {
    let code = code.map_or_else(|| "null".to_owned(), |code| code.to_string());
    let mut parts = vec![format!(
        "OpenCode server exited before startup completed (code: {code})."
    )];
    for (name, text) in [("stdout", stdout), ("stderr", stderr)] {
        let text = talia_prims::js::trim(text);
        if !text.is_empty() {
            parts.push(format!("{name}:\n{text}"));
        }
    }
    regex!(BUSY, r"(?i)SQLITE_BUSY|database is locked");
    StartError {
        detail: parts.join("\n\n"),
        busy: BUSY.is_match(stderr),
    }
}
