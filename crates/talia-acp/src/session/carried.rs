//! Subagents that work on after the turn that started them
//! (`carryoverSubagents`), and the ends an agent tells of by itself
//! (`finishSubagent`).

use talia_model::*;
use talia_provider::AdapterEvent;

use super::State;
use super::emit::Emit;
use super::subagents::{Subagent, is_over};
use super::turn::{Ending, Turn};
use crate::flavor::{SharedFlavor, SubagentEnd, SubagentReport, SubagentStatus};
use crate::model::{ToolCall, merge_tool_call};
use crate::update::Update;

impl State {
    /// What a finished turn does with the subagents that still work. Where the
    /// agent's subagents outlive the turns, they are left running and kept: a
    /// message that takes the turn's place, a cancel nobody asked for and a
    /// failure the agent tells of are no end of theirs. Stop and the loss of
    /// what ran them are (`terminalizeSubagents: directStopQuarantine`,
    /// `terminalizeOpenSubagents`).
    pub(super) fn finish_subagents(
        &mut self,
        emit: &mut Emit<'_>,
        turn: &mut Turn,
        ending: Ending,
    ) {
        // What is held back of their words is written, however the turn ends
        // (`flushPendingSubagentAssistant`).
        for subagent in turn.subagents.values_mut() {
            subagent.flush(emit);
        }
        let completed = ending == Ending::Completed;
        if turn.subagents_outlive && (completed || !turn.subagents_end) {
            let mut working = turn.working_subagents(emit);
            // A child that is told of as a session is kept with its turn.
            let children = &self.work.children;
            working.retain(|it| !children.shows(it, turn));
            // One that ended meanwhile was kept for what is still said of it.
            self.carried.retain(Subagent::is_working);
            self.carried.extend(working);
            // The next turn counts them as its own.
            self.work.children.left_working |= !self.carried.is_empty();
            self.carried_quiet = !(completed || turn.subagents_heard);
            return;
        }
        // A child that is told of as a session is not its turn's to end: it
        // works on until it says otherwise, or Stop or its process ends it.
        let children = self.work.children.cards(turn);
        turn.settle_subagents(emit, ending, &children);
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
            if !subagent.show_end(emit) && subagent.is_working() {
                subagent.over(emit, status, None);
            }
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
            && turn.subagent_of(child).is_some_and(|it| it.is_working())
        {
            turn.end_subagent(&mut emit, child, end.status, end.result);
            return;
        }
        let quiet = self.turn.is_none() && self.carried_quiet;
        let mut carried = self.carried.iter_mut();
        if let Some(known) = carried.find(|it| it.session() == Some(child) && it.is_working()) {
            if quiet {
                known.over_later(end.status, end.result);
            } else {
                known.over(&mut emit, end.status, end.result);
            }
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
        let unread = self.background.stopped || self.loading.is_some() || self.carried_quiet;
        if self.turn.is_none() && unread {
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
                    if let Some(report) = self.reported(flavor, &call) {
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
            // One at work, before one that is over.
            let carried = self.carried.iter_mut();
            let of = carried.filter(|it| it.session() == Some(session));
            if let Some(known) = of.min_by_key(|it| !it.is_working()) {
                known.hear(&mut emit, update, commands);
                // Nothing wakes a turn for words held of one that is not its own.
                known.flush(&mut emit);
            }
        }
    }

    /// Whether a call of the thread's own session only says how a subagent of
    /// an earlier turn is doing (`updateCarryoverSubagentStatus`). The end of
    /// one is written once; a call that tells of it again changes nothing, and
    /// makes no second one of it in the turn that runs.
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
        if self.carried.is_empty() && !self.work.children.keeps_turns() {
            return false;
        }
        // A turn reads a call with what it was told of it before (`emitTool`).
        let known = self.turn.as_ref().and_then(|turn| turn.tools.get(&call.id));
        let call = flavor.normalize_call(merge_tool_call(known, call));
        let Some(report) = self.reported(flavor, &call) else {
            return false;
        };
        // What the running turn has a card of is that card's, unless an
        // earlier one has the very task.
        if let Some(turn) = self.turn.as_ref()
            && turn.subagents.values().any(|it| it.is_of(&report))
            && (turn.subagents.contains_key(&report.task) || !self.has_task(&report.task))
        {
            return false;
        }
        let mut emit = Emit {
            names: &self.names,
            now,
            out,
        };
        let quiet = self.turn.is_none() && self.carried_quiet;
        // One card of all that earlier turns show: a child may have several.
        let shown = self.work.children.claim(&report, &call.id);
        let own = |it: &Subagent| it.claim(&report, &call.id);
        let cards = self.carried.iter_mut();
        let cards = cards.filter(|it| own(it).is_some_and(|claim| Some(claim) >= shown));
        let carried = if let Some(known) = cards.max_by_key(|it| own(it)) {
            if is_over(report.status) && known.is_working() {
                if quiet {
                    known.over_later(report.status, report.result);
                } else {
                    known.over(&mut emit, report.status, report.result);
                }
            }
            true
        } else {
            self.work.children.report(&mut emit, report, &call.id)
        };
        if carried && let Some(turn) = self.turn.as_mut() {
            turn.keep_subagent_call(call);
        }
        carried
    }

    /// Whether an earlier turn has a card of this task.
    fn has_task(&self, task: &str) -> bool {
        self.carried.iter().any(|it| it.task() == task) || self.work.children.has_task(task)
    }

    /// The subagent a call tells of, if this agent's are read.
    pub(super) fn reported(
        &self,
        flavor: &SharedFlavor,
        call: &ToolCall,
    ) -> Option<SubagentReport> {
        let reads = !flavor.subagents_need_work_state() || self.work.follows;
        reads.then(|| flavor.subagent(call)).flatten()
    }
}
