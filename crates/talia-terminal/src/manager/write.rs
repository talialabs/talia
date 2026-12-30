//! Client input: in order, in parts when a client splits a paste, and held back
//! while a starting shell would cut a long line.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use rustix::termios::{LocalModes, tcgetattr};
use serde_json::Value;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use super::session::Key;
use super::{Inner, State, Terminals, is_running};
use crate::error::TerminalError;

const PASTE_START: &str = "\u{1b}[200~";
const PASTE_END: &str = "\u{1b}[201~";
/// A sender that went quiet for this long cannot close its bracket itself.
const PASTE_IDLE: Duration = Duration::from_secs(15);
/// A terminal nobody reads raw yet keeps this much of a line and drops the rest.
const LINE_BYTES: usize = if cfg!(target_os = "linux") {
    4095
} else {
    1023
};
/// Long enough for slow startup files; a shell without a line editor never
/// reads raw.
const RAW_WAIT: Duration = Duration::from_secs(60);
const RAW_SPACING: Duration = Duration::from_millis(250);
const RAW_QUIET: Duration = Duration::from_secs(1);
/// Ctrl+C, Ctrl+Z and Ctrl+\, each typed alone.
const STOPS: [&str; 3] = ["\u{3}", "\u{1a}", "\u{1c}"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WritePhase {
    Start,
    Continue,
    End,
    Abort,
}

/// One write of several that belong together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitWrite {
    pub phase: WritePhase,
    /// A bracketed paste, not just writes that nothing may come between.
    pub bracketed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct WriteRequest {
    pub thread_id: String,
    pub terminal_id: String,
    pub data: String,
    pub bracketed_paste: Option<WritePhase>,
    pub plain_write: Option<WritePhase>,
    /// The data is bytes, one per UTF-16 unit.
    pub binary: bool,
    /// The client's terminal answering a query of the program.
    pub reply: bool,
    /// Only while this process is the terminal's.
    pub expected_pid: Option<i32>,
}

/// Asked right before a write goes out.
pub type Authorize = Arc<dyn Fn() -> BoxFuture<'static, bool> + Send + Sync>;

#[derive(Debug)]
struct Paste {
    owner: String,
    bracketed: bool,
    finished: CancellationToken,
    last_write: Duration,
    /// The end of what was written, to find the closing bracket across writes.
    trailing: String,
}

/// A line that waits for the shell to read raw.
#[derive(Debug)]
struct Held {
    written: watch::Sender<Option<bool>>,
    cancel: CancellationToken,
}

#[derive(Debug, Default)]
enum Raw {
    #[default]
    Unknown,
    Watching(watch::Receiver<Option<bool>>),
    Reads,
}

/// What a session's process remembers of its input.
#[derive(Debug, Default)]
pub(super) struct Inputs {
    paste: Option<Paste>,
    held: Option<Arc<Held>>,
    raw: Raw,
    watched: bool,
    output: Arc<Notify>,
    gone: CancellationToken,
}

/// Frees whoever waits on a process that is gone.
pub(super) fn release(inputs: Option<Inputs>) {
    if let Some(inputs) = inputs {
        inputs.gone.cancel();
        if let Some(paste) = inputs.paste {
            paste.finished.cancel();
        }
    }
}

/// A line editor enters raw mode and then draws its prompt, so output is when
/// to look again.
pub(super) fn output_arrived(inputs: Option<&Inputs>) {
    if let Some(inputs) = inputs
        && matches!(inputs.raw, Raw::Watching(_))
    {
        inputs.output.notify_one();
    }
}

fn local_modes(device: &Path) -> Option<LocalModes> {
    use rustix::fs::{Mode, OFlags};

    // Never waits, as the state may be held.
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let terminal = rustix::fs::open(device, flags, Mode::empty()).ok()?;
    Some(tcgetattr(&terminal).ok()?.local_modes)
}

/// Whether the terminal still reads whole lines.
fn canonical(device: &Path) -> Option<bool> {
    Some(local_modes(device)?.contains(LocalModes::ICANON))
}

/// Whether one of [`STOPS`] stops the program and is no key of its own. `less`
/// and a shell's prompt get the signal too, but read key by key: they may have
/// set modes (the alternate screen, bracketed paste) that a snapshot lacks.
fn stops_program(device: &Path) -> bool {
    local_modes(device).is_some_and(|m| m.contains(LocalModes::ISIG | LocalModes::ICANON))
}

fn exceeds_line(data: &str) -> bool {
    data.len() > LINE_BYTES && data.split(['\r', '\n']).any(|line| line.len() > LINE_BYTES)
}

fn bytes(data: &str, binary: bool) -> Vec<u8> {
    if binary {
        // Node's `latin1`: the low byte of each unit.
        data.encode_utf16().map(|unit| unit as u8).collect()
    } else {
        data.as_bytes().to_vec()
    }
}

/// The last `bytes` of a text, whole characters.
fn tail(text: &str, bytes: usize) -> String {
    let mut start = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// Lets later input through once a held line was written or has failed.
struct Hold {
    inner: Arc<Inner>,
    key: Key,
    line: Arc<Held>,
    written: bool,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self.inner.state();
        if let Some(inputs) = state.inputs.get_mut(&self.key)
            && inputs
                .held
                .as_ref()
                .is_some_and(|held| Arc::ptr_eq(held, &self.line))
        {
            inputs.held = None;
        }
        self.line.written.send_replace(Some(self.written));
    }
}

/// One write on its way, and the process it is for.
struct Write {
    inner: Arc<Inner>,
    key: Key,
    epoch: u64,
    pid: i32,
}

impl Write {
    fn failed(&self, cause: &str) -> TerminalError {
        TerminalError::Write {
            thread_id: self.key.0.clone(),
            terminal_id: self.key.1.clone(),
            pid: self.pid,
            cause: Value::String(cause.to_owned()),
        }
    }

    fn not_running(&self) -> TerminalError {
        TerminalError::NotRunning {
            thread_id: self.key.0.clone(),
            terminal_id: self.key.1.clone(),
        }
    }

    fn same_process(&self, state: &State) -> bool {
        let session = state.sessions.get(&self.key);
        session.is_some_and(|s| s.epoch == self.epoch && is_running(s))
    }

    fn send(&self, state: &mut State, data: &str, binary: bool) -> Result<(), TerminalError> {
        let Some(session) = state.sessions.get_mut(&self.key) else {
            return Err(self.not_running());
        };
        session.input_count += 1;
        let Some(process) = &session.process else {
            return Err(self.not_running());
        };
        process
            .write(bytes(data, binary))
            .map_err(|error| self.failed(&error.to_string()))
    }

    /// Watches until the shell reads raw, or gives up.
    fn watch_raw(&self, inputs: &mut Inputs, device: PathBuf) -> watch::Receiver<Option<bool>> {
        let (ready, watching) = watch::channel(None);
        inputs.raw = Raw::Watching(watching.clone());
        inputs.watched = true;
        let output = Arc::clone(&inputs.output);
        let gone = inputs.gone.clone();
        let inner = Arc::clone(&self.inner);
        let key = self.key.clone();
        self.inner.tasks.spawn(async move {
            let clock = Arc::clone(&inner.env.clock);
            let watch = async {
                loop {
                    let device = device.clone();
                    let answer = tokio::task::spawn_blocking(move || canonical(&device)).await;
                    if answer.ok().flatten() != Some(true) {
                        return;
                    }
                    tokio::select! {
                        () = output.notified() => {}
                        () = clock.sleep(RAW_QUIET) => {}
                    }
                    clock.sleep(RAW_SPACING).await;
                }
            };
            let reads = tokio::select! {
                () = gone.cancelled() => true,
                done = talia_prims::clock::timeout(&*clock, RAW_WAIT, watch) => done.is_some(),
            };
            if let Some(inputs) = inner.state().inputs.get_mut(&key)
                && !gone.is_cancelled()
            {
                // A write that gave up leaves the next long one to look again.
                inputs.raw = if reads { Raw::Reads } else { Raw::Unknown };
            }
            ready.send_replace(Some(reads));
        });
        watching
    }

    /// Waits for held lines before this one, then holds this one if the shell
    /// would cut it.
    async fn wait_for_shell(
        &self,
        data: &str,
        starts_split: bool,
    ) -> Result<Option<Option<Hold>>, TerminalError> {
        // Ctrl+C or Ctrl+D cancels the held line and reaches the shell at once.
        if data.contains(['\u{3}', '\u{4}']) {
            let mut state = self.inner.state();
            let inputs = state.inputs.get_mut(&self.key);
            if let Some(held) = inputs.and_then(|inputs| inputs.held.take()) {
                held.written.send_replace(Some(false));
                held.cancel.cancel();
            }
        }
        loop {
            let held = {
                let state = self.inner.state();
                state.inputs.get(&self.key).and_then(|i| i.held.clone())
            };
            let Some(held) = held else {
                break;
            };
            let mut written = held.written.subscribe();
            let written = written.wait_for(Option::is_some).await;
            let written = written.map(|written| *written == Some(true));
            if !self.same_process(&self.inner.state()) {
                return Err(self.not_running());
            }
            if !written.unwrap_or(false) {
                return Ok(None);
            }
        }

        let overlong = exceeds_line(data);
        let (mut raw, hold) = {
            let mut state = self.inner.state();
            let device = state
                .sessions
                .get(&self.key)
                .and_then(|s| s.process.as_ref())
                .and_then(|p| p.device().map(Path::to_owned));
            let inputs = state.inputs.entry(self.key.clone()).or_default();
            let raw = match (&inputs.raw, device) {
                (Raw::Reads, _) | (_, None) => None,
                (Raw::Watching(watching), _) => Some(watching.clone()),
                (Raw::Unknown, Some(device)) => {
                    (overlong || !inputs.watched).then(|| self.watch_raw(inputs, device))
                }
            };
            let Some(raw) = raw.filter(|_| overlong) else {
                return Ok(Some(None));
            };
            // The first part of a split write stays cancellable even if it ends
            // a line.
            let hold = (!data.ends_with(['\r', '\n']) || starts_split).then(|| {
                let line = Arc::new(Held {
                    written: watch::Sender::new(None),
                    cancel: CancellationToken::new(),
                });
                inputs.held = Some(Arc::clone(&line));
                Hold {
                    inner: Arc::clone(&self.inner),
                    key: self.key.clone(),
                    line,
                    written: false,
                }
            });
            (raw, hold)
        };
        let cancel = hold.as_ref().map(|hold| hold.line.cancel.clone());
        let cancel = cancel.unwrap_or_default();
        let ready = tokio::select! {
            () = cancel.cancelled() => {
                return Err(self.failed("Input cancelled before the shell was ready"));
            }
            ready = raw.wait_for(Option::is_some) => ready.is_ok_and(|ready| *ready == Some(true)),
        };
        if !self.same_process(&self.inner.state()) {
            return Err(self.not_running());
        }
        if !ready {
            return Err(self.failed("The shell reads whole lines and would cut this input"));
        }
        Ok(Some(hold))
    }

    /// Closes the bracket of a paste whose sender went quiet, before queued
    /// input follows it.
    fn watch_paste(&self, finished: CancellationToken) {
        let write = Write {
            inner: Arc::clone(&self.inner),
            key: self.key.clone(),
            epoch: self.epoch,
            pid: self.pid,
        };
        self.inner.tasks.spawn(async move {
            let clock = Arc::clone(&write.inner.env.clock);
            loop {
                let remaining = {
                    let mut state = write.inner.state();
                    let paste = state.inputs.get(&write.key).and_then(|i| i.paste.as_ref());
                    let Some(paste) = paste.filter(|_| !finished.is_cancelled()) else {
                        return;
                    };
                    let due = paste.last_write + PASTE_IDLE;
                    let remaining = due.saturating_sub(clock.monotonic());
                    if remaining.is_zero() {
                        if paste.bracketed
                            && let Err(error) = write.send(&mut state, PASTE_END, false)
                        {
                            tracing::warn!(%error, "could not close an idle paste");
                        }
                        if let Some(inputs) = state.inputs.get_mut(&write.key) {
                            inputs.paste = None;
                        }
                        finished.cancel();
                        return;
                    }
                    remaining
                };
                tokio::select! {
                    () = finished.cancelled() => return,
                    () = clock.sleep(remaining) => {}
                }
            }
        });
    }
}

impl Terminals {
    /// Sends input to a terminal's program. `false` when `authorize` refused.
    pub async fn write(
        &self,
        request: WriteRequest,
        viewer: Option<&str>,
        authorize: Option<Authorize>,
    ) -> Result<bool, TerminalError> {
        let inner = &self.0;
        let key = (request.thread_id.clone(), request.terminal_id.clone());
        let phase = request.bracketed_paste.or(request.plain_write);
        let bracketed = request.bracketed_paste.is_some();
        let write = {
            let mut state = inner.state();
            let Some(session) = state.sessions.get(&key) else {
                return Err(match request.expected_pid {
                    Some(_) => TerminalError::ProcessChanged,
                    None => TerminalError::SessionLookup {
                        thread_id: key.0,
                        terminal_id: key.1,
                    },
                });
            };
            let running = is_running(session);
            if let Some(expected) = request.expected_pid
                && (session.pid() != Some(expected) || !running)
            {
                return Err(TerminalError::ProcessChanged);
            }
            let Some(pid) = session.pid().filter(|_| running) else {
                if session.status == talia_contracts_rpc::TerminalSessionStatus::Exited {
                    return Ok(true);
                }
                return Err(TerminalError::NotRunning {
                    thread_id: key.0,
                    terminal_id: key.1,
                });
            };
            let epoch = session.epoch;
            if request.reply && !state.accepts_query_reply(&key, viewer) {
                return Ok(true);
            }
            // Every viewer's terminal answers the queries it was handed, so any
            // write retires them: one that missed them must not answer again.
            let delivered = viewer.and_then(|id| state.viewer(&key, id)?.delivered.clone());
            if let (Some(delivered), Some(session)) = (delivered, state.sessions.get_mut(&key))
                && delivered
                    .generation
                    .as_ref()
                    .is_none_or(|g| *g == session.generation)
            {
                session
                    .omitted
                    .retain(|(sequence, _)| *sequence > delivered.sequence);
            }
            Write {
                inner: Arc::clone(inner),
                key,
                epoch,
                pid,
            }
        };

        if phase.is_some()
            && (viewer.is_none()
                || request.binary
                || request.reply
                || (bracketed && request.plain_write.is_some()))
        {
            return Err(write.failed("Invalid split terminal write"));
        }
        if let Some(phase @ (WritePhase::Continue | WritePhase::End | WritePhase::Abort)) = phase {
            let now = inner.env.clock.monotonic();
            let mut state = inner.state();
            let inputs = state.inputs.get_mut(&write.key);
            let paste = inputs
                .and_then(|inputs| inputs.paste.as_mut())
                .filter(|p| Some(p.owner.as_str()) == viewer && p.bracketed == bracketed);
            let Some(paste) = paste else {
                if phase == WritePhase::Abort {
                    return Ok(true);
                }
                return Err(write.failed("Split terminal write is no longer active"));
            };
            if bracketed
                && phase == WritePhase::End
                && !format!("{}{}", paste.trailing, request.data).ends_with(PASTE_END)
            {
                return Err(write.failed("Missing end of bracketed paste"));
            }
            paste.last_write = now;
            if phase == WritePhase::Continue {
                let joined = format!("{}{}", paste.trailing, request.data);
                paste.trailing = tail(&joined, PASTE_END.len() - 1);
                write.send(&mut state, &request.data, false)?;
                return Ok(true);
            }
            if phase != WritePhase::Abort || bracketed {
                let data = if phase == WritePhase::Abort {
                    PASTE_END
                } else {
                    &request.data
                };
                write.send(&mut state, data, false)?;
            }
            let inputs = state.inputs.get_mut(&write.key);
            if let Some(paste) = inputs.and_then(|inputs| inputs.paste.take()) {
                paste.finished.cancel();
            }
            return Ok(true);
        }

        let mut hold = None;
        if !request.reply {
            let starts = phase == Some(WritePhase::Start);
            match write.wait_for_shell(&request.data, starts).await? {
                Some(held) => hold = held,
                // Typed after a line that failed: dropped with it.
                None => return Ok(true),
            }
        }

        // A write that waits for a paste belongs to the same process even if
        // its session restarts.
        let mut authorized = false;
        loop {
            let paste = {
                let mut state = inner.state();
                let inputs = state.inputs.get(&write.key);
                match inputs.and_then(|inputs| inputs.paste.as_ref()) {
                    Some(paste) => {
                        if phase == Some(WritePhase::Start) && Some(paste.owner.as_str()) == viewer
                        {
                            return Err(write.failed("Split terminal write already active"));
                        }
                        Some(paste.finished.clone())
                    }
                    None if authorize.is_none() || authorized => {
                        if authorized && !write.same_process(&state) {
                            return Err(TerminalError::ProcessChanged);
                        }
                        if hold.as_ref().is_some_and(|h| h.line.cancel.is_cancelled()) {
                            return Err(write.failed("Input cancelled before the shell was ready"));
                        }
                        let split = viewer.filter(|_| phase == Some(WritePhase::Start));
                        if split.is_some() && bracketed && !request.data.starts_with(PASTE_START) {
                            return Err(write.failed("Missing start of bracketed paste"));
                        }
                        // Read before the write, which can end the program.
                        let stopping = viewer.filter(|_| {
                            let session = state.sessions.get(&write.key);
                            let process = session.and_then(|s| s.process.as_ref());
                            STOPS.contains(&&*request.data)
                                && process.and_then(|p| p.device()).is_some_and(stops_program)
                        });
                        write.send(&mut state, &request.data, request.binary)?;
                        if let Some(viewer) = stopping {
                            state.skip_ahead(&write.key, viewer);
                        }
                        if let Some(owner) = split {
                            let finished = CancellationToken::new();
                            let inputs = state.inputs.entry(write.key.clone()).or_default();
                            inputs.paste = Some(Paste {
                                owner: owner.to_owned(),
                                bracketed,
                                finished: finished.clone(),
                                last_write: inner.env.clock.monotonic(),
                                trailing: tail(&request.data, PASTE_END.len() - 1),
                            });
                            write.watch_paste(finished);
                        }
                        break;
                    }
                    None => None,
                }
            };
            match (paste, &authorize) {
                (Some(finished), _) => {
                    finished.cancelled().await;
                    authorized = false;
                    if !write.same_process(&inner.state()) {
                        return Err(write.not_running());
                    }
                }
                (None, Some(authorize)) => {
                    if !authorize().await {
                        return Ok(false);
                    }
                    authorized = true;
                }
                (None, None) => {}
            }
        }
        if let Some(mut hold) = hold {
            hold.written = true;
        }
        Ok(true)
    }
}
