//! Turns that end before the session opens: messages that cannot be sent, and
//! what needs a part of upstream that is not built.

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2ContextHandoffDeliveryStatus as Delivery,
    OrchestrationV2ContextHandoffStatus as Status,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
};
use talia_model::*;
use talia_prims::js;

use crate::failure::{self, Class};
use crate::handoff::delivery;
use crate::prompt;
use crate::settle::{Ending, at_rest};
use crate::starter::{Halt, Start};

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
        let foreign = self.carried.iter().any(|handoff| !self.is_own(handoff));
        if fork || foreign {
            let text = "This turn needs the earlier conversation handed over to the agent, which this server cannot do yet. Start a new thread to continue.";
            return Err(self.refuse(text).await);
        }
        Ok(())
    }

    /// Whether a start of this provider thread made it: the messages it missed
    /// or the summary for a new session. Any other history comes from a fork, a
    /// provider switch or a side chat.
    fn is_own(&self, handoff: &ContextHandoff) -> bool {
        handoff.thread_id == self.thread().id
            && handoff.from_provider_thread_ids == [self.provider_thread.id.clone()]
            && handoff.to_provider_thread_id == self.provider_thread.id
    }
}

/// History that still waits for this run (`isPendingForRun`, 1070-1136). The
/// exceptions for rewound runs concern only the history of other threads,
/// which is refused in any case.
pub(crate) fn pending_handoffs(
    records: &ThreadRecords,
    run: &Run,
    provider_thread: &ProviderThread,
    commands: &HashSet<MessageId>,
) -> Vec<ContextHandoff> {
    let of_subagent = |handoff: &ContextHandoff| {
        let id = handoff.transfer_id.as_ref().and_then(Option::as_ref);
        records.context_transfers.iter().any(|transfer| {
            Some(&transfer.id) == id && transfer.r#type == TransferType::SubagentResult
        })
    };
    let own_thread = |id: &ProviderThreadId| {
        let mut threads = records.provider_threads.iter();
        threads.any(|thread| thread.id == *id)
    };
    let pending = records.context_handoffs.iter().filter(|handoff| {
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
        let from = &handoff.from_provider_thread_ids;
        let delivery = delivery(handoff);
        let settled = delivery.is_some_and(|delivery| delivery.status != Delivery::Pending)
            && !from.is_empty()
            && from.iter().all(own_thread);
        handoff.to_provider_thread_id == provider_thread.id
            && match target.status {
                RunStatus::Failed | RunStatus::Interrupted | RunStatus::Cancelled => !settled,
                RunStatus::RolledBack => !settled && *from != [provider_thread.id.clone()],
                RunStatus::Completed => {
                    delivery.is_none() && commands.contains(&target.user_message_id)
                }
                _ => false,
            }
    });
    pending.cloned().collect()
}
