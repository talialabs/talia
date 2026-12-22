//! A child's run ended: its result goes to the task in the parent, and the parent
//! is woken or not (`finalizeAppOwnedSubagent`, `Orchestrator.ts:17763-18228`).

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherKind,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2SubagentStatus as TaskStatus, OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{DispatchError, RecordFilter, Write};
use talia_model::*;
use talia_rules as rules;

use crate::Delegation;
use crate::plan::{self, ParentRecords, delivery_state, in_state};
use crate::progress::{self, State, is_held, run_outcome};
use crate::records::{Transfer, transfer};
use crate::result::{self, result_of};
use crate::support::{Records, Scope, value};

/// The thread that delegated a child of the app's own, and the first task.
pub(crate) fn parent_of(child: &Thread) -> Option<(&ThreadId, &NodeId)> {
    let is_subagent = child.lineage.relationship_to_parent == Some(Relationship::Subagent);
    match (&child.lineage.parent_thread_id, &child.forked_from) {
        (Some(parent), Some(ForkedFrom::Node(node))) if is_subagent => {
            Some((parent, &node.node_id))
        }
        _ => None,
    }
}

/// The lists that say how far a child is. Upstream reads a window of the runs and
/// everything only when the answer may lie before it.
pub(crate) async fn child_controls(
    records: &Records<'_>,
    child_id: &ThreadId,
) -> Result<ThreadRecords, DispatchError> {
    let fields = [
        RecordField::Runs,
        RecordField::Messages,
        RecordField::Subagents,
        RecordField::ProviderThreads,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        message_roles: Some(vec!["user"]),
        turn_item_types: Some(vec!["user_message", "notification"]),
        turn_item_statuses: Some(vec!["pending"]),
        ..Default::default()
    };
    records.of(child_id, &fields, filter).await
}

/// The parent's record of one task: the row, its node and its card.
pub(crate) struct TaskRecords {
    pub task: Option<Subagent>,
    pub node: Option<Node>,
    pub item: Option<TurnItem>,
}

pub(crate) async fn task_records(
    records: &Records<'_>,
    parent_id: &ThreadId,
    task_id: &NodeId,
) -> Result<TaskRecords, DispatchError> {
    let fields = [
        RecordField::Subagents,
        RecordField::Nodes,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        subagent_ids: Some(vec![task_id.clone()]),
        node_ids: Some(vec![task_id.clone()]),
        turn_item_node_ids: Some(vec![task_id.clone()]),
        turn_item_types: Some(vec!["subagent"]),
        ..Default::default()
    };
    let found = records.of(parent_id, &fields, filter).await?;
    let is_card =
        |item: &TurnItem| matches!(item, TurnItem::Subagent(card) if card.subagent_id == *task_id);
    Ok(TaskRecords {
        task: found.subagents.into_iter().find(|task| task.id == *task_id),
        node: found.nodes.into_iter().find(|node| node.id == *task_id),
        item: found.turn_items.into_iter().find(is_card),
    })
}

/// What is left to do once the parent's lock is free.
#[derive(Default)]
pub(crate) struct After {
    /// Questions of the child that nobody will answer any more.
    pub questions: Vec<RuntimeRequestId>,
}

/// Why the parent's tasks are looked at.
#[derive(Clone, Copy, Default)]
pub(crate) struct News<'a> {
    /// The run that has news.
    pub run: Option<&'a RunId>,
    /// A restart cut this run off, and what to do about it was just done.
    pub continued: Option<&'a RunId>,
}

impl Delegation {
    /// Brings the parent's tasks of this child up to date. The caller holds the
    /// parent's lock: a wake policy writes the same rows whole.
    pub(crate) async fn finalize(
        &self,
        child_id: &ThreadId,
        news: News<'_>,
    ) -> Result<After, DispatchError> {
        let records = &self.records();
        let fields = [RecordField::ContextTransfers];
        let child = { records.of(child_id, &fields, RecordFilter::default()) }.await?;
        let Some((parent_id, first_task)) = parent_of(&child.thread) else {
            return Ok(After::default());
        };
        let filter = RecordFilter {
            subagent_child_thread_ids: Some(vec![child_id.clone()]),
            ..Default::default()
        };
        let parent = { records.of(parent_id, &[RecordField::Subagents], filter) }.await?;
        let result_sent = { child.context_transfers.iter() }
            .any(|transfer| is_result_to(transfer, child_id, parent_id));
        let open: Vec<&Subagent> = { parent.subagents.iter() }
            .filter(|task| {
                task.origin == Origin::AppOwned && !(task.result.is_some() && result_sent)
            })
            .collect();
        let unsettled = { open.iter() }
            .any(|task| task.id == *first_task && value(&task.cancelled_run_id).is_none());
        let controls = child_controls(records, child_id).await?;
        let progress = progress::progress(&controls, unsettled);
        let cancel_awaits_work = progress.state == State::Working && !progress.only_awaits_user_run;
        let has_result = progress.state == State::ResultAvailable;
        for task in open {
            // A cancelled task does not wait for the work its cancel is stopping.
            let waits = match value(&task.cancelled_run_id) {
                Some(_) => cancel_awaits_work,
                None => !has_result,
            };
            if task.id == *first_task && waits {
                continue;
            }
            self.finalize_task(&controls, &child, task, progress.result_run, news)
                .await?;
        }

        // Only the run a cancelled task settled from ends with it.
        let Some(result_run) = progress.result_run else {
            return Ok(After::default());
        };
        let result_task = value(&result_run.delegated_task_id).unwrap_or(first_task);
        let result_task = { parent.subagents.iter() }.find(|task| task.id == *result_task);
        let cancelled = result_task.and_then(|task| value(&task.cancelled_run_id));
        let cancelled =
            rules::cancel_covers_run(&controls.runs, &controls.messages, cancelled, result_run);
        let waits = if cancelled {
            cancel_awaits_work
        } else {
            !has_result
        };
        let was_stopped = matches!(
            rules::delegated_task_terminal_status(run_outcome(result_run)),
            Some(TaskStatus::Interrupted | TaskStatus::Cancelled)
        );
        if waits || !(was_stopped || cancelled) {
            return Ok(After::default());
        }
        let all: Vec<&Run> = controls.runs.iter().collect();
        if awaits_follow_up(records, &controls, &all, result_run, news.continued).await? {
            return Ok(After::default());
        }
        let questions = self.questions_of(&controls, result_run).await?;
        Ok(After { questions })
    }

    /// Writes one task's end, or how a follow-up is doing
    /// (`finalizeAppOwnedSubagentTask`).
    async fn finalize_task(
        &self,
        controls: &ThreadRecords,
        child: &ThreadRecords,
        task: &Subagent,
        result_run: Option<&Run>,
        news: News<'_>,
    ) -> Result<(), DispatchError> {
        let records = &self.records();
        let child_id = &controls.thread.id;
        let Some((parent_id, first_task)) = parent_of(&controls.thread) else {
            return Ok(());
        };
        let is_first = task.id == *first_task;
        let runs = progress::task_runs(controls, &task.id);
        let run = match runs.is_empty() {
            true => result_run.filter(|_| is_first),
            false => progress::task_result_run(&runs),
        };
        let Some(run) = run else {
            return Ok(());
        };
        let mut outcome = run_outcome(run);
        let Some(mut status) = rules::delegated_task_terminal_status(outcome) else {
            if value(&run.delegated_task_id).is_some() && news.run == Some(&run.id) {
                self.show_progress(parent_id, task, run).await?;
            }
            return Ok(());
        };
        // A follow-up ends with the work it awaits, as the first task does. A
        // cancelled task does not wait for the background work its cancel stops.
        let threads = match value(&task.cancelled_run_id) {
            Some(_) => &[][..],
            None => &controls.provider_threads,
        };
        if progress::runs_await_work(&runs, &controls.subagents, threads) {
            return Ok(());
        }
        let own = match runs.is_empty() {
            true => controls.runs.iter().collect(),
            false => runs,
        };
        if awaits_follow_up(records, controls, &own, run, news.continued).await? {
            return Ok(());
        }

        // A run queued behind the report can end the task without saying anything.
        let judged = Run {
            status: outcome,
            ..run.clone()
        };
        let reports = progress::report_runs(controls, &judged);
        let said = self.result_records(controls, run, &reports).await?;
        let parent = task_records(records, parent_id, &task.id).await?;
        let Some(task) = parent.task.filter(|task| {
            task.origin == Origin::AppOwned && task.child_thread_id.as_ref() == Some(child_id)
        }) else {
            return Ok(());
        };
        // The completed run of a cancelled task ends it interrupted. So does one
        // whose turn the parent's Stop interrupted to end background work; Stop's
        // mark on an idle run names no turn and interrupted nothing.
        let cancelled = rules::cancel_covers_run(
            &controls.runs,
            &controls.messages,
            value(&task.cancelled_run_id),
            run,
        );
        let stopped = delivery_state(&task) == Some(DeliveryState::Disposed)
            && said.turn_items.iter().any(|item| {
                matches!(item, TurnItem::RunInterruptRequest(mark)
                    if mark.run_id.as_ref() == Some(&run.id) && mark.provider_turn_id.is_some())
            });
        if (cancelled || stopped) && status == TaskStatus::Completed {
            (outcome, status) = (RunStatus::Interrupted, TaskStatus::Interrupted);
        }
        let result_sent = child.context_transfers.iter().any(|transfer| {
            let from = value(&transfer.source_point.run_id);
            is_result_to(transfer, child_id, parent_id)
                && (from == Some(&run.id) || (is_first && from.is_none()))
        });
        // Follow-ups that overlap can end with one run, so another task's result
        // from it does not end an open one.
        if result_sent && (is_first || task.completed_at.is_some()) {
            return Ok(());
        }

        let now = records.env.now();
        let judged = Run {
            status: outcome,
            ..run.clone()
        };
        let result = result_of(&said, &judged, &reports);
        let plan_records = ParentRecords::read(records, parent_id, &task).await?;
        let updated = Subagent {
            provider_thread_id: run.provider_thread_id.clone(),
            status,
            result: Some(result.text.clone()),
            completed_at: Some(now),
            updated_at: now,
            // The parent that cancelled gets no wake, and the task records the run
            // it ended with.
            cancelled_run_id: match cancelled {
                true => Some(Some(run.id.clone())),
                false => task.cancelled_run_id.clone(),
            },
            completion_delivery: match cancelled {
                true => in_state(DeliveryState::Disposed),
                false => task.completion_delivery.clone(),
            },
            ..task.clone()
        };
        let planned = plan::plan(records, &plan_records, &task, updated, now).await?;
        let mut source_point = rules::context_source_point_for_run(&said, run);
        source_point.turn_item_id = result.turn_item_id.map(Some);
        let parent_run = plan_records.run.as_ref();
        let instance = &plan_records.wake.thread.provider_instance_id;
        let transfer = transfer(
            records.env,
            Transfer {
                kind: TransferType::SubagentResult,
                source_point,
                source_instance: run.provider_instance_id.clone(),
                target_thread_id: parent_id.clone(),
                target_instance: parent_run
                    .map_or(instance, |run| &run.provider_instance_id)
                    .clone(),
                target_run_id: parent_run.map(|run| run.id.clone()),
                created_by: Actor::System,
            },
            now,
        );

        let mut scope = Scope::of_task(&task, now);
        scope.instance = None;
        let body = EventBody::SubagentUpdated(Box::new(planned.task.clone()));
        let mut events = vec![scope.draft(body)];
        events.extend(plan::plan_events(&planned, instance, now));
        if let Some(node) = parent.node {
            scope.run_id = node.run_id.clone();
            let node = Node {
                status: node_status(status),
                provider_thread_id: run.provider_thread_id.clone(),
                completed_at: Some(now),
                ..node
            };
            events.push(scope.draft(EventBody::NodeUpdated(Box::new(node))));
        }
        if let Some(TurnItem::Subagent(mut item)) = parent.item {
            scope.run_id = item.run_id.clone();
            scope.node_id = item.node_id.clone();
            item.status = item_status(status);
            item.result = Some(result.text);
            item.completed_at = Some(now);
            item.updated_at = now;
            let item = TurnItem::Subagent(item);
            events.push(scope.draft(EventBody::TurnItemUpdated(Box::new(item))));
        }
        let mut scope = Scope::new(parent_id, now);
        scope.run_id = parent_run.map(|run| run.id.clone());
        scope.instance = Some(run.provider_instance_id.clone());
        events.push(scope.draft(EventBody::ContextTransferCreated(Box::new(transfer))));
        self.write(parent_id, events, true).await?;

        self.release_sessions(child_id, &run.id).await;
        if let (true, Some(run)) = (planned.offer, &planned.parent_run) {
            self.offer(parent_id, &run.id, None).await?;
        }
        Ok(())
    }

    /// A follow-up whose run has not ended: the task shows how it is doing.
    async fn show_progress(
        &self,
        parent_id: &ThreadId,
        task: &Subagent,
        run: &Run,
    ) -> Result<(), DispatchError> {
        let status = match run.status {
            RunStatus::Queued if is_held(run) => TaskStatus::Idle,
            RunStatus::Queued => TaskStatus::Pending,
            RunStatus::Waiting => TaskStatus::Waiting,
            _ => TaskStatus::Running,
        };
        if task.result.is_some() || task.status == status {
            return Ok(());
        }
        let records = self.records();
        let parent = task_records(&records, parent_id, &task.id).await?;
        let now = records.env.now();
        let mut scope = Scope::of_task(task, now);
        scope.driver = None;
        let updated = Subagent {
            status,
            completed_at: None,
            updated_at: now,
            ..task.clone()
        };
        let mut events = vec![scope.draft(EventBody::SubagentUpdated(Box::new(updated)))];
        if let Some(node) = parent.node {
            let node = Node {
                status: node_status(status),
                completed_at: None,
                ..node
            };
            events.push(scope.draft(EventBody::NodeUpdated(Box::new(node))));
        }
        if let Some(TurnItem::Subagent(mut item)) = parent.item {
            item.status = item_status(status);
            item.completed_at = None;
            item.updated_at = now;
            let item = TurnItem::Subagent(item);
            events.push(scope.draft(EventBody::TurnItemUpdated(Box::new(item))));
        }
        self.write(parent_id, events, false).await
    }

    /// What the run and those it may have reported in said, with the turn it
    /// ended in.
    async fn result_records(
        &self,
        controls: &ThreadRecords,
        run: &Run,
        reports: &[&Run],
    ) -> Result<ThreadRecords, DispatchError> {
        let records = self.records();
        let child_id = &controls.thread.id;
        let all = || std::iter::once(&run).chain(reports);
        let ids: Vec<RunId> = all().map(|run| run.id.clone()).collect();
        let mut types = result::ITEM_TYPES.to_vec();
        types.push("run_interrupt_request");
        let attempt = run.active_attempt_id.as_ref();
        let filter = RecordFilter {
            message_roles: Some(vec!["assistant"]),
            message_run_ids: Some(ids.clone()),
            turn_item_run_ids: Some(ids.into_iter().map(Some).collect()),
            turn_item_types: Some(types),
            provider_turn_attempt_ids: Some(
                all()
                    .filter_map(|run| run.active_attempt_id.clone())
                    .collect(),
            ),
            attempt_ids: Some(attempt.into_iter().cloned().collect()),
            ..Default::default()
        };
        let fields = [
            RecordField::Messages,
            RecordField::TurnItems,
            RecordField::ProviderTurns,
            RecordField::Attempts,
        ];
        let mut said = records.of(child_id, &fields, filter).await?;
        // A steered run's attempt can point at a turn that another attempt started.
        let has_own =
            { said.provider_turns.iter() }.any(|turn| turn.run_attempt_id.as_ref() == attempt);
        let named = { said.attempts.first() }.and_then(|attempt| attempt.provider_turn_id.clone());
        if let (false, Some(turn)) = (has_own, named) {
            let steered = crate::support::turns_by_id(records.reads, child_id, turn).await?;
            said.provider_turns.extend(steered);
        }
        said.provider_threads = controls.provider_threads.clone();
        Ok(said)
    }

    /// The open questions of the runs that led to this one: with the task's end
    /// nobody waits for their answers.
    async fn questions_of(
        &self,
        controls: &ThreadRecords,
        result_run: &Run,
    ) -> Result<Vec<RuntimeRequestId>, DispatchError> {
        let records = self.records();
        let child_id = &controls.thread.id;
        let fields = [RecordField::RuntimeRequests, RecordField::Nodes];
        let filter = RecordFilter {
            runtime_request_statuses: Some(vec!["pending"]),
            ..Default::default()
        };
        let asked = records.of(child_id, &fields, filter).await?;
        let mut led_here = Vec::new();
        let mut run = Some(result_run);
        while let Some(current) = run.filter(|run| !led_here.contains(&&run.id)) {
            led_here.push(&current.id);
            let source = value(&current.restart_continuation_of_run_id);
            run = { controls.runs.iter() }.find(|run| Some(&run.id) == source);
        }
        let is_open = |request: &&RuntimeRequest| {
            request.status == RequestStatus::Pending
                && request.kind == RequestKind::Variant1(OtherKind::UserInput)
                && matches!(
                    request.response_capability,
                    talia_contracts::OrchestrationV2RuntimeRequestResponseCapability::Message(_)
                )
                && asked.nodes.iter().any(|node| {
                    node.id == request.node_id && { node.run_id.as_ref() }
                        .is_some_and(|run| led_here.contains(&run))
                })
        };
        let open = asked.runtime_requests.iter().filter(is_open);
        Ok(open.map(|request| request.id.clone()).collect())
    }

    /// Events that no command caused. With `completion_only` a run keeps
    /// everything but its delegated completion as it is stored.
    pub(crate) async fn write(
        &self,
        thread_id: &ThreadId,
        events: Vec<EventDraft>,
        completion_only: bool,
    ) -> Result<(), DispatchError> {
        let env = self.services().env.get();
        let events = events.into_iter();
        let write = Write {
            events: events.map(|draft| draft.with_id(env.event_id())).collect(),
            delegated_completion_only: completion_only,
            ..Write::default()
        };
        let written = self.services().sink.get().write(write).await;
        written
            .map(drop)
            .map_err(|error| crate::support::projection(thread_id, error))
    }
}

fn is_result_to(transfer: &ContextTransfer, child_id: &ThreadId, parent_id: &ThreadId) -> bool {
    transfer.r#type == TransferType::SubagentResult
        && transfer.source_thread_id == *child_id
        && transfer.target_thread_id == *parent_id
}

/// The result's run is not the last word: a steer it did not read becomes a run,
/// or a restart owes a continuation (`childAwaitsFollowUp`). That of `continued`
/// is being settled.
pub(crate) async fn awaits_follow_up(
    records: &Records<'_>,
    controls: &ThreadRecords,
    runs: &[&Run],
    result_run: &Run,
    continued: Option<&RunId>,
) -> Result<bool, DispatchError> {
    use rules::TurnItemFields;
    let mut items = controls.turn_items.iter();
    if items.any(|item| item.run_id() == Some(&result_run.id) && rules::is_unread_steer(item)) {
        return Ok(true);
    }
    for run in runs {
        let counts = Some(&run.id) != continued
            && (run.id == result_run.id || rules::run_ran_after(run, result_run));
        if counts && records.awaits_continuation(run).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn node_status(status: TaskStatus) -> NodeStatus {
    match status {
        TaskStatus::Pending => NodeStatus::Pending,
        TaskStatus::Running => NodeStatus::Running,
        TaskStatus::Waiting => NodeStatus::Waiting,
        TaskStatus::Idle => NodeStatus::Idle,
        TaskStatus::Completed => NodeStatus::Completed,
        TaskStatus::Interrupted => NodeStatus::Interrupted,
        TaskStatus::Failed => NodeStatus::Failed,
        TaskStatus::Cancelled => NodeStatus::Cancelled,
    }
}

pub(crate) fn item_status(status: TaskStatus) -> ItemStatus {
    match status {
        TaskStatus::Pending => ItemStatus::Pending,
        TaskStatus::Running => ItemStatus::Running,
        TaskStatus::Waiting => ItemStatus::Waiting,
        TaskStatus::Idle => ItemStatus::Idle,
        TaskStatus::Completed => ItemStatus::Completed,
        TaskStatus::Interrupted => ItemStatus::Interrupted,
        TaskStatus::Failed => ItemStatus::Failed,
        TaskStatus::Cancelled => ItemStatus::Cancelled,
    }
}
