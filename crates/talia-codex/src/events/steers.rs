//! Steers: only the user message Codex records proves that one arrived
//! (`CodexSteerReceipts.ts`).

use std::sync::Arc;

use talia_model::*;
use talia_provider::{AdapterEvent, SteerStatus};

use super::turn::{PendingSteer, Turn};
use super::{Events, Step};

fn update(steer: PendingSteer, status: SteerStatus, at_prompt_start: bool) -> AdapterEvent {
    AdapterEvent::SteerUpdated {
        thread: steer.thread,
        run: steer.run,
        message: steer.message,
        status,
        at_prompt_start,
    }
}

/// `recordCodexSteers`.
pub(super) fn recorded(turn: &mut Turn, client_id: Option<&str>, step: &mut Step) {
    let Some(client_id) = client_id else {
        return;
    };
    if let Some(steer) = turn.steers.shift_remove(client_id) {
        turn.last_steer = Some(Arc::clone(&steer.words));
        step.events
            .push(update(steer, SteerStatus::Completed, true));
        return;
    }
    // A prompt that carries steers the last turn did not read. A subagent's
    // turn has the input of the turn that started it.
    let message = &turn.input.message;
    if turn.subagent.is_some()
        || turn.carried_recorded
        || message.carried_steers.is_empty()
        || message.message_id.as_str() != client_id
    {
        return;
    }
    turn.carried_recorded = true;
    let words = Arc::new(message.clone());
    for message in &message.carried_steers {
        let steer = PendingSteer {
            thread: turn.input.thread_id.clone(),
            run: turn.input.run_id.clone(),
            message: message.clone(),
            words: Arc::clone(&words),
        };
        step.events
            .push(update(steer, SteerStatus::Completed, false));
    }
}

impl Events {
    /// The native turn a provider turn is, while it runs.
    pub fn steerable(&self, turn: &ProviderTurnId) -> Option<(String, String)> {
        let latest = self.latest(turn);
        self.turns
            .values()
            .find(|it| it.id == latest && it.phase == super::Phase::Active)
            .map(|it| (it.native_thread.clone(), it.native.clone()))
    }

    /// The model a running turn is on: its own, unless Codex rerouted it.
    pub fn running_model(&self, turn: &ProviderTurnId) -> String {
        let latest = self.latest(turn);
        let turn = self.turns.values().find(|it| it.id == latest);
        let rerouted = turn.and_then(|it| self.rerouted_turns.get(&it.native));
        rerouted
            .cloned()
            .or_else(|| turn.map(|it| it.input.model_selection.model.to_string()))
            .unwrap_or_default()
    }

    /// A steer goes out.
    pub fn steer_sent(&mut self, turn: &str, client_id: &str, steer: PendingSteer) -> Step {
        let mut step = Step::default();
        if let Some(turn) = self.active(turn) {
            turn.steers.insert(client_id.to_owned(), steer.clone());
            step.events.push(update(steer, SteerStatus::Pending, false));
        }
        step
    }

    /// Codex refused it, or will not say. `requeued` ones are sent again.
    pub fn steer_refused(&mut self, turn: &str, client_id: &str, requeued: bool) -> Step {
        let mut step = Step::default();
        let steer = self
            .turns
            .get_mut(turn)
            .and_then(|turn| turn.steers.shift_remove(client_id));
        if let Some(steer) = steer {
            let status = if requeued {
                SteerStatus::Cancelled
            } else {
                SteerStatus::Completed
            };
            step.events.push(update(steer, status, false));
        }
        step
    }
}
