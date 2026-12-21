//! Turns that end before the session opens: messages that cannot be sent, and
//! what needs a part of upstream that is not built.

use talia_contracts::{
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
};
use talia_kernel::RecordFilter;
use talia_model::*;
use talia_prims::js;

use crate::failure::{self, Class};
use crate::settle::{Ending, at_rest};
use crate::starter::{Halt, Start};
use crate::{prompt, records};

impl Start {
    /// Messages that cannot be sent at all.
    pub async fn check_message(&self, message: &Message) -> Result<(), Halt> {
        if js::utf16_len(&message.text) > prompt::MAX_INPUT {
            let text = "Message exceeds 120,000 characters after expanding quotes. Shorten it and try again.";
            let mut ending = Ending::message(
                "expanded-input-too-long",
                "Message is too long",
                text,
                &self.provider_thread,
            );
            ending.failure = failure::failure(Class::ValidationError, text, None);
            return Err(self.settle(ending).await);
        }
        if message.attachments.is_empty()
            && prompt::is_compact_text(&message.text)
            && !self.context.has_conversation
        {
            let text = "Start a conversation before compacting this thread.";
            let native = self.last_native_thread();
            let title = "Cannot compact an empty thread";
            let mut ending = Ending::message("empty-compaction", title, text, native);
            ending.failure = failure::failure(Class::ValidationError, text, None);
            ending.instance = Some(native.provider_instance_id.clone());
            ending.started = true;
            ending.provider_thread = Some(at_rest(&self.provider_thread, self.env().now()));
            return Err(self.settle(ending).await);
        }
        Ok(())
    }

    /// The thread's last native session, which commands about it address.
    fn last_native_thread(&self) -> &ProviderThread {
        let native = |id: &ProviderThreadId| {
            let mut threads = self.records().provider_threads.iter();
            threads.find(|thread| {
                thread.id == *id
                    && thread.owner_node_id.is_none()
                    && thread.native_thread_ref.is_some()
            })
        };
        let earlier = self.records().runs.iter();
        let earlier = earlier.filter(|run| run.ordinal < self.run().ordinal);
        let used = earlier
            .filter_map(|run| Some((run.ordinal, native(run.provider_thread_id.as_ref()?)?)))
            .max_by_key(|(ordinal, _)| *ordinal);
        let active = self.thread().active_provider_thread_id.as_ref();
        used.map(|(_, thread)| thread)
            .or_else(|| native(active.unwrap_or(&self.provider_thread.id)))
            .unwrap_or(&self.provider_thread)
    }

    /// Turns that need a part of upstream that is not built.
    pub async fn check_supported(&self, message: &Message) -> Result<(), Halt> {
        let (records, run) = (self.records(), self.run());
        if prompt::has_references(&message.text) {
            let text = "This message quotes or attaches something that this server cannot pass to the agent yet. Send it as plain text.";
            return Err(self.refuse(text).await);
        }
        let fork = records.context_transfers.iter().any(|transfer| {
            transfer.r#type == TransferType::Fork
                && transfer.target_thread_id == self.thread().id
                && transfer.target_run_id.as_ref() == Some(&run.id)
                && transfer.status == TransferStatus::Pending
                && transfer.resolution.is_none()
        });
        if fork || self.has_pending_handoff() {
            let text = "This turn needs the earlier conversation handed over to the agent, which this server cannot do yet. Start a new thread to continue.";
            return Err(self.refuse(text).await);
        }
        // A command takes no history; the next message still owes it.
        if !prompt::is_slash_command(message) {
            let missed = records::missed_runs(records, run, &self.provider_thread.id);
            let missed: Vec<RunId> = missed.iter().map(|run| run.id.clone()).collect();
            if !missed.is_empty() && self.have_items(&missed).await? {
                let text = "An earlier message of this thread never reached the agent, and this server cannot send it along yet. Start a new thread to continue.";
                return Err(self.refuse(text).await);
            }
        }
        Ok(())
    }

    /// Whether history of this thread, or of the one it came from, still waits
    /// for this run (`isPendingForRun`, 1070-1136, without its exceptions for
    /// rewound runs: those are refused too).
    fn has_pending_handoff(&self) -> bool {
        use talia_contracts::{
            OrchestrationV2ContextHandoffDeliveryStatus as Delivery,
            OrchestrationV2ContextHandoffStatus as Status,
        };
        let (records, run) = (self.records(), self.run());
        let of_subagent = |handoff: &ContextHandoff| {
            let id = handoff.transfer_id.as_ref().and_then(Option::as_ref);
            records.context_transfers.iter().any(|transfer| {
                Some(&transfer.id) == id && transfer.r#type == TransferType::SubagentResult
            })
        };
        records.context_handoffs.iter().any(|handoff| {
            if handoff.status != Status::Ready || of_subagent(handoff) {
                return false;
            }
            if handoff.target_run_id == run.id {
                return true;
            }
            let mut runs = records.runs.iter();
            let Some(target) = runs.find(|run| run.id == handoff.target_run_id) else {
                return false;
            };
            let delivery = handoff.delivery.as_ref().and_then(Option::as_ref);
            let own = |id: &ProviderThreadId| {
                records
                    .provider_threads
                    .iter()
                    .any(|thread| thread.id == *id)
            };
            let settled = delivery.is_some_and(|delivery| delivery.status != Delivery::Pending)
                && !handoff.from_provider_thread_ids.is_empty()
                && handoff.from_provider_thread_ids.iter().all(own);
            handoff.to_provider_thread_id == self.provider_thread.id
                && match target.status {
                    RunStatus::Failed
                    | RunStatus::Interrupted
                    | RunStatus::Cancelled
                    | RunStatus::RolledBack => !settled,
                    RunStatus::Completed => {
                        delivery.is_none() && self.commands.contains(&target.user_message_id)
                    }
                    _ => false,
                }
        })
    }

    async fn have_items(&self, runs: &[RunId]) -> Result<bool, Halt> {
        let filter = RecordFilter {
            turn_item_run_ids: Some(runs.iter().cloned().map(Some).collect()),
            ..RecordFilter::default()
        };
        let stored = self.read(&[RecordField::TurnItems], filter).await?;
        Ok(stored.turn_items.iter().any(|item| match item {
            TurnItem::UserMessage(item) => item.run_id.as_ref().is_some_and(|id| runs.contains(id)),
            TurnItem::AssistantMessage(item) => {
                item.run_id.as_ref().is_some_and(|id| runs.contains(id))
            }
            _ => false,
        }))
    }
}
