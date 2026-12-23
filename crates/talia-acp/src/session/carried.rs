//! Subagents that work on after the turn that started them
//! (`carryoverSubagents`), and the ends an agent tells of by itself
//! (`finishSubagent`).

use talia_model::*;
use talia_provider::AdapterEvent;

use super::State;
use super::emit::Emit;
use super::turn::{Ending, Turn};
use crate::flavor::{SubagentEnd, SubagentReport, SubagentStatus};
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
            let mut working = turn.working_subagents(emit);
            // A child that is told of as a session is kept with its turn.
            let children = &self.work.children;
            working.retain(|it| !it.session().is_some_and(|session| children.knows(session)));
            self.carried.extend(working);
            // The next turn counts them as its own.
            self.work.children.left_working |= !self.carried.is_empty();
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

    /// Whether the call of `report` is that of a kept subagent, which it then
    /// speaks of.
    pub(super) fn carried_by_call(&mut self, report: &SubagentReport, emit: &mut Emit<'_>) -> bool {
        let known = self.carried.iter().position(|it| it.task() == report.task);
        let Some(at) = known else {
            return false;
        };
        if !matches!(
            report.status,
            SubagentStatus::Running | SubagentStatus::Pending
        ) {
            let mut subagent = self.carried.remove(at);
            subagent.over(emit, report.status, report.result.clone());
        }
        true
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

    /// Updates of the session of a kept subagent. They are read while a turn
    /// runs, as upstream does.
    pub(super) fn carried_update(
        &mut self,
        session: &str,
        updates: Vec<Update>,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let names = self.names.clone();
        let mut emit = Emit {
            names: &names,
            now,
            out,
        };
        let known = self
            .carried
            .iter_mut()
            .find(|it| it.session() == Some(session));
        let (Some(subagent), Some(turn)) = (known, self.turn.as_mut()) else {
            return;
        };
        for update in updates {
            subagent.hear(&mut emit, turn, update);
        }
        // Nothing wakes a turn for words held of a subagent that is not its own.
        subagent.flush(&mut emit);
    }
}
