//! What happens to a thread's terminals when its work is done: settling closes
//! those nobody uses, and running programs keep a thread from being settled.

use std::path::PathBuf;
use std::sync::Arc;

use talia_contracts_rpc::TerminalSessionStatus;
use talia_kernel::RunningShell;
use talia_model::ThreadId;

use super::{Inner, Key, State, Terminals, is_running};
use crate::process;
use crate::subprocess::Processes;

/// The id `talia-vcs` gives the terminal of a settle script, as upstream does.
fn is_settle_script(terminal_id: &str) -> bool {
    terminal_id.starts_with("settle-")
}

/// A shell with a process, and how far its terminal was.
struct Running {
    key: Key,
    pid: i32,
    shell: Option<String>,
    mark: u64,
    /// What the last look saw.
    busy: bool,
    stop_on_settle: bool,
}

impl State {
    fn running(&self, thread_id: &str) -> Vec<Running> {
        let mine = self
            .sessions
            .iter()
            .filter(|(key, session)| key.0 == thread_id && is_running(session));
        mine.filter_map(|(key, session)| {
            Some(Running {
                key: key.clone(),
                pid: session.pid()?,
                shell: session.shell.clone(),
                mark: session.mark(),
                busy: session.running_subprocess,
                stop_on_settle: session.stop_on_settle,
            })
        })
        .collect()
    }
}

/// A look at the processes made now, not at the last poll.
async fn look() -> Option<Processes> {
    let table = tokio::task::spawn_blocking(process::table).await;
    match table.unwrap_or_else(|error| Err(std::io::Error::other(error))) {
        Ok(table) => Some(Processes::new(table)),
        Err(error) => {
            tracing::warn!(%error, "could not list processes for the terminals");
            None
        }
    }
}

impl Inner {
    /// Closes the thread's shells that run nothing and do nothing while being
    /// looked at. The caller holds the thread's lock.
    async fn close_idle_locked(
        self: &Arc<Self>,
        thread_id: &str,
        terminal_id: Option<&str>,
        expected_pid: Option<i32>,
        settling: bool,
    ) {
        let mut running = self.state().running(thread_id);
        running.retain(|r| {
            terminal_id.is_none_or(|id| r.key.1 == id)
                && expected_pid.is_none_or(|pid| r.pid == pid)
                && !(settling && is_settle_script(&r.key.1))
        });
        if running.is_empty() {
            return;
        }
        let Some(processes) = look().await else {
            return;
        };
        for shell in running {
            if processes
                .running(shell.pid, shell.shell.as_deref())
                .is_some()
            {
                continue;
            }
            let unchanged = self
                .state()
                .sessions
                .get(&shell.key)
                .is_some_and(|session| session.mark() == shell.mark);
            if unchanged && let Err(error) = self.close_one(&shell.key, false).await {
                tracing::warn!(%error, "could not close an idle terminal");
            }
        }
    }
}

impl Terminals {
    /// Closes the thread's terminals that run no command (`closeIdle`).
    pub async fn close_idle(
        &self,
        thread_id: &str,
        terminal_id: Option<&str>,
        expected_pid: Option<i32>,
    ) {
        let _thread = self.0.locks.lock(thread_id.to_owned()).await;
        self.0
            .close_idle_locked(thread_id, terminal_id, expected_pid, false)
            .await;
    }

    /// Closes what a settled thread has no further use for: the terminals
    /// that end with it, and the idle ones. Not the terminal of a settle
    /// script, which the same settlement may have opened already and whose
    /// shell is idle until the script is typed.
    pub async fn close_on_settle(&self, thread_id: &str) {
        let _thread = self.0.locks.lock(thread_id.to_owned()).await;
        for key in self.0.thread_keys(thread_id) {
            let ends = self
                .0
                .state()
                .sessions
                .get(&key)
                .is_some_and(|session| session.stop_on_settle);
            if ends
                && !is_settle_script(&key.1)
                && let Err(error) = self.0.close_one(&key, false).await
            {
                tracing::warn!(%error, "could not close a settled thread's terminal");
            }
        }
        self.0.close_idle_locked(thread_id, None, None, true).await;
    }

    /// The shells that had a command running at the last look.
    pub(crate) fn running_shells(&self) -> Vec<RunningShell> {
        let state = self.0.state();
        let busy = state
            .sessions
            .values()
            .filter(|session| is_running(session) && session.running_subprocess);
        busy.filter_map(|session| {
            Some(RunningShell {
                thread_id: ThreadId::new(session.thread_id.as_str()).ok()?,
                terminal_id: session.terminal_id.clone(),
                pid: u32::try_from(session.pid()?).ok()?,
            })
        })
        .collect()
    }

    /// Whether a program runs that should keep the thread from being settled.
    /// Terminals that end with the thread do not count.
    pub async fn has_active_subprocess(&self, thread_id: &str) -> bool {
        let mut running = self.0.state().running(thread_id);
        running.retain(|r| !r.stop_on_settle);
        if running.is_empty() {
            return false;
        }
        match look().await {
            Some(processes) => running
                .iter()
                .any(|r| processes.running(r.pid, r.shell.as_deref()).is_some()),
            None => running.iter().any(|r| r.busy),
        }
    }

    /// Whether a terminal is open that was started in one of the folders or
    /// inside one, whatever its shell does and wherever that is now.
    pub async fn is_open_in(&self, folders: &[PathBuf]) -> bool {
        use TerminalSessionStatus::{Running, Starting};
        let places: Vec<String> = {
            let state = self.0.state();
            let sessions = state.sessions.values();
            let open = sessions.filter(|it| matches!(it.status, Starting | Running));
            open.flat_map(|session| {
                let worktree = session.worktree_path.as_ref().map(ToString::to_string);
                worktree.into_iter().chain([session.cwd.clone()])
            })
            .collect()
        };
        for place in places {
            let real = tokio::fs::canonicalize(&place).await.ok();
            let names = [Some(PathBuf::from(place)), real];
            let is_in = |name: &PathBuf| folders.iter().any(|folder| name.starts_with(folder));
            if names.iter().flatten().any(is_in) {
                return true;
            }
        }
        false
    }
}
