//! What an agent says of its sessions in notifications of its own: that it
//! compacted one, and whether it works or is idle (`markSessionCompacted` and
//! `reportForegroundWork` of `adapter.ts`).

use talia_model::Timestamp;
use talia_provider::AdapterEvent;

use super::turn::Ending;
use super::{Shared, State, Told};
use crate::flavor::SessionNotice;

impl State {
    /// A summary does not hold the instructions: the next prompt says them
    /// again, also where the one that is out has said them.
    pub(super) fn forget_told(&mut self, session: &str) {
        let known = self.told.entry(session.to_owned()).or_default();
        *known = Told {
            compactions: known.compactions + 1,
            ..Told::default()
        };
        if let Some(turn) = self.turn.as_mut().filter(|turn| turn.session == session) {
            turn.offered.clear();
        }
    }

    /// Keeps what an answered prompt told the session.
    pub(super) fn remember_told(&mut self, session: &str, told: Told) {
        let known = self.told.entry(session.to_owned()).or_default();
        if told.compactions == known.compactions {
            known.wrap = told.wrap.or(known.wrap.take());
            known.runtime = told.runtime.or(known.runtime.take());
            known.notes.extend(told.notes);
        }
    }

    pub(super) fn noticed(
        &mut self,
        shared: &Shared,
        session: &str,
        notice: SessionNotice,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let working = match notice {
            SessionNotice::Compacted => return self.forget_told(session),
            SessionNotice::Working => true,
            SessionNotice::Idle => false,
        };
        if self.background.stopped {
            return;
        }
        if self.active.as_deref() == Some(session) {
            self.foreground = Some(working);
        }
        let turn = self.turn.as_mut();
        let Some(turn) = turn.filter(|turn| turn.session == session && !turn.interrupted) else {
            return;
        };
        // An idle before any word of work is of an earlier prompt.
        if working {
            turn.held.work_accepted = true;
        } else if turn.held.work_accepted {
            self.finish(shared, Ending::Completed, None, out, now);
        }
    }

    /// A turn the agent asked for, of one that says itself when it is idle, has
    /// what was said before it began. It ends there, unless the agent is at
    /// work again. `said` is whether there was anything.
    pub(super) fn woken(
        &mut self,
        shared: &Shared,
        said: bool,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if said && self.foreground == Some(true) {
            if let Some(turn) = self.turn.as_mut() {
                turn.held.settled = None;
                turn.held.work_accepted = true;
                turn.held.awaits_idle = true;
            }
        } else {
            self.finish(shared, Ending::Completed, None, out, now);
        }
    }

    /// The agent's process ended, and what it ran beside the turns failed with
    /// it.
    pub(super) fn close_carried_by_exit(&mut self, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        let names = self.names.clone();
        let mut emit = super::Emit {
            names: &names,
            now,
            out,
        };
        self.close_carried(&mut emit, crate::flavor::SubagentStatus::Failed);
    }
}
