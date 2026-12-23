//! The first turn of a forked thread, in a copy of the source's native
//! conversation or told of it, and what a side chat is told of its parent
//! (`ProviderTurnStartService.ts:1112-1181, 2427-2640, 3016-3032`).

use std::collections::HashSet;
use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2ContextHandoffStatus as HandoffStatus,
    OrchestrationV2ContextHandoffStrategy as Strategy,
    OrchestrationV2ContextTransferResolution as Resolution,
    OrchestrationV2ContextTransferResolutionVariant0 as Native,
    OrchestrationV2ContextTransferResolutionVariant1 as Portable,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType, OrchestrationV2ProviderRef,
    OrchestrationV2TurnItemStatus, OrchestrationV2TurnItemSystemNotice as Notice,
};
use talia_kernel::{ReadError, RecordFilter, Write};
use talia_model::*;
use talia_prims::ids;
use talia_provider::*;
use talia_rules::TurnItemFields;
use talia_rules::handoff::{self as rules, Route};
use talia_rules::{can_fork_busy_source_natively, is_active_run, latest_provider_turn_for_attempt};

use crate::checks::{is_of_undone_fork, is_pending};
use crate::delivery::Prompt;
use crate::failure::{self, Class};
use crate::handoff::delivery;
use crate::load::Loaded;
use crate::records;
use crate::settle;
use crate::starter::{Halt, Start, StartError};

/// How a fork's first turn got the source's conversation.
#[derive(Clone, Debug)]
pub(crate) enum Forked {
    /// The agent copied its native conversation.
    Copied(Box<ContextTransfer>),
    /// The agent is told it, though it was to copy it.
    Told(ContextHandoffId),
}

/// `nativeForkTransfer`
pub(crate) fn pending_native_fork(records: &ThreadRecords, run: &Run) -> Option<ContextTransfer> {
    let mut transfers = records.context_transfers.iter();
    let fork = transfers.find(|transfer| {
        transfer.r#type == TransferType::Fork
            && transfer.target_thread_id == records.thread.id
            && transfer.target_run_id.as_ref() == Some(&run.id)
            && transfer.status == TransferStatus::Pending
            && transfer.resolution.is_none()
    });
    fork.cloned()
}

fn is_fresh(run: &Run) -> bool {
    run.fresh_context.flatten() == Some(true)
}

/// Whether this tells a side chat what its parent did.
pub(crate) fn is_side_chat_handoff(thread: &Thread, handoff: &ContextHandoff) -> bool {
    thread.lineage.side_chat.flatten() == Some(true)
        && handoff.strategy == Strategy::ManualContext
        && handoff.transfer_id.as_ref().is_some_and(Option::is_some)
}

/// What a side chat is told of its parent: until an agent takes it, and again
/// when the conversation moves to a new native session.
#[derive(Clone, Debug, Default)]
pub(crate) struct SideChat {
    active: Vec<ContextHandoff>,
    /// Not told yet.
    waiting: Option<ContextHandoff>,
}

impl SideChat {
    /// Whether this run takes the history of the parent along.
    pub fn carries(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn of(records: &ThreadRecords, run: &Run, commands: &HashSet<MessageId>) -> Self {
        let handoffs = records.context_handoffs.iter().filter(|handoff| {
            is_side_chat_handoff(&records.thread, handoff) && handoff.status == HandoffStatus::Ready
        });
        let active: Vec<ContextHandoff> = handoffs.cloned().collect();
        let waiting = active.iter().find(|handoff| {
            handoff.delivery.is_none() && is_pending(records, run, None, commands, handoff)
        });
        Self {
            waiting: waiting.filter(|_| !is_fresh(run)).cloned(),
            active,
        }
    }
}

impl Start {
    /// A thread that begins again leaves its parent's part behind. The fresh run
    /// of a schedule is a conversation beside it, which does not.
    pub async fn retire_side_chat(&self) -> Result<(), Halt> {
        let (records, run) = (self.records(), self.run());
        let active = &self.side_chat.active;
        if active.is_empty()
            || !is_fresh(run)
            || records::is_scheduled_fresh_run(run, &records.turn_items)
        {
            return Ok(());
        }
        let now = self.env().now();
        let retired = active.iter().cloned().map(|mut handoff| {
            handoff.status = HandoffStatus::Superseded;
            handoff.updated_at = now;
            let body = EventBody::ContextHandoffUpdated(Box::new(handoff));
            let draft = self.draft(now, body).run(run.id.clone());
            draft.with_id(self.env().event_id())
        });
        self.write_starting(retired.collect()).await
    }

    /// What the session `native` must be told of the parent, when it is told
    /// `handoffs` (`sideChatHandoffForThread`).
    pub fn side_chat_for(
        &self,
        native: Option<&str>,
        handoffs: &[ContextHandoff],
    ) -> Option<ContextHandoff> {
        let (records, run) = (self.records(), self.run());
        if is_fresh(run) {
            return None;
        }
        let SideChat { active, waiting } = &self.side_chat;
        if waiting.is_some() || active.is_empty() {
            return waiting.clone();
        }
        if records::context_boundary(&records.runs, &records.turn_items) > 0 {
            return None;
        }
        let mut handoffs = handoffs.iter();
        let full = handoffs.any(|handoff| handoff.strategy == Strategy::FullThreadSummary);
        let mut active = active.iter();
        let untold = active.find(|handoff| {
            // Native ids are unique within one provider thread only.
            let told = handoff.to_provider_thread_id == self.provider_thread.id
                && delivery(handoff)
                    .is_some_and(|delivery| Some(delivery.native_thread_id.as_str()) == native);
            !told && (full || is_of_undone_fork(records, run, handoff))
        });
        untold.cloned()
    }

    /// The transfer, now that the turn runs in a copy.
    pub fn consumed_fork(
        &self,
        mut transfer: ContextTransfer,
        native: OrchestrationV2ProviderRef,
        now: Timestamp,
    ) -> ContextTransfer {
        let run = self.run();
        transfer.target_provider_instance_id = Some(run.provider_instance_id.clone());
        transfer.target_run_id = Some(run.id.clone());
        transfer.status = TransferStatus::Consumed;
        transfer.resolution = Some(Resolution::Variant0(Native {
            strategy: Default::default(),
            provider_thread_ref: native,
        }));
        transfer.error = None;
        transfer.updated_at = now;
        transfer.consumed_at = Some(now);
        transfer
    }

    /// Has the agent copy the source's conversation. When it cannot, a new
    /// session is told it.
    pub async fn load_fork(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
        prompt: &Prompt,
        transfer: &ContextTransfer,
    ) -> Result<Loaded, Halt> {
        let source_id = &transfer.source_thread_id;
        let fields = [
            RecordField::Runs,
            RecordField::ProviderThreads,
            RecordField::Attempts,
            RecordField::ProviderTurns,
        ];
        let read = self
            .reads()
            .thread_records(source_id, &fields, RecordFilter::default());
        let mut source = read.await?;
        let none = || StartError::ForkSource(transfer.id.clone());
        let run_id = transfer.source_point.run_id.as_ref();
        let run_id = run_id.and_then(Option::as_ref);
        let mut runs = source.runs.iter();
        let run = runs.find(|run| Some(&run.id) == run_id).ok_or_else(none)?;
        let run = run.clone();
        let mut threads = source.provider_threads.iter();
        let from = threads.find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref());
        let from = from.ok_or_else(none)?.clone();

        let mut failed = None;
        if let Some(copy) = self.copy_of(session, policy, &source, &run, &from).await? {
            let error = match session.fork_thread(copy).await {
                Ok(loaded) => {
                    self.still_starting().await?;
                    let handoffs = self.carried.clone();
                    let earlier = self.earlier(&loaded, handoffs, false, prompt).await?;
                    let mut loaded = Loaded::same(loaded, earlier);
                    loaded.forked = Some(Forked::Copied(Box::new(transfer.clone())));
                    return Ok(loaded);
                }
                Err(error) => error,
            };
            if self.will_retry {
                return Err(error.into());
            }
            self.still_starting().await?;
            let run_id = self.run().id.as_str();
            tracing::warn!(run = run_id, %error, "the agent could not copy the conversation; the fork starts in a new one");
            let message = failure::start_message(&error);
            let failure = failure::failure(Class::ProviderError, &message, None);
            failed = Some(String::from(failure.message));
            // It took a while: the source may have gone on.
            let fields = [RecordField::Runs, RecordField::Attempts];
            let filter = RecordFilter::default();
            let now = self.reads().thread_records(source_id, &fields, filter);
            let now = now.await?;
            (source.runs, source.attempts) = (now.runs, now.attempts);
        }
        self.tell_fork(
            session, policy, prompt, transfer, &source, &run, from, failed,
        )
        .await
    }

    /// What to ask for, unless the source's conversation cannot be copied now:
    /// it may have started a turn since the run was planned.
    async fn copy_of(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
        source: &ThreadRecords,
        run: &Run,
        from: &ProviderThread,
    ) -> Result<Option<ForkThread>, ReadError> {
        let mut attempts = source.attempts.iter();
        let attempt = attempts.find(|attempt| Some(&attempt.id) == run.active_attempt_id.as_ref());
        let turns = &source.provider_turns;
        let latest = latest_provider_turn_for_attempt(turns, attempt.map(|attempt| &attempt.id));
        let turn = latest.or_else(|| {
            let id = attempt?.provider_turn_id.as_ref()?;
            turns.iter().find(|turn| turn.id == *id)
        });
        let mut later = source.runs.iter();
        let busy = later.any(|later| later.ordinal > run.ordinal && is_active_run(later));
        let capabilities = &session.provider_session().capabilities;
        let bounded = turn.is_some_and(|turn| turn.native_turn_ref.is_some());
        if !matches!(run.status, RunStatus::Completed | RunStatus::Waiting)
            || (busy && !can_fork_busy_source_natively(capabilities, bounded))
        {
            return Ok(None);
        }
        // Turns that were taken back are not in the conversation any more, so
        // none of them can bound the copy.
        let gone: HashSet<&RunId> = { source.runs.iter() }
            .filter(|run| run.status == RunStatus::RolledBack)
            .map(|run| &run.id)
            .collect();
        let gone: HashSet<&RunAttemptId> = { source.attempts.iter() }
            .filter(|attempt| gone.contains(&attempt.run_id))
            .map(|attempt| &attempt.id)
            .collect();
        let kept = turns.iter().filter(|turn| {
            let attempt = turn.run_attempt_id.as_ref();
            attempt.is_none_or(|attempt| !gone.contains(attempt))
        });
        let filter = RecordFilter {
            message_ids: Some(vec![run.user_message_id.clone()]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Messages];
        let messages = self
            .reads()
            .thread_records(&source.thread.id, &fields, filter);
        let mut messages = messages.await?.messages.into_iter();
        Ok(Some(ForkThread {
            source: from.clone(),
            source_turns: kept.cloned().collect(),
            turn: turn.map(|turn| turn.id.clone()),
            message: messages.find(|message| message.id == run.user_message_id),
            target_thread: self.thread().id.clone(),
            owner_node: None,
            model_selection: Some(self.run().model_selection.clone()),
            runtime_policy: Some(policy.clone()),
        }))
    }

    /// Starts a new session that is told the source's conversation; `failed`
    /// says why it was not copied, when that was tried.
    #[allow(clippy::too_many_arguments)]
    async fn tell_fork(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
        prompt: &Prompt,
        transfer: &ContextTransfer,
        source: &ThreadRecords,
        source_run: &Run,
        from: ProviderThread,
        failed: Option<String>,
    ) -> Result<Loaded, Halt> {
        let (thread, run) = (self.thread(), self.run());
        let items = self.handoffs()?;
        let items = items.fork_items(self.reads(), source, source_run, &thread.id);
        let items = items.await?;
        let now = self.env().now();
        let id = ids::context_handoff(
            thread.id.as_str(),
            source_run.provider_instance_id.as_str(),
            run.provider_instance_id.as_str(),
            &self.env().uuids.v4(),
        );
        let route = Route {
            id: ContextHandoffId::new(id).expect("the id has a prefix"),
            transfer_id: Some(transfer.id.clone()),
            thread_id: thread.id.clone(),
            target_run_id: run.id.clone(),
            from: vec![from.id],
            to: self.provider_thread.id.clone(),
            covered: rules::covered_ordinals(&source.runs, items.iter().map(|item| item.run_id())),
            now,
        };
        let items: Vec<&TurnItem> = items.iter().collect();
        let strategy = Strategy::FullThreadSummary;
        let handoff = rules::provider_handoff(route, &thread.id, strategy, &items, &source.runs);

        // The attempt may have left the session half in the other conversation.
        let force_new = failed.is_some();
        let mut existing = self.provider_thread.clone();
        existing.forked_from = None;
        if force_new {
            existing.native_thread_ref = None;
        }
        let loaded = self.ensure(session, policy, existing, force_new).await;
        let loaded = self.loaded(loaded).await?;

        let mut resolved = transfer.clone();
        resolved.target_provider_instance_id = Some(run.provider_instance_id.clone());
        resolved.status = TransferStatus::ResolvedPortable;
        resolved.resolution = Some(Resolution::Variant1(Portable {
            strategy: Default::default(),
            context_handoff_id: handoff.id.clone(),
        }));
        resolved.error = None;
        resolved.updated_at = now;
        let mut bodies = vec![
            EventBody::ContextHandoffUpdated(Box::new(handoff.clone())),
            EventBody::ContextTransferUpdated(Box::new(resolved)),
        ];
        if let Some(why) = failed {
            let notice = TurnItem::SystemNotice(Box::new(self.fork_notice(&why, now)));
            bodies.push(EventBody::TurnItemUpdated(Box::new(notice)));
        }
        let events = bodies.into_iter().map(|body| {
            let draft = self.draft(now, body).run(run.id.clone());
            draft.with_id(self.env().event_id())
        });
        let write = Write {
            events: events.collect(),
            ..Write::default()
        };
        self.sink().write(write).await?;
        self.still_starting().await?;

        let id = handoff.id.clone();
        let handoffs = [handoff].into_iter().chain(self.carried.iter().cloned());
        let earlier = self.earlier(&loaded, handoffs.collect(), false, prompt);
        let mut loaded = Loaded::same(loaded.clone(), earlier.await?);
        loaded.forked = Some(Forked::Told(id));
        Ok(loaded)
    }

    fn fork_notice(&self, why: &str, now: Timestamp) -> Notice {
        let run = self.run();
        Notice {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: derive::run_signal_turn_item(&run.id, "native-fork-fallback"),
            thread_id: run.thread_id.clone(),
            run_id: Some(run.id.clone()),
            node_id: Some(self.starting.root_node.id.clone()),
            provider_thread_id: Some(self.provider_thread.id.clone()),
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: settle::last_ordinal(&self.records().turn_items, &run.id) + 1,
            status: OrchestrationV2TurnItemStatus::Completed,
            title: Some("Native fork failed".to_owned()),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: Default::default(),
            message: format!(
                "Could not fork the source conversation natively ({why}). Started a fresh session with its history."
            ),
            level: None,
            mcp_sign_in: None,
        }
    }
}
