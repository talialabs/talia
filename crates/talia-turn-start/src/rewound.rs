//! The full history that a provider switch prepared, after a rewind undid the
//! run that carried it (`ProviderTurnStartService.ts:1026-1086`). The next run
//! takes it again instead of a new summary.

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2ContextHandoffDeliveryStatus as Delivery,
    OrchestrationV2ContextHandoffStatus as Status,
    OrchestrationV2ContextHandoffStrategy as Strategy,
};
use talia_kernel::ReadError;
use talia_model::*;

use crate::handoff::delivery;
use crate::records;
use crate::starter::Start;

/// `findProviderHandoffAtRewindBoundary`: the history that `thread` began with,
/// when the last run before it failed on another provider thread.
fn at_boundary<'a>(
    thread: &ProviderThread,
    before: &Run,
    handoffs: &'a [ContextHandoff],
) -> Option<&'a ContextHandoff> {
    let source = before.provider_thread_id.as_ref()?;
    if before.status != RunStatus::Failed
        || before.checkpoint_id.is_some()
        || *source == thread.id
        || thread.first_run_ordinal != Some(before.ordinal + 1)
    {
        return None;
    }
    handoffs.iter().find(|handoff| {
        handoff.to_provider_thread_id == thread.id
            && handoff.from_provider_thread_ids.contains(source)
            && handoff.covered_run_ordinals.to == before.ordinal
            && handoff.strategy == Strategy::FullThreadSummary
            && handoff.status == Status::Ready
    })
}

/// What a rewind left to say again.
#[derive(Default)]
pub(crate) struct Rewound {
    /// The run starts with it, as the first one of its provider thread did.
    pub handoff: Option<ContextHandoff>,
    /// Slash commands ran since and took no history, so it still waits.
    pub deferred: Option<ContextHandoffId>,
}

impl Rewound {
    pub fn of(
        records: &ThreadRecords,
        run: &Run,
        thread: &ProviderThread,
        commands: &HashSet<MessageId>,
    ) -> Self {
        let Some(first) = thread.first_run_ordinal else {
            return Self::default();
        };
        let boundary = records::context_boundary(&records.runs, &records.turn_items);
        if run.fresh_context.flatten() == Some(true) || first <= boundary.max(1) {
            return Self::default();
        }
        let before = records.runs.iter().find(|run| run.ordinal == first - 1);
        let handoff =
            before.and_then(|before| at_boundary(thread, before, &records.context_handoffs));
        let Some(handoff) = handoff.filter(|handoff| {
            delivery(handoff).is_none_or(|delivery| delivery.status == Delivery::Pending)
                && records.runs.iter().any(|run| {
                    run.id == handoff.target_run_id && run.status == RunStatus::RolledBack
                })
        }) else {
            return Self::default();
        };
        let delivered = records::delivered_attempts(&records.provider_turns);
        let accepted = |run: &Run| {
            let mut attempts = records.attempts.iter();
            attempts.any(|attempt| attempt.run_id == run.id && delivered.contains(&attempt.id))
        };
        let since = records.runs.iter().filter(|kept| {
            kept.provider_thread_id == run.provider_thread_id
                && kept.ordinal > handoff.covered_run_ordinals.to
                && kept.ordinal < run.ordinal
                && kept.status != RunStatus::RolledBack
                && (kept.status == RunStatus::Completed || accepted(kept))
        });
        let since: Vec<&Run> = since.collect();
        let only_commands = since
            .iter()
            .all(|run| commands.contains(&run.user_message_id));
        Self {
            handoff: since.is_empty().then(|| handoff.clone()),
            deferred: (delivery(handoff).is_none() && only_commands).then(|| handoff.id.clone()),
        }
    }

    pub fn waits(&self, handoff: &ContextHandoffId) -> bool {
        self.handoff.as_ref().is_some_and(|own| own.id == *handoff)
            || self.deferred.as_ref() == Some(handoff)
    }
}

impl Start {
    /// The item that showed the history at the undone run, for this one, and
    /// the user's message without the change of model that the item shows.
    pub async fn moved_item(&self, now: Timestamp) -> Result<Vec<TurnItem>, ReadError> {
        let Some(handoff) = &self.rewound.handoff else {
            return Ok(Vec::new());
        };
        let signal = format!("context-handoff:{}", handoff.id);
        let id = derive::run_signal_turn_item(&handoff.target_run_id, &signal);
        let prior = self.reads().turn_item(&self.thread().id, &id).await?;
        let Some(TurnItem::Handoff(mut item)) = prior else {
            return Ok(Vec::new());
        };
        let run = self.run();
        item.run_id = Some(run.id.clone());
        item.node_id = Some(self.starting.root_node.id.clone());
        item.provider_thread_id = Some(self.provider_thread.id.clone());
        item.to_provider_thread_id = self.provider_thread.id.clone();
        item.to_model = Some(Some(run.model_selection.model.to_string()));
        // The run's first place; the write asks the store for it.
        item.ordinal = run.ordinal * 1_000_000;
        item.updated_at = now;
        let mut items = vec![TurnItem::Handoff(item)];
        let prompt = self
            .records()
            .turn_items
            .iter()
            .find_map(|item| match item {
                TurnItem::UserMessage(item) if item.message_id == self.message.id => Some(item),
                _ => None,
            });
        if let Some(prompt) = prompt.filter(|prompt| prompt.model_switch.is_some()) {
            let mut prompt = prompt.clone();
            prompt.model_switch = None;
            items.push(TurnItem::UserMessage(prompt));
        }
        Ok(items)
    }
}
