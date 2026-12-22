//! Calls that a steer waits for. Claude reads a steer between two calls, so
//! upstream puts a long one into the background
//! (`scheduleSteerBackgroundMoves`).

use talia_model::{ProviderTurnId, Timestamp};

use crate::session::ClaudeEvents;
use crate::turn::TurnState;

/// Calls that Claude can go on without.
const MOVABLE: [&str; 3] = ["Bash", "PowerShell", "Task"];

impl ClaudeEvents {
    /// The calls that keep Claude from reading a steer, by tool use id, with the
    /// time each started. Ask after a steer was written and on
    /// [`crate::Action::SteerWaits`]. Three seconds after its start a call may
    /// be moved ([`Self::may_move`]); report it with [`Self::call_moved`].
    pub fn calls_before_steer(&self) -> Vec<(String, Timestamp)> {
        let Some(turn) = self.waiting_turn() else {
            return Vec::new();
        };
        let calls = turn.tool_calls.values();
        let calls = calls
            .filter(|call| {
                MOVABLE.contains(&call.name.as_str())
                    && call.input.get("run_in_background") != Some(&true.into())
                    && !call.backgrounded
            })
            .map(|call| (call.id.clone(), call.started_at));
        calls.chain(self.subagents_before_steer(turn)).collect()
    }

    /// Whether the call still runs in the foreground of this turn and a steer
    /// still waits for it.
    pub fn may_move(&self, turn: &ProviderTurnId, tool_use_id: &str) -> bool {
        self.waiting_turn().is_some_and(|active| {
            active.id == *turn
                && self.is_foreground(active, tool_use_id)
                && !active.has_later_call_in_batch(tool_use_id)
        })
    }

    /// The CLI moved the call to the background.
    pub fn call_moved(&mut self, tool_use_id: &str) {
        let Some(mut turn) = self.active.take() else {
            return;
        };
        if self.is_foreground(&turn, tool_use_id) {
            if let Some(call) = turn.tool_calls.get_mut(tool_use_id) {
                call.backgrounded = true;
            } else if let Some(task) = self.subagents.task_of(&turn, tool_use_id) {
                self.subagents.backgrounded.insert(task);
            }
        }
        self.active = Some(turn);
    }

    fn waiting_turn(&self) -> Option<&TurnState> {
        let turn = self.active.as_deref()?;
        let waits = !turn.pending_steers.is_empty() && !turn.steers_closed && !turn.interrupted;
        waits.then_some(turn)
    }

    fn is_foreground(&self, turn: &TurnState, tool_use_id: &str) -> bool {
        match turn.tool_calls.get(tool_use_id) {
            Some(call) => !call.backgrounded,
            None => self.subagents.is_foreground_call(tool_use_id),
        }
    }
}

impl TurnState {
    /// Claude starts the next call of a batch as soon as one moves to the
    /// background, so one that later calls wait for has to finish.
    fn has_later_call_in_batch(&self, tool_use_id: &str) -> bool {
        let Some((at, _, batch)) = self.unresolved_calls.get_full(tool_use_id) else {
            return false;
        };
        let mut later = self.unresolved_calls.values().skip(at + 1);
        later.any(|other| other == batch)
    }
}
