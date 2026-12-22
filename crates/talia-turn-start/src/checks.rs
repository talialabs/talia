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
use talia_rules::expand_assistant_citations_for_provider;

use crate::failure::{self, Class};
use crate::handoff::delivery;
use crate::prompt;
use crate::records;
use crate::rewound::Rewound;
use crate::settle::{Ending, at_rest};
use crate::starter::{Halt, Start};

impl Start {
    /// Messages that cannot be sent at all.
    pub async fn check_message(&self, message: &Message) -> Result<(), Halt> {
        let expanded = expand_assistant_citations_for_provider(&message.text);
        if js::utf16_len(&expanded) > prompt::MAX_INPUT {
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
    pub async fn check_supported(&self) -> Result<(), Halt> {
        let (records, run) = (self.records(), self.run());
        let fork = records.context_transfers.iter().any(|transfer| {
            transfer.r#type == TransferType::Fork
                && transfer.target_thread_id == self.thread().id
                && transfer.target_run_id.as_ref() == Some(&run.id)
                && transfer.status == TransferStatus::Pending
                && transfer.resolution.is_none()
        });
        if fork {
            let text = "This turn needs the earlier conversation handed over to the agent, which this server cannot do yet. Start a new thread to continue.";
            return Err(self.refuse(text).await);
        }
        Ok(())
    }
}

/// History that still waits for this run (`isPendingForRun`, 1087-1131).
pub(crate) fn pending_handoffs(
    records: &ThreadRecords,
    run: &Run,
    provider_thread: &ProviderThread,
    commands: &HashSet<MessageId>,
    rewound: &Rewound,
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
    // Rewinding a fork to its start can leave an empty native session, without
    // the turn that carried the source thread's history. Delivery skips a
    // session that holds it already.
    let fresh = run.fresh_context.flatten() == Some(true);
    let boundary = records::context_boundary(&records.runs, &records.turn_items);
    let of_undone_fork = |handoff: &ContextHandoff, target: &Run| {
        let id = handoff.transfer_id.as_ref().and_then(Option::as_ref);
        !fresh
            && target.status == RunStatus::RolledBack
            && target.ordinal >= boundary
            && records.context_transfers.iter().any(|transfer| {
                Some(&transfer.id) == id
                    && transfer.r#type == TransferType::Fork
                    && transfer.target_thread_id == records.thread.id
            })
    };
    let pending = records.context_handoffs.iter().filter(|handoff| {
        if handoff.status != Status::Ready || of_subagent(handoff) {
            return false;
        }
        if handoff.target_run_id == run.id || rewound.waits(&handoff.id) {
            return true;
        }
        let mut runs = records.runs.iter();
        let Some(target) = runs.find(|run| run.id == handoff.target_run_id) else {
            return false;
        };
        if of_undone_fork(handoff, target) {
            return true;
        }
        let from = &handoff.from_provider_thread_ids;
        let delivery = delivery(handoff);
        let settled = delivery.is_some_and(|delivery| delivery.status != Delivery::Pending)
            && !from.is_empty()
            && from.iter().all(own_thread);
        handoff.to_provider_thread_id == provider_thread.id
            && match target.status {
                RunStatus::Failed | RunStatus::Interrupted | RunStatus::Cancelled => !settled,
                RunStatus::Completed => {
                    delivery.is_none() && commands.contains(&target.user_message_id)
                }
                _ => false,
            }
    });
    pending.cloned().collect()
}
