use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_contracts::{
    AgentFeedbackPreview, AgentFeedbackRequestStatus, AgentFeedbackTrace, AuthMcpClientAccess,
    EnvironmentId, OrchestrationV2HandoffRequestStatus, OrchestrationV2LinkRequestStatus,
    OrchestrationV2Notification, OrchestrationV2NotificationSourceMonitorPullRequestSection,
    OrchestrationV2RemoteTaskChild, OrchestrationV2SecretRequestDelivery,
    OrchestrationV2SecretRequestField, OrchestrationV2SecretRequestStatus,
    OrchestrationV2ThreadHandoff, ThreadPullRequestWatch, TrimmedNonEmptyString,
};
use talia_contracts::{GuestMessageId, GuestShareId};

use crate::records::*;

/// A command as handlers receive it (`DispatchCommand`, `Orchestrator.ts:495-500`).
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Client(Box<ClientCommand>),
    /// A server caller may send `run.interrupt` for a run that has already ended.
    InterruptEvenIfSettled(Box<talia_contracts::OrchestrationV2CommandRunInterrupt>),
    Internal(Box<InternalCommand>),
}

impl From<ClientCommand> for Command {
    fn from(command: ClientCommand) -> Self {
        Self::Client(Box::new(command))
    }
}

impl From<InternalCommand> for Command {
    fn from(command: InternalCommand) -> Self {
        Self::Internal(Box::new(command))
    }
}

macro_rules! client_commands {
    ($($name:ident($thread:ident) = $tag:literal),* $(,)?) => {
        impl Command {
            pub const CLIENT_TYPES: &'static [&'static str] = &[$($tag),*];

            /// The command's `type`.
            pub fn kind(&self) -> &'static str {
                match self {
                    Self::Client(command) => match command.as_ref() {
                        $(ClientCommand::$name(_) => $tag),*
                    },
                    Self::InterruptEvenIfSettled(_) => "run.interrupt",
                    Self::Internal(command) => command.kind(),
                }
            }

            pub fn command_id(&self) -> &CommandId {
                match self {
                    Self::Client(command) => match command.as_ref() {
                        $(ClientCommand::$name(command) => &command.command_id),*
                    },
                    Self::InterruptEvenIfSettled(command) => &command.command_id,
                    Self::Internal(command) => command.command_id(),
                }
            }

            /// The thread the receipt belongs to (`commandThreadId`,
            /// `Orchestrator.ts:783-866`): the target of a fork or merge, the
            /// parent of a delegated task.
            pub fn thread_id(&self) -> &ThreadId {
                match self {
                    Self::Client(command) => match command.as_ref() {
                        $(ClientCommand::$name(command) => &command.$thread),*
                    },
                    Self::InterruptEvenIfSettled(command) => &command.thread_id,
                    Self::Internal(command) => command.thread_id(),
                }
            }
        }
    };
}

client_commands! {
    ThreadStop(thread_id) = "thread.stop",
    ThreadCreate(thread_id) = "thread.create",
    ThreadArchive(thread_id) = "thread.archive",
    ThreadGuestShareClose(thread_id) = "thread.guest-share.close",
    ThreadGuestMessageDismiss(thread_id) = "thread.guest-message.dismiss",
    ThreadUnarchive(thread_id) = "thread.unarchive",
    ThreadDelete(thread_id) = "thread.delete",
    ThreadSettle(thread_id) = "thread.settle",
    ThreadAutoSettle(thread_id) = "thread.auto-settle",
    ThreadUnsettle(thread_id) = "thread.unsettle",
    ThreadSnooze(thread_id) = "thread.snooze",
    ThreadUnsnooze(thread_id) = "thread.unsnooze",
    ThreadAutoSettleSet(thread_id) = "thread.auto-settle.set",
    ThreadPin(thread_id) = "thread.pin",
    ThreadUnpin(thread_id) = "thread.unpin",
    ThreadTagSet(thread_id) = "thread.tag.set",
    ThreadGroupSet(thread_id) = "thread.group.set",
    ThreadToolOverridesSet(thread_id) = "thread.tool-overrides.set",
    ThreadPinReorder(thread_id) = "thread.pin.reorder",
    ThreadActiveReorder(thread_id) = "thread.active.reorder",
    ThreadVisit(thread_id) = "thread.visit",
    ThreadMarkUnread(thread_id) = "thread.mark-unread",
    ThreadMetadataUpdate(thread_id) = "thread.metadata.update",
    ThreadPullRequestLink(thread_id) = "thread.pull-request.link",
    ThreadPullRequestUnlink(thread_id) = "thread.pull-request.unlink",
    ThreadPullRequestLinkSync(thread_id) = "thread.pull-request-link.sync",
    ThreadIssueLink(thread_id) = "thread.issue.link",
    ThreadIssueUnlink(thread_id) = "thread.issue.unlink",
    ThreadPullRequestWatch(thread_id) = "thread.pull-request.watch",
    ThreadPullRequestSync(thread_id) = "thread.pull-request.sync",
    ThreadTitleRegenerationComplete(thread_id) = "thread.title.regeneration.complete",
    ThreadRuntimeModeSet(thread_id) = "thread.runtime-mode.set",
    ThreadInteractionModeSet(thread_id) = "thread.interaction-mode.set",
    ThreadModelSelectionSet(thread_id) = "thread.model-selection.set",
    ProviderSessionDetach(thread_id) = "provider-session.detach",
    MessageDispatch(thread_id) = "message.dispatch",
    PreparedRunRelease(thread_id) = "prepared-run.release",
    NotificationDeliveryAccept(thread_id) = "notification.delivery.accept",
    PreparedRunProgress(thread_id) = "prepared-run.progress",
    PreparedRunFail(thread_id) = "prepared-run.fail",
    PreparedRunRetry(thread_id) = "prepared-run.retry",
    SubagentStop(thread_id) = "subagent.stop",
    RunInterrupt(thread_id) = "run.interrupt",
    QueuedMessagePromoteToSteer(thread_id) = "queued-message.promote-to-steer",
    QueueResume(thread_id) = "queue.resume",
    QueuedRunStart(thread_id) = "queued-run.start",
    QueuedRunReorder(thread_id) = "queued-run.reorder",
    QueuedRunCancel(thread_id) = "queued-run.cancel",
    QueuedRunEdit(thread_id) = "queued-run.edit",
    RuntimeRequestRespond(thread_id) = "runtime-request.respond",
    ThreadUserInputDismiss(thread_id) = "thread.user-input.dismiss",
    CheckpointRollback(thread_id) = "checkpoint.rollback",
    ThreadFork(target_thread_id) = "thread.fork",
    ThreadMergeBack(target_thread_id) = "thread.merge_back",
    DelegatedTaskRequest(parent_thread_id) = "delegated_task.request",
    DelegatedTaskWakePolicy(parent_thread_id) = "delegated_task.wake-policy",
    DelegatedTaskCompletionDeliveryAcknowledge(parent_thread_id) = "delegated_task.completion-delivery.acknowledge",
    DelegatedTaskCompletionDeliveryDispose(parent_thread_id) = "delegated_task.completion-delivery.dispose",
    ThreadCreatedRecord(parent_thread_id) = "thread.created.record",
    ProviderSwitch(thread_id) = "provider.switch",
}

macro_rules! internal_commands {
    ($(
        $(#[$doc:meta])*
        $name:ident($thread:ident) = $tag:literal {
            $($(#[$attr:meta])* $field:ident: $type:ty),* $(,)?
        }
    ),* $(,)?) => {
        /// Commands only the server issues (`OrchestrationV2InternalCommand`,
        /// `orchestrationV2.ts:4129-4445`). Upstream does not export their schema,
        /// so they are written here. Missing, to be added by whoever builds the
        /// feature: the other `*_request.record` cards.
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "type")]
        pub enum InternalCommand {$(
            $(#[$doc])*
            #[serde(rename = $tag, rename_all = "camelCase")]
            $name {
                command_id: CommandId,
                $thread: ThreadId,
                $($(#[$attr])* $field: $type),*
            }
        ),*}

        impl InternalCommand {
            pub fn kind(&self) -> &'static str {
                match self { $(Self::$name { .. } => $tag),* }
            }
            pub fn command_id(&self) -> &CommandId {
                match self { $(Self::$name { command_id, .. } => command_id),* }
            }
            pub fn thread_id(&self) -> &ThreadId {
                match self { $(Self::$name { $thread, .. } => $thread),* }
            }
        }
    };
}

internal_commands! {
    /// What the server read of watched pull requests, and the news the thread
    /// is told of it.
    ThreadPullRequestWatchSync(thread_id) = "thread.pull-request-watch.sync" {
        reading: Box<WatchReading>,
        /// More watches of this thread recorded together, which `wake` also
        /// reports on.
        #[serde(default)]
        others: Vec<WatchReading>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wake: Option<Box<WatchWake>>,
    },
    /// A push or a rerun: what the watches knew of their checks is no longer so.
    ThreadPullRequestWatchChecksReopen(thread_id) = "thread.pull-request-watch.checks-reopen" {
        /// A push may change the head. A CI rerun keeps it.
        #[serde(default)]
        after_push: bool,
    },
    RunOutputSubmit(thread_id) = "run.output.submit" {
        run_id: RunId,
        value: Value,
    },
    /// A new guest link. The server checked that its host serves it.
    ThreadGuestShareOpen(thread_id) = "thread.guest-share.open" {
        share_id: GuestShareId,
        host: TrimmedNonEmptyString,
        expires_at: String,
    },
    /// A guest opened the link and gave a name. It works once.
    ThreadGuestShareRedeem(thread_id) = "thread.guest-share.redeem" {
        share_id: GuestShareId,
        guest_name: TrimmedNonEmptyString,
    },
    /// A guest proposes a message. It waits for the owner to send or dismiss it.
    ThreadGuestMessageSubmit(thread_id) = "thread.guest-message.submit" {
        share_id: GuestShareId,
        guest_message_id: GuestMessageId,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<ChatAttachment>,
    },
    ThreadWorkspaceMove(thread_id) = "thread.workspace.move" {
        project_id: ProjectId,
        worktree_path: Option<TrimmedNonEmptyString>,
        expected_project_id: ProjectId,
        expected_worktree_path: Option<TrimmedNonEmptyString>,
    },
    ThreadProjectAdoptFolder(thread_id) = "thread.project.adopt-folder" {
        project_id: ProjectId,
    },
    ThreadLinkOriginAdopt(thread_id) = "thread.link-origin.adopt" {},
    ThreadHandoffUpdate(thread_id) = "thread.handoff.update" {
        /// `pending`, `departing`, `departed` or `failed`.
        expected: Option<String>,
        handoff: Option<Box<OrchestrationV2ThreadHandoff>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accept_request_id: Option<TurnItemId>,
    },
    DelegatedTaskRemoteRequest(parent_thread_id) = "delegated_task.remote.request" {
        parent_run_id: RunId,
        parent_node_id: NodeId,
        task: TrimmedNonEmptyString,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<TrimmedNonEmptyString>,
        driver: ProviderDriverKind,
        model_selection: ModelSelection,
        remote_child: Box<OrchestrationV2RemoteTaskChild>,
        /// `always` or `settled_only`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completion_wake: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued: Option<bool>,
    },
    DelegatedTaskRemoteStart(parent_thread_id) = "delegated_task.remote.start" {
        task_id: NodeId,
    },
    DelegatedTaskRemoteComplete(parent_thread_id) = "delegated_task.remote.complete" {
        task_id: NodeId,
        status: RemoteOutcome,
        result: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        executed_model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_result_run_id: Option<RunId>,
        /// `ran-out` or `stopped`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped_there: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_count: Option<u64>,
    },
    DelegatedTaskRemoteStop(parent_thread_id) = "delegated_task.remote.stop" {
        task_id: NodeId,
    },
    CheckpointRollbackFail(thread_id) = "checkpoint.rollback.fail" {
        request_id: CommandId,
        message: TrimmedNonEmptyString,
    },
    /// Delivering the answer to a request failed on its last attempt.
    RuntimeRequestDeliveryFail(thread_id) = "runtime-request.delivery.fail" {
        request_id: RuntimeRequestId,
    },
    /// The provider did not confirm a Stop of this turn in time.
    ThreadInterruptUnresponsive(thread_id) = "thread.interrupt.unresponsive" {
        provider_thread_id: ProviderThreadId,
        provider_turn_id: ProviderTurnId,
    },
    ThreadBackgroundWorkSettle(thread_id) = "thread.background-work.settle" {
        provider_thread_id: ProviderThreadId,
        provider_turn_id: ProviderTurnId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<SubagentStopped>,
    },
    /// The card of `request_secret` and how it ended. It never holds the value.
    SecretRequestRecord(thread_id) = "secret_request.record" {
        run_id: RunId,
        node_id: NodeId,
        turn_item_id: TurnItemId,
        label: TrimmedNonEmptyString,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery: Option<OrchestrationV2SecretRequestDelivery>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fields: Option<Vec<OrchestrationV2SecretRequestField>>,
        secret_status: OrchestrationV2SecretRequestStatus,
    },
    /// The card that asks the thread's user to sign in to an MCP server,
    /// `requested` when an agent just added the server for them.
    McpSignInNoticeRecord(thread_id) = "mcp_sign_in.notice.record" {
        run_id: RunId,
        server: String,
        requested: bool,
    },
    /// The card of `t3_thread_handoff` that asks the user to move the thread.
    HandoffRequestRecord(thread_id) = "handoff_request.record" {
        run_id: RunId,
        node_id: NodeId,
        turn_item_id: TurnItemId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment_id: Option<EnvironmentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<ProjectId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        continuation_prompt: Option<String>,
        handoff_status: OrchestrationV2HandoffRequestStatus,
    },
    /// The card of a feedback report that the user asked the agent for.
    FeedbackRequestRecord(thread_id) = "feedback_request.record" {
        run_id: RunId,
        node_id: NodeId,
        turn_item_id: TurnItemId,
        preview: AgentFeedbackPreview,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_trace: Option<AgentFeedbackTrace>,
        feedback_status: AgentFeedbackRequestStatus,
    },
    /// The card of `t3_environment_link` and how it ended. It never holds a
    /// pairing code.
    LinkRequestRecord(thread_id) = "link_request.record" {
        run_id: RunId,
        node_id: NodeId,
        turn_item_id: TurnItemId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<TrimmedNonEmptyString>,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment_id: Option<EnvironmentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requested_access: Option<AuthMcpClientAccess>,
        link_status: OrchestrationV2LinkRequestStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        linked_environment_id: Option<EnvironmentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        linked_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        linked_access: Option<AuthMcpClientAccess>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<String>,
        /// Cards that are being answered while this one links. A link ends the
        /// older cards that ask for the same, but not these.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answering_turn_item_ids: Option<Vec<TurnItemId>>,
        /// Tells the agent how the card ended, in the same commit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wake: Option<Box<LinkRequestWake>>,
    },
}

/// One read of a watched pull request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchReading {
    pub host: TrimmedNonEmptyString,
    pub repository: TrimmedNonEmptyString,
    pub number: u64,
    /// The watch that was read.
    pub started_at: String,
    /// The watch from now on; none ends it.
    #[serde(default)]
    pub watch: Option<ThreadPullRequestWatch>,
    /// The watch's `checksPending` when the read started. A push that clears
    /// it during the read makes the answer the old head's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_pending_before: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_at_before: Option<String>,
    /// With no `watch`, what the ended one keeps instead of its last saved
    /// state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_watch: Option<ThreadPullRequestWatch>,
    /// The news has comments, which a later push does not make stale.
    #[serde(default)]
    pub includes_remarks: bool,
}

/// The message that tells an agent the news of its watches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchWake {
    pub message_id: MessageId,
    pub text: String,
    pub notification: OrchestrationV2Notification,
    /// With `others`, each pull request's own part, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<OrchestrationV2NotificationSourceMonitorPullRequestSection>,
}

/// The message that tells an agent how its link request ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRequestWake {
    pub message_id: MessageId,
    pub text: String,
    pub notification: OrchestrationV2Notification,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteOutcome {
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentStopped {
    pub id: NodeId,
    pub stopped_at: Timestamp,
    /// `{ status, completedAt, result }`
    pub outcome: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delegated_task_belongs_to_its_parent() {
        let command: InternalCommand = serde_json::from_value(serde_json::json!({
            "type": "delegated_task.remote.start",
            "commandId": "c", "parentThreadId": "parent", "taskId": "n",
        }))
        .expect("reads");
        let command = Command::from(command);
        assert_eq!(command.kind(), "delegated_task.remote.start");
        assert_eq!(command.thread_id().as_str(), "parent");
    }

    #[test]
    fn a_client_command_knows_its_type() {
        let command: ClientCommand = serde_json::from_value(serde_json::json!({
            "type": "run.interrupt", "commandId": "c", "threadId": "t", "runId": "r",
        }))
        .expect("reads");
        assert_eq!(Command::from(command).kind(), "run.interrupt");
        assert_eq!(Command::CLIENT_TYPES.len(), 60);
    }
}
