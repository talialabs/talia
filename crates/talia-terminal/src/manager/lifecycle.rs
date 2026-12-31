//! Opening, starting, ending, clearing and closing terminals.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;

use talia_agent_scope::{AgentScopes, Launch};
use talia_contracts::{NonBlankString, lit};
use talia_contracts_rpc as wire;
use talia_contracts_rpc::TerminalSessionSnapshot;
use talia_contracts_rpc::{TerminalAttachStreamEvent as Event, TerminalSessionStatus as Status};
use talia_prims::meter;
use tokio::runtime::Handle;

use super::session::{CLIENT_BUFFER_BYTES, Deltas, Key, Session, activity};
use super::{DEFAULT_COLS, DEFAULT_ROWS, Inner, State, Terminals, detached, write};
use crate::error::TerminalError;
use crate::process::terminate;
use crate::pty::{self, Events, PtyEvent, PtyProcess};
use crate::sanitize::{Pending, sanitize, unfinished_replay};
use crate::shell::{self, Environment, EnvironmentInput, Shell};
use crate::subprocess::OwnWork;

/// Sessions without a process that are still remembered.
const MAX_INACTIVE: usize = 128;

#[derive(Clone, Debug, Default)]
pub struct OpenRequest {
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    /// `None` keeps what the session has.
    pub worktree_path: Option<Option<NonBlankString>>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub env: BTreeMap<String, String>,
    /// Variables of the server the shell must not get.
    pub unset_env: BTreeSet<String>,
    pub stop_on_settle: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct CloseRequest {
    pub thread_id: String,
    /// Without one, every terminal of the thread.
    pub terminal_id: Option<String>,
    /// Only while this process is the terminal's.
    pub expected_pid: Option<i32>,
    pub delete_history: bool,
}

/// What `start` needs to run a shell, away from the async workers.
struct ShellStart {
    base: Environment,
    runtime: BTreeMap<String, String>,
    unset: BTreeSet<String>,
    home: std::path::PathBuf,
    data_dir: Option<std::path::PathBuf>,
    thread_id: String,
    version: String,
    browser: Option<std::path::PathBuf>,
    cwd: std::path::PathBuf,
    cols: u16,
    rows: u16,
    scopes: AgentScopes,
    /// Where systemd is asked from.
    workers: Handle,
}

impl ShellStart {
    /// Tries the shells in order until one starts.
    fn run(self) -> Result<(PtyProcess, Events, String), String> {
        let own = |name: &str| {
            self.base
                .get(std::ffi::OsStr::new(name))
                .map(|value| value.to_string_lossy().into_owned())
        };
        let configured = self.runtime.get("T3CODE_TERMINAL_SHELL").cloned();
        let configured = configured.or_else(|| own("T3CODE_TERMINAL_SHELL"));
        let candidates = shell::candidates(configured.as_deref(), own("SHELL").as_deref());
        let mut env = shell::environment(EnvironmentInput {
            base: &self.base,
            runtime: &self.runtime,
            unset: &self.unset,
            home: &self.home,
            thread_id: &self.thread_id,
            server_version: &self.version,
            browser: self.browser.as_deref(),
        });
        if let Some(data) = &self.data_dir {
            let managed = talia_acp_registry::installed::directories(data);
            shell::append_path(&mut env, &managed);
        }
        for candidate in &candidates {
            let Some(program) = shell::find(&candidate.command, &self.cwd, &env) else {
                continue;
            };
            let args: Vec<String> = candidate.args.iter().map(ToString::to_string).collect();
            let launched = program.to_str().map(|program| {
                // It ends with the last process in it. What a closed terminal
                // may leave, such as a daemon, is the same as without a scope.
                self.workers.block_on(self.scopes.wrap(Launch {
                    command: program,
                    args: &args,
                    name: "terminal",
                    thread: None,
                    env: &env,
                    survives_restart: true,
                    shared: false,
                }))
            });
            let (program, args) = match launched {
                Some(launched) => (launched.command.into(), launched.args),
                None => (program, args),
            };
            let spawned = pty::spawn(pty::Command {
                program: &program,
                args: &args,
                cwd: &self.cwd,
                env: &env,
                cols: self.cols,
                rows: self.rows,
            });
            match spawned {
                Ok((process, events)) => return Ok((process, events, candidate.command.clone())),
                Err(error) if retryable(&error) => {}
                Err(error) => {
                    return Err(format!(
                        "Failed to spawn PTY process '{}' with portable-pty. {error}",
                        candidate.command
                    ));
                }
            }
        }
        let tried: Vec<String> = candidates.iter().map(Shell::label).collect();
        Err(format!(
            "Failed to spawn PTY process with terminal-manager. Tried shells: {}.",
            tried.join(", ")
        ))
    }
}

/// Whether another shell may start where this one did not.
fn retryable(error: &io::Error) -> bool {
    let message = error.to_string().to_lowercase();
    error.kind() == io::ErrorKind::NotFound
        || ["posix_spawnp failed", "enoent", "not found", "no such file"]
            .iter()
            .any(|part| message.contains(part))
}

async fn check_folder(cwd: &str) -> Result<(), TerminalError> {
    let cwd = cwd.to_owned();
    match tokio::fs::metadata(&cwd).await {
        Ok(found) if found.is_dir() => Ok(()),
        Ok(_) => Err(TerminalError::CwdNotDirectory { cwd }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(TerminalError::CwdNotFound { cwd })
        }
        Err(cause) => Err(TerminalError::CwdStat { cwd, cause }),
    }
}

fn output(key: &Key, sequence: u64, data: String) -> Event {
    Event::Output(wire::TerminalAttachStreamEventOutput {
        thread_id: key.0.clone(),
        terminal_id: key.1.clone(),
        sequence: Some(Some(sequence)),
        r#type: lit::Output,
        data,
    })
}

impl Inner {
    /// Opens or reconfigures a terminal. The caller holds the thread's lock.
    pub(super) async fn open(
        self: &Arc<Self>,
        mut request: OpenRequest,
    ) -> Result<(), TerminalError> {
        let key = (request.thread_id.clone(), request.terminal_id.clone());
        // Until the shell runs: from then on whoever would remove the folder
        // sees the terminal.
        let _lease = match &self.leases {
            Some(leases) => {
                let worktree = request.worktree_path.as_ref().and_then(Option::as_ref);
                let folder = worktree.map_or(request.cwd.as_str(), |worktree| worktree.as_str());
                let leasing = leases.open_terminal(folder);
                let leased = self.stop.run_until_cancelled(leasing).await;
                // The server stops, and that waits for this.
                let (thread_id, terminal_id) = key.clone();
                Some(leased.ok_or(TerminalError::SessionLookup {
                    thread_id,
                    terminal_id,
                })?)
            }
            None => None,
        };
        check_folder(&request.cwd).await?;
        if let Some((cols, rows)) = self.state().shared_grid(&key) {
            request.cols = Some(cols);
            request.rows = Some(rows);
        }

        let fresh = !self.state().sessions.contains_key(&key);
        if fresh {
            let history = self.load_history(&key).await?;
            let cols = request.cols.unwrap_or(DEFAULT_COLS);
            let rows = request.rows.unwrap_or(DEFAULT_ROWS);
            {
                let mut state = self.state();
                let generation = self.generation(&mut state);
                let session = Session {
                    thread_id: key.0.clone(),
                    terminal_id: key.1.clone(),
                    cwd: request.cwd,
                    worktree_path: request.worktree_path.flatten(),
                    status: Status::Starting,
                    process: None,
                    epoch: 0,
                    shell: None,
                    history,
                    pending: Pending::default(),
                    generation,
                    deltas: Deltas::default(),
                    omitted: std::collections::VecDeque::new(),
                    exit_code: None,
                    exit_signal: None,
                    updated_at: self.now(),
                    sequence: 0,
                    input_count: 0,
                    cols,
                    rows,
                    running_subprocess: false,
                    running_command: None,
                    last_command_exit_code: None,
                    quiet: None,
                    own_work: OwnWork::default(),
                    written: None,
                    runtime_env: request.env,
                    unset_env: request.unset_env,
                    stop_on_settle: request.stop_on_settle.unwrap_or(false),
                    startup_error: None,
                };
                state.closed.remove(&key);
                state.sessions.insert(key.clone(), session);
            }
            self.start(&key, cols, rows).await;
            return Ok(());
        }

        let (cols, rows, restart) = {
            let mut state = self.state();
            let generation = self.generation(&mut state);
            let Some(session) = state.sessions.get_mut(&key) else {
                return Ok(());
            };
            if let Some(stop) = request.stop_on_settle {
                session.stop_on_settle = stop;
            }
            let cols = request.cols.unwrap_or(session.cols);
            let rows = request.rows.unwrap_or(session.rows);
            let worktree = match request.worktree_path {
                Some(path) => path,
                None => session.worktree_path.clone(),
            };
            let changed = session.cwd != request.cwd
                || session.runtime_env != request.env
                || session.unset_env != request.unset_env
                || session.worktree_path != worktree;
            let ended = matches!(session.status, Status::Exited | Status::Error);
            if changed {
                self.stop(&mut state, &key);
            }
            let Some(session) = state.sessions.get_mut(&key) else {
                return Ok(());
            };
            if changed || ended {
                session.cwd = request.cwd;
                session.worktree_path = worktree;
                session.runtime_env = request.env;
                session.unset_env = request.unset_env;
                session.history.clear();
                session.pending.clear();
                session.reset_generation(generation);
            }
            let restart = session.process.is_none();
            if changed || ended {
                self.persist_now(&mut state, &key);
            }
            (cols, rows, restart)
        };
        if restart {
            self.start(&key, cols, rows).await;
        } else {
            self.resize_to(&mut self.state(), &key, cols, rows)?;
        }
        Ok(())
    }

    /// Runs a new shell for the session.
    async fn start(self: &Arc<Self>, key: &Key, cols: u16, rows: u16) {
        let spec = {
            let mut state = self.state();
            self.stop(&mut state, key);
            let now = self.now();
            let Some(session) = state.sessions.get_mut(key) else {
                return;
            };
            session.status = Status::Starting;
            session.startup_error = None;
            session.shell = None;
            session.cols = cols;
            session.rows = rows;
            session.exit_code = None;
            session.exit_signal = None;
            session.running_subprocess = false;
            session.running_command = None;
            session.last_command_exit_code = None;
            session.quiet = None;
            session.own_work = OwnWork::default();
            session.updated_at = now;
            ShellStart {
                base: self.config.base_env.clone(),
                runtime: session.runtime_env.clone(),
                unset: session.unset_env.clone(),
                home: self.config.home.clone(),
                data_dir: self.config.data_dir.clone(),
                thread_id: key.0.clone(),
                version: self.config.server_version.clone(),
                browser: self.config.browser.clone(),
                cwd: session.cwd.clone().into(),
                cols,
                rows,
                scopes: self.config.scopes.clone(),
                workers: self.runtime.clone(),
            }
        };
        // Upstream has no other value here: it has no restart of its own.
        meter::count(&meter::TERMINAL_SESSIONS, &[("lifecycle", "started")]);
        let refused = match &self.config.worktrees.0 {
            Some(worktrees) => worktrees.unfinished(&spec.cwd).await,
            None => None,
        };
        // Told as a shell that did not start, which shows its message.
        let started = match refused {
            Some(why) => Err(why),
            None => tokio::task::spawn_blocking(move || spec.run())
                .await
                .unwrap_or_else(|error| Err(error.to_string())),
        };

        let mut state = self.state();
        let epoch = state.next_id();
        let generation = self.generation(&mut state);
        let now = self.now();
        state.inputs.remove(key);
        let Some(session) = state.sessions.get_mut(key) else {
            return;
        };
        session.epoch = epoch;
        if state.stopping {
            if let Ok((process, _, _)) = started {
                self.end(Arc::new(process));
            }
            return;
        }
        let Some(session) = state.sessions.get_mut(key) else {
            return;
        };
        let failure = match started {
            Ok((process, events, shell)) => {
                let process = Arc::new(process);
                session.process = Some(Arc::clone(&process));
                session.shell = Some(shell);
                session.status = Status::Running;
                let sequence = session.advance(now.clone());
                session.reset_generation(generation.clone());
                let snapshot = session.snapshot(false);
                state.publish(
                    key,
                    &Event::Snapshot(Box::new(wire::TerminalAttachStreamEventSnapshot {
                        r#type: lit::Snapshot,
                        snapshot,
                    })),
                );
                state.metadata_changed(key);
                tracing::debug!(sequence, "terminal started");
                self.poll(&mut state);
                // Under the lock: output waits until `started` went out.
                let inner = Arc::downgrade(self);
                let key_of_events = key.clone();
                let delivered = events.start(move |event| {
                    let Some(inner) = inner.upgrade() else {
                        return;
                    };
                    match event {
                        PtyEvent::Output(data) => inner.on_output(&key_of_events, epoch, data),
                        PtyEvent::Exit { code, signal } => {
                            inner.on_exit(&key_of_events, epoch, code, signal);
                        }
                    }
                });
                let Err(error) = delivered else {
                    return;
                };
                self.stop(&mut state, key);
                format!("Failed to read the terminal: {error}")
            }
            Err(message) => message,
        };
        tracing::error!(
            thread = key.0,
            terminal = key.1,
            failure,
            "failed to start terminal"
        );
        let Some(session) = state.sessions.get_mut(key) else {
            return;
        };
        session.status = Status::Error;
        session.startup_error = Some(failure.clone());
        session.process = None;
        let sequence = session.advance(now);
        session.reset_generation(generation);
        self.evict(&mut state);
        state.publish(
            key,
            &Event::Error(wire::TerminalAttachStreamEventError {
                thread_id: key.0.clone(),
                terminal_id: key.1.clone(),
                sequence: Some(Some(sequence)),
                r#type: lit::Error,
                message: failure,
            }),
        );
        state.metadata_changed(key);
    }

    /// Takes the session's process away and ends it in the background.
    pub(super) fn stop(self: &Arc<Self>, state: &mut State, key: &Key) {
        let Some(session) = state.sessions.get_mut(key) else {
            return;
        };
        let Some(process) = session.process.take() else {
            return;
        };
        session.status = Status::Exited;
        session.running_subprocess = false;
        session.running_command = None;
        session.last_command_exit_code = None;
        session.pending.clear();
        session.omitted.clear();
        session.updated_at = self.now();
        self.persist(state, key);
        write::release(state.inputs.remove(key));
        self.end(process);
    }

    fn end(&self, process: Arc<PtyProcess>) {
        let clock = Arc::clone(&self.env.clock);
        let grace = self.config.kill_grace;
        let ending = async move { terminate(&process, &clock, grace).await };
        self.tasks.spawn_on(ending, &self.runtime);
    }

    fn on_output(self: &Arc<Self>, key: &Key, epoch: u64, data: String) {
        let mut state = self.state();
        let now = self.now();
        let limit = self.config.history_byte_limit.min(CLIENT_BUFFER_BYTES);
        let Some(session) = state.sessions.get_mut(key) else {
            return;
        };
        if session.epoch != epoch || session.process.is_none() {
            return;
        }
        let mut omitted = Vec::new();
        let mut finished = None;
        let visible = sanitize(
            &mut session.pending,
            &data,
            Some(&mut omitted),
            &mut finished,
        );
        session.history.append(&visible);
        let sequence = session.advance(now.clone());
        if !omitted.is_empty() {
            session.record_omitted(sequence, omitted.concat());
        }
        let pending = !session.pending.is_empty();
        let kept = !visible.is_empty();
        session.deltas.record(sequence, visible, pending, limit);
        let changed = finished.filter(|code| *code != session.last_command_exit_code);
        let activity = changed.map(|code| {
            session.last_command_exit_code = code;
            let sequence = session.advance(now);
            activity(key, sequence, session, None)
        });
        if kept {
            self.persist(&mut state, key);
        }
        write::output_arrived(state.inputs.get(key));
        state.publish(key, &output(key, sequence, data));
        if let Some(activity) = activity {
            state.publish(key, &activity);
            state.metadata_changed(key);
        }
    }

    fn on_exit(self: &Arc<Self>, key: &Key, epoch: u64, code: i32, signal: i32) {
        let mut state = self.state();
        let now = self.now();
        let Some(session) = state.sessions.get_mut(key) else {
            return;
        };
        if session.epoch != epoch || session.process.take().is_none() {
            return;
        }
        session.status = Status::Exited;
        session.running_subprocess = false;
        session.running_command = None;
        session.last_command_exit_code = None;
        session.pending.clear();
        session.omitted.clear();
        session.exit_code = Some(code.into());
        session.exit_signal = Some(signal.into());
        let sequence = session.advance(now);
        self.persist(&mut state, key);
        write::release(state.inputs.remove(key));
        state.publish(
            key,
            &Event::Exited(wire::TerminalAttachStreamEventExited {
                thread_id: key.0.clone(),
                terminal_id: key.1.clone(),
                sequence: Some(Some(sequence)),
                r#type: lit::Exited,
                exit_code: Some(code.into()),
                exit_signal: Some(signal.into()),
            }),
        );
        state.metadata_changed(key);
        self.evict(&mut state);
    }

    /// Forgets the oldest sessions without a process when there are too many.
    fn evict(&self, state: &mut State) {
        let mut inactive: Vec<(&str, &Key)> = state
            .sessions
            .iter()
            .filter(|(_, s)| matches!(s.status, Status::Exited | Status::Error))
            .map(|(key, s)| (s.updated_at.as_str(), key))
            .collect();
        let Some(extra) = inactive.len().checked_sub(MAX_INACTIVE) else {
            return;
        };
        inactive.sort();
        let evicted: Vec<Key> = inactive[..extra]
            .iter()
            .map(|(_, k)| (*k).clone())
            .collect();
        for key in evicted {
            self.retire(state, &key);
        }
    }

    /// Removes a session, remembering that its id was closed.
    fn retire(&self, state: &mut State, key: &Key) -> Option<Session> {
        let session = state.sessions.remove(key)?;
        state.leave_history(key, &session);
        state.closed.insert(key.clone());
        state.metadata_removed(key);
        Some(session)
    }

    /// The caller holds the thread's lock.
    pub(super) async fn close_one(
        self: &Arc<Self>,
        key: &Key,
        delete_history: bool,
    ) -> Result<(), TerminalError> {
        {
            let mut state = self.state();
            self.stop(&mut state, key);
            self.persist_now(&mut state, key);
        }
        self.flush_history(key).await;
        {
            let mut state = self.state();
            state.closed.insert(key.clone());
            let now = self.now();
            if let Some(mut session) = self.retire(&mut state, key) {
                let sequence = session.advance(now);
                state.publish(
                    key,
                    &Event::Closed(wire::TerminalAttachStreamEventClosed {
                        thread_id: key.0.clone(),
                        terminal_id: key.1.clone(),
                        sequence: Some(Some(sequence)),
                        r#type: lit::Closed,
                    }),
                );
            }
        }
        if delete_history {
            self.delete_history(key).await;
        }
        Ok(())
    }

    pub(super) fn thread_keys(&self, thread_id: &str) -> Vec<Key> {
        let state = self.state();
        let keys = state.sessions.keys();
        keys.filter(|key| key.0 == thread_id).cloned().collect()
    }
}

impl Terminals {
    /// Starts a terminal, or reconfigures the one of that id.
    pub async fn open(
        &self,
        request: OpenRequest,
    ) -> Result<TerminalSessionSnapshot, TerminalError> {
        let inner = Arc::clone(&self.0);
        detached(&self.0.tasks, async move {
            let _thread = inner.locks.lock(request.thread_id.clone()).await;
            let key = (request.thread_id.clone(), request.terminal_id.clone());
            inner.open(request).await?;
            let state = inner.state();
            let session = state.require(&key)?;
            Ok(session.snapshot(false))
        })
        .await
    }

    /// Empties a terminal's scrollback.
    pub async fn clear(&self, thread_id: &str, terminal_id: &str) -> Result<(), TerminalError> {
        let inner = &self.0;
        let _thread = inner.locks.lock(thread_id.to_owned()).await;
        let key = (thread_id.to_owned(), terminal_id.to_owned());
        let mut state = inner.state();
        let generation = inner.generation(&mut state);
        state.require(&key)?;
        let now = inner.now();
        let Some(session) = state.sessions.get_mut(&key) else {
            return Ok(());
        };
        // Controls inside an unfinished CSI ran before the clear.
        if session.pending.as_str().starts_with("\u{1b}[") {
            let rest = session.pending.as_str().chars().filter(|c| *c > '\u{f}');
            let rest = rest.collect();
            session.pending.set(rest);
        }
        session.history.clear();
        let sequence = session.advance(now);
        session.reset_generation(generation);
        let replay = unfinished_replay(&session.pending);
        inner.persist_now(&mut state, &key);
        state.publish(
            &key,
            &Event::Cleared(wire::TerminalAttachStreamEventCleared {
                thread_id: key.0.clone(),
                terminal_id: key.1.clone(),
                sequence: Some(Some(sequence)),
                r#type: lit::Cleared,
                pending_control_sequence: Some(replay).filter(|replay| !replay.is_empty()),
            }),
        );
        Ok(())
    }

    /// Ends a terminal, or all of a thread's.
    pub async fn close(&self, request: CloseRequest) -> Result<(), TerminalError> {
        let inner = Arc::clone(&self.0);
        detached(&self.0.tasks, async move { inner.close(request).await }).await
    }

    /// Ends every process, and waits until they are gone and histories are
    /// written.
    pub async fn shutdown(&self) {
        let processes: Vec<Arc<PtyProcess>> = {
            let mut state = self.0.state();
            state.stopping = true;
            self.0.stop.cancel();
            state.listeners.clear();
            state
                .inputs
                .drain()
                .for_each(|(_, i)| write::release(Some(i)));
            let sessions = state.sessions.values_mut();
            sessions.filter_map(|s| s.process.take()).collect()
        };
        for process in processes {
            self.0.end(process);
        }
        self.0.flush_all().await;
        self.0.tasks.close();
        self.0.tasks.wait().await;
    }
}

impl Inner {
    async fn close(self: &Arc<Self>, request: CloseRequest) -> Result<(), TerminalError> {
        let inner = self;
        let _thread = inner.locks.lock(request.thread_id.clone()).await;
        if let Some(terminal_id) = request.terminal_id {
            let key = (request.thread_id, terminal_id);
            if let Some(expected) = request.expected_pid {
                let pid = inner.state().sessions.get(&key).and_then(Session::pid);
                if pid != Some(expected) {
                    return Ok(());
                }
            }
            return inner.close_one(&key, request.delete_history).await;
        }
        for key in inner.thread_keys(&request.thread_id) {
            inner.close_one(&key, false).await?;
        }
        if request.delete_history {
            inner.delete_thread_history(&request.thread_id).await;
        }
        Ok(())
    }
}

impl State {
    pub(super) fn require(&self, key: &Key) -> Result<&Session, TerminalError> {
        self.sessions
            .get(key)
            .ok_or_else(|| TerminalError::SessionLookup {
                thread_id: key.0.clone(),
                terminal_id: key.1.clone(),
            })
    }
}
