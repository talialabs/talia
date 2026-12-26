//! One event of an agent becomes the events that are stored
//! (`ProviderEventIngestor.ts:1-541` and the switch in `normalize`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_agent_scope::AgentScopes;
use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2AppThreadSettledOverride as SettledOverride,
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2NotificationSource as Source,
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherRequestKind,
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2SubagentOrigin as SubagentOrigin,
    OrchestrationV2SubagentStatus as SubagentStatus, OrchestrationV2TurnItemStatus as ItemStatus,
    ProviderOptionSelection, ProviderOptionSelectionValue as OptionValue, lit,
};
use talia_kernel::{
    Cause, Dispatcher, Env, EventSink, Guard, HubResets, ProviderSnapshots, ReadError, Reads,
    RecordFilter, SessionEventStore, SinkError, VcsStatusRefresh, WorkRecord, Write, cause,
};
use talia_model::*;
use talia_provider::failure::{FailurePlace, failure_item};
use talia_provider::{AdapterEvent, SelectionChange, SteerStatus, TerminalStatus};

use crate::bounds::{bound_for_storage, with_step_durations};
use crate::items::{Active, End, ItemFields, given, is_ended_turn};
use crate::rewind::{rolled_back, runs_off_native_branch};

pub(crate) struct Ingestor {
    pub sink: Need<dyn EventSink>,
    pub reads: Need<dyn Reads>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub env: Need<Env>,
    /// Without it nobody knows why an agent was killed.
    pub scopes: Want<AgentScopes>,
    pub snapshots: Want<dyn ProviderSnapshots>,
    pub hub_resets: Want<dyn HubResets>,
    pub vcs: Want<dyn VcsStatusRefresh>,
}

/// Whose turn the events belong to.
pub(crate) struct Origin {
    pub driver: ProviderDriverKind,
    pub instance: ProviderInstanceId,
    pub thread: ThreadId,
    pub run: RunId,
    pub run_ordinal: u64,
    pub attempt: RunAttemptId,
    pub node: NodeId,
    pub provider_thread: ProviderThreadId,
}

/// Where an event comes from: a run's turn, or a session outside of any.
pub(crate) struct Reporter<'a> {
    pub driver: &'a ProviderDriverKind,
    pub instance: &'a ProviderInstanceId,
    pub thread: &'a ThreadId,
    pub turn: Option<&'a Origin>,
}

/// What must still hold when the events are committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum While {
    Always,
    /// The attempt is the run's current one and the run is running.
    Running,
    /// No later run has used the native conversation.
    OwnsThread,
    /// The work that the event has as going on did not end after the event: its
    /// write was held up.
    NotEndedSince,
}

/// `endedAfterSnapshot`: a Stop and the end of a session end stored work
/// directly, past the events that wait.
fn not_ended_since(event: &AdapterEvent) -> Guard {
    let (record, at) = match event {
        AdapterEvent::SubagentUpdated { subagent, .. } if subagent.status.active() => (
            WorkRecord::Subagent(subagent.id.clone()),
            Some(subagent.updated_at),
        ),
        AdapterEvent::NodeUpdated(node) if node.status.active() => {
            (WorkRecord::Node(node.id.clone()), node.started_at)
        }
        AdapterEvent::TurnItemUpdated { item, .. } if item.is_active() => (
            WorkRecord::TurnItem(item.id().clone()),
            Some(talia_rules::TurnItemFields::updated_at(&**item)),
        ),
        AdapterEvent::TurnUpdated { turn, .. } if !is_ended_turn(turn.status) => {
            (WorkRecord::ProviderTurn(turn.id.clone()), turn.started_at)
        }
        _ => return Guard::None,
    };
    at.map_or(Guard::None, |at| Guard::NotEndedAfter { record, at })
}

impl Origin {
    pub fn source(&self) -> Reporter<'_> {
        Reporter {
            driver: &self.driver,
            instance: &self.instance,
            thread: &self.thread,
            turn: Some(self),
        }
    }

    pub fn running(&self) -> Guard {
        Guard::RunCurrent {
            thread_id: self.thread.clone(),
            run_id: self.run.clone(),
            attempt_id: self.attempt.clone(),
            status: RunStatus::Running,
            unless_interrupt_requested: None,
        }
    }

    fn guard(&self, condition: While, event: &AdapterEvent) -> Guard {
        match condition {
            While::Always => Guard::None,
            While::NotEndedSince => not_ended_since(event),
            While::Running => self.running(),
            While::OwnsThread => Guard::ProviderThreadOwner {
                provider_thread_id: self.provider_thread.clone(),
                run_id: self.run.clone(),
                attempt_id: self.attempt.clone(),
                last_run_ordinal: self.run_ordinal,
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum IngestError {
    #[error("Failed to normalize provider event {event} for thread {thread}.")]
    Normalize {
        event: &'static str,
        thread: ThreadId,
        #[source]
        cause: Cause,
    },
    #[error("Failed to publish {count} normalized provider event(s).")]
    Publish {
        count: usize,
        #[source]
        cause: SinkError,
    },
}

/// Whether an error is, or was caused by, one whose text contains `text`.
/// SQLite's errors reach this crate behind interfaces, as text.
pub(crate) fn mentions(error: &(dyn std::error::Error + 'static), text: &str) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error.to_string().contains(text) {
            return true;
        }
        next = error.source();
    }
    false
}

/// A write that gives up on a lock has changed nothing, so it is repeated: a
/// run must not fail over a moment of contention.
const LOCK_RETRIES: usize = 2;

fn event_name(event: &AdapterEvent) -> &'static str {
    match event {
        AdapterEvent::AppThreadCreated { .. } => "app_thread.created",
        AdapterEvent::SessionUpdated(_) => "provider_session.updated",
        AdapterEvent::ThreadUpdated { .. } => "provider_thread.updated",
        AdapterEvent::ModelSelectionUpdated { .. } => "thread_model_selection.updated",
        AdapterEvent::TurnUpdated { .. } => "provider_turn.updated",
        AdapterEvent::NodeUpdated(_) => "node.updated",
        AdapterEvent::SubagentUpdated { .. } => "subagent.updated",
        AdapterEvent::MessageUpdated(_) => "message.updated",
        AdapterEvent::TurnItemUpdated { .. } => "turn_item.updated",
        AdapterEvent::SteerUpdated { .. } => "steer.updated",
        AdapterEvent::BackgroundWorkUpdated { .. } => "background_work.updated",
        AdapterEvent::BackgroundWorkLost { .. } => "background_work.lost",
        AdapterEvent::CommandOutput { .. } => "command_output.delta",
        AdapterEvent::PromptSuggestion { .. } => "prompt_suggestion.updated",
        AdapterEvent::RuntimeRequestUpdated { .. } => "runtime_request.updated",
        AdapterEvent::PlanUpdated(_) => "plan.updated",
        AdapterEvent::TurnTerminal { .. } => "turn.terminal",
    }
}

/// `opensLiveTurnQuestion`: a question a running turn waits on.
fn opens_question(request: &RuntimeRequest) -> bool {
    request.status == RequestStatus::Pending
        && request.kind == RequestKind::Variant1(OtherRequestKind::UserInput)
        && matches!(request.response_capability, ResponseCapability::Live(_))
        && request.provider_turn_id.is_some()
}

/// The thread as it is stored. Upstream decodes what an adapter reports before it
/// stores it (`ProviderEventIngestor.ts:325`), which fills every key that has a
/// decoding default; an adapter builds its records without those keys.
fn decoded(thread: &ProviderThread) -> Result<ProviderThread, serde_json::Error> {
    serde_json::from_value(talia_contracts::stored::to_value(thread)?)
}

/// Whether the event ends a turn, or a native subagent's work, on a usage limit.
fn ran_out(event: &AdapterEvent) -> bool {
    match event {
        AdapterEvent::TurnTerminal {
            status: TerminalStatus::Failed(failed),
            ..
        } => failed.failure.class == FailureClass::UsageLimit,
        // A native subagent's last failure comes without a turn of its own to end.
        AdapterEvent::TurnItemUpdated {
            item,
            retry_model: Some(_),
            ..
        } => matches!(&**item, TurnItem::Error(item)
            if item.failure.class == FailureClass::UsageLimit && item.status == ItemStatus::Failed),
        _ => false,
    }
}

pub(crate) fn end_of(status: &TerminalStatus) -> End {
    match status {
        TerminalStatus::Completed { .. } => End::Completed,
        TerminalStatus::Interrupted { .. } => End::Interrupted,
        TerminalStatus::Cancelled { .. } => End::Cancelled,
        TerminalStatus::Failed(_) => End::Failed,
    }
}

impl Ingestor {
    /// Stores what the event means and returns it. Empty when it meant nothing
    /// new, or when `condition` did not hold.
    pub async fn ingest(
        &self,
        origin: &Reporter<'_>,
        event: &AdapterEvent,
        condition: While,
    ) -> Result<Vec<Arc<StoredEvent>>, IngestError> {
        let mut stored = self.publish(origin, event, condition).await?;
        if stored.is_empty() {
            return Ok(stored);
        }
        match event {
            AdapterEvent::SubagentUpdated { subagent, .. } => {
                let written = self.unsettle_resumed(origin, subagent).await;
                stored.extend(written.map_err(|cause| IngestError::Publish { count: 1, cause })?);
            }
            AdapterEvent::AppThreadCreated { thread, .. } => {
                match self.recheck_branch(origin, &stored).await {
                    Ok(synced) => stored.extend(synced),
                    Err(error) => {
                        tracing::warn!(thread = %thread.id, %error, "could not check the branch of a subagent's thread again");
                    }
                }
            }
            _ => {}
        }
        if ran_out(event)
            && let Some(snapshots) = self.snapshots.get()
        {
            // At once: until the next check the list would show what it had.
            let (snapshots, instance) = (Arc::clone(snapshots), origin.instance.clone());
            tokio::spawn(async move { snapshots.refresh_usage(&instance).await });
        }
        Ok(stored)
    }

    /// A native subagent's thread has no runs, so no run's start takes it out of
    /// the settled list when the parent takes the subagent up again
    /// (`unsettleResumedSubagentThread`).
    async fn unsettle_resumed(
        &self,
        origin: &Reporter<'_>,
        subagent: &Subagent,
    ) -> Result<Vec<Arc<StoredEvent>>, SinkError> {
        let active = matches!(
            subagent.status,
            SubagentStatus::Pending | SubagentStatus::Running | SubagentStatus::Waiting
        );
        let (SubagentOrigin::ProviderNative, Some(child), Some(started), true) = (
            &subagent.origin,
            &subagent.child_thread_id,
            subagent.started_at,
            active,
        ) else {
            return Ok(Vec::new());
        };
        // Settled after the work started means the user settled it during the work.
        let settled = async || {
            let thread = self.reads.get().find_thread(child).await;
            let thread = thread.map_err(|error| SinkError::Write {
                event_count: 1,
                cause: Some(cause(error)),
            })?;
            Ok::<_, SinkError>(thread.filter(|thread| {
                thread.settled_override == Some(SettledOverride::Settled)
                    && thread.settled_at.is_some_and(|at| at <= started)
            }))
        };
        if settled().await?.is_none() {
            return Ok(Vec::new());
        }
        let _lock = self.dispatcher.get().lock_thread(child).await;
        let Some(thread) = settled().await? else {
            return Ok(Vec::new());
        };
        let now = self.env.get().now();
        let thread = Thread {
            settled_override: None,
            settled_at: None,
            unsettled_at: Some(Some(now)),
            updated_at: now,
            ..thread
        };
        let body = EventBody::ThreadUnsettled(Box::new(thread));
        self.append(origin, child, now, body).await
    }

    /// Git renames a branch before it looks for the threads on it. A thread
    /// made meanwhile has the old name although `HEAD` has the new one.
    async fn recheck_branch(
        &self,
        origin: &Reporter<'_>,
        stored: &[Arc<StoredEvent>],
    ) -> Result<Vec<Arc<StoredEvent>>, SinkError> {
        let child = stored.iter().find_map(|stored| match &stored.event.body {
            EventBody::ThreadCreated(thread) => Some(thread),
            _ => None,
        });
        let (Some(child), Some(vcs)) = (child, self.vcs.get()) else {
            return Ok(Vec::new());
        };
        let (Some(path), Some(branch)) = (&child.worktree_path, &child.branch) else {
            return Ok(Vec::new());
        };
        let Some(head) = vcs.checked_out_branch(path).await else {
            return Ok(Vec::new());
        };
        if head == **branch {
            return Ok(Vec::new());
        }
        let now = self.env.get().now();
        let thread = Thread {
            branch: head.as_str().try_into().ok(),
            updated_at: now,
            ..(**child).clone()
        };
        let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
        self.append(origin, &child.id, now, body).await
    }

    /// Stores one event about a thread, outside the turn's guard.
    async fn append(
        &self,
        origin: &Reporter<'_>,
        thread: &ThreadId,
        at: Timestamp,
        body: EventBody,
    ) -> Result<Vec<Arc<StoredEvent>>, SinkError> {
        let turn = origin.turn;
        let draft = EventDraft::new(thread.clone(), at, body).instance(origin.instance.clone());
        let draft = EventDraft {
            run_id: turn.map(|turn| turn.run.clone()),
            node_id: turn.map(|turn| turn.node.clone()),
            driver: Some(origin.driver.clone()),
            ..draft
        };
        let write = Write {
            events: vec![draft.with_id(self.env.get().event_id())],
            ..Write::default()
        };
        let written = self.sink.get().write(write).await?;
        Ok(written.events)
    }

    async fn publish(
        &self,
        origin: &Reporter<'_>,
        event: &AdapterEvent,
        condition: While,
    ) -> Result<Vec<Arc<StoredEvent>>, IngestError> {
        // Decisions about these read what is written here under the same lock.
        let locked = match event {
            AdapterEvent::AppThreadCreated { thread, .. } => Some(&thread.id),
            AdapterEvent::ModelSelectionUpdated { thread, .. } => Some(thread),
            AdapterEvent::RuntimeRequestUpdated { thread, request } if opens_question(request) => {
                Some(thread.as_ref().unwrap_or(origin.thread))
            }
            _ => None,
        };
        let _lock = match locked {
            Some(thread) => Some(self.dispatcher.get().lock_thread(thread).await),
            None => None,
        };
        let events =
            self.normalize(origin, event)
                .await
                .map_err(|cause| IngestError::Normalize {
                    event: event_name(event),
                    thread: origin.thread.clone(),
                    cause,
                })?;
        if events.is_empty() {
            return Ok(Vec::new());
        }
        let count = events.len();
        let moved = match (event, &events[0].body) {
            (
                AdapterEvent::SteerUpdated {
                    status: SteerStatus::Completed,
                    at_prompt_start: true,
                    ..
                },
                EventBody::TurnItemUpdated(item),
            ) if matches!(**item, TurnItem::UserMessage(_)) => Some(item.id().clone()),
            _ => None,
        };
        let write = |events| Write {
            events,
            guard: origin
                .turn
                .map_or(Guard::None, |turn| turn.guard(condition, event)),
            guard_pending_request_cancellations: match event {
                AdapterEvent::TurnTerminal { .. } | AdapterEvent::TurnUpdated { .. } => true,
                AdapterEvent::RuntimeRequestUpdated { request, .. } => {
                    request.kind == RequestKind::Variant1(OtherRequestKind::UserInput)
                }
                _ => false,
            },
            // Agents send an unchanged node again with every few words.
            skip_unchanged_node: matches!(event, AdapterEvent::NodeUpdated(_)),
            move_turn_item_to_end: moved.clone(),
            ..Write::default()
        };
        for _ in 0..LOCK_RETRIES {
            match self.sink.get().write(write(events.clone())).await {
                Err(error) if mentions(&error, "database is locked") => {}
                Err(cause) => return Err(IngestError::Publish { count, cause }),
                Ok(written) => return Ok(written.events),
            }
        }
        let written = self.sink.get().write(write(events)).await;
        written
            .map(|written| written.events)
            .map_err(|cause| IngestError::Publish { count, cause })
    }

    async fn normalize(
        &self,
        origin: &Reporter<'_>,
        event: &AdapterEvent,
    ) -> Result<Vec<Event>, Cause> {
        let at = self.env.get().now();
        let draft = |thread: &ThreadId, run: Option<&RunId>, node: Option<&NodeId>, body| {
            let turn = origin.turn;
            let draft = EventDraft::new(thread.clone(), at, body).instance(origin.instance.clone());
            let draft = EventDraft {
                run_id: run.or(turn.map(|turn| &turn.run)).cloned(),
                node_id: node.or(turn.map(|turn| &turn.node)).cloned(),
                driver: Some(origin.driver.clone()),
                ..draft
            };
            draft.with_id(self.env.get().event_id())
        };
        Ok(match event {
            AdapterEvent::AppThreadCreated {
                thread: offered,
                create_only,
            } => {
                let body = match self
                    .reads
                    .get()
                    .find_thread(&offered.id)
                    .await
                    .map_err(cause)?
                {
                    None => EventBody::ThreadCreated(offered.clone()),
                    Some(stored)
                        if *create_only
                            || (stored.title == offered.title
                                && same_selection(
                                    &stored.model_selection,
                                    &offered.model_selection,
                                )) =>
                    {
                        return Ok(Vec::new());
                    }
                    Some(stored) => EventBody::ThreadMetadataUpdated(Box::new(Thread {
                        title: offered.title.clone(),
                        model_selection: offered.model_selection.clone(),
                        updated_at: at,
                        ..stored
                    })),
                };
                vec![draft(&offered.id, None, None, body)]
            }
            AdapterEvent::ModelSelectionUpdated {
                thread,
                instance,
                model,
                changes,
            } => {
                let stored = self.reads.get().find_thread(thread).await.map_err(cause)?;
                let Some(stored) = stored.filter(|t| t.model_selection.instance_id == *instance)
                else {
                    return Ok(Vec::new());
                };
                let Some(selection) = changed_selection(&stored.model_selection, model, changes)
                else {
                    return Ok(Vec::new());
                };
                let body = EventBody::ThreadModelSelectionUpdated(Box::new(Thread {
                    model_selection: selection,
                    updated_at: at,
                    ..stored
                }));
                vec![draft(thread, None, None, body)]
            }
            AdapterEvent::SessionUpdated(session) => {
                let body = EventBody::ProviderSessionUpdated(session.clone());
                vec![draft(origin.thread, None, None, body)]
            }
            AdapterEvent::ThreadUpdated {
                thread,
                retained_native_turn_ids,
                ..
            } => {
                let app_thread = thread.app_thread_id.as_ref().unwrap_or(origin.thread);
                let stored = decoded(thread).map_err(cause)?;
                let body = EventBody::ProviderThreadUpdated(Box::new(stored));
                let mut events = vec![draft(app_thread, None, None, body)];
                if let Some(retained) = retained_native_turn_ids {
                    let gone = self.rewound(origin, app_thread, &thread.id, retained, at);
                    events.extend(gone.await?);
                }
                events
            }
            AdapterEvent::TurnUpdated {
                thread,
                turn,
                retained_requests,
            } => {
                let thread = thread.as_ref().unwrap_or(origin.thread);
                if self.repeats_ended_turn(thread, turn).await? {
                    return Ok(Vec::new());
                }
                let mut events = Vec::new();
                if is_ended_turn(turn.status) {
                    let kept = retained_requests.as_deref().unwrap_or_default();
                    events = self
                        .dismiss_requests(thread, &turn.id, kept, at, &draft)
                        .await?;
                }
                let body = EventBody::ProviderTurnUpdated(turn.clone());
                events.push(draft(thread, None, Some(&turn.node_id), body));
                events
            }
            AdapterEvent::NodeUpdated(node) => vec![draft(
                &node.thread_id,
                node.run_id.as_ref(),
                Some(&node.id),
                EventBody::NodeUpdated(node.clone()),
            )],
            AdapterEvent::SubagentUpdated { subagent, .. } => {
                let mut events = vec![draft(
                    &subagent.thread_id,
                    subagent.run_id.as_ref(),
                    Some(&subagent.id),
                    EventBody::SubagentUpdated(subagent.clone()),
                )];
                if let Some(child) = self.child_with_reported_model(subagent, at).await? {
                    let id = child.id.clone();
                    let body = EventBody::ThreadModelSelectionUpdated(Box::new(child));
                    events.push(draft(&id, None, None, body));
                }
                events
            }
            AdapterEvent::MessageUpdated(message) => vec![draft(
                &message.thread_id,
                message.run_id.as_ref(),
                message.node_id.as_ref(),
                EventBody::MessageUpdated(message.clone()),
            )],
            AdapterEvent::TurnItemUpdated { item, .. } => {
                let mut item = item.clone();
                bound_for_storage(&mut item);
                vec![item_event(&draft, item)]
            }
            AdapterEvent::RuntimeRequestUpdated { thread, request } => vec![draft(
                thread.as_ref().unwrap_or(origin.thread),
                None,
                Some(&request.node_id),
                EventBody::RuntimeRequestUpdated(request.clone()),
            )],
            AdapterEvent::PlanUpdated(plan) => {
                let mut plan = plan.clone();
                if let Plan::TodoList(list) = &mut *plan {
                    let previous = self.stored_plan(&list.thread_id, &list.id).await?;
                    with_step_durations(list, previous.as_ref(), at);
                    list.reported_by_run_id = origin.turn.map(|turn| Some(turn.run.clone()));
                }
                let (thread, run, node) = match &*plan {
                    Plan::ProposedPlan(plan) => (&plan.thread_id, &plan.run_id, &plan.node_id),
                    Plan::TodoList(plan) => (&plan.thread_id, &plan.run_id, &plan.node_id),
                };
                let (thread, run, node) = (thread.clone(), run.clone(), node.clone());
                let body = EventBody::PlanUpdated(plan);
                vec![draft(&thread, run.as_ref(), Some(&node), body)]
            }
            AdapterEvent::SteerUpdated {
                thread,
                run,
                message,
                status,
                ..
            } => {
                let id = derive::user_turn_item(message);
                let item = self
                    .reads
                    .get()
                    .turn_item(thread, &id)
                    .await
                    .map_err(cause)?;
                match item.and_then(|item| steered(&item, run, *status, at)) {
                    Some(item) => vec![item_event(&draft, Box::new(item))],
                    None => Vec::new(),
                }
            }
            AdapterEvent::BackgroundWorkUpdated { .. }
            | AdapterEvent::BackgroundWorkLost { .. }
            | AdapterEvent::CommandOutput { .. }
            | AdapterEvent::PromptSuggestion { .. } => Vec::new(),
            AdapterEvent::TurnTerminal {
                provider_thread,
                turn,
                status,
                prompt_dropped,
                retained_requests,
                ..
            } => {
                let kept = retained_requests.as_deref().unwrap_or_default();
                let thread = origin.thread;
                let mut events = self
                    .dismiss_requests(thread, turn, kept, at, &draft)
                    .await?;
                let ended = self.end_turn(thread, turn, end_of(status), *prompt_dropped, at);
                if let Some(turn) = ended.await? {
                    let node = turn.node_id.clone();
                    let body = EventBody::ProviderTurnUpdated(Box::new(turn));
                    events.push(draft(thread, None, Some(&node), body));
                }
                if let TerminalStatus::Failed(failed) = status {
                    let place = FailurePlace {
                        id: failed.item_id.clone(),
                        driver: origin.driver.clone(),
                        thread: thread.clone(),
                        run: origin.turn.map(|turn| turn.run.clone()),
                        node: origin.turn.map(|turn| turn.node.clone()),
                        provider_thread: provider_thread.clone(),
                        provider_turn: turn.clone(),
                        ordinal: failed.item_ordinal.unsigned_abs(),
                    };
                    let reported = self.reported(thread, &failed.failure).await?;
                    let item = failure_item(
                        place,
                        self.with_hub_reset(origin, &reported).await,
                        failed.retry.clone(),
                        failed.retry_started_at,
                        at,
                    );
                    events.push(item_event(&draft, Box::new(item)));
                }
                events
            }
        })
    }

    /// The failure as the user reads it: an agent that the kernel killed for
    /// its memory cannot say so itself (`ProviderEventIngestor.ts:864`).
    async fn reported(
        &self,
        thread: &ThreadId,
        failure: &ProviderFailure,
    ) -> Result<ProviderFailure, Cause> {
        let mut failure = failure.clone();
        if let Some(scopes) = self.scopes.get()
            && scopes.oom_killed(thread.as_str()).await
        {
            failure.message = "Killed: out of memory.".parse().map_err(cause)?;
            failure.code = Some("oom_kill".parse().map_err(cause)?);
        }
        Ok(failure)
    }

    /// The runs the agent's own rewind took out of the conversation.
    async fn rewound(
        &self,
        origin: &Reporter<'_>,
        thread: &ThreadId,
        provider_thread: &ProviderThreadId,
        retained: &[String],
        at: Timestamp,
    ) -> Result<Vec<Event>, Cause> {
        use RecordField::{Attempts, Checkpoints, Nodes, ProviderTurns, Runs};
        let fields = [Runs, Attempts, ProviderTurns, Nodes, Checkpoints];
        let records = self.records(thread, &fields, RecordFilter::default());
        let Some(records) = records.await? else {
            return Ok(Vec::new());
        };
        let retained = retained.iter().map(String::as_str).collect();
        let reporting = origin.turn.map(|turn| &turn.run);
        let runs = runs_off_native_branch(
            &records.runs,
            &records.attempts,
            &records.provider_turns,
            provider_thread,
            &retained,
            reporting,
        );
        let drafts = rolled_back(&records, &runs, origin.instance, at);
        Ok(drafts
            .into_iter()
            .map(|draft| draft.with_id(self.env.get().event_id()))
            .collect())
    }

    /// Lists of a thread; `None` when it is not stored.
    async fn records(
        &self,
        thread: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<Option<ThreadRecords>, Cause> {
        match self
            .reads
            .get()
            .thread_records(thread, fields, filter)
            .await
        {
            Ok(records) => Ok(Some(records)),
            Err(ReadError::NotFound(_)) => Ok(None),
            Err(error) => Err(cause(error)),
        }
    }

    async fn stored_turn(
        &self,
        thread: &ThreadId,
        turn: &ProviderTurnId,
    ) -> Result<Option<ProviderTurn>, Cause> {
        let filter = RecordFilter {
            provider_turn_ids: Some(vec![turn.clone()]),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread, &[RecordField::ProviderTurns], filter)
            .await?;
        let mut turns = records
            .into_iter()
            .flat_map(|records| records.provider_turns);
        Ok(turns.find(|stored| stored.id == *turn))
    }

    /// The thread of an agent's own subagent, where the agent has since named another
    /// model for it (upstream `syncSubagentThreadModel`).
    async fn child_with_reported_model(
        &self,
        subagent: &Subagent,
        at: Timestamp,
    ) -> Result<Option<Thread>, Cause> {
        let own = subagent.model_selection.clone().flatten();
        let (SubagentOrigin::ProviderNative, Some(child)) =
            (&subagent.origin, &subagent.child_thread_id)
        else {
            return Ok(None);
        };
        if subagent.model.is_none() && own.is_none() {
            return Ok(None);
        }
        let Some(stored) = self.reads.get().find_thread(child).await.map_err(cause)? else {
            return Ok(None);
        };
        let selection = own.or_else(|| {
            let model = subagent.model.as_deref()?;
            (model != &*stored.model_selection.model).then_some(ModelSelection {
                instance_id: stored.model_selection.instance_id.clone(),
                model: model.try_into().ok()?,
                options: None,
            })
        });
        Ok(selection
            .filter(|selection| !same_selection(&stored.model_selection, selection))
            .map(|model_selection| Thread {
                model_selection,
                updated_at: at,
                ..stored
            }))
    }

    async fn stored_plan(
        &self,
        thread: &ThreadId,
        id: &PlanId,
    ) -> Result<Option<talia_contracts::OrchestrationV2PlanArtifactTodoList>, Cause> {
        let filter = RecordFilter::default();
        let records = self.records(thread, &[RecordField::Plans], filter).await?;
        let mut plans = records.into_iter().flat_map(|records| records.plans);
        Ok(plans.find_map(|plan| match plan {
            Plan::TodoList(plan) if plan.id == *id => Some(plan),
            _ => None,
        }))
    }

    /// `endRootProviderTurn`: an agent need not report its turn as ended when it
    /// already said how the turn ended.
    async fn end_turn(
        &self,
        thread: &ThreadId,
        turn: &ProviderTurnId,
        end: End,
        prompt_dropped: bool,
        at: Timestamp,
    ) -> Result<Option<ProviderTurn>, Cause> {
        let Some(stored) = self.stored_turn(thread, turn).await? else {
            return Ok(None);
        };
        let was_dropped = given(&stored.prompt_dropped).is_some();
        let dropped = prompt_dropped || was_dropped;
        if stored.status == end.into() && stored.completed_at.is_some() && dropped == was_dropped {
            return Ok(None);
        }
        Ok(Some(ProviderTurn {
            status: end.into(),
            completed_at: stored.completed_at.or(Some(at)),
            prompt_dropped: dropped.then_some(Some(lit::True)),
            ..stored
        }))
    }

    /// `repeatsEndedRootTurn`: the turn's own last update after its terminal.
    async fn repeats_ended_turn(
        &self,
        thread: &ThreadId,
        turn: &ProviderTurn,
    ) -> Result<bool, Cause> {
        if turn.run_attempt_id.is_none() || !is_ended_turn(turn.status) {
            return Ok(false);
        }
        let Some(stored) = self.stored_turn(thread, &turn.id).await? else {
            return Ok(false);
        };
        // The end time is this server's, and an update may leave out the usage.
        let usage = given(&turn.token_usage).or(given(&stored.token_usage));
        let incoming = ProviderTurn {
            completed_at: stored.completed_at,
            token_usage: usage.cloned().map(Some),
            ..turn.clone()
        };
        let json = talia_contracts::stored::to_value;
        Ok(json(&incoming).map_err(cause)? == json(&stored).map_err(cause)?)
    }

    /// `dismissNativeRequests`: nobody waits for the answer to a question or
    /// an approval of a turn that ended.
    async fn dismiss_requests(
        &self,
        thread: &ThreadId,
        turn: &ProviderTurnId,
        retained: &[RuntimeRequestId],
        at: Timestamp,
        draft: &(impl Fn(&ThreadId, Option<&RunId>, Option<&NodeId>, EventBody) -> Event + Sync),
    ) -> Result<Vec<Event>, Cause> {
        let filter = RecordFilter {
            runtime_request_statuses: Some(vec!["pending"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::RuntimeRequests];
        let Some(records) = self.records(thread, &fields, filter).await? else {
            return Ok(Vec::new());
        };
        let mut requests = records.runtime_requests;
        requests.retain(|request| {
            request.status == RequestStatus::Pending
                && request.provider_turn_id.as_ref() == Some(turn)
                && matches!(
                    request.kind,
                    RequestKind::ProviderRequestKind(_)
                        | RequestKind::Variant1(OtherRequestKind::UserInput)
                )
                && !matches!(request.response_capability, ResponseCapability::Message(_))
                && !retained.contains(&request.id)
        });
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        let node_ids = requests
            .iter()
            .map(|request| request.node_id.clone())
            .collect();
        let filter = RecordFilter {
            node_ids: Some(node_ids),
            turn_item_types: Some(vec!["approval_request", "user_input_request"]),
            turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Nodes, RecordField::TurnItems];
        let Some(mut records) = self.records(thread, &fields, filter).await? else {
            return Ok(Vec::new());
        };
        records.nodes.retain(|node| {
            matches!(
                node.kind,
                NodeKind::ApprovalRequest | NodeKind::UserInputRequest
            ) && requests.iter().any(|request| request.node_id == node.id)
        });
        // An approval below a child stays: only the agent knows whether the
        // child's own child still waits.
        let nested = self.nested_approvals(thread, &records.nodes).await?;
        requests.retain(|request| !nested.contains(&request.node_id));
        records.nodes.retain(|node| !nested.contains(&node.id));

        let mut events = Vec::new();
        for request in &requests {
            let body = EventBody::RuntimeRequestUpdated(Box::new(RuntimeRequest {
                status: RequestStatus::Cancelled,
                resolved_at: Some(at),
                ..request.clone()
            }));
            events.push(draft(thread, None, Some(&request.node_id), body));
        }
        for node in records.nodes {
            let (run, id) = (node.run_id.clone(), node.id.clone());
            let body = EventBody::NodeUpdated(Box::new(Node {
                status: End::Cancelled.into(),
                completed_at: Some(at),
                ..node
            }));
            events.push(draft(thread, run.as_ref(), Some(&id), body));
        }
        for item in &records.turn_items {
            let request = match item {
                TurnItem::ApprovalRequest(item) => &item.request_id,
                TurnItem::UserInputRequest(item) => &item.request_id,
                _ => continue,
            };
            if item.is_active()
                && item.provider_turn_id() == Some(turn)
                && requests.iter().any(|dismissed| dismissed.id == *request)
            {
                let ended = item.ended(ItemStatus::Cancelled, at);
                events.push(item_event(draft, Box::new(ended)));
            }
        }
        Ok(events)
    }

    async fn nested_approvals(
        &self,
        thread: &ThreadId,
        nodes: &[Node],
    ) -> Result<Vec<NodeId>, Cause> {
        let approvals = nodes.iter().filter(|n| n.kind == NodeKind::ApprovalRequest);
        let parents: Vec<(NodeId, NodeId)> = approvals
            .filter_map(|node| Some((node.id.clone(), node.parent_node_id.clone()?)))
            .collect();
        if parents.is_empty() {
            return Ok(Vec::new());
        }
        let filter = RecordFilter {
            subagent_ids: Some(parents.iter().map(|(_, parent)| parent.clone()).collect()),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread, &[RecordField::Subagents], filter)
            .await?;
        let children = records.map(|records| records.subagents).unwrap_or_default();
        Ok(parents
            .into_iter()
            .filter(|(_, parent)| children.iter().any(|child| child.id == *parent))
            .map(|(node, _)| node)
            .collect())
    }
}

fn item_event(
    draft: &impl Fn(&ThreadId, Option<&RunId>, Option<&NodeId>, EventBody) -> Event,
    item: Box<TurnItem>,
) -> Event {
    let (thread, run) = (item.thread_id().clone(), item.run_id().cloned());
    let node = item.node_id().cloned();
    let body = EventBody::TurnItemUpdated(item);
    draft(&thread, run.as_ref(), node.as_ref(), body)
}

/// The item of a message sent to a running turn, with what became of it.
fn steered(item: &TurnItem, run: &RunId, status: SteerStatus, at: Timestamp) -> Option<TurnItem> {
    let launch_notice = match item {
        TurnItem::UserMessage(_) => false,
        TurnItem::Notification(item) => matches!(&item.source, Source::System(source)
            if given(&source.launched_thread_id).is_some()),
        _ => return None,
    };
    let status = match status {
        SteerStatus::Pending => ItemStatus::Pending,
        SteerStatus::Completed => ItemStatus::Completed,
        // Stays pending, so that it is queued again.
        SteerStatus::Cancelled if launch_notice => return None,
        SteerStatus::Cancelled => ItemStatus::Cancelled,
    };
    let open = matches!(item.status(), ItemStatus::Pending | ItemStatus::Completed);
    (item.run_id() == Some(run) && item.status() != status && open).then(|| item.ended(status, at))
}

/// `modelSelectionsEqual`: the order of the options does not matter.
fn same_selection(left: &ModelSelection, right: &ModelSelection) -> bool {
    fn options(selection: &ModelSelection) -> Vec<&ProviderOptionSelection> {
        let mut options: Vec<_> = selection.options.iter().flat_map(|o| o.iter()).collect();
        options.sort_by(|a, b| a.id.encode_utf16().cmp(b.id.encode_utf16()));
        options
    }
    left.instance_id == right.instance_id
        && left.model == right.model
        && options(left) == options(right)
}

/// What the agent changed itself, where the thread still has the old value.
fn changed_selection(
    current: &ModelSelection,
    model: &Option<(String, String)>,
    changes: &[SelectionChange],
) -> Option<ModelSelection> {
    let mut next = current.clone();
    if let Some((from, to)) = model
        && **from == *current.model
    {
        next.model = to.as_str().try_into().ok()?;
    }
    if let Some(options) = &mut next.options {
        for option in options.iter_mut() {
            let change = changes.iter().find(|change| {
                *change.id == *option.id
                    && matches!(&option.value, OptionValue::TrimmedNonEmptyString(value)
                        if **value == *change.from)
            });
            if let Some(change) = change {
                option.value =
                    OptionValue::TrimmedNonEmptyString(change.to.as_str().try_into().ok()?);
            }
        }
    }
    (next != *current).then_some(next)
}

#[async_trait]
impl SessionEventStore for Ingestor {
    async fn store(
        &self,
        session: &ProviderSession,
        thread_id: &ThreadId,
        event: AdapterEvent,
    ) -> Result<(), Cause> {
        let source = Reporter {
            driver: &session.driver,
            instance: &session.provider_instance_id,
            thread: thread_id,
            turn: None,
        };
        let stored = self.ingest(&source, &event, While::Always).await;
        stored.map(drop).map_err(cause)
    }
}
