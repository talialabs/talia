//! A child asks a question. Its parent's agent is told, because it can often answer,
//! and nobody else may look (`DelegatedTaskQuestionReactor.ts`).

use async_trait::async_trait;
use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandQueuedRunCancel as QueuedRunCancel,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2SubagentCompletionWake as CompletionWake,
    OrchestrationV2SubagentOrigin as Origin,
};
use talia_kernel::{Cause, DispatchError, KeyedLocks, Reactor, RecordFilter, cause};
use talia_model::*;
use talia_rules as rules;

use crate::Delegation;
use crate::plan::delivery_state;
use crate::support::value;

/// Follows the questions of children.
pub struct Questions {
    delegation: Delegation,
    /// Keeps a question's message ahead of its task's end. The engine orders only
    /// the events of one thread.
    parents: KeyedLocks<ThreadId>,
}

impl Questions {
    pub fn new(delegation: Delegation) -> Self {
        Self {
            delegation,
            parents: KeyedLocks::default(),
        }
    }
}

const WITHOUT_RESULT: [&str; 4] = ["idle", "pending", "running", "waiting"];

#[async_trait]
impl Reactor for Questions {
    fn name(&self) -> &'static str {
        "delegation-questions"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            EventBody::RunUpdated(run) => matches!(
                run.status,
                RunStatus::Completed | RunStatus::Failed | RunStatus::Waiting
            ),
            EventBody::SubagentUpdated(task) => {
                task.origin == Origin::AppOwned
                    && task.child_thread_id.is_some()
                    && rules::is_settled_task(task)
            }
            EventBody::RuntimeRequestUpdated(request) => rules::is_question(request),
            _ => false,
        }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let thread_id = &event.event.thread_id;
        let handled = match &event.event.body {
            EventBody::RunUpdated(run) => {
                let _one = self.parents.lock(thread_id.clone()).await;
                self.delegation.tell_of_open_questions(thread_id, run).await
            }
            EventBody::SubagentUpdated(task) => {
                let _one = self.parents.lock(thread_id.clone()).await;
                self.delegation.withdraw_questions_of(task).await
            }
            EventBody::RuntimeRequestUpdated(request) => {
                let child = self.delegation.records();
                let child = child.of(thread_id, &[RecordField::Runs], RecordFilter::default());
                let child = child.await.map_err(cause)?;
                let Some(parent_id) = child.thread.lineage.parent_thread_id.clone() else {
                    return Ok(());
                };
                let _one = self.parents.lock(parent_id.clone()).await;
                let run_id = event.event.run_id.as_ref();
                self.delegation
                    .hear_question(&parent_id, &child, request, run_id)
                    .await
            }
            _ => Ok(()),
        };
        handled.map_err(cause)
    }
}

fn is_gone(thread: &Thread) -> bool {
    thread.archived_at.is_some() || thread.deleted_at.is_some()
}

/// The call that waits for the task returns its questions itself.
fn waits_in_call(task: &Subagent) -> bool {
    value(&task.completion_wake) == Some(&CompletionWake::SettledOnly)
}

fn is_live(request: &RuntimeRequest) -> bool {
    matches!(request.response_capability, Capability::Live(_))
}

impl Delegation {
    /// The parent's turn is over, so no call waits any more.
    async fn tell_of_open_questions(
        &self,
        parent_id: &ThreadId,
        run: &Run,
    ) -> Result<(), DispatchError> {
        let records = &self.records();
        let filter = RecordFilter {
            subagent_run_ids: Some(vec![run.id.clone()]),
            subagent_statuses: Some(WITHOUT_RESULT.to_vec()),
            ..Default::default()
        };
        let parent = { records.of(parent_id, &[RecordField::Subagents], filter) }.await?;
        if is_gone(&parent.thread) {
            return Ok(());
        }
        for task in &parent.subagents {
            let Some(child_id) = &task.child_thread_id else {
                continue;
            };
            if task.origin != Origin::AppOwned
                || !waits_in_call(task)
                || delivery_state(task) == Some(DeliveryState::Disposed)
            {
                continue;
            }
            let filter = RecordFilter {
                runtime_request_statuses: Some(vec!["pending"]),
                ..Default::default()
            };
            let fields = [RecordField::RuntimeRequests];
            let child = records.of(child_id, &fields, filter).await?;
            for request in &child.runtime_requests {
                if !rules::is_question(request) || !is_live(request) {
                    continue;
                }
                if let Err(error) = self.tell_of_question(task, child_id, request).await {
                    tracing::warn!(
                        task_id = %task.id,
                        request_id = %request.id,
                        error = &error as &dyn std::error::Error,
                        "failed to tell a parent of an open question"
                    );
                }
            }
        }
        Ok(())
    }

    /// A settled task can no longer use an answer.
    async fn withdraw_questions_of(&self, task: &Subagent) -> Result<(), DispatchError> {
        let Some(child_id) = &task.child_thread_id else {
            return Ok(());
        };
        let records = &self.records();
        let fields = [RecordField::RuntimeRequests];
        let mut asked = { records.of(child_id, &fields, RecordFilter::default()) }.await?;
        asked.runtime_requests.retain(rules::is_question);
        if asked.runtime_requests.is_empty() {
            return Ok(());
        }
        let fields = [RecordField::Runs, RecordField::Nodes];
        let child = { records.of(child_id, &fields, RecordFilter::default()) }.await?;
        let is_first = matches!(&child.thread.forked_from, Some(ForkedFrom::Node(from)) if from.node_id == task.id);
        let is_own = |run: &&Run| match value(&run.delegated_task_id) {
            Some(id) => *id == task.id,
            None => is_first,
        };
        let runs: Vec<&RunId> = { child.runs.iter() }
            .filter(is_own)
            .map(|run| &run.id)
            .collect();
        let of_task = |request: &&RuntimeRequest| {
            child.nodes.iter().any(|node| {
                node.id == request.node_id
                    && node.run_id.as_ref().is_some_and(|id| runs.contains(&id))
            })
        };
        let open = asked.runtime_requests.iter().filter(of_task);
        let open: Vec<&RuntimeRequestId> = open.map(|request| &request.id).collect();
        self.withdraw_questions(&task.thread_id, &open).await
    }

    async fn hear_question(
        &self,
        parent_id: &ThreadId,
        child: &ThreadRecords,
        request: &RuntimeRequest,
        run_id: Option<&RunId>,
    ) -> Result<(), DispatchError> {
        let records = &self.records();
        let child_id = &child.thread.id;
        let filter = RecordFilter {
            runtime_request_statuses: Some(vec!["pending"]),
            ..Default::default()
        };
        let fields = [RecordField::RuntimeRequests];
        let open = records.of(child_id, &fields, filter).await?;
        let is_open = open.runtime_requests.iter().any(|it| it.id == request.id);
        if request.status != RequestStatus::Pending || !is_open {
            return self.withdraw_questions(parent_id, &[&request.id]).await;
        }
        let fields = [RecordField::Subagents, RecordField::Runs];
        let parent = { records.of(parent_id, &fields, RecordFilter::default()) }.await?;
        let run = { child.runs.iter() }
            .find(|run| Some(&run.id) == run_id)
            .or_else(|| child.runs.iter().max_by_key(|run| run.ordinal));
        let first = match &child.thread.forked_from {
            Some(ForkedFrom::Node(from)) => Some(&from.node_id),
            _ => None,
        };
        let task_id = run.and_then(|run| value(&run.delegated_task_id)).or(first);
        let task = { parent.subagents.iter() }
            .find(|task| task.origin == Origin::AppOwned && Some(&task.id) == task_id);
        let Some(task) = task.filter(|_| !is_gone(&parent.thread)) else {
            return Ok(());
        };
        let parent_runs = parent.runs.iter().any(|run| {
            Some(&run.id) == task.run_id.as_ref()
                && matches!(
                    run.status,
                    RunStatus::Preparing | RunStatus::Starting | RunStatus::Running
                )
        });
        if waits_in_call(task) && is_live(request) && parent_runs {
            return Ok(());
        }
        let Some(child_id) = &task.child_thread_id else {
            return Ok(());
        };
        self.tell_of_question(task, child_id, request).await
    }

    async fn tell_of_question(
        &self,
        task: &Subagent,
        child_id: &ThreadId,
        request: &RuntimeRequest,
    ) -> Result<(), DispatchError> {
        let (parent_id, task_id, request_id) = (&task.thread_id, &task.id, &request.id);
        let title = task.title.as_ref().map(|title| title.trim());
        let label = title.filter(|title| !title.is_empty());
        let label = rules::report_label(label.unwrap_or(&task.prompt));
        let label = label.map_or_else(String::new, |label| format!(" \"{label}\""));
        let situation = match request.response_capability {
            Capability::Message(_) => "asked a question and is still working.",
            _ => "is blocked on a question and cannot continue until it is answered.",
        };
        let text = format!(
            "Delegated task {task_id} {situation} Read it with pending_request action read, threadId {child_id}, and requestId {request_id}. Answer it with action respond when the answer follows from the task or the user's instructions; otherwise ask the user with your question tool if you have one, then answer it. If it is no longer pending, it was answered or dismissed."
        );
        let command = serde_json::from_value::<MessageCommand>(serde_json::json!({
            "type": "message.dispatch",
            "commandId": format!("server:delegated-task-question:{parent_id}:{request_id}"),
            "threadId": parent_id,
            "messageId": rules::question_wake_id(parent_id, request_id),
            "text": text,
            "notification": {
                "source": {
                    "kind": "delegated_task",
                    "taskIds": [task_id],
                    "childThreadId": child_id,
                },
                "outcome": "updated",
                "summary": format!("Delegated task{label} has a question"),
            },
            "attachments": [],
            "dispatchMode": { "type": "queue_after_active" },
            "createdBy": "agent",
            "creationSource": "server",
        }));
        let command = command.expect("a command of our own");
        let command = ClientCommand::MessageDispatch(Box::new(command));
        let dispatcher = self.services().dispatcher.get();
        { dispatcher.dispatch(command.into(), Default::default()) }
            .await
            .map(drop)
    }

    /// Cancels the messages about these questions that still wait in the queue.
    async fn withdraw_questions(
        &self,
        parent_id: &ThreadId,
        requests: &[&RuntimeRequestId],
    ) -> Result<(), DispatchError> {
        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Queued]),
            ..Default::default()
        };
        let parent = self.records();
        let parent = { parent.of(parent_id, &[RecordField::Runs], filter) }.await?;
        for request in requests {
            let message = rules::question_wake_id(parent_id, request);
            let queued = { parent.runs.iter() }.find(|run| run.user_message_id.as_str() == message);
            let Some(run) = queued else {
                continue;
            };
            let id = format!("server:delegated-task-question-cancel:{parent_id}:{request}");
            let command = ClientCommand::QueuedRunCancel(QueuedRunCancel {
                r#type: Default::default(),
                command_id: CommandId::new(id).expect("the id has a prefix"),
                thread_id: parent_id.clone(),
                run_id: run.id.clone(),
            });
            let dispatcher = self.services().dispatcher.get();
            let sent = dispatcher.dispatch(command.into(), Default::default());
            if let Err(error) = sent.await {
                tracing::warn!(
                    thread_id = %parent_id,
                    request_id = %request,
                    error = &error as &dyn std::error::Error,
                    "failed to withdraw a question of a task"
                );
            }
        }
        Ok(())
    }
}
