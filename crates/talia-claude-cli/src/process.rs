//! Runs the CLI as a real process.
//!
//! The CLI leads its own process group and is started through a small shell
//! script (upstream's, from its Claude adapter). The script holds two pipes of
//! ours: it starts the CLI only once we have recorded the pid, and if this
//! process goes away it terminates the group. Tools the CLI started in the
//! background therefore never outlive the query.

use std::future::Future;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use command_fds::{CommandFdExt, FdMapping};
use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use tokio::io::AsyncReadExt;
use tokio::process::{ChildStderr, Command as TokioCommand};
use tokio::sync::watch;

use crate::command::Command;
use crate::error::Error;
use crate::handlers::StderrHandler;
use crate::transport::{Connection, ExitStatus, ProcessControl, Spawner, append_tail};

/// `$0` is a name, `$1` the working directory, the rest the command. fd 4 is the
/// gate, fd 3 the watchdog whose end of file kills the group.
const GROUP_WATCH: &str = r#"read -r _ <&4 || exit 1
exec 4<&-
{ trap '' TERM; PATH=/usr/bin:/bin${PATH:+:$PATH}; read -r _ <&3; kill -TERM 0; sleep 5; kill -KILL 0; } </dev/null >/dev/null 2>&1 &
cd -P -- "$1" || exit 125
shift
exec "$@" 3<&-"#;

/// How long to wait for stderr to close after the process has exited.
const STDERR_DRAIN: Duration = Duration::from_secs(1);

/// Called with the process id before the CLI itself starts. An error stops it
/// from starting.
pub type OnSpawn = Arc<dyn Fn(u32) -> io::Result<()> + Send + Sync>;

/// The environment variable that marks a CLI and everything it starts.
pub const PROCESS_MARKER: &str = "T3CODE_CLAUDE_CLI";

/// Spawns the CLI on this machine.
#[derive(Clone, Default)]
pub struct ProcessSpawner {
    /// Records the pid (to kill leftovers after a crash of talia itself).
    pub on_spawn: Option<OnSpawn>,
    /// When set, the CLI gets [`PROCESS_MARKER`] with this value and, after it
    /// exits, every process still carrying it is killed. It catches children
    /// that moved to their own process group.
    pub marker: Option<String>,
}

fn io_error(error: io::Error) -> Error {
    Error::Spawn(Arc::new(error))
}

fn pipe() -> Result<(OwnedFd, OwnedFd), Error> {
    let (reader, writer) = io::pipe().map_err(io_error)?;
    Ok((reader.into(), writer.into()))
}

fn pid_of(raw: u32) -> Option<Pid> {
    i32::try_from(raw).ok().and_then(Pid::from_raw)
}

/// Fails as `spawn` itself would if the program or directory is missing, which
/// the shell wrapper would otherwise turn into an exit code.
fn check_launchable(command: &Command) -> Result<(), Error> {
    if let Some(cwd) = &command.cwd
        && !cwd.is_dir()
    {
        return Err(io_error(io::Error::new(
            io::ErrorKind::NotFound,
            format!("working directory does not exist: {}", cwd.display()),
        )));
    }
    let program = std::path::Path::new(&command.program);
    let found = if program.components().count() > 1 {
        match &command.cwd {
            Some(cwd) => cwd.join(program).is_file(),
            None => program.is_file(),
        }
    } else {
        crate::executable::find_on_path(&command.program, &command.env).is_some()
    };
    if found {
        Ok(())
    } else {
        Err(io_error(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Claude Code executable not found at {}", program.display()),
        )))
    }
}

impl Spawner for ProcessSpawner {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        check_launchable(command)?;
        let (watchdog_read, watchdog_write) = pipe()?;
        let (gate_read, gate_write) = pipe()?;

        let mut shell = TokioCommand::new("/bin/sh");
        shell
            .arg("-c")
            .arg(GROUP_WATCH)
            .arg("talia-claude")
            .arg(command.cwd.as_deref().map_or_else(
                || "./.".into(),
                |cwd| {
                    if cwd.is_absolute() {
                        cwd.to_path_buf()
                    } else {
                        std::path::Path::new(".").join(cwd)
                    }
                },
            ))
            .arg(&command.program)
            .args(&command.args)
            .env_clear()
            .envs(&command.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        if let Some(marker) = &self.marker {
            shell.env(PROCESS_MARKER, marker);
        }
        shell
            .fd_mappings(vec![
                FdMapping {
                    parent_fd: watchdog_read,
                    child_fd: 3,
                },
                FdMapping {
                    parent_fd: gate_read,
                    child_fd: 4,
                },
            ])
            .map_err(|error| io_error(io::Error::other(error)))?;

        let mut child = shell.spawn().map_err(io_error)?;
        // Before the gate opens, so before the CLI runs.
        talia_prims::descriptors::give_back(child.id());
        // Closes our copies of the read ends.
        drop(shell);

        let pid = child.id();
        let (Some(stdin), Some(stdout), Some(stderr_pipe)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(io_error(io::Error::other("the CLI's pipes are missing")));
        };

        if let (Some(on_spawn), Some(pid)) = (&self.on_spawn, pid)
            && let Err(error) = on_spawn(pid)
        {
            // Closing the gate unwritten makes the shell exit.
            drop(gate_write);
            tokio::spawn(async move { child.wait().await });
            return Err(io_error(error));
        }
        {
            use std::io::Write;
            let mut gate = std::fs::File::from(gate_write);
            gate.write_all(b"ready\n").map_err(io_error)?;
        }

        let tail = Arc::new(Mutex::new(String::new()));
        let (stderr_done_tx, stderr_done) = watch::channel(false);
        tokio::spawn(read_stderr(
            stderr_pipe,
            Arc::clone(&tail),
            stderr,
            stderr_done_tx,
        ));

        let (exit_tx, exit) = watch::channel(None);
        let exited = Arc::new(Mutex::new(false));
        let marker = self.marker.clone();
        let reaped = Arc::clone(&exited);
        tokio::spawn(async move {
            let status = match child.wait().await {
                Ok(status) => ExitStatus {
                    code: status.code(),
                    signal: status.signal(),
                },
                Err(_) => ExitStatus {
                    code: None,
                    signal: None,
                },
            };
            // Whatever the CLI left running goes with it. The group id stays
            // reserved while the group has members.
            if let Some(group) = pid.and_then(pid_of) {
                let _ = kill_process_group(group, Signal::KILL);
            }
            *reaped.lock().unwrap_or_else(PoisonError::into_inner) = true;
            if let Some(marker) = marker {
                let _ = tokio::task::spawn_blocking(move || kill_marked(&marker)).await;
            }
            drop(watchdog_write);
            let _ = exit_tx.send(Some(status));
        });

        Ok(Connection {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            control: Arc::new(Running {
                pid,
                exited,
                exit,
                tail,
                stderr_done,
            }),
        })
    }
}

async fn read_stderr(
    mut pipe: ChildStderr,
    tail: Arc<Mutex<String>>,
    handler: Option<Arc<dyn StderrHandler>>,
    done: watch::Sender<bool>,
) {
    let mut buffer = [0u8; 4096];
    let mut pending = Vec::new();
    loop {
        let read = match pipe.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        pending.extend_from_slice(&buffer[..read]);
        // Hold back a character cut in two by the read.
        let complete = match std::str::from_utf8(&pending) {
            Ok(_) => pending.len(),
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => pending.len(),
        };
        if complete == 0 {
            continue;
        }
        let chunk = String::from_utf8_lossy(&pending[..complete]).into_owned();
        pending.drain(..complete);
        append_tail(
            &mut tail.lock().unwrap_or_else(PoisonError::into_inner),
            &chunk,
        );
        if let Some(handler) = &handler {
            handler.stderr(&chunk);
        }
    }
    let _ = done.send(true);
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

/// Kills every process whose environment carries the marker. It reads `/proc`,
/// or asks a Mac ([`talia_mac`]), so it blocks.
pub fn kill_marked(marker: &str) {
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
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }
        if carries(&entry.path(), &wanted)
            && let Some(pid) = pid_of(pid)
        {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

struct Running {
    pid: Option<u32>,
    /// Set once the child is reaped, after which its pid may be someone else's.
    exited: Arc<Mutex<bool>>,
    exit: watch::Receiver<Option<ExitStatus>>,
    tail: Arc<Mutex<String>>,
    stderr_done: watch::Receiver<bool>,
}

#[async_trait]
impl ProcessControl for Running {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn terminate(&self) {
        let exited = self.exited.lock().unwrap_or_else(PoisonError::into_inner);
        if !*exited && let Some(pid) = self.pid.and_then(pid_of) {
            let _ = kill_process(pid, Signal::TERM);
        }
    }

    fn kill(&self) {
        let exited = self.exited.lock().unwrap_or_else(PoisonError::into_inner);
        if !*exited && let Some(group) = self.pid.and_then(pid_of) {
            let _ = kill_process_group(group, Signal::KILL);
        }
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
        let mut exit = self.exit.clone();
        Box::pin(async move {
            // An error means that whoever waits for the CLI is gone too.
            let _ = exit.wait_for(Option::is_some).await;
        })
    }

    async fn stderr_tail(&self) -> String {
        let mut done = self.stderr_done.clone();
        let _ = tokio::time::timeout(STDERR_DRAIN, done.wait_for(|done| *done)).await;
        self.tail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Running {
    /// A dropped query that was never closed still takes its processes with it.
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;

    use super::*;

    /// One that is making way for another program at that moment is found too.
    #[test]
    fn a_process_is_killed_also_while_it_changes_its_program() {
        // Starts itself anew for ever, in the same process.
        let again = r#"exec /bin/sh -c "$0" "$0""#;
        let marker = format!("again-{}", std::process::id());
        let mut all: Vec<_> = (0..40)
            .map(|_| {
                let mut one = std::process::Command::new("/bin/sh");
                one.args(["-c", again, again]);
                one.env_clear().env(PROCESS_MARKER, &marker);
                one.spawn().unwrap()
            })
            .collect();
        kill_marked(&marker);
        let mut left = Vec::new();
        for one in &mut all {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let ended = loop {
                match one.try_wait().unwrap() {
                    Some(ended) => break Some(ended),
                    None if std::time::Instant::now() > deadline => break None,
                    None => std::thread::yield_now(),
                }
            };
            if ended.and_then(|ended| ended.signal()) != Some(9) {
                left.push(one.id());
                let _ = one.kill();
                let _ = one.wait();
            }
        }
        assert!(left.is_empty(), "{left:?} go on");
    }
}
