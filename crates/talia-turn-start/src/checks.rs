//! Turns that end before the session opens because their message cannot be
//! sent, and the history that waits for a turn.

use std::collections::HashSet;
use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ContextHandoffDeliveryStatus as DeliveryStatus,
    OrchestrationV2ContextHandoffStatus as Status,
    OrchestrationV2ContextHandoffStrategy as Strategy,
    OrchestrationV2ContextTransferType as TransferType,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::SessionRuntime;
use talia_rules::expand_assistant_citations_for_provider;

use crate::failure::{self, Class};
use crate::fork;
use crate::handoff::delivery;
use crate::prompt;
use crate::records;
use crate::rewound::Rewound;
use crate::settle::{Ending, Outcome, at_rest};
use crate::starter::{Halt, Start};

impl Start {
    /// Messages that cannot be sent at all, and `/logout`, which the server
    /// answers itself.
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
            ending.failed(Class::ValidationError, text);
            return Err(self.settle(ending).await);
        }
        if !message.attachments.is_empty() || !js::trim(&message.text).starts_with('/') {
            return Ok(());
        }
        let native = self.last_native_thread();
        let (signal, title, outcome) =
            if prompt::is_compact_text(&message.text) && !self.context.has_conversation {
                let text = "Start a conversation before compacting this thread.";
                let failed = failure::failure(Class::ValidationError, text, None);
                let title = "Cannot compact an empty thread";
                ("empty-compaction", title, Outcome::Failed(failed))
            } else {
                let Some(sign_ins) = self.services.sign_ins.get() else {
                    return Ok(());
                };
                // A scheduled message keeps the author of its task.
                let by_person =
                    message.created_by == Actor::User && message.scheduled_task_id.is_none();
                let text = prompt::provider_text(message);
                let of = &native.provider_instance_id;
                let asked = sign_ins.prompt_command(of, &text, by_person);
                let (title, outcome) = match asked.await {
                    Ok(false) => return Ok(()),
                    Ok(true) => {
                        let input = js::trim(&message.text).to_owned();
                        let output = "Provider signed out";
                        (output, Outcome::Done { input, output })
                    }
                    Err(error) => {
                        let failed = failure::failure(Class::PermissionError, &error, None);
                        ("Provider sign-out failed", Outcome::Failed(failed))
                    }
                };
                ("provider-sign-out", title, outcome)
            };
        let ending = Ending {
            signal,
            title,
            outcome,
            item_provider_thread: Some(native.id.clone()),
            instance: Some(native.provider_instance_id.clone()),
            started: true,
            provider_thread: Some(at_rest(&self.provider_thread, self.env().now())),
        };
        Err(self.settle(ending).await)
    }

    /// A compaction carries no inline history, so while the whole summary of
    /// the conversation still waits, there is nothing for it to summarise.
    pub async fn check_compaction(
        &self,
        message: &Message,
        session: &Arc<dyn SessionRuntime>,
    ) -> Result<(), Halt> {
        if session.features().inject_history
            || !message.attachments.is_empty()
            || !prompt::is_compact_text(&message.text)
        {
            return Ok(());
        }
        let native = records::native_id(&self.provider_thread);
        let waits = self.carried.iter().any(|handoff| {
            handoff.strategy == Strategy::FullThreadSummary
                && delivery(handoff).is_none_or(|delivery| {
                    native != Some(delivery.native_thread_id.as_str())
                        || delivery.status == DeliveryStatus::Pending
                })
        });
        if !waits {
            return Ok(());
        }
        let outcome = Outcome::NothingToCompact {
            driver: session.driver().clone(),
            summary: "This thread's earlier conversation reaches the agent with your next \
                      message. Send a message before compacting.",
        };
        let ending = Ending {
            signal: "empty-compaction",
            title: "Nothing to compact yet",
            outcome,
            item_provider_thread: Some(self.provider_thread.id.clone()),
            instance: None,
            started: true,
            provider_thread: Some(at_rest(&self.provider_thread, self.env().now())),
        };
        Err(self.settle(ending).await)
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
}

/// Rewinding a fork to its start can leave an empty native session, without
/// the turn that carried the source thread's history. Delivery skips a session
/// that holds it already (`isForkHistoryOfRewoundRun`).
pub(crate) fn is_of_undone_fork(records: &ThreadRecords, run: &Run, of: &ContextHandoff) -> bool {
    let id = of.transfer_id.as_ref().and_then(Option::as_ref);
    let from_fork = records.context_transfers.iter().any(|transfer| {
        Some(&transfer.id) == id
            && transfer.r#type == TransferType::Fork
            && transfer.target_thread_id == records.thread.id
    });
    let mut runs = records.runs.iter();
    run.fresh_context.flatten() != Some(true)
        && from_fork
        && runs.any(|target| {
            target.id == of.target_run_id
                && target.status == RunStatus::RolledBack
                && target.ordinal >= records::context_boundary(&records.runs, &records.turn_items)
        })
}

/// History that still waits for this run (`handoffs`, 1087-1131).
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
    let pending = records.context_handoffs.iter().filter(|handoff| {
        !fork::is_side_chat_handoff(&records.thread, handoff)
            && !of_subagent(handoff)
            && (rewound.waits(&handoff.id)
                || is_pending(records, run, Some(&provider_thread.id), commands, handoff))
    });
    pending.cloned().collect()
}

/// `isPendingForRun`; `to` is `None` for history that any provider thread may
/// take.
pub(crate) fn is_pending(
    records: &ThreadRecords,
    run: &Run,
    to: Option<&ProviderThreadId>,
    commands: &HashSet<MessageId>,
    handoff: &ContextHandoff,
) -> bool {
    if handoff.status != Status::Ready {
        return false;
    }
    if handoff.target_run_id == run.id || is_of_undone_fork(records, run, handoff) {
        return true;
    }
    let mut runs = records.runs.iter();
    let Some(target) = runs.find(|run| run.id == handoff.target_run_id) else {
        return false;
    };
    let own_thread = |id: &ProviderThreadId| {
        let mut threads = records.provider_threads.iter();
        threads.any(|thread| thread.id == *id)
    };
    let from = &handoff.from_provider_thread_ids;
    let delivery = delivery(handoff);
    let settled = delivery.is_some_and(|delivery| delivery.status != DeliveryStatus::Pending)
        && !from.is_empty()
        && from.iter().all(own_thread);
    to.is_none_or(|to| handoff.to_provider_thread_id == *to)
        && match target.status {
            RunStatus::Failed | RunStatus::Interrupted | RunStatus::Cancelled => !settled,
            RunStatus::Completed => {
                delivery.is_none() && commands.contains(&target.user_message_id)
            }
            _ => false,
        }
}
