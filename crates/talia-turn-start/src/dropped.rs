//! Turns that a Stop or a restart cut off and that the agent did not keep
//! (`ProviderTurnStartService.ts`, the check before the native thread is
//! loaded). Each is marked as dropped, so that its message is sent again with
//! this turn.

use std::sync::Arc;

use talia_contracts::{OrchestrationV2ContextHandoffDeliveryStatus as Delivery, lit};
use talia_model::*;
use talia_provider::SessionRuntime;

use crate::records;
use crate::starter::{Halt, Start};

impl Start {
    /// Whether turns were settled as dropped. The start then begins again, with
    /// what is stored now.
    pub async fn settle_dropped_turns(
        &self,
        session: &Arc<dyn SessionRuntime>,
    ) -> Result<bool, Halt> {
        let thread = &self.provider_thread;
        // A dropped turn may have carried an earlier stopped request, which is
        // lost with it: ask back to a turn that the agent kept.
        let mut dropped = Vec::new();
        let mut candidate = records::unsettled_stopped_turn(self.records(), self.run(), thread);
        while let Some(stopped) = candidate.filter(|_| session.features().native_turn_kept) {
            let kept = session.native_turn_kept(thread, stopped.native_turn).await;
            // Without an answer the request is sent again rather than lost.
            if kept.unwrap_or(false) {
                break;
            }
            candidate = records::unsettled_stopped_turn(self.records(), stopped.run, thread);
            dropped.push(stopped);
        }
        let Some(earliest) = dropped.last() else {
            return Ok(false);
        };

        let now = self.env().now();
        let draft = |run: &Run, body| {
            EventDraft::new(self.thread().id.clone(), now, body)
                .run(run.id.clone())
                .instance(run.provider_instance_id.clone())
        };
        let mut events: Vec<Event> = dropped
            .iter()
            .map(|stopped| {
                let mut turn = stopped.turn.clone();
                turn.prompt_dropped = Some(Some(lit::True));
                let node = turn.node_id.clone();
                let body = EventBody::ProviderTurnUpdated(Box::new(turn));
                let draft = draft(stopped.run, body).node(node);
                draft.with_id(self.env().event_id())
            })
            .collect();

        // What went along with those turns, or later, is lost with them.
        let attempt = earliest.run.active_attempt_id.as_ref();
        let attempts = &self.records().attempts;
        let attempt = attempts.iter().find(|known| Some(&known.id) == attempt);
        let cut_at = attempt
            .and_then(|attempt| attempt.started_at)
            .or(earliest.run.started_at);
        let native = records::native_id(thread);
        for handoff in &self.records().context_handoffs {
            let Some(delivery) = handoff.delivery.as_ref().and_then(Option::as_ref) else {
                continue;
            };
            let own = dropped
                .iter()
                .find(|stopped| stopped.run.id == handoff.target_run_id);
            if delivery.status != Delivery::Inline
                || Some(delivery.native_thread_id.as_str()) != native
                || (own.is_none() && cut_at.is_none_or(|at| handoff.updated_at < at))
            {
                continue;
            }
            let owner = own.unwrap_or(earliest).run;
            let mut handoff = handoff.clone();
            handoff.delivery = None;
            handoff.updated_at = now;
            let body = EventBody::ContextHandoffUpdated(Box::new(handoff));
            events.push(draft(owner, body).with_id(self.env().event_id()));
        }
        self.write_starting(events).await?;
        Ok(true)
    }
}
