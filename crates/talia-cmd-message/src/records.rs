//! The records a new run consists of. Starting and queueing write the same
//! ones with a few fields apart.

use talia_contracts::{
    OrchestrationV2CheckpointScopeKind as ScopeKind,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2ConversationMessageDelegatedCompletion as MessageWake,
    OrchestrationV2ConversationMessageRole as Role, OrchestrationV2ExecutionNodeKind as NodeKind,
    OrchestrationV2ExecutionNodeStatus as NodeStatus, OrchestrationV2Notification as Notification,
    OrchestrationV2NotificationSource as Source,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    OrchestrationV2NotificationSourceSystem as System,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2RunAttemptReason as AttemptReason,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
};
use talia_kernel::Decide;
use talia_model::*;
use talia_rules as rules;

use crate::dispatch::{Delivery, Send};
use crate::refuse::{optional, value};

/// A run that does not exist yet: the ids of its records, and what they share.
pub(crate) struct NewRun<'a> {
    pub message: &'a MessageCommand,
    /// The text to store. Empty for a resumed run.
    pub text: String,
    pub notification: Option<Notification>,
    pub wake: Option<MessageWake>,
    pub selection: ModelSelection,
    pub follows_thread_selection: bool,
    pub ordinal: u64,
    pub run_id: RunId,
    pub attempt_id: RunAttemptId,
    pub root_node_id: NodeId,
    pub now: Timestamp,
}

impl<'a> NewRun<'a> {
    /// A run that starts now, for the message `send` brings.
    pub fn of(send: &Send<'a, '_>, delivery: &Delivery, now: Timestamp) -> Self {
        let message = send.message;
        let ordinal = rules::next_run_ordinal(&send.records.runs);
        let run_id = derive::run(&message.thread_id, ordinal);
        let (text, notification) = shown(send);
        Self {
            message,
            text,
            notification,
            wake: send.wake.clone(),
            follows_thread_selection: delivery.follows_thread_selection,
            ordinal,
            attempt_id: derive::run_attempt(&run_id, 1),
            root_node_id: derive::root_node(&run_id),
            run_id,
            now,
            selection: delivery.selection.clone(),
        }
    }
    /// `status` and the queue fields are the caller's to change.
    pub fn run(&self, provider_thread_id: &ProviderThreadId) -> Run {
        Run {
            id: self.run_id.clone(),
            thread_id: self.message.thread_id.clone(),
            ordinal: self.ordinal,
            provider_instance_id: self.selection.instance_id.clone(),
            model_selection: self.selection.clone(),
            provider_thread_id: Some(provider_thread_id.clone()),
            user_message_id: self.message.message_id.clone(),
            root_node_id: Some(self.root_node_id.clone()),
            active_attempt_id: Some(self.attempt_id.clone()),
            status: RunStatus::Starting,
            queue_position: Some(None),
            queue_held: None,
            explicit_queue: None,
            steer_when_ready_run_id: None,
            requested_at: self.now,
            started_at: None,
            completed_at: None,
            checkpoint_id: None,
            context_handoff_id: None,
            restart_continuation_of_run_id: optional(&self.message.restart_continuation_of_run_id),
            manual_continuation_of_run_id: optional(&self.message.manual_continuation_of_run_id),
            usage_limit_continuation_of_run_id: optional(
                &self.message.usage_limit_continuation_of_run_id,
            ),
            delegated_task_id: None,
            work_started_at: None,
            restart_cancelled_background_work: None,
            source_plan_ref: None,
            delegated_completion: None,
            workspace_preparation: None,
            fresh_context: self.is_fresh().then_some(Some(true)),
            output_schema: None,
            output: None,
        }
    }

    pub fn is_fresh(&self) -> bool {
        self.message.fresh_context == Some(Some(true))
    }

    pub fn attempt(&self, provider_thread_id: &ProviderThreadId) -> RunAttempt {
        RunAttempt {
            id: self.attempt_id.clone(),
            native_thread_id: None,
            run_id: self.run_id.clone(),
            attempt_ordinal: 1,
            root_node_id: self.root_node_id.clone(),
            provider_instance_id: self.selection.instance_id.clone(),
            provider_thread_id: provider_thread_id.clone(),
            provider_turn_id: None,
            reason: AttemptReason::Initial,
            status: AttemptStatus::Pending,
            started_at: None,
            completed_at: None,
            started_modes: None,
        }
    }

    pub fn root_node(
        &self,
        provider_thread_id: &ProviderThreadId,
        scope: Option<&CheckpointScope>,
    ) -> Node {
        Node {
            id: self.root_node_id.clone(),
            thread_id: self.message.thread_id.clone(),
            run_id: Some(self.run_id.clone()),
            parent_node_id: None,
            root_node_id: self.root_node_id.clone(),
            kind: NodeKind::RootTurn,
            status: NodeStatus::Pending,
            counts_for_run: true,
            provider_thread_id: Some(provider_thread_id.clone()),
            provider_turn_id: None,
            native_item_ref: None,
            runtime_request_id: None,
            checkpoint_scope_id: scope.map(|scope| scope.id.clone()),
            started_at: None,
            completed_at: None,
        }
    }

    pub fn checkpoint_scope(
        &self,
        provider_thread_id: &ProviderThreadId,
        cwd: String,
    ) -> Option<CheckpointScope> {
        root_scope(
            &self.message.thread_id,
            &self.run_id,
            &self.root_node_id,
            provider_thread_id,
            cwd,
            self.now,
        )
    }

    pub fn message(&self) -> Message {
        Message {
            notification: self.notification.clone().map(Some),
            delegated_completion: self.wake.clone().map(Some),
            follows_thread_selection: { self.follows_thread_selection }
                .then_some(Some(Default::default())),
            run_id: Some(self.run_id.clone()),
            node_id: Some(self.root_node_id.clone()),
            text: self.text.clone(),
            ..sent_message(self.message, self.now)
        }
    }

    /// A provider thread nothing has run on yet.
    pub fn provider_thread(
        &self,
        id: ProviderThreadId,
        driver: &ProviderDriverKind,
        session: Option<ProviderSessionId>,
        run_ordinal: Option<u64>,
    ) -> ProviderThread {
        ProviderThread {
            id,
            driver: driver.clone(),
            provider_instance_id: self.selection.instance_id.clone(),
            provider_session_id: session,
            app_thread_id: Some(self.message.thread_id.clone()),
            owner_node_id: None,
            native_thread_ref: None,
            native_conversation_head_ref: None,
            status: ProviderThreadStatus::NotLoaded,
            first_run_ordinal: run_ordinal,
            last_run_ordinal: run_ordinal,
            handoff_ids: Vec::new(),
            forked_from: None,
            // Upstream leaves these keys out of a new thread.
            pending_background_tasks: Default::default(),
            context_usage: Default::default(),
            native_metadata: Default::default(),
            goal: Default::default(),
            created_at: self.now,
            updated_at: self.now,
        }
    }

    /// Adds an event of this run.
    pub fn emit(&self, cx: &mut Decide<'_>, body: EventBody) {
        let draft = self.draft(body).run(self.run_id.clone());
        cx.emit(draft.node(self.root_node_id.clone()));
    }

    /// An event of the thread, on the run's provider instance.
    pub fn draft(&self, body: EventBody) -> EventDraft {
        EventDraft::new(self.message.thread_id.clone(), self.now, body)
            .instance(self.selection.instance_id.clone())
    }
}

/// The text and the notice a new run stores for its message. A resumed thread
/// shows a notice in place of what the client sent.
pub(crate) fn shown(send: &Send<'_, '_>) -> (String, Option<Notification>) {
    if value(&send.message.manual_continuation_of_run_id).is_none() {
        return (send.text(), send.notification().cloned());
    }
    let notice = "Resumed thread".to_owned().try_into().ok();
    (String::new(), notice.map(resumed))
}

fn resumed(summary: talia_contracts::TrimmedNonEmptyString) -> Notification {
    Notification {
        source: Source::System(System {
            kind: Default::default(),
            launched_thread_id: None,
        }),
        source_run_id: None,
        outcome: Outcome::Updated,
        summary,
        detail: None,
    }
}

/// `makeRootRunScope` (`CheckpointService.ts:327`). It touches no files.
/// `None` when the path is blank, which no folder is.
pub(crate) fn root_scope(
    thread_id: &ThreadId,
    run_id: &RunId,
    root_node_id: &NodeId,
    provider_thread_id: &ProviderThreadId,
    cwd: String,
    now: Timestamp,
) -> Option<CheckpointScope> {
    Some(CheckpointScope {
        id: derive::checkpoint_scope(thread_id, "root"),
        thread_id: thread_id.clone(),
        run_id: Some(run_id.clone()),
        node_id: root_node_id.clone(),
        parent_scope_id: None,
        provider_thread_id: Some(provider_thread_id.clone()),
        kind: ScopeKind::RootRun,
        ordinal_within_parent: 0,
        advances_app_run_count: true,
        cwd: cwd.try_into().ok()?,
        label: None,
        repository_path: None,
        created_at: now,
    })
}

/// A message as it was sent, without a run yet.
pub(crate) fn sent_message(sent: &MessageCommand, now: Timestamp) -> Message {
    Message {
        notification: None,
        created_by: sent.created_by,
        creation_source: sent.creation_source,
        scheduled_task_id: optional(&sent.scheduled_task_id),
        follows_thread_selection: None,
        sender_thread_id: optional(&sent.sender_thread_id),
        linked_sender: optional(&sent.linked_sender),
        idle_compaction: optional(&sent.idle_compaction),
        workflow_script: None,
        retry_of_run_id: optional(&sent.retry_of_run_id),
        id: sent.message_id.clone(),
        thread_id: sent.thread_id.clone(),
        run_id: None,
        node_id: None,
        role: Role::User,
        text: sent.text.clone(),
        context: optional(&sent.context),
        attachments: sent.attachments.clone(),
        media_sizes: None,
        streaming: false,
        created_at: now,
        updated_at: now,
        delegated_completion: None,
    }
}
