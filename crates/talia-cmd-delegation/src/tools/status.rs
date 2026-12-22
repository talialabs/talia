//! What a task is doing and what it came to (`readTask`), and the wait for its
//! end (`awaitTask`, `waitForTask`).

use std::collections::HashSet;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2CommandDelegatedTaskCompletionDeliveryAcknowledge as Acknowledge,
    OrchestrationV2CommandDelegatedTaskWakePolicy as WakePolicy,
    OrchestrationV2CommandDelegatedTaskWakePolicyCompletionWake as Wake,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherRequest,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2SubagentStatus as TaskStatus,
};
use talia_kernel::{
    AgentCaller, AgentToolFailure, DispatchError, RecordFilter, SettledSubagents, SinkError,
    Subscription,
};
use talia_model::*;
use talia_rules as rules;
use tokio_util::sync::CancellationToken;

use super::{command_id, internal, latest_active_run, refusal};
use crate::Delegation;
use crate::complete::awaits_follow_up;
use crate::plan::delivery_state;
use crate::progress::{self, State};
use crate::result::{ITEM_TYPES, result_of};
use crate::support::value;

type Delivery = talia_contracts::OrchestrationV2DelegatedCompletionTaskDeliveryState;

const DEFAULT_WAIT_MS: f64 = 30_000.0;
const MAX_WAIT_MS: f64 = 45_000.0;

/// How many open tasks an answer about an unknown one names.
const LISTED: usize = 10;

/// Told while the task runs (`ORCHESTRATOR_MCP_RUNNING_TASK_NEXT`).
const NEXT: &str = "Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left.";

/// The events that can end a wait, of the parent and of the child: one
/// subscription each, so that what the child writes passes none.
const WAKES: [(bool, &str); 5] = [
    (true, "subagent.updated"),
    (false, "run.updated"),
    (false, "subagent.updated"),
    (false, "provider-thread.updated"),
    (false, "runtime-request.updated"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Queued,
    Starting,
    Running,
    Waiting,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl Status {
    /// `taskStatusForRun`.
    fn of(run: Option<&Run>) -> Self {
        run.map_or(Self::Running, |run| Self::from(progress::run_outcome(run)))
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}

impl From<RunStatus> for Status {
    fn from(status: RunStatus) -> Self {
        match status {
            RunStatus::Queued => Self::Queued,
            RunStatus::Starting => Self::Starting,
            RunStatus::Preparing | RunStatus::Running => Self::Running,
            RunStatus::Waiting => Self::Waiting,
            RunStatus::Completed => Self::Completed,
            RunStatus::Failed => Self::Failed,
            RunStatus::Cancelled | RunStatus::RolledBack => Self::Cancelled,
            RunStatus::Interrupted => Self::Interrupted,
        }
    }
}

/// A task as an agent is told of it.
pub(super) struct TaskRead {
    pub status: Status,
    /// `None` for a task in a linked environment.
    pub child_thread_id: Option<ThreadId>,
    /// `OrchestratorMcpDelegateTaskResult`.
    pub answer: Value,
    /// It ended, or somebody has to answer it.
    pub ends_wait: bool,
}

/// How far a task is.
struct Work<'a> {
    status: Status,
    state: &'static str,
    first: Option<&'a Run>,
    /// The run that has the task's result, or will.
    result: Option<&'a Run>,
    /// The run of the child that ended last, also one the task does not own.
    latest: Option<&'a Run>,
}

/// `isTerminalRunStatus`.
fn is_over(run: &Run) -> bool {
    progress::is_terminal(run) || run.status == RunStatus::RolledBack
}

fn is(run: Option<&Run>, other: &Run) -> bool {
    run.is_some_and(|run| run.id == other.id)
}

/// The run the task began with, or the one a follow-up of the same child began
/// with (`delegatedTaskRun`).
fn first_run<'a>(child: &'a ThreadRecords, task: &Subagent) -> Option<&'a Run> {
    let own = |run: &&Run| value(&run.delegated_task_id) == Some(&task.id);
    if let Some(run) = child.runs.iter().find(own) {
        return Some(run);
    }
    let spawn = child.context_transfers.iter().find(|transfer| {
        transfer.r#type == TransferType::SubagentSpawn
            && transfer.source_thread_id == task.thread_id
            && Some(&transfer.target_thread_id) == task.child_thread_id.as_ref()
    });
    match spawn {
        None => child.runs.first(),
        Some(spawn) => {
            let target = spawn.target_run_id.as_ref()?;
            child.runs.iter().find(|run| run.id == *target)
        }
    }
}

/// The transfer that carried the task's result to the parent
/// (`taskResultTransfer`).
fn result_transfer<'a>(
    results: &[&'a ContextTransfer],
    child: &ThreadRecords,
    task: &Subagent,
    first: Option<&Run>,
) -> Option<&'a ContextTransfer> {
    // The first task of a child may have runs that name none.
    let is_unnamed = first.is_none_or(|run| value(&run.delegated_task_id).is_none());
    let of_task = |run: &&Run| match value(&run.delegated_task_id) {
        Some(named) => *named == task.id,
        None => is_unnamed,
    };
    let mut runs: HashSet<&RunId> = { child.runs.iter() }
        .filter(of_task)
        .map(|run| &run.id)
        .collect();
    runs.extend(first.map(|run| &run.id));
    let mut results = results.iter().copied();
    results.find(|transfer| match value(&transfer.source_point.run_id) {
        Some(run) => runs.contains(run),
        None => is_unnamed,
    })
}

/// The run that ended last with something to say. A run that a restart cut, and
/// the ones it continued, have no outcome while a continuation is pending, runs
/// or ran (`latestTerminalResultRun`).
fn latest_result_run<'a>(
    child: &'a ThreadRecords,
    first: Option<&Run>,
    continued: Option<&Run>,
) -> Option<&'a Run> {
    let monitor_runs = rules::monitor_update_run_ids(&child.messages, &child.runs);
    let mut superseded: HashSet<&RunId> = HashSet::new();
    let mut supersede = |from: Option<&'a RunId>| {
        let mut next = from;
        while let Some(id) = next.filter(|id| superseded.insert(id)) {
            let run = child.runs.iter().find(|run| run.id == *id);
            next = run.and_then(|run| value(&run.restart_continuation_of_run_id));
        }
    };
    let continued = continued.and_then(|cut| child.runs.iter().find(|run| run.id == cut.id));
    supersede(continued.map(|run| &run.id));
    for run in &child.runs {
        if !is_over(run) || (run.status != RunStatus::RolledBack && run.started_at.is_some()) {
            supersede(value(&run.restart_continuation_of_run_id));
        }
    }
    { child.runs.iter() }
        .filter(|run| {
            is_over(run)
                && run.status != RunStatus::RolledBack
                && !monitor_runs.contains(&run.id)
                && !superseded.contains(&run.id)
                && (first.is_some_and(|first| first.id == run.id) || run.started_at.is_some())
        })
        .reduce(|latest, run| match rules::run_ran_after(run, latest) {
            true => run,
            false => latest,
        })
}

/// The oldest approval that work of the task waits for (`pendingTaskApproval`).
fn pending_approval(child: &ThreadRecords, task: &NodeId, first: Option<&Run>) -> Value {
    // Later turns of the child are not the work of a task without named runs.
    let is_own = |run: &Run| match value(&run.delegated_task_id) {
        Some(named) => named == task,
        None => first.is_some_and(|first| first.id == run.id),
    };
    let own: HashSet<&RunId> = { child.runs.iter() }
        .filter(|run| !is_over(run) && is_own(run))
        .map(|run| &run.id)
        .collect();
    let asked = child.runtime_requests.iter().filter_map(|request| {
        let RequestKind::ProviderRequestKind(kind) = &request.kind else {
            return None;
        };
        let node = child.nodes.iter().find(|node| node.id == request.node_id)?;
        let run = node.run_id.as_ref().filter(|run| own.contains(run))?;
        is_open(request).then_some((request, kind, run))
    });
    let oldest = asked.min_by_key(|(request, ..)| request.created_at.epoch_millis());
    oldest.map_or(Value::Null, |(request, kind, run)| {
        json!({ "requestId": request.id, "kind": kind.as_str(), "runId": run })
    })
}

fn is_open(request: &RuntimeRequest) -> bool {
    request.status == RequestStatus::Pending
        && matches!(request.response_capability, Capability::Live(_))
}

fn asks_user(child: &ThreadRecords) -> bool {
    let user_input = RequestKind::Variant1(OtherRequest::UserInput);
    let mut requests = child.runtime_requests.iter();
    requests.any(|request| request.kind == user_input && is_open(request))
}

impl Delegation {
    pub(super) async fn task(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
    ) -> Result<Subagent, AgentToolFailure> {
        let filter = RecordFilter {
            subagent_ids: Some(vec![task_id.clone()]),
            ..RecordFilter::default()
        };
        let read = self.thread(&caller.thread_id, &[RecordField::Subagents], filter);
        let found = read.await?.subagents.into_iter().find(|task| {
            task.id == *task_id
                && task.origin == Origin::AppOwned
                && task.thread_id == caller.thread_id
                && (task.child_thread_id.is_some() || task.remote_child.is_some())
        });
        match found {
            Some(task) => Ok(task),
            None => Err(self.not_found(caller, task_id).await?),
        }
    }

    /// Whose the task is, or which ones the caller has open (`taskNotFound`).
    async fn not_found(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
    ) -> Result<AgentToolFailure, AgentToolFailure> {
        let own = &caller.thread_id;
        let reads = self.services().reads.get();
        let owner = reads.app_owned_task_thread(task_id).await;
        if let Some(owner) = owner.map_err(internal)?
            && owner != *own
        {
            let why = format!(
                "Delegated task {task_id} belongs to thread {owner}, not thread {own}. Only the thread that delegated a task can check or cancel it."
            );
            return Ok(refusal("task_not_found", why));
        }
        let filter = RecordFilter {
            omit_settled_subagents: SettledSubagents::Omit,
            ..RecordFilter::default()
        };
        let read = self.thread(own, &[RecordField::Subagents], filter).await?;
        let open: Vec<&Subagent> = { read.subagents.iter() }
            .filter(|task| {
                task.origin == Origin::AppOwned
                    && (task.child_thread_id.is_some() || task.remote_child.is_some())
            })
            .collect();
        let listed: Vec<String> = { open.iter().take(LISTED) }
            .map(|task| match &task.title {
                Some(title) if !title.is_empty() => format!("{} ({title})", task.id),
                _ => task.id.to_string(),
            })
            .collect();
        let more = match open.len().saturating_sub(LISTED) {
            0 => String::new(),
            more => format!(", and {more} more"),
        };
        let has = match open.is_empty() {
            true => "This thread has no open delegated tasks.".to_owned(),
            false => format!(
                "Open delegated tasks on this thread: {}{more}.",
                listed.join(", ")
            ),
        };
        let why = format!("No delegated task with id {task_id} exists on thread {own}. {has}");
        Ok(refusal("task_not_found", why))
    }

    pub(super) async fn child_records(
        &self,
        child: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, AgentToolFailure> {
        let records = self.records().of(child, fields, filter).await;
        records.map_err(internal)
    }

    async fn work_of<'a>(
        &self,
        child: &'a ThreadRecords,
        task: &Subagent,
    ) -> Result<Work<'a>, AgentToolFailure> {
        let has_result = task.result.is_some();
        let cancelled = value(&task.cancelled_run_id).is_some();
        let first = first_run(child, task);
        let follow_up = first.and_then(|run| value(&run.delegated_task_id));
        let (result, mut state) = if follow_up == Some(&task.id) {
            let runs = progress::task_runs(child, &task.id);
            let result = progress::task_result_run(&runs);
            let waits =
                || progress::runs_await_work(&runs, &child.subagents, &child.provider_threads);
            let state = match Status::of(result).is_terminal() {
                false => State::Working,
                true if waits() => State::WaitingForChildren,
                true => State::ResultAvailable,
            };
            (result, state)
        } else {
            let progress = progress::progress(child, !has_result && !cancelled);
            (progress.result_run, progress.state)
        };
        let is_held = !has_result && state == State::ResultAvailable && {
            let pending = self.result_pending(&child.thread.id, follow_up).await;
            pending.map_err(internal)?
        };
        let latest = latest_result_run(child, first, result.filter(|_| is_held));
        if has_result {
            state = State::ResultAvailable;
        } else if is_held {
            state = State::Working;
        }
        let status = Status::of(result.or(first));
        let status = match (state, status) {
            _ if has_result => match task.status {
                TaskStatus::Completed => Status::Completed,
                TaskStatus::Failed => Status::Failed,
                TaskStatus::Cancelled => Status::Cancelled,
                TaskStatus::Interrupted => Status::Interrupted,
                _ => Status::of(first),
            },
            // The turn of a cancelled task that still finished ends it so.
            (State::ResultAvailable, Status::Completed) if cancelled => Status::Interrupted,
            (State::ResultAvailable, status) => status,
            (_, Status::Queued | Status::Starting) => status,
            _ => Status::Running,
        };
        let state = match state {
            State::Working => "working",
            State::WaitingForChildren => "waiting_for_children",
            State::ResultAvailable => "result_available",
        };
        Ok(Work {
            status,
            state,
            first,
            result,
            latest,
        })
    }

    /// The child ended a run that is not its last word
    /// (`delegatedTaskResultPending`).
    pub(super) async fn result_pending(
        &self,
        child_id: &ThreadId,
        follow_up: Option<&NodeId>,
    ) -> Result<bool, DispatchError> {
        let records = self.records();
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
            ..RecordFilter::default()
        };
        let child = records.of(child_id, &fields, filter).await?;
        let (runs, result) = match follow_up {
            Some(task) => {
                let runs = progress::task_runs(&child, task);
                let result = progress::task_result_run(&runs);
                let Some(result) = result.filter(|run| progress::is_terminal(run)) else {
                    return Ok(true);
                };
                if progress::runs_await_work(&runs, &child.subagents, &child.provider_threads) {
                    return Ok(true);
                }
                (runs, result)
            }
            None => {
                let progress = progress::progress(&child, false);
                match progress.result_run {
                    _ if progress.state != State::ResultAvailable => return Ok(true),
                    None => return Ok(false),
                    Some(result) => (child.runs.iter().collect(), result),
                }
            }
        };
        awaits_follow_up(&records, &child, &runs, result, None).await
    }

    /// The text of the task's result, unless it is stored, and that of a run
    /// that ended later.
    async fn texts(
        &self,
        child: &ThreadRecords,
        work: &Work<'_>,
        has_result: bool,
    ) -> Result<[Option<String>; 2], AgentToolFailure> {
        let summary = work
            .result
            .filter(|_| !has_result && work.status.is_terminal());
        let later = work
            .latest
            .filter(|run| !is(work.first, run) && !is(summary, run));
        let is_result = |run: &Run| is(work.result, run);
        let asked = [summary, later];
        // Only the task's own result may have been said in an earlier run.
        let reports = match work.result {
            Some(run) if !has_result && asked.into_iter().flatten().any(is_result) => {
                progress::report_runs(child, run)
            }
            _ => Vec::new(),
        };
        let mut said: Vec<RunId> = Vec::new();
        for run in asked.into_iter().flatten().chain(reports.iter().copied()) {
            if !said.contains(&run.id) {
                said.push(run.id.clone());
            }
        }
        if said.is_empty() {
            return Ok([None, None]);
        }
        let filter = RecordFilter {
            message_roles: Some(vec!["assistant"]),
            message_run_ids: Some(said.clone()),
            turn_item_run_ids: Some(said.into_iter().map(Some).collect()),
            turn_item_types: Some(ITEM_TYPES.to_vec()),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Messages, RecordField::TurnItems];
        let mut records = self
            .child_records(&child.thread.id, &fields, filter)
            .await?;
        records.provider_turns.clone_from(&child.provider_turns);
        Ok(asked.map(|run| {
            let run = run?;
            let earlier = if is_result(run) { &reports[..] } else { &[] };
            Some(result_of(&records, run, earlier).text)
        }))
    }

    /// `acknowledge`: whoever reads a result here needs no wake for it.
    pub(super) async fn read_task(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
        timed_out: bool,
        acknowledge: bool,
    ) -> Result<TaskRead, AgentToolFailure> {
        let task = self.task(caller, task_id).await?;
        let Some(child_id) = task.child_thread_id.clone() else {
            return self.read_there(caller, &task, timed_out, acknowledge).await;
        };
        let fields = [
            RecordField::Runs,
            RecordField::Messages,
            RecordField::ContextTransfers,
            RecordField::Subagents,
            RecordField::ProviderThreads,
            RecordField::ProviderTurns,
            RecordField::RuntimeRequests,
            RecordField::Nodes,
        ];
        let filter = RecordFilter {
            message_roles: Some(vec!["user"]),
            omit_settled_leaf_nodes: true,
            omit_settled_subagents: SettledSubagents::Omit,
            ..RecordFilter::default()
        };
        let child = self.child_records(&child_id, &fields, filter).await?;
        let work = self.work_of(&child, &task).await?;
        let [summary, later] = self.texts(&child, &work, task.result.is_some()).await?;
        let summary = summary.or_else(|| task.result.clone());

        let ended = work.status.is_terminal();
        let state = delivery_state(&task);
        let is_disposed = state == Some(Delivery::Disposed);
        let has_question = !ended && asks_user(&child);
        let approval = match ended || is_disposed {
            true => Value::Null,
            false => pending_approval(&child, &task.id, work.first),
        };
        let ends_wait = ended || has_question || !approval.is_null();
        let mut answer = describe(caller, &task, &child, &work);
        answer["summary"] = json!(summary);
        answer["latestTerminalSummary"] =
            json!(later.filter(|later| Some(later) != summary.as_ref()));
        answer["hasPendingQuestion"] = json!(has_question);
        answer["pendingApproval"] = approval;
        answer["waitTimedOut"] = json!(timed_out);
        if !ends_wait && !is_disposed {
            answer["next"] = json!(NEXT);
        }
        if acknowledge && ended && !is_disposed && state != Some(Delivery::Acknowledged) {
            self.acknowledge(caller, task_id).await?;
        }
        Ok(TaskRead {
            status: work.status,
            child_thread_id: Some(child_id),
            answer,
            ends_wait,
        })
    }

    pub(super) async fn acknowledge(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
    ) -> Result<(), AgentToolFailure> {
        let parent = self.caller_thread(caller).await?;
        let own =
            { parent.runs.iter() }.filter(|run| run.provider_instance_id == caller.instance_id);
        let observer = latest_active_run(own).map(|run| run.id.clone());
        let key = self.request_key(None);
        let command = ClientCommand::DelegatedTaskCompletionDeliveryAcknowledge(Acknowledge {
            r#type: Default::default(),
            command_id: command_id(caller, "task-status-acknowledge", &key)?,
            parent_thread_id: caller.thread_id.clone(),
            task_id: task_id.clone(),
            observed_by_run_id: observer,
        });
        let sent = self.send_whole(command).await;
        sent.map(drop).map_err(|error| {
            internal(format!(
                "Unable to acknowledge delegated task {task_id}: {error}"
            ))
        })
    }

    /// Waits for the end of a task, or until it asks something. A wait that ends
    /// without a result has the task wake the parent after all; so does one the
    /// agent gave up, which `gone` tells.
    pub(super) async fn await_task(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
        request_key: &str,
        timeout_ms: Option<f64>,
        gone: &CancellationToken,
    ) -> Result<TaskRead, AgentToolFailure> {
        let timeout = timeout_ms
            .unwrap_or(DEFAULT_WAIT_MS)
            .clamp(1.0, MAX_WAIT_MS);
        let timeout = Duration::from_secs_f64(timeout / 1000.0);
        let clock = self.services().env.get().clock.clone();
        let wait =
            talia_prims::timeout(clock.as_ref(), timeout, self.wait_for_end(caller, task_id));
        let waited = gone.run_until_cancelled(wait).await;
        let is_gone = waited.is_none();
        let waited = waited.flatten().transpose().map(Option::flatten);
        match waited {
            Ok(Some(read)) if read.status.is_terminal() => return Ok(read),
            _ => self.wake_after_all(caller, task_id, request_key).await,
        }
        if is_gone {
            return Err(internal("The call was cancelled."));
        }
        let timed_out = waited?.is_none();
        let read = self.read_task(caller, task_id, timed_out, true);
        let read = gone.run_until_cancelled(read).await;
        read.unwrap_or_else(|| Err(internal("The call was cancelled.")))
    }

    async fn wake_after_all(&self, caller: &AgentCaller, task_id: &NodeId, request_key: &str) {
        let command_id = match command_id(caller, "delegate-task-wake-policy", request_key) {
            Ok(id) => id,
            Err(error) => return tracing::warn!(%task_id, %error, "a wake has no command id"),
        };
        let command = ClientCommand::DelegatedTaskWakePolicy(WakePolicy {
            r#type: Default::default(),
            command_id,
            parent_thread_id: caller.thread_id.clone(),
            task_id: task_id.clone(),
            completion_wake: Wake::Always,
        });
        if let Err(error) = self.send_whole(command).await {
            tracing::warn!(%task_id, %error, "a task whose wait ended may not wake its parent");
        }
    }

    /// `None` when the events end first (`waitForTask`).
    async fn wait_for_end(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
    ) -> Result<Option<TaskRead>, AgentToolFailure> {
        let failed = |error: SinkError| {
            internal(format!("Unable to watch delegated task {task_id}: {error}"))
        };
        // Read before the task, so that nothing passes between the two.
        let sink = self.services().sink.get();
        let after = sink.latest_sequence(Some(&caller.thread_id)).await;
        let after = after.map_err(failed)?;
        let first = self.read_task(caller, task_id, false, true).await?;
        if first.ends_wait {
            return Ok(Some(first));
        }
        // The end of a task in a linked environment is written to the parent.
        let wakes = WAKES.into_iter().filter_map(|(of_parent, kind)| {
            let thread_id = match of_parent {
                true => Some(&caller.thread_id),
                false => first.child_thread_id.as_ref(),
            };
            Some(sink.subscribe(Subscription {
                thread_id: Some(thread_id?.clone()),
                after_sequence: after,
                kind: Some(kind),
                ..Subscription::default()
            }))
        });
        let mut events = stream::select_all(wakes);
        while let Some(event) = events.next().await {
            let event = event.map_err(failed)?;
            if event.event.thread_id == caller.thread_id
                && matches!(&event.event.body, EventBody::SubagentUpdated(task) if task.id != *task_id)
            {
                continue;
            }
            let read = self.read_task(caller, task_id, false, true).await?;
            if read.ends_wait {
                return Ok(Some(read));
            }
        }
        Ok(None)
    }
}

/// `OrchestratorMcpDelegateTaskResult`, in its order. The caller fills in what is
/// `null` here and always has a value.
fn describe(
    caller: &AgentCaller,
    task: &Subagent,
    child: &ThreadRecords,
    work: &Work<'_>,
) -> Value {
    let results: Vec<&ContextTransfer> = { child.context_transfers.iter() }
        .filter(|transfer| {
            transfer.r#type == TransferType::SubagentResult
                && Some(&transfer.source_thread_id) == task.child_thread_id.as_ref()
                && transfer.target_thread_id == caller.thread_id
        })
        .collect();
    let of_run = |run: Option<&RunId>| {
        let mut results = results.iter();
        results.find(|transfer| value(&transfer.source_point.run_id) == run)
    };
    let transfer = result_transfer(&results, child, task, work.first);
    let source = transfer.and_then(|transfer| value(&transfer.source_point.run_id));
    let latest = work.latest.and_then(|run| {
        let unnamed = || of_run(None).filter(|_| is(work.first, run));
        of_run(Some(&run.id)).or_else(unnamed)
    });
    let (transfer, latest) = (transfer.map(|t| &t.id), latest.map(|t| &t.id));

    let executed = match task.result {
        None => work.result.or(work.first),
        Some(_) => {
            let from = child.runs.iter().find(|run| source == Some(&run.id));
            from.or(work.first)
        }
    };
    let selection = executed.map_or(&child.thread.model_selection, |run| &run.model_selection);
    let executed_model = executed.and_then(|run| {
        let attempt = run.active_attempt_id.as_ref();
        rules::latest_provider_turn_for_attempt(&child.provider_turns, attempt)?
            .model
            .as_ref()
    });
    let waits_later = child.runs.iter().any(|run| {
        !is_over(run)
            && !progress::is_held(run)
            && work.first.is_none_or(|first| run.ordinal > first.ordinal)
    });
    let title = &child.thread.title;
    json!({
        "taskId": task.id,
        "childThreadId": task.child_thread_id,
        "link": rules::format_thread_link(&caller.environment_id, child.thread.id.as_str(), title),
        "childRunId": work.first.map(|run| &run.id),
        "childNodeId": task.id,
        "status": work.status.as_str(),
        "workState": work.state,
        "hasPendingChildRuns": waits_later,
        "latestTerminalRunId": work.latest.map(|run| &run.id),
        "latestTerminalStatus": work.latest.map(|run| Status::of(Some(run)).as_str()),
        "latestTerminalSummary": null,
        "latestTerminalResultContextTransferId": latest.filter(|id| Some(*id) != transfer),
        "providerInstanceId": selection.instance_id,
        "model": selection.model,
        "executedModel": executed_model,
        "options": selection.options.as_deref().map_or(&[][..], |options| options),
        "summary": null,
        "resultContextTransferId": transfer,
        "hasPendingQuestion": null,
        "pendingApproval": null,
        "waitTimedOut": null,
    })
}
