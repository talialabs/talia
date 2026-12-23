//! A command of an agent as a real process, and everything it starts.
//!
//! The command leads a process group of its own and carries a mark that what it
//! starts inherits. A small shell script stands before it: it starts the
//! command only once the gate opens, and if talia goes away it ends the group.
//! What the command leaves in the background stays until the terminal is ended.
//! The release of a command that has ended by itself ends the group alone, so
//! what left it on purpose goes on.

use std::io::{self, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use command_fds::{CommandFdExt as _, FdMapping};
use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use talia_claude_cli::executable::find_on_path;
use talia_claude_cli::options::Env;
use talia_claude_cli::{PROCESS_MARKER, kill_marked};
use talia_prims::Clock;
use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::watch;

/// fd 4 is the gate. The end of fd 3 is the end of the group. The part that
/// watches is no child of the command, which may wait for all it has.
const GROUP_WATCH: &str = r#"read -r _ <&4 || exit 1
exec 4<&-
( { trap '' TERM; PATH=/usr/bin:/bin${PATH:+:$PATH}; read -r _ <&3; kill -TERM 0; sleep 5; kill -KILL 0; } </dev/null >/dev/null 2>&1 & )
exec "$@" 3<&-"#;
/// `$0` of the script, by which its watching half is told from the command.
const WATCH_NAME: &str = "talia-terminal";

const POLL: Duration = Duration::from_millis(20);

/// How the command ended: its exit code, or the signal that ended it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

pub(super) struct What<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a Env,
    /// Of this process alone.
    pub mark: String,
}

/// What the command still holds open.
struct Held {
    gate: Option<OwnedFd>,
    /// Open while the command may leave things in the background.
    _watchdog: OwnedFd,
    _stdin: Option<ChildStdin>,
}

pub(super) struct Process {
    group: Option<Pid>,
    mark: String,
    exit: watch::Receiver<Option<Exit>>,
    /// Taken once nothing of the command is left, after which the number of
    /// its group may be somebody else's.
    held: Mutex<Option<Held>>,
}

pub(super) struct Started {
    pub process: Process,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

fn missing(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, what.to_owned())
}

/// Starts the shell that waits at the gate. Nothing of the command has run when
/// this returns.
pub(super) fn start(what: What<'_>) -> io::Result<Started> {
    if !what.cwd.is_dir() {
        return Err(missing("the working directory does not exist"));
    }
    let found = if what.program.contains('/') {
        find_on_path(&what.cwd.join(what.program).to_string_lossy(), what.env)
    } else {
        find_on_path(what.program, what.env)
    };
    // The shell would report a missing program as an exit code.
    let found = found.ok_or_else(|| missing("the program does not exist"))?;
    // `exec` would take such a name for an option of its own.
    let program = match what.program.starts_with('-') {
        true => found.into_os_string(),
        false => what.program.into(),
    };
    let (watchdog_read, watchdog) = io::pipe()?;
    let (gate_read, gate) = io::pipe()?;
    let mut shell = Command::new("/bin/sh");
    shell
        .arg("-c")
        .arg(GROUP_WATCH)
        .arg(WATCH_NAME)
        .arg(program)
        .args(what.args)
        .current_dir(what.cwd)
        .env_clear()
        .envs(what.env)
        .env(PROCESS_MARKER, &what.mark)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    shell
        .fd_mappings(vec![
            FdMapping {
                parent_fd: watchdog_read.into(),
                child_fd: 3,
            },
            FdMapping {
                parent_fd: gate_read.into(),
                child_fd: 4,
            },
        ])
        .map_err(io::Error::other)?;
    let mut child = shell.spawn()?;
    // Before the gate opens, so before the command runs.
    talia_prims::descriptors::give_back(child.id());
    // Closes our copies of the read ends.
    drop(shell);
    let group = child.id().and_then(|pid| i32::try_from(pid).ok());
    let group = group.and_then(Pid::from_raw);
    let stdin = child.stdin.take();
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        // The gate closes unopened, which ends the shell.
        return Err(io::Error::other("the pipes of a command are missing"));
    };
    let (ended, exit) = watch::channel(None);
    tokio::spawn(async move {
        let exit = match child.wait().await {
            Ok(status) => Exit {
                code: status.code(),
                signal: status.signal(),
            },
            Err(_) => Exit {
                code: None,
                signal: None,
            },
        };
        // As upstream's spawner: what a failed command started ends with it.
        // The watching half of the script keeps the number of the group.
        if let (Some(group), Some(1..)) = (group, exit.code) {
            let _ = kill_process_group(group, Signal::TERM);
        }
        let _ = ended.send(Some(exit));
    });
    Ok(Started {
        process: Process {
            group,
            mark: what.mark,
            exit,
            held: Mutex::new(Some(Held {
                gate: Some(gate.into()),
                _watchdog: watchdog.into(),
                _stdin: stdin,
            })),
        },
        stdout,
        stderr,
    })
}

impl Process {
    /// Lets the command begin.
    pub fn open_gate(&self) -> io::Result<()> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let gate = held.as_mut().and_then(|held| held.gate.take());
        let gate = gate.ok_or_else(|| missing("the command was ended before it began"))?;
        std::fs::File::from(gate).write_all(b"ready\n")
    }

    pub async fn exit(&self) -> Exit {
        let mut exit = self.exit.clone();
        let exit = exit.wait_for(Option::is_some).await;
        exit.ok().and_then(|exit| *exit).unwrap_or(Exit {
            code: None,
            signal: None,
        })
    }

    /// Asks the command and all it started to end, and ends within `grace` what
    /// does not (`terminateProcessGroup`).
    pub async fn end(&self, clock: &dyn Clock, grace: Duration) {
        if self.lock().is_none() {
            self.exit().await;
            return;
        }
        self.signal_group(Signal::TERM);
        let gone = async {
            self.exit().await;
            // In groups of their own, or not as quick as the command.
            for pid in self.others().await {
                let _ = kill_process(pid, Signal::TERM);
            }
            while !self.others().await.is_empty() {
                clock.sleep(POLL).await;
            }
        };
        let _ = talia_prims::clock::timeout(clock, grace, gone).await;
        self.signal_group(Signal::KILL);
        let mark = self.mark.clone();
        let _ = tokio::task::spawn_blocking(move || kill_marked(&mark)).await;
        self.exit().await;
        self.lock().take();
    }

    /// `terminal/release`. A command that has ended by itself gets what
    /// upstream's scope gives it: TERM to its group, and KILL to what is still
    /// in it after `grace`. What left the group on purpose (`setsid`: a server,
    /// `tmux`, `gpg-agent`) is not looked for. One that still runs ends whole.
    pub async fn release(&self, clock: &dyn Clock, grace: Duration) {
        if self.exit.borrow().is_none() {
            return self.end(clock, grace).await;
        }
        if self.lock().is_none() {
            return;
        }
        self.signal_group(Signal::TERM);
        let gone = async {
            while !self.in_group().await.is_empty() {
                clock.sleep(POLL).await;
            }
        };
        let _ = talia_prims::clock::timeout(clock, grace, gone).await;
        self.signal_group(Signal::KILL);
        self.lock().take();
    }

    /// Ends everything at once, without waiting for it.
    pub fn end_now(&self) {
        if self.lock().is_none() {
            return;
        }
        self.signal_group(Signal::KILL);
        self.lock().take();
        let mark = self.mark.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(move || kill_marked(&mark))),
            Err(_) => kill_marked(&mark),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only while the watching half of the script is there to keep the number.
    fn signal_group(&self, signal: Signal) {
        let held = self.lock();
        if let (Some(group), Some(_)) = (self.group, held.as_ref()) {
            let _ = kill_process_group(group, signal);
        }
    }

    /// What the command started and is still there.
    async fn others(&self) -> Vec<Pid> {
        let mark = self.mark.clone();
        let found = tokio::task::spawn_blocking(move || marked(&mark)).await;
        found.unwrap_or_default()
    }

    /// What is still in the command's group, with the mark or without.
    async fn in_group(&self) -> Vec<Pid> {
        let Some(group) = self.group else {
            return Vec::new();
        };
        let found = tokio::task::spawn_blocking(move || members(group)).await;
        found.unwrap_or_default()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.end_now();
    }
}

/// The processes that carry the mark, without the script that watches them.
/// Looks in `/proc`; where there is none, nothing is found and only the group
/// is given time to end. `kill_marked` finds the others there too.
fn marked(mark: &str) -> Vec<Pid> {
    let wanted = format!("{PROCESS_MARKER}={mark}").into_bytes();
    processes(|folder| {
        let environ = std::fs::read(folder.join("environ")).unwrap_or_default();
        environ.split(|byte| *byte == 0).any(|line| line == wanted)
    })
}

/// The living processes of a group, without the script that watches them.
/// Where there is no `/proc`, nothing is found.
fn members(group: Pid) -> Vec<Pid> {
    let group = group.as_raw_nonzero().get().to_string();
    processes(|folder| {
        let stat = std::fs::read_to_string(folder.join("stat")).unwrap_or_default();
        // After the name, which may hold anything: state, parent, group.
        let mut fields = stat.rsplit(')').next().unwrap_or("").split_whitespace();
        let state = fields.next();
        state != Some("Z") && fields.nth(1) == Some(group.as_str())
    })
}

/// Those of `/proc` that are asked for, without the watching scripts.
fn processes(wanted: impl Fn(&Path) -> bool) -> Vec<Pid> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let watches = |folder: &Path| {
        let line = std::fs::read(folder.join("cmdline")).unwrap_or_default();
        line.split(|byte| *byte == 0).nth(3) == Some(WATCH_NAME.as_bytes())
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            let folder = entry.path();
            (wanted(&folder) && !watches(&folder)).then(|| Pid::from_raw(pid))?
        })
        .collect()
}
