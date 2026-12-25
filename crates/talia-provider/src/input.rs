use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;
use talia_model::*;

/// An environment variable's value. Its `Debug` output hides the text.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// Where and how freely a turn runs (`ProviderAdapterRuntimePolicy`).
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimePolicy {
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
    pub cwd: Option<String>,
    pub approval_policy: Option<Value>,
    pub sandbox_policy: Option<Value>,
    pub max_runtime_mode: Option<RuntimeMode>,
    pub workspace: Option<Workspace>,
    pub environment: BTreeMap<String, Secret>,
}

impl RuntimePolicy {
    /// The sandbox of an agent that reads what strangers wrote, which upstream
    /// does not have: its reading tools and nothing else, whatever the user's
    /// own settings, launch arguments and MCP servers would give it. Only an
    /// adapter that keeps to [`Self::only_reads`] may get it.
    pub fn reading_only() -> Value {
        serde_json::json!({ "type": "readOnly", "nothingElse": true })
    }

    pub fn only_reads(&self) -> bool {
        self.sandbox_policy.as_ref() == Some(&Self::reading_only())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workspace {
    pub folders: Vec<WorkspaceFolder>,
    pub extra_roots: Vec<String>,
    /// Folders inside one of `extra_roots`, writable with it. Only for an agent
    /// that protects some files (`.git`) at the top of each root it is given.
    pub nested_roots: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceFolder {
    pub name: String,
    pub path: String,
    pub is_git_repository: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TurnMessage {
    pub message_id: MessageId,
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
    pub created_by: String,
    pub creation_source: String,
    pub scheduled_task_id: Option<String>,
    pub sender_thread_id: Option<ThreadId>,
    pub carried_steers: Vec<MessageId>,
}

#[derive(Clone, Debug)]
pub struct OpenSession {
    pub thread_id: ThreadId,
    pub provider_session_id: ProviderSessionId,
    pub model_selection: ModelSelection,
    pub runtime_policy: RuntimePolicy,
    pub allow_prompt_suggestions: bool,
    pub background_compaction: bool,
    pub resume_from: Option<ProviderSession>,
    pub initial_native_thread_id: Option<String>,
    /// `initialProviderItemIdentityVersion: 2`.
    pub item_identity_v2: bool,
}

#[derive(Clone, Debug)]
pub struct EnsureThread {
    pub thread_id: ThreadId,
    pub title: Option<String>,
    pub model_selection: ModelSelection,
    pub runtime_policy: RuntimePolicy,
    pub provider_session_id: Option<ProviderSessionId>,
    pub existing: Option<ProviderThread>,
    pub force_new: bool,
}

#[derive(Clone, Debug)]
pub struct ResumeThread {
    pub provider_thread: ProviderThread,
    pub thread_id: Option<ThreadId>,
    pub model_selection: Option<ModelSelection>,
    pub runtime_policy: Option<RuntimePolicy>,
    pub imported_native_session: bool,
    pub restart_continuation_run: Option<RunId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppContext {
    pub key: String,
    pub text: String,
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug)]
pub struct StartTurn {
    pub app_thread: Thread,
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub run_ordinal: i64,
    pub native_thread_has_turns: Option<bool>,
    pub provider_turn_ordinal: i64,
    pub restart_continuation_of: Option<RunId>,
    /// Continues the native turn that was cut off; the message text is empty.
    pub resume: bool,
    pub attempt_id: RunAttemptId,
    pub root_node_id: NodeId,
    pub provider_thread: ProviderThread,
    pub message: TurnMessage,
    /// How much of the text is context the server put before the user's words.
    pub inline_context_length: Option<usize>,
    pub model_selection: ModelSelection,
    pub runtime_policy: RuntimePolicy,
    pub app_context: Vec<AppContext>,
    pub agent_feedback: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SteerTurn {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub provider_thread: ProviderThread,
    pub provider_turn_id: ProviderTurnId,
    pub message: TurnMessage,
    pub model_selection: Option<ModelSelection>,
    pub app_context: Vec<AppContext>,
    pub requeued_if_unread: bool,
}

#[derive(Clone, Debug)]
pub struct InterruptTurn {
    pub provider_thread: ProviderThread,
    pub provider_turn_id: ProviderTurnId,
    pub request_runtime_restart: bool,
}

#[derive(Clone, Debug)]
pub struct RequestResponse {
    pub request_id: RuntimeRequestId,
    pub decision: Option<ProviderApprovalDecision>,
    pub feedback: Option<String>,
    /// `ProviderUserInputAnswers`
    pub answers: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct StopSubagent {
    pub provider_thread: ProviderThread,
    pub native_task_id: String,
    pub requested_at: Option<Timestamp>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubagentOutcome {
    /// `completed`, `failed` or `cancelled`.
    pub status: &'static str,
    pub completed_at: Timestamp,
    pub result: Option<String>,
}

#[derive(Clone, Debug)]
pub enum RollbackTarget {
    ThreadStart {
        checkpoint: CheckpointId,
    },
    Turn {
        checkpoint: CheckpointId,
        run_ordinal: i64,
        turn: Box<ProviderTurn>,
        message: Option<Box<Message>>,
    },
}

#[derive(Clone, Debug)]
pub struct RollbackThread {
    pub provider_thread: ProviderThread,
    pub target: RollbackTarget,
    pub turns: Vec<ProviderTurn>,
}

#[derive(Clone, Debug)]
pub struct ForkThread {
    pub source: ProviderThread,
    pub source_turns: Vec<ProviderTurn>,
    pub turn: Option<ProviderTurnId>,
    pub message: Option<Message>,
    pub target_thread: ThreadId,
    pub owner_node: Option<NodeId>,
    pub model_selection: Option<ModelSelection>,
    pub runtime_policy: Option<RuntimePolicy>,
}

#[derive(Clone, Debug)]
pub struct ThreadSnapshot {
    pub provider_thread: ProviderThread,
    pub messages: Vec<Message>,
    pub reasoning_messages: Vec<MessageId>,
    pub runtime_requests: Vec<RuntimeRequest>,
    pub provider_payload: Option<Value>,
}

/// `provider-core/src/server/selectionTransition.ts`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionTransition {
    ApplyOnNextTurn,
    RestartSession,
    CreateWithHandoff,
    Reject { reason: String },
}
