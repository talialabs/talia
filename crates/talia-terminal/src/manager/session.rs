//! One terminal: what clients are told of it and what it remembers to bring
//! them up to date (`TerminalSessionState` in upstream's `Manager.ts`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use talia_contracts::{NonBlankString, lit};
use talia_contracts_rpc::{
    TerminalAttachStreamEvent, TerminalAttachStreamEventActivity, TerminalSessionSnapshot,
    TerminalSessionStatus, TerminalSummary,
};
use talia_prims::js::utf16_len;

use crate::history::History;
use crate::label::label;
use crate::pty::PtyProcess;
use crate::sanitize::{Pending, snapshot_history};

/// `(threadId, terminalId)`.
pub type Key = (String, String);

const MAX_OUTPUT_DELTAS: usize = 4096;
const MAX_OMITTED_QUERIES: usize = 4096;
/// `DEFAULT_MAX_TERMINAL_BUFFER_BYTES`: what a client keeps.
pub const CLIENT_BUFFER_BYTES: usize = 512 * 1024;

#[derive(Debug)]
struct Delta {
    sequence: u64,
    data: String,
    /// The history was inside a control sequence after this output.
    pending_after: bool,
}

/// The newest output, so a client that reattaches gets only what it missed.
#[derive(Debug, Default)]
pub struct Deltas {
    entries: VecDeque<Delta>,
    bytes: usize,
    base_sequence: u64,
    evicted_through: u64,
    base_pending: bool,
}

impl Deltas {
    pub fn reset(&mut self, sequence: u64, pending: bool) {
        *self = Self {
            base_sequence: sequence,
            evicted_through: sequence,
            base_pending: pending,
            ..Self::default()
        };
    }

    pub fn record(&mut self, sequence: u64, data: String, pending_after: bool, limit: usize) {
        if data.len() > limit {
            self.entries.clear();
            self.bytes = 0;
            self.evicted_through = sequence;
            self.base_pending = pending_after;
            return;
        }
        self.bytes += data.len();
        self.entries.push_back(Delta {
            sequence,
            data,
            pending_after,
        });
        while self.bytes > limit || self.entries.len() > MAX_OUTPUT_DELTAS {
            let Some(evicted) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= evicted.data.len();
            self.evicted_through = evicted.sequence;
            self.base_pending = evicted.pending_after;
        }
    }

    /// Whether the output after `after` is all still here.
    fn covers(&self, after: u64) -> bool {
        after >= self.base_sequence && after >= self.evicted_through
    }

    /// The history a client at `after` lacks, or `None` when only a whole
    /// snapshot brings it up to date.
    fn since(&self, after: u64, max_bytes: usize) -> Option<String> {
        if !self.covers(after) {
            return None;
        }
        let mut pending_at_boundary = self.base_pending;
        let mut pending_at_tail = self.base_pending;
        let mut text = String::new();
        for entry in &self.entries {
            if entry.sequence <= after {
                pending_at_boundary = entry.pending_after;
                pending_at_tail = entry.pending_after;
                continue;
            }
            if pending_at_boundary || text.len() + entry.data.len() > max_bytes {
                return None;
            }
            pending_at_tail = entry.pending_after;
            text.push_str(&entry.data);
        }
        (!pending_at_tail).then_some(text)
    }
}

/// What a client says it already has, and what it can take.
#[derive(Clone, Debug, Default)]
pub struct Cursor {
    pub after_sequence: Option<u64>,
    pub generation: Option<String>,
    pub max_history_bytes: Option<usize>,
    pub supports_sequence_state: bool,
}

#[derive(Debug)]
pub struct Session {
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    pub worktree_path: Option<NonBlankString>,
    pub status: TerminalSessionStatus,
    pub process: Option<Arc<PtyProcess>>,
    /// Which start of a shell the session is at; callbacks of an earlier one
    /// are ignored.
    pub epoch: u64,
    pub shell: Option<String>,
    pub history: History,
    pub pending: Pending,
    pub generation: String,
    pub deltas: Deltas,
    /// Queries history left out, by the output that carried them.
    pub omitted: VecDeque<(u64, String)>,
    pub exit_code: Option<i64>,
    pub exit_signal: Option<i64>,
    pub updated_at: String,
    pub sequence: u64,
    pub input_count: u64,
    pub cols: u16,
    pub rows: u16,
    pub running_subprocess: bool,
    pub running_command: Option<String>,
    /// Of the last command the shell's integration marked as finished.
    pub last_command_exit_code: Option<i64>,
    pub(super) quiet: Option<super::poll::Quiet>,
    pub(super) own_work: crate::subprocess::OwnWork,
    /// Where the history file stands.
    pub(super) written: Option<crate::history::Cursor>,
    pub runtime_env: BTreeMap<String, String>,
    pub unset_env: BTreeSet<String>,
    pub stop_on_settle: bool,
    pub startup_error: Option<String>,
}

impl Session {
    pub fn pid(&self) -> Option<i32> {
        self.process.as_ref().map(|process| process.pid())
    }

    pub fn label(&self) -> String {
        let command = self.running_command.as_deref();
        label(
            &self.terminal_id,
            command.filter(|_| self.running_subprocess),
        )
    }

    /// Moves with everything the terminal does, printing and input included.
    pub fn mark(&self) -> u64 {
        self.sequence + self.input_count
    }

    fn wire_pid(&self) -> Option<u64> {
        self.pid().and_then(|pid| u64::try_from(pid).ok())
    }

    fn snapshot_of(&self, history: String) -> TerminalSessionSnapshot {
        TerminalSessionSnapshot {
            thread_id: self.thread_id.clone(),
            terminal_id: self.terminal_id.clone(),
            cwd: self.cwd.clone(),
            worktree_path: self.worktree_path.clone(),
            status: self.status,
            pid: self.wire_pid(),
            supports_conditional_writes: Some(Some(true)),
            history,
            history_sequence_state: None,
            exit_code: self.exit_code,
            exit_signal: self.exit_signal,
            label: self.label(),
            updated_at: self.updated_at.clone(),
            sequence: Some(Some(self.sequence)),
            session_generation: talia_contracts::TrimmedNonEmptyString::new(&*self.generation)
                .ok()
                .map(Some),
            incremental: None,
            cols: Some(Some(self.cols.into())),
            rows: Some(Some(self.rows.into())),
            error: self.startup_error.clone().map(Some),
        }
    }

    pub fn snapshot(&self, supports_sequence_state: bool) -> TerminalSessionSnapshot {
        let (history, state) =
            snapshot_history(self.history.value(), &self.pending, supports_sequence_state);
        let mut snapshot = self.snapshot_of(history);
        snapshot.history_sequence_state = state.map(|state| Some(state.into()));
        snapshot
    }

    /// The history the client lacks, when that is all it needs.
    fn incremental(&self, cursor: &Cursor) -> Option<String> {
        let after = cursor.after_sequence?;
        if cursor.generation.as_deref()? != self.generation
            || after > self.sequence
            || !self.pending.is_empty()
        {
            return None;
        }
        if after == self.sequence {
            return self.deltas.covers(after).then(String::new);
        }
        let max = cursor.max_history_bytes.unwrap_or(usize::MAX);
        self.deltas.since(after, max)
    }

    pub fn snapshot_for(&self, cursor: &Cursor) -> TerminalSessionSnapshot {
        match self.incremental(cursor) {
            Some(history) => {
                let mut snapshot = self.snapshot_of(history);
                snapshot.incremental = Some(Some(true));
                snapshot
            }
            None => self.snapshot(cursor.supports_sequence_state),
        }
    }

    pub fn summary(&self) -> TerminalSummary {
        TerminalSummary {
            thread_id: self.thread_id.clone(),
            terminal_id: self.terminal_id.clone(),
            cwd: self.cwd.clone(),
            worktree_path: self.worktree_path.clone(),
            status: self.status,
            pid: self.wire_pid(),
            exit_code: self.exit_code,
            exit_signal: self.exit_signal,
            has_running_subprocess: self.running_subprocess,
            last_command_exit_code: self.last_command_exit_code,
            label: self.label(),
            updated_at: self.updated_at.clone(),
        }
    }

    pub fn advance(&mut self, now: String) -> u64 {
        self.sequence += 1;
        self.updated_at = now;
        self.sequence
    }

    /// Starts a generation: what clients hold of the history no longer counts.
    pub fn reset_generation(&mut self, generation: String) {
        self.generation = generation;
        self.deltas.reset(self.sequence, !self.pending.is_empty());
        self.omitted.clear();
    }

    pub fn record_omitted(&mut self, sequence: u64, data: String) {
        self.omitted.push_back((sequence, data));
        let mut length: usize = self.omitted.iter().map(|(_, data)| utf16_len(data)).sum();
        while length > MAX_OMITTED_QUERIES {
            let Some((_, dropped)) = self.omitted.pop_front() else {
                break;
            };
            length -= utf16_len(&dropped);
        }
    }

    /// The queries of output after `after` up to `through`.
    pub fn omitted_between(&self, after: u64, through: u64) -> String {
        self.omitted
            .iter()
            .filter(|(sequence, _)| *sequence > after && *sequence <= through)
            .map(|(_, data)| data.as_str())
            .collect()
    }
}

/// The `activity` event of what a terminal is doing now, with its grid when
/// that is what changed.
pub(super) fn activity(
    key: &Key,
    sequence: u64,
    session: &Session,
    grid: Option<(u16, u16)>,
) -> TerminalAttachStreamEvent {
    TerminalAttachStreamEvent::Activity(TerminalAttachStreamEventActivity {
        thread_id: key.0.clone(),
        terminal_id: key.1.clone(),
        sequence: Some(Some(sequence)),
        r#type: lit::Activity,
        has_running_subprocess: session.running_subprocess,
        last_command_exit_code: session.last_command_exit_code,
        label: session.label(),
        cols: grid.map(|(cols, _)| Some(cols.into())),
        rows: grid.map(|(_, rows)| Some(rows.into())),
    })
}
