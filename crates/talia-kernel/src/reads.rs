use async_trait::async_trait;
use talia_model::*;

use crate::effect::EffectRequest;
use crate::error::Cause;

/// The reads that decisions and turns make (`ProjectionStoreV2Shape`,
/// `ProjectionStore.ts:800-1291`). Implemented by `talia-reads`. Reads for the
/// client (history pages, shells, snapshots) are not here; the crate that serves
/// them owns them.
///
/// Its owner adds methods as handlers need them, each with a default body that
/// returns [`ReadError::NotBuilt`], so fakes keep compiling.
#[async_trait]
pub trait Reads: Send + Sync {
    /// `None` when there is no such thread. Deleted threads are found.
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError>;

    /// The thread and the lists in `fields`, narrowed by the filter. A list that
    /// was not asked for is empty.
    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError>;

    /// [`thread_records`](Self::thread_records) for deciding a command, which
    /// converts no transcript of the old format first: upstream's orchestrator
    /// reads its store as it is. What a command needs of one is converted
    /// before it is decided (`ensureCommandTranscripts`, `talia-engine`).
    async fn records_as_stored(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        self.thread_records(thread_id, fields, filter).await
    }

    /// The runs of the source thread whose history a fork shows, as recorded
    /// when it was made (`getForkSourceRunIds`). Empty for a thread that is no
    /// fork.
    async fn fork_source_run_ids(&self, _thread_id: &ThreadId) -> Result<Vec<RunId>, ReadError> {
        Err(ReadError::NotBuilt("fork_source_run_ids"))
    }

    /// The turn items the thread shows, in order, with what it inherited from
    /// the threads it was forked from (`visibleTurnItems`), without the rows
    /// that only mark a place.
    async fn visible_items(&self, _thread_id: &ThreadId) -> Result<Vec<TurnItem>, ReadError> {
        Err(ReadError::NotBuilt("visible_items"))
    }

    /// Whether a fork that is not deleted still shows this run of the thread,
    /// directly or through a fork of its own (`isRunShownByLiveFork`).
    async fn is_run_shown_by_live_fork(
        &self,
        _thread_id: &ThreadId,
        _run_id: &RunId,
    ) -> Result<bool, ReadError> {
        Err(ReadError::NotBuilt("is_run_shown_by_live_fork"))
    }

    /// The attachment files the thread's records name (`getThreadAttachmentIds`).
    /// Without `include_shown_by_live_fork`, not those of runs a live fork
    /// still shows, and with those that only this fork kept of deleted
    /// sources: what deleting the thread may delete.
    async fn thread_attachment_ids(
        &self,
        _thread_id: &ThreadId,
        _include_shown_by_live_fork: bool,
    ) -> Result<Vec<String>, ReadError> {
        Err(ReadError::NotBuilt("thread_attachment_ids"))
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError>;

    /// The newest items of some runs and types, newest first; `None` stands for
    /// items without a run (`getTurnItemTail`).
    async fn turn_item_tail(
        &self,
        _thread_id: &ThreadId,
        _tail: ItemTail,
    ) -> Result<Vec<TurnItem>, ReadError> {
        Err(ReadError::NotBuilt("turn_item_tail"))
    }

    async fn next_turn_item_ordinal(&self, _thread_id: &ThreadId) -> Result<u64, ReadError> {
        Err(ReadError::NotBuilt("next_turn_item_ordinal"))
    }

    /// The threads of a thread group that are not archived, settled or deleted
    /// (`getShellSnapshot` with `unsettledOnly` and `groupId`).
    async fn group_members(&self, _group_id: &str) -> Result<Vec<ThreadId>, ReadError> {
        Err(ReadError::NotBuilt("group_members"))
    }

    /// Child threads of the tasks the server started for this thread, in order.
    async fn app_owned_children(&self, _thread_id: &ThreadId) -> Result<Vec<ThreadId>, ReadError> {
        Err(ReadError::NotBuilt("app_owned_children"))
    }

    /// The thread with the server's task of this id, whichever that is
    /// (`findAppOwnedTaskThreadId`).
    async fn app_owned_task_thread(
        &self,
        _task_id: &NodeId,
    ) -> Result<Option<ThreadId>, ReadError> {
        Err(ReadError::NotBuilt("app_owned_task_thread"))
    }

    /// The tasks in linked environments that have to be followed after a
    /// start: without a result, or with a stop there that is still owed. Each
    /// with its parent thread (`getOpenRemoteDelegatedTasks`).
    async fn open_remote_tasks(&self) -> Result<Vec<(ThreadId, NodeId)>, ReadError> {
        Err(ReadError::NotBuilt("open_remote_tasks"))
    }

    /// Whether a record of this provider thread is stored for any thread, also
    /// a deleted one. `thread_id` is the reader, named in errors.
    async fn has_provider_thread(
        &self,
        _thread_id: &ThreadId,
        _provider_thread_id: &ProviderThreadId,
    ) -> Result<bool, ReadError> {
        Err(ReadError::NotBuilt("has_provider_thread"))
    }

    /// Whether a checkpoint of this thread still has to be captured.
    async fn has_unsettled_capture(&self, _thread_id: &ThreadId) -> Result<bool, ReadError> {
        Err(ReadError::NotBuilt("has_unsettled_capture"))
    }

    /// When this effect was stored. A stop of a subagent must not end one that
    /// started later.
    async fn effect_created_at(&self, _effect_id: &str) -> Result<Timestamp, ReadError> {
        Err(ReadError::NotBuilt("effect_created_at"))
    }

    /// What starting a run needs, in one read (`getTurnStartContext`,
    /// `ProjectionStore.ts:7651-7943`).
    async fn turn_start(
        &self,
        _thread_id: &ThreadId,
        _run_id: &RunId,
    ) -> Result<TurnStartContext, ReadError> {
        Err(ReadError::NotBuilt("turn_start"))
    }

    /// How many messages the thread has, of any role (`getMessageCount`).
    async fn message_count(&self, _thread_id: &ThreadId) -> Result<u64, ReadError> {
        Err(ReadError::NotBuilt("message_count"))
    }

    /// Whether this effect is stored as pending or running.
    async fn effect_is_unsettled(&self, _effect_id: &str) -> Result<bool, ReadError> {
        Err(ReadError::NotBuilt("effect_is_unsettled"))
    }

    /// Whether an effect this command asked for is pending or running.
    async fn command_has_unsettled_effects(
        &self,
        _command_id: &CommandId,
    ) -> Result<bool, ReadError> {
        Err(ReadError::NotBuilt("command_has_unsettled_effects"))
    }

    /// Subagent threads and side chats of this thread's family that are not
    /// deleted, each with its parent, ordered by thread id
    /// (`listLiveNestedThreads`, by lineage).
    async fn live_nested_threads(
        &self,
        _thread_id: &ThreadId,
    ) -> Result<Vec<(ThreadId, ThreadId)>, ReadError> {
        Err(ReadError::NotBuilt("live_nested_threads"))
    }

    /// Every thread that is not deleted, archived ones too, with the folders it
    /// may write to: what a file restore must not reach
    /// (`getRestoreIsolationThreads`, `getCheckpointScopeCwds`,
    /// `getLiveSessionCwds`).
    async fn folder_users(&self) -> Result<Vec<FolderUser>, ReadError> {
        Err(ReadError::NotBuilt("folder_users"))
    }

    /// Whether any run is queued or going on, or any background task that a
    /// thread waits for is (`KeepAwake.hasProviderWork`).
    async fn has_provider_work(&self) -> Result<bool, ReadError> {
        Err(ReadError::NotBuilt("has_provider_work"))
    }

    /// Threads that startup recovery has to look at, oldest first
    /// (`getRecoveryThreadIds("runtime")`, `ProjectionStore.ts:7347-7436`): not
    /// only those with a run that is not over, but also with a pending request,
    /// a session that is not stopped, an active provider thread, open
    /// background work or native subagents, or unsettled effects. Without
    /// deleted threads.
    async fn threads_to_recover(&self) -> Result<Vec<ThreadId>, ReadError> {
        Err(ReadError::NotBuilt("threads_to_recover"))
    }

    /// The records of a thread that recovery decides about
    /// (`getRuntimeRecoveryProjection`, `ProjectionStore.ts:8182-8535`),
    /// also the live sessions the thread has detached from.
    async fn recovery_records(&self, _thread_id: &ThreadId) -> Result<ThreadRecords, ReadError> {
        Err(ReadError::NotBuilt("recovery_records"))
    }

    /// The effects a command asked for, settled ones too, oldest first
    /// (`EffectOutbox.listByCommandId`).
    async fn command_effects(
        &self,
        _command_id: &CommandId,
    ) -> Result<Vec<StoredEffect>, ReadError> {
        Err(ReadError::NotBuilt("command_effects"))
    }

    /// The first `provider-turn.steer` of each message
    /// (`EffectOutbox.firstSteers`): it says which runs were queued before the
    /// message was sent.
    async fn first_steers(
        &self,
        _thread_id: &ThreadId,
        _message_ids: &[MessageId],
    ) -> Result<Vec<StoredEffect>, ReadError> {
        Err(ReadError::NotBuilt("first_steers"))
    }

    /// Threads with a message that an ended turn took and never read, oldest
    /// first (`getRecoveryThreadIds("unread-steers")`).
    async fn threads_with_unread_steers(&self) -> Result<Vec<ThreadId>, ReadError> {
        Err(ReadError::NotBuilt("threads_with_unread_steers"))
    }

    /// Child threads of delegated tasks whose result their parent does not have
    /// though the run is over, oldest first
    /// (`getRecoveryThreadIds("subagent-results")`).
    async fn threads_with_unsent_results(&self) -> Result<Vec<ThreadId>, ReadError> {
        Err(ReadError::NotBuilt("threads_with_unsent_results"))
    }

    /// Threads with a wake for delegated tasks that is out, oldest first
    /// (`getRecoveryThreadIds("delegated-completions")`).
    async fn threads_with_open_wakes(&self) -> Result<Vec<ThreadId>, ReadError> {
        Err(ReadError::NotBuilt("threads_with_open_wakes"))
    }

    /// Whether a task of this child has no result yet, or its wake is not
    /// settled (`hasPendingDelegatedCompletion`).
    async fn owes_delegated_result(&self, _child_id: &ThreadId) -> Result<bool, ReadError> {
        Err(ReadError::NotBuilt("owes_delegated_result"))
    }

    /// One stored effect (`EffectOutbox.get`).
    async fn stored_effect(&self, _effect_id: &str) -> Result<Option<StoredEffect>, ReadError> {
        Err(ReadError::NotBuilt("stored_effect"))
    }
}

/// See [`Reads::turn_item_tail`].
#[derive(Clone, Debug, PartialEq)]
pub struct ItemTail {
    pub run_ids: Vec<Option<RunId>>,
    /// Upstream's strings.
    pub types: Vec<&'static str>,
    pub limit: u64,
    /// The ordinal and id of the oldest item that is known already.
    pub before: Option<(u64, TurnItemId)>,
}

/// One thread of [`Reads::folder_users`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderUser {
    pub thread_id: ThreadId,
    pub project_id: ProjectId,
    /// Without one it works in its project's folder.
    pub worktree_path: Option<String>,
    pub parent_thread_id: Option<ThreadId>,
    /// Whether it is a task of its parent (`relationshipToParent`).
    pub is_subagent: bool,
    /// Where its checkpoints were taken, then where its live sessions were
    /// opened. A session that failed can still write.
    pub other_folders: Vec<String>,
}

/// An effect as it is in the outbox.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredEffect {
    pub id: String,
    pub thread_id: ThreadId,
    pub request: EffectRequest,
    pub status: EffectStatus,
    /// How often a worker claimed it.
    pub attempts: u32,
    pub created_at: Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// The records of [`Reads::turn_start`]: the thread and its runs in ordinal
/// order, the run's own node, message, scope and items, the attempts, provider
/// threads, sessions and turns, and the context handoffs and transfers.
#[derive(Clone, Debug)]
pub struct TurnStartContext {
    pub records: ThreadRecords,
    /// `records` lacks older completed runs with their attempts and turns.
    pub omitted_completed_runs: bool,
    /// The thread holds something a compaction could summarise.
    pub has_conversation: bool,
    /// Agent-started subagents that can still report to this thread.
    pub routable_subagents: Vec<RoutableSubagent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutableSubagent {
    pub child_thread_id: Option<ThreadId>,
    pub provider_thread_id: Option<ProviderThreadId>,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum ReadError {
    /// `ProjectionStoreThreadNotFoundError` (`ProjectionStore.ts:209-218`).
    #[error("No orchestration projection exists for thread {0}.")]
    NotFound(ThreadId),
    #[error("Failed to read orchestration records.")]
    Failed { cause: Cause },
    #[error("the read {0} is not built yet")]
    NotBuilt(&'static str),
}

/// The cause of a [`ReadError::Failed`] when the database answered, but a record
/// in it cannot be read.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct Unreadable(pub Cause);

impl ReadError {
    /// Whether a record is to blame, and not the database: only what needs that
    /// record cannot go on.
    #[must_use]
    pub fn is_unreadable(&self) -> bool {
        matches!(self, Self::Failed { cause } if cause.is::<Unreadable>())
    }
}

/// Narrows [`Reads::thread_records`] (`ProjectionRecordFilter`,
/// `ProjectionStore.ts:597-690`). Every field has upstream's name. `None` does
/// not narrow; an empty list matches nothing. The implementation must reject a
/// filter it does not support instead of ignoring it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecordFilter {
    pub provider_thread_ids: Option<Vec<ProviderThreadId>>,
    pub provider_threads_with_pending_background_tasks_only: bool,
    pub provider_turn_ids: Option<Vec<ProviderTurnId>>,
    /// `Some(None)` selects turns without a run.
    pub provider_turn_attempt_id: Option<Option<RunAttemptId>>,
    pub provider_turn_attempt_ids: Option<Vec<RunAttemptId>>,
    pub attempt_ids: Option<Vec<RunAttemptId>>,
    pub checkpoint_ids: Option<Vec<CheckpointId>>,
    pub message_roles: Option<Vec<&'static str>>,
    pub recent_message_limit: Option<u64>,
    pub monitor_notifications_only: bool,
    pub delegated_task_messages_only: bool,
    pub delegated_deliveries_only: bool,
    /// Message, parent run.
    pub mailbox_delivery: Option<(MessageId, RunId)>,
    pub turn_item_run_id: Option<RunId>,
    pub message_ids: Option<Vec<MessageId>>,
    pub message_run_ids: Option<Vec<RunId>>,
    pub turn_item_run_ids: Option<Vec<Option<RunId>>>,
    pub turn_item_node_ids: Option<Vec<NodeId>>,
    pub run_ids: Option<Vec<RunId>>,
    pub stop_run_ids: Option<Vec<RunId>>,
    pub include_restart_continuations: bool,
    pub run_for_message_id: Option<MessageId>,
    pub first_user_message_item_for_message_id: Option<MessageId>,
    pub scheduled_run_message_id: Option<MessageId>,
    pub run_statuses: Option<Vec<RunStatus>>,
    pub include_latest_run: bool,
    pub latest_run_limit: Option<u64>,
    pub include_latest_executed_run: bool,
    pub provider_turn_thread_ids: Option<Vec<ProviderThreadId>>,
    pub running_provider_turns_only: bool,
    pub latest_provider_turn_only: bool,
    pub latest_provider_turn_usage_only: bool,
    /// Statuses and item types are upstream's strings.
    pub runtime_request_statuses: Option<Vec<&'static str>>,
    pub context_transfer_statuses: Option<Vec<&'static str>>,
    pub subagent_ids: Option<Vec<NodeId>>,
    pub subagent_run_ids: Option<Vec<RunId>>,
    pub subagent_statuses: Option<Vec<&'static str>>,
    pub subagent_child_thread_ids: Option<Vec<ThreadId>>,
    /// Of the tasks that this answer of a thread in a linked environment ended,
    /// the one that tells the parent.
    pub subagent_remote_result: Option<RemoteResult>,
    pub node_ids: Option<Vec<NodeId>>,
    pub node_run_id: Option<RunId>,
    pub turn_item_request_ids: Option<Vec<RuntimeRequestId>>,
    pub turn_item_types: Option<Vec<&'static str>>,
    pub turn_item_statuses: Option<Vec<&'static str>>,
    pub archive_work_only: bool,
    pub omit_settled_leaf_nodes: bool,
    pub omit_settled_subagents: SettledSubagents,
    pub omit_settled_subagent_records: bool,
    pub recent_command_runs: Option<RecentRuns>,
}

/// A run of a thread in a linked environment (`subagentRemoteResult`).
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteResult {
    pub environment_id: String,
    pub thread_id: ThreadId,
    pub run_id: RunId,
    /// The tasks that were given this answer after the one that tells of it.
    /// `false`: that one, unless its answer was disposed of.
    pub shared: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SettledSubagents {
    #[default]
    Keep,
    Omit,
    OmitExcept(Vec<NodeId>),
}

/// `recentCommandRuns`: the runs a decision can depend on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecentRuns {
    pub keep_run_ids: Vec<RunId>,
    pub keep_message_id: Option<MessageId>,
    pub omit_older_completed_runs: bool,
    /// Upstream's `"dispatch"` value of the same option.
    pub for_dispatch: bool,
}
