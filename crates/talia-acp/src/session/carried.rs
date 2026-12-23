//! Subagents that work on after the turn that started them
//! (`carryoverSubagents`), and the ends an agent tells of by itself
//! (`finishSubagent`).

use talia_model::*;
use talia_provider::AdapterEvent;

use super::State;
use super::emit::Emit;
use super::subagents::is_over;
use super::turn::{Ending, Turn};
use crate::flavor::{SharedFlavor, SubagentEnd, SubagentStatus};
use crate::update::Update;

impl State {
    /// What a finished turn does with the subagents that still work. Where the
    /// agent's subagents outlive the turns, a completed one leaves them running
    /// and keeps them; any other end is theirs too.
    pub(super) fn finish_subagents(
        &mut self,
        emit: &mut Emit<'_>,
        turn: &mut Turn,
        ending: Ending,
    ) {
        if ending == Ending::Completed && turn.subagents_outlive {
            self.carried.extend(turn.working_subagents(emit));
            return;
        }
        turn.settle_subagents(emit, ending);
        if ending != Ending::Completed {
            let status = match ending {
                Ending::Interrupted => SubagentStatus::Interrupted,
                Ending::Cancelled => SubagentStatus::Cancelled,
                Ending::Completed | Ending::Failed => SubagentStatus::Failed,
            };
            self.close_carried(emit, status);
        }
    }

    pub(super) fn close_carried(&mut self, emit: &mut Emit<'_>, status: SubagentStatus) {
        for mut subagent in std::mem::take(&mut self.carried) {
            subagent.over(emit, status, None);
        }
    }

    /// The process is gone, and what it ran with it.
    pub(super) fn end_carried(&mut self, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        let names = self.names.clone();
        let mut emit = Emit {
            names: &names,
            now,
            out,
        };
        self.close_carried(&mut emit, SubagentStatus::Interrupted);
    }

    /// The agent says that a subagent is over.
    pub(super) fn subagent_over(
        &mut self,
        end: SubagentEnd,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let names = self.names.clone();
        let mut emit = Emit {
            names: &names,
            now,
            out,
        };
        let child = end.session.as_str();
        if let Some(turn) = self.turn.as_mut()
            && turn.has_subagent_session(child)
        {
            turn.end_subagent(&mut emit, child, end.status, end.result);
            return;
        }
        let known = self
            .carried
            .iter()
            .position(|it| it.session() == Some(child));
        if let Some(at) = known {
            self.carried
                .remove(at)
                .over(&mut emit, end.status, end.result);
        }
    }

    /// Updates of the session of a subagent (`projectSubagentSessionUpdate`).
    /// One that outlived its turn is heard without a turn too.
    pub(super) fn child_update(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        updates: Vec<Update>,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if self.turn.is_none() && (self.background.stopped || self.loading.is_some()) {
            return;
        }
        let names = self.names.clone();
        let mut emit = Emit {
            names: &names,
            now,
            out,
        };
        for update in updates {
            let mut commands = None;
            let update = match update {
                Update::ToolCall(call) => {
                    let call = flavor.normalize_call(*call);
                    if let Some(report) = flavor.subagent(&call) {
                        // Of itself; what it says of another is not shown.
                        if let Some(turn) = self.turn.as_mut()
                            && let Some(known) = turn.subagent_of(session)
                            && known.is_of(&report)
                        {
                            turn.subagent(&mut emit, report);
                        }
                        continue;
                    }
                    commands = self.terminal_commands.get(&call.id);
                    Update::ToolCall(Box::new(call))
                }
                other => other,
            };
            let turn = self.turn.as_mut();
            if let Some(known) = turn.and_then(|turn| turn.subagent_of(session)) {
                known.hear(&mut emit, update, commands);
                continue;
            }
            let mut carried = self.carried.iter_mut();
            if let Some(known) = carried.find(|it| it.session() == Some(session)) {
                known.hear(&mut emit, update, commands);
                // Nothing wakes a turn for words held of one that is not its own.
                known.flush(&mut emit);
            }
        }
    }

    /// Whether a call of the thread's own session only says how a subagent of
    /// an earlier turn is doing (`updateCarryoverSubagentStatus`). The end of
    /// one is written.
    pub(super) fn carried_call(
        &mut self,
        flavor: &SharedFlavor,
        update: &Update,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> bool {
        let Update::ToolCall(call) = update else {
            return false;
        };
        if self.carried.is_empty() {
            return false;
        }
        let Some(report) = flavor.subagent(&flavor.normalize_call(*call.clone())) else {
            return false;
        };
        let Some(at) = self.carried.iter().position(|it| it.is_of(&report)) else {
            return false;
        };
        if is_over(report.status) {
            let names = self.names.clone();
            let mut emit = Emit {
                names: &names,
                now,
                out,
            };
            let mut known = self.carried.remove(at);
            known.over(&mut emit, report.status, report.result);
        }
        true
    }
}
