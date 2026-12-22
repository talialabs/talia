//! What this client reads of the server's messages. Only the fields it uses: the whole contract is
//! `talia-contracts`, which takes a minute to compile and is only needed to check these in the tests.
//! Unknown fields and unknown kinds are ignored, as upstream's clients do.

use serde::Deserialize;
use serde_json::Value;

/// `GET /.well-known/t3/environment`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub environment_id: String,
    pub label: String,
    #[serde(default)]
    pub orchestration_protocol_version: Option<i64>,
    #[serde(default)]
    pub capabilities: Capabilities,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    #[serde(default)]
    pub ws_ack_window: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum ShellItem {
    #[serde(rename = "snapshot")]
    Snapshot {
        snapshot: ShellSnapshot,
        /// Set on a snapshot that only fills in the repositories of projects.
        #[serde(default, rename = "resolvedRepositoryIdentityRoots")]
        resolved_roots: Option<Vec<String>>,
    },
    #[serde(rename = "cursor")]
    Cursor { sequence: i64 },
    #[serde(rename = "project.updated")]
    ProjectUpdated { sequence: i64, project: Project },
    #[serde(rename = "project.removed", rename_all = "camelCase")]
    ProjectRemoved { sequence: i64, project_id: String },
    #[serde(rename = "thread.updated")]
    ThreadUpdated {
        sequence: i64,
        location: Location,
        thread: Box<Thread>,
    },
    #[serde(rename = "thread.removed", rename_all = "camelCase")]
    ThreadRemoved { sequence: i64, thread_id: String },
    #[serde(rename = "synchronized")]
    Synchronized,
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Location {
    Active,
    Archive,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellSnapshot {
    pub snapshot_sequence: i64,
    pub threads: Vec<Thread>,
    pub projects: Vec<Project>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub workspace_root: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Thread {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub status: String,
    pub model_selection: ModelSelection,
    pub runtime_mode: String,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub lineage: Lineage,
    pub active_run_id: Option<String>,
    pub last_error: Option<String>,
    pub pending_runtime_request: Option<PendingRequest>,
    pub latest_user_message_at: Option<String>,
    pub latest_user_authored_message_at: Option<String>,
    pub latest_run_requested_at: Option<String>,
    pub latest_run_started_at: Option<String>,
    pub latest_run_completed_at: Option<String>,
    pub unsettled_at: Option<String>,
    pub last_visited_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub settled_override: Option<String>,
    pub settled_at: Option<String>,
    pub archived_at: Option<String>,
    pub deleted_at: Option<String>,
    pub pinned_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelSelection {
    pub instance_id: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Lineage {
    pub parent_thread_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PendingRequest {
    pub kind: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum ThreadItem {
    #[serde(rename = "snapshot")]
    Snapshot(Box<ThreadSnapshot>),
    #[serde(rename = "event")]
    Event { sequence: i64, event: DomainEvent },
    #[serde(rename = "text-delta")]
    TextDelta(TextDelta),
    #[serde(rename = "synchronized")]
    Synchronized,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSnapshot {
    pub snapshot_sequence: i64,
    pub projection: Projection,
    #[serde(default)]
    pub history_cursor: Option<String>,
    #[serde(default)]
    pub has_more_history: Option<bool>,
}

/// What `subscribeVcsStatus` says, of which only the line counts are read.
#[derive(Debug, Deserialize)]
pub struct VcsEvent {
    /// Absent from an event that is only about the remote.
    #[serde(default)]
    pub local: Option<VcsLocal>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VcsLocal {
    pub is_repo: bool,
    pub working_tree: Lines,
    #[serde(default)]
    pub branch_changes: Option<Lines>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lines {
    /// Of a branch's count; the working tree has none.
    #[serde(default)]
    pub base_ref: Option<String>,
    pub insertions: u64,
    pub deletions: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Projection {
    pub runs: Vec<Run>,
    #[serde(default)]
    pub attempts: Vec<Attempt>,
    pub turn_items: Vec<TurnItem>,
    pub visible_turn_items: Vec<VisibleItem>,
    #[serde(default)]
    pub provider_threads: Vec<ProviderThread>,
    #[serde(default)]
    pub provider_turns: Vec<ProviderTurn>,
}

/// One turn of that agent, of which only what it says about the context is read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTurn {
    pub id: String,
    #[serde(default)]
    pub token_usage: Option<TokenUsage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub updated_at: String,
    #[serde(flatten)]
    pub context: ContextUsage,
}

/// The agent's own thread behind a thread, of which only its filled context is read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderThread {
    pub id: String,
    pub updated_at: String,
    #[serde(default)]
    pub context_usage: Option<ContextUsage>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(default)]
    pub max_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleItem {
    pub visibility: String,
    pub item: TurnItem,
}

/// `GET /api/orchestration/threads/<id>/history`: the rows before a cursor.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub items: Vec<VisibleItem>,
    pub next_cursor: Option<String>,
    pub has_more_history: bool,
}

/// An event of a thread. The payload is read once the type is known.
#[derive(Debug, Deserialize)]
pub struct DomainEvent {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDelta {
    pub sequence: i64,
    pub target: DeltaTarget,
    pub id: String,
    #[serde(default)]
    pub mirror_item_id: Option<String>,
    /// How long the text is that the chunk goes on, in UTF-16 units.
    pub offset: usize,
    pub chunk: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DeltaTarget {
    Message,
    TurnItem,
    Plan,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    pub id: String,
    pub status: String,
    pub requested_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Attempt {
    pub id: String,
    pub run_id: String,
    pub root_node_id: String,
    pub status: String,
}

/// Any item of a turn. Upstream has a type for each kind; they share the fields up to
/// `completed_at`, and of the others a kind has only its own.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnItem {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub ordinal: i64,
    pub status: String,
    pub title: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,

    // Messages, reasoning and plans.
    pub text: Option<String>,
    pub markdown: Option<String>,
    pub streaming: bool,
    pub input_intent: Option<String>,
    pub attachments: Option<Vec<Value>>,

    // Tools. `input` is text for a command and any JSON for other tools.
    pub tool_name: Option<String>,
    pub input: Value,
    pub description: Option<String>,
    pub output: Value,
    pub exit_code: Option<i64>,
    pub file_name: Option<String>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub diff_str: Option<String>,
    pub pattern: Option<String>,
    pub patterns: Option<Vec<String>>,
    pub prompt: Option<String>,
    pub result: Option<String>,

    // Notices.
    pub message: Option<String>,
    pub failure: Option<Failure>,
    pub steps: Option<Vec<Step>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Failure {
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Step {
    pub text: String,
    pub status: String,
}
