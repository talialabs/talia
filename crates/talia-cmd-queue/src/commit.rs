//! The events and effects that make a queued run a starting one
//! (`Orchestrator.ts:3513-3921`).

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CheckpointScopeKind as ScopeKind,
    OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2ProviderSessionDetached as SessionDetached,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemUserMessage as UserMessage,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_kernel::{DispatchError, EffectRequest, PendingEffect, RecordFilter, SwitchHandoffs};
use talia_model::*;
use talia_provider::ProviderAdapter;
use talia_rules as rules;

use crate::Queue;
use crate::common::{failed, is_held, optional, start_command, unbuilt, value};
use crate::start::Next;

/// Everything about a start that has been decided.
pub(crate) struct Start<'a> {
    pub records: &'a ThreadRecords,
    pub next: &'a Next,
    /// As stored, or new.
    pub thread: ProviderThread,
    pub adapter: Arc<dyn ProviderAdapter>,
    /// Sessions the switch replaces, also those that stay up because they are
    /// busy.
    pub released: &'a [ProviderSessionId],
    pub detached: &'a [&'a ProviderSession],
    /// The conversation of another instance that this one goes on with.
    pub resumed: Option<&'a ProviderThread>,
    /// What the agent is told of the conversation.
    pub told: SwitchHandoffs,
    pub superseded: Option<&'a ContextTransfer>,
    pub selection_changed: bool,
    pub ended: Option<&'a RunId>,
}

impl Start<'_> {
    /// An event of the thread, on the run's agent.
    fn draft(&self, body: EventBody) -> EventDraft {
        let thread_id = self.records.thread.id.clone();
        EventDraft::new(thread_id, self.next.now, body)
            .instance(self.next.run.provider_instance_id.clone())
    }

    /// An event of the run.
    fn of_run(&self, body: EventBody) -> EventDraft {
        let run = self.draft(body).run(self.next.run.id.clone());
        run.node(self.next.root_node.id.clone())
    }

    fn detach_reason(&self) -> &'static str {
        match self.next.is_fresh() {
            true => rules::FRESH_CONTEXT_DETACH_REASON,
            false => "Provider or model selection changed.",
        }
    }

    /// `wakeWorkStartedAt`: a wake continues the work before it, and so does an
    /// agent's message unless someone started the queue.
    fn work_started_at(&self, explicit: bool) -> Option<Option<Timestamp>> {
        let message = &self.next.message;
        let from_agent = message.created_by == Actor::Agent
            && message.creation_source == CreationSource::Mcp
            && value(&message.sender_thread_id).is_some();
        let wakes = value(&message.notification).is_some()
            || value(&message.delegated_completion).is_some()
            || value(&self.next.run.restart_continuation_of_run_id).is_some();
        if !wakes && (!from_agent || explicit) {
            return None;
        }
        let started = |run: &&Run| run.started_at.map(|at| (at, run.ordinal));
        let previous = { self.records.runs.iter() }
            .filter(|run| run.started_at.is_some())
            .max_by_key(started)?;
        let since = value(&previous.work_started_at).copied();
        Some(since.or(previous.started_at))
    }

    /// The message as the timeline shows it.
    /// `tasks` are those a wake may speak of.
    fn prompt_item(&self, tasks: &[Subagent]) -> TurnItem {
        let (records, next) = (self.records, self.next);
        let (run, message, now) = (&next.run, &next.message, next.now);
        let stored = records.turn_items.iter().find_map(|item| match item {
            TurnItem::UserMessage(item)
                if item.run_id.as_ref() == Some(&run.id) && item.message_id == message.id =>
            {
                Some(item.as_ref().clone())
            }
            _ => None,
        });
        let mut item = stored.unwrap_or_else(|| UserMessage {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: derive::user_turn_item(&message.id),
            thread_id: records.thread.id.clone(),
            run_id: Some(run.id.clone()),
            node_id: Some(next.root_node.id.clone()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: next.ordinal * 100,
            status: ItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: now,
            created_by: message.created_by,
            creation_source: message.creation_source,
            r#type: Default::default(),
            message_id: message.id.clone(),
            scheduled_task_id: optional(&message.scheduled_task_id),
            sender_thread_id: optional(&message.sender_thread_id),
            linked_sender: optional(&message.linked_sender),
            idle_compaction: optional(&message.idle_compaction),
            workflow_script: None,
            retry_of_run_id: optional(&message.retry_of_run_id),
            fresh_context: None,
            input_intent: InputIntent::QueuedTurn,
            text: message.text.clone(),
            text_omitted: None,
            context: optional(&message.context),
            attachments: message.attachments.clone(),
            model_switch: None,
        });
        if next.is_fresh() {
            item.fresh_context = Some(Some(true));
        }
        item.provider_thread_id = Some(self.thread.id.clone());
        item.input_intent = InputIntent::QueuedTurn;
        item.status = ItemStatus::Completed;
        item.started_at = Some(now);
        item.completed_at = Some(now);
        item.updated_at = now;
        // A handoff above it says so already.
        let unsaid = self.told.active().is_none();
        let switch = rules::model_switch_since(records, &run.model_selection, None);
        if let Some(switch) = switch.filter(|_| unsaid) {
            item.model_switch = Some(Some(switch));
        }
        rules::notification_turn_item(item, message, tasks)
    }
}

impl Queue {
    pub(crate) async fn commit(&self, mut start: Start<'_>) -> Result<(), DispatchError> {
        let (records, next) = (start.records, start.next);
        let (thread_id, run, now) = (&records.thread.id, &next.run, next.now);
        let scope = self.scope(&start).await?;
        let session_id = match &start.thread.provider_session_id {
            Some(id) if start.resumed.is_none() && !start.released.contains(id) => id.clone(),
            _ => self.new_session_id(&start).await?,
        };
        let explicit = is_held(run)
            || match start.ended {
                None => true,
                Some(ended) => self.was_stopped(thread_id, ended).await?,
            };

        let moved = next.scope.as_ref().is_none_or(|stored| *stored != scope)
            || next.reserved.id != start.thread.id
            || next.attempt.provider_instance_id != run.provider_instance_id;
        let thread = &mut start.thread;
        thread.provider_session_id = Some(session_id);
        if thread.status != ProviderThreadStatus::Error {
            thread.status = ProviderThreadStatus::NotLoaded;
        }
        thread.first_run_ordinal.get_or_insert(next.ordinal);
        thread.last_run_ordinal = Some(next.ordinal);
        thread.updated_at = now;
        let told = { start.told.switch.iter() }.map(|switch| &switch.handoff);
        let told = told.chain(start.told.imported.iter().map(|(handoff, _)| handoff));
        thread
            .handoff_ids
            .extend(told.map(|handoff| handoff.id.clone()));

        let tasks = match value(&next.message.delegated_completion) {
            Some(wake) => {
                let filter = RecordFilter {
                    subagent_run_ids: Some(vec![wake.parent_run_id.clone()]),
                    ..Default::default()
                };
                let found = self.read(thread_id, &[RecordField::Subagents], filter);
                found.await?.subagents
            }
            None => Vec::new(),
        };

        let mut events = Vec::new();
        if start.selection_changed {
            let mut thread = records.thread.clone();
            let same_agent = thread.provider_instance_id == run.provider_instance_id;
            thread.provider_instance_id = run.provider_instance_id.clone();
            thread.model_selection = run.model_selection.clone();
            thread.updated_at = now;
            let thread = Box::new(thread);
            events.push(start.draft(match same_agent {
                true => EventBody::ThreadModelSelectionUpdated(thread),
                false => EventBody::ThreadProviderSwitched(thread),
            }));
        }
        let of_run = |body| start.draft(body).run(run.id.clone());
        if let Some(switch) = &start.told.switch {
            let transfer = Box::new(switch.transfer.clone());
            events.push(of_run(EventBody::ContextTransferCreated(transfer)));
            let handoff = Box::new(switch.handoff.clone());
            events.push(of_run(EventBody::ContextHandoffUpdated(handoff)));
        }
        if let Some((handoff, _)) = &start.told.imported {
            let handoff = Box::new(handoff.clone());
            events.push(of_run(EventBody::ContextHandoffUpdated(handoff)));
        }
        if let Some(transfer) = start.superseded {
            let instance = run.provider_instance_id.clone();
            let run_id = run.id.clone();
            let event = rules::fork_transfer_superseded_event(transfer, run_id, instance, now);
            events.push(event);
        }
        if let Some((_, item)) = start.told.active() {
            let item = Box::new(item.clone());
            events.push(start.of_run(EventBody::TurnItemUpdated(item)));
        }
        for session in start.detached {
            let body = EventBody::ProviderSessionDetached(Box::new(SessionDetached {
                provider_session_id: session.id.clone(),
                detached_at: now,
                reason: Some(Some(start.detach_reason().to_owned())),
            }));
            let mut event = EventDraft::new(thread_id.clone(), now, body)
                .instance(session.provider_instance_id.clone());
            event.driver = Some(session.driver.clone());
            events.push(event);
        }
        if moved {
            let provider_thread_id = Some(start.thread.id.clone());
            let mut scope = scope;
            scope.provider_thread_id = provider_thread_id.clone();
            let mut node = next.root_node.clone();
            node.provider_thread_id = provider_thread_id.clone();
            node.checkpoint_scope_id = Some(scope.id.clone());
            let mut attempt = next.attempt.clone();
            attempt.provider_instance_id = run.provider_instance_id.clone();
            attempt.provider_thread_id = start.thread.id.clone();
            events.extend([
                start.of_run(EventBody::CheckpointScopeCreated(Box::new(scope))),
                start.of_run(EventBody::NodeUpdated(Box::new(node))),
                start.of_run(EventBody::RunAttemptUpdated(Box::new(attempt))),
            ]);
        }
        let thread = Box::new(start.thread.clone());
        events.push(start.draft(EventBody::ProviderThreadUpdated(thread)));
        let item = Box::new(start.prompt_item(&tasks));
        events.push(start.of_run(EventBody::TurnItemUpdated(item)));
        let mut starting = run.clone();
        starting.provider_thread_id = Some(start.thread.id.clone());
        starting.ordinal = next.ordinal;
        starting.status = RunStatus::Starting;
        starting.queue_position = Some(None);
        starting.started_at = None;
        let told = start.told.active();
        starting.context_handoff_id = told.map(|(handoff, _)| handoff.id.clone());
        if let Some(since) = start.work_started_at(explicit) {
            starting.work_started_at = Some(since);
        }
        events.push(start.of_run(EventBody::RunUpdated(Box::new(starting))));

        let effects = self.effects(&start);
        self.write(thread_id, events, effects).await
    }

    fn effects(&self, start: &Start<'_>) -> Vec<PendingEffect> {
        let run_id = &start.next.run.id;
        let command_id = start_command(run_id);
        let effect = |what: String, request| PendingEffect {
            id: format!("effect:{command_id}:{what}"),
            command_id: command_id.clone(),
            thread_id: start.records.thread.id.clone(),
            request,
            available_at: None,
        };
        let mut effects: Vec<PendingEffect> = { start.detached.iter() }
            .map(|session| {
                // Its process still has the conversation that goes on elsewhere.
                let left = start
                    .resumed
                    .filter(|thread| thread.provider_session_id.as_ref() == Some(&session.id));
                let request = EffectRequest::SessionDetach {
                    provider_session_id: session.id.clone(),
                    detail: Some(start.detach_reason().to_owned()),
                    revoke_mcp_credential: None,
                    handoff_provider_thread: left.cloned().map(Box::new),
                    handoff_run_id: left.map(|_| run_id.clone()),
                };
                effect(format!("provider-session.detach:{}", session.id), request)
            })
            .collect();
        // A restart can put the run back into the queue after its first start
        // effect was cancelled, so the id is new every time.
        let unique = self.services().env.get().event_id();
        let request = EffectRequest::TurnStart {
            run_id: run_id.clone(),
        };
        effects.push(effect(
            format!("provider-turn.start:{run_id}:{unique}"),
            request,
        ));
        effects
    }

    /// The scope the run's checkpoints belong to. The thread may have moved
    /// between worktree and checkout while the message waited.
    async fn scope(&self, start: &Start<'_>) -> Result<CheckpointScope, DispatchError> {
        let (thread, next) = (&start.records.thread, start.next);
        let run = &next.run;
        let worktree = thread.worktree_path.as_ref().map(|path| path.as_str());
        let stored = next.scope.as_ref();
        if let Some(scope) = stored
            && worktree == Some(scope.cwd.as_str())
        {
            return Ok(scope.clone());
        }
        let Some(policy) = self.services().policy.get() else {
            return Err(unbuilt(&run.id, "Finding the folder of a thread"));
        };
        let policy = policy.resolve(thread, &run.model_selection, false).await;
        let cwd = policy.map_err(|error| failed(&run.id, error))?.cwd;
        let cwd = match cwd.or_else(|| worktree.map(str::to_owned)) {
            Some(cwd) => cwd,
            None => std::env::current_dir()
                .map_err(|error| failed(&run.id, error))?
                .to_string_lossy()
                .into_owned(),
        };
        if let Some(scope) = stored.filter(|scope| scope.cwd.as_str() == cwd) {
            return Ok(scope.clone());
        }
        // `makeRootRunScope` (`CheckpointService.ts:327`). It touches no files.
        Ok(CheckpointScope {
            id: derive::checkpoint_scope(&thread.id, "root"),
            thread_id: thread.id.clone(),
            run_id: Some(run.id.clone()),
            node_id: next.root_node.id.clone(),
            parent_scope_id: None,
            provider_thread_id: Some(start.thread.id.clone()),
            kind: ScopeKind::RootRun,
            ordinal_within_parent: 0,
            advances_app_run_count: true,
            cwd: cwd.try_into().map_err(|error| failed(&run.id, error))?,
            label: None,
            repository_path: None,
            created_at: next.now,
        })
    }

    /// `providerSessionIdFor`.
    async fn new_session_id(&self, start: &Start<'_>) -> Result<ProviderSessionId, DispatchError> {
        let run = &start.next.run;
        let capabilities = start.adapter.capabilities().await;
        let sessions = capabilities
            .map_err(|error| failed(&run.id, error))?
            .sessions;
        let instance = &run.provider_instance_id;
        if sessions.supports_multiple_provider_threads_per_session {
            return Ok(derive::provider_session(instance));
        }
        let uuid = self.services().env.get().uuids.v4();
        let thread_id = start.records.thread.id.as_str();
        let id = talia_prims::ids::provider_session(instance.as_str(), thread_id, &uuid);
        ProviderSessionId::new(id).map_err(|error| failed(&run.id, error))
    }

    /// Resume can clear the hold before the stopped run ends; its Stop mark
    /// still makes the start one that someone asked for.
    async fn was_stopped(&self, thread_id: &ThreadId, run: &RunId) -> Result<bool, DispatchError> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_statuses: Some(vec!["completed"]),
            turn_item_run_ids: Some(vec![Some(run.clone())]),
            ..Default::default()
        };
        let read = self.read(thread_id, &[RecordField::TurnItems], filter);
        Ok(!read.await?.turn_items.is_empty())
    }
}
