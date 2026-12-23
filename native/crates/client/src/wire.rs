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
    /// The output of a running command can be followed.
    #[serde(default)]
    pub command_output_streaming: Option<bool>,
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
    ProjectUpdated {
        sequence: i64,
        project: Box<Project>,
    },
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
    /// The user named it, so it keeps that name among the copies of one repository.
    #[serde(default)]
    pub has_custom_title: bool,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub workspace_root: String,
    /// Its actions, as the server has them: what is not read here goes back unchanged.
    #[serde(default)]
    pub scripts: Vec<serde_json::Value>,
    /// The repository it is a checkout of; the server may say so only later.
    #[serde(default)]
    pub repository_identity: Option<crate::thread_pulls::identity::Identity>,
    /// The picture chosen as its icon, a file of the project or of the machine.
    #[serde(default)]
    pub favicon_path: Option<String>,
    /// The icon chosen for it (`ProjectIconOverride`).
    #[serde(default)]
    pub project_icon: Option<serde_json::Value>,
    /// It is a project of several: folders in it are tracked, each asked for by
    /// `workspace.listFolders`.
    #[serde(default, rename = "trackedFolders", deserialize_with = "any")]
    pub tracks_folders: bool,
    /// The user pinned it (the server says when); it is offered first.
    #[serde(default, rename = "pinnedAt", deserialize_with = "is_said")]
    pub pinned: bool,
    /// The user put it away (the server says when): no picker offers it, its threads stay.
    #[serde(default, rename = "archivedAt", deserialize_with = "is_said")]
    pub archived: bool,
    #[serde(default)]
    pub created_at: String,
}

/// Whether a list that may be left out has anything in it.
fn any<'de, D: serde::Deserializer<'de>>(list: D) -> Result<bool, D::Error> {
    let list = Option::<Vec<serde::de::IgnoredAny>>::deserialize(list)?;
    Ok(list.is_some_and(|list| !list.is_empty()))
}

/// Whether a member that is a value or null is a value.
fn is_said<'de, D: serde::Deserializer<'de>>(from: D) -> Result<bool, D::Error> {
    Ok(Option::<serde::de::IgnoredAny>::deserialize(from)?.is_some())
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
    pub interaction_mode: String,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub lineage: Lineage,
    pub forked_from: Option<ForkSource>,
    pub active_provider_thread_id: Option<String>,
    pub active_run_id: Option<String>,
    // What being told of a thread needs (`alerts.rs`).
    pub latest_run_id: Option<String>,
    pub latest_run_stop_requested: bool,
    pub latest_run_quiet: bool,
    pub latest_run_background_wake: bool,
    /// Absent from a server that does not say, null while nothing is at work.
    #[serde(deserialize_with = "said")]
    pub activity_run_status: Option<Option<String>>,
    pub blocked_on_thread_wait: bool,
    pub last_error_class: Option<String>,
    pub last_error_code: Option<String>,
    /// When a usage limit that ended the latest run resets.
    pub usage_limit_reset_at: Option<String>,
    pub limit_recovery: Option<crate::turns::banners::Recovery>,
    pub goal: Option<crate::turns::banners::Goal>,
    pub pending_guest_message_count: u64,
    /// What still runs after its runs; left out while a run is live.
    pub pending_background_tasks: Vec<BackgroundTask>,
    pub snoozed_until: Option<String>,
    pub snoozed_at: Option<String>,
    /// `provider` for what an agent's own program started.
    pub creation_source: Option<String>,
    pub last_error: Option<String>,
    pub pending_runtime_request: Option<PendingRequest>,
    /// How many items its timeline has.
    pub item_count: u64,
    /// The account its latest work ran on, and the ones it has run on.
    pub provider_instance_id: Option<String>,
    pub provider_instance_history: Vec<String>,
    pub latest_user_message_at: Option<String>,
    /// Who handed this work to the thread, for one that another delegated.
    pub delegated_from: Value,
    /// Not there from an old server, which does not say who wrote; null where the user never did.
    #[serde(deserialize_with = "said")]
    pub latest_user_authored_message_at: Option<Option<String>>,
    pub latest_run_requested_at: Option<String>,
    pub latest_run_started_at: Option<String>,
    pub latest_run_completed_at: Option<String>,
    /// `{role, text, …}` of the newest message a reader sees.
    pub latest_visible_message: Value,
    /// The issues it is linked to.
    pub issues: Vec<crate::issues::Link>,
    pub unsettled_at: Option<String>,
    pub last_visited_at: Option<String>,
    /// When and how often it was opened.
    pub opens: Option<serde_json::Value>,
    pub created_at: String,
    pub updated_at: String,
    pub settled_override: Option<String>,
    pub settled_at: Option<String>,
    pub archived_at: Option<String>,
    pub deleted_at: Option<String>,
    pub pinned_at: Option<String>,
    /// Set while the server is writing a new title.
    pub title_regeneration: Option<serde_json::Value>,
    pub last_title_regeneration: Option<serde_json::Value>,
    pub auto_settle_disabled_at: Option<String>,
    pub pull_requests: Vec<crate::thread_pulls::Link>,
    pub linked_pull_request: Option<crate::commits::pulls::Linked>,
    pub handoff: Option<crate::handoff::Handoff>,
    /// Set where an agent of a linked machine started it.
    pub link_origin: Option<crate::handoff::LinkOrigin>,
    pub branch_pull_request: Option<crate::commits::pulls::Linked>,
    /// Where the user put it among the pinned ones.
    pub pin_order_key: Option<String>,
    /// The group of threads it is in.
    pub group: Option<crate::thread_groups::Group>,
    /// Where the user put it among the active ones, and when.
    pub active_order_key: Option<String>,
    pub active_order_at: Option<String>,
    // What a row of the list says (`glance.rs`).
    pub has_actionable_proposed_plan: bool,
    pub running_subagent_count: Option<u64>,
    /// When the work that goes on began; absent from a server that does not say.
    #[serde(deserialize_with = "said")]
    pub activity_run_started_at: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelSelection {
    pub instance_id: String,
    pub model: String,
    pub options: Vec<OptionValue>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct OptionValue {
    pub id: String,
    pub value: serde_json::Value,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Lineage {
    pub parent_thread_id: Option<String>,
    /// `subagent`, `fork` and the like.
    pub relationship_to_parent: Option<String>,
    pub side_chat: Option<bool>,
    pub workflow_step: Option<bool>,
}

impl Lineage {
    /// Whether thread lists show the thread. Subagents and side chats live inside their parent's
    /// view, a workflow's steps inside the run's (`isListedThreadLineage`).
    #[must_use]
    pub fn is_listed(&self) -> bool {
        self.relationship_to_parent.as_deref() != Some("subagent")
            && self.side_chat != Some(true)
            && self.workflow_step != Some(true)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PendingRequest {
    pub id: String,
    pub kind: String,
    pub created_at: Option<String>,
    pub user_only: bool,
}

/// A field that is there, null or not.
fn said<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(from).map(Some)
}

/// One entry of `pendingBackgroundTasks`, of a thread's row or of an agent's session.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct BackgroundTask {
    pub task_id: String,
    pub kind: String,
    pub awaited: bool,
    pub needs_user_action: bool,
    pub needs_user_action_at: Option<String>,
    // What the lines over the message field say of it (`background.rs`).
    pub description: Option<String>,
    pub command: Option<String>,
    pub item_id: Option<String>,
    pub native_item_id: Option<String>,
    pub child_thread_id: Option<String>,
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
    #[serde(default)]
    pub has_working_tree_changes: bool,
    /// The branch that is checked out, none for a detached head.
    #[serde(default)]
    pub ref_name: Option<String>,
    #[serde(default)]
    pub head_sha: Option<String>,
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
    /// Of a working tree whose files were left out: what stands for them.
    #[serde(default)]
    pub files_digest: Option<String>,
    #[serde(default)]
    pub file_count: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Projection {
    #[serde(default)]
    pub thread: crate::rewind::ThreadRecord,
    #[serde(default)]
    pub checkpoint_scopes: Vec<crate::rewind::Scope>,
    pub runs: Vec<Run>,
    #[serde(default)]
    pub messages: Vec<Sent>,
    #[serde(default)]
    pub attempts: Vec<Attempt>,
    pub turn_items: Vec<TurnItem>,
    pub visible_turn_items: Vec<VisibleItem>,
    /// Read where each kind is shown: rows by [`crate::thread::agent`], workflows by
    /// [`crate::workflows::tool`].
    #[serde(default)]
    pub subagents: Vec<Value>,
    #[serde(default)]
    pub provider_threads: Vec<ProviderThread>,
    #[serde(default)]
    pub provider_sessions: Vec<crate::forks::Session>,
    #[serde(default)]
    pub context_transfers: Vec<crate::forks::lineage::Transfer>,
    #[serde(default)]
    pub provider_turns: Vec<ProviderTurn>,
    #[serde(default)]
    pub checkpoints: Vec<crate::changes::Checkpoint>,
    #[serde(default)]
    pub runtime_requests: Vec<RuntimeRequest>,
    #[serde(default)]
    pub plans: Vec<crate::details_card::tasks::Plan>,
}

/// A message of the conversation, as far as the queue needs it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Sent {
    pub id: String,
    pub role: String,
    pub text: String,
    /// The turn it is of.
    pub run_id: Option<String>,
    pub attachments: Vec<serde::de::IgnoredAny>,
    /// Quoted text, comments and the like, and who of a guest wrote it.
    pub context: Value,
    /// Set for what a finished task or a watch sends by itself.
    pub delegated_completion: Value,
    pub notification: Value,
}

/// One turn of that agent, of which only what it says about the context is read.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTurn {
    pub id: String,
    #[serde(default)]
    pub provider_thread_id: Option<String>,
    #[serde(default)]
    pub run_attempt_id: Option<String>,
    #[serde(default)]
    pub ordinal: i64,
    #[serde(default)]
    pub token_usage: Option<TokenUsage>,
    /// Only for [`ProviderTurn::after`]: what tells a finished turn of OpenCode's.
    #[serde(default)]
    pub native_turn_ref: Option<NativeTurnRef>,
    #[serde(default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub turn_token_usage: Option<serde::de::IgnoredAny>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct NativeTurnRef {
    #[serde(default)]
    pub driver: String,
}

impl ProviderTurn {
    /// The web app's `withPreviousProviderTurnUsage`: an update that says nothing
    /// about the context keeps what the turn said before. OpenCode's last report of
    /// a finished turn says nothing because the session compacted after that step.
    pub(crate) fn after(mut self, previous: &Self) -> Self {
        let compacted = self
            .native_turn_ref
            .as_ref()
            .is_some_and(|r| r.driver == "opencode")
            && self.completed_at.is_some()
            && self.turn_token_usage.is_some();
        if self.token_usage.is_none() && !compacted {
            self.token_usage = previous.token_usage.clone();
        }
        self
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub updated_at: String,
    #[serde(default)]
    pub prompt_cache_ttl_ms: Option<u64>,
    #[serde(flatten)]
    pub context: ContextUsage,
}

/// The agent's own thread behind a thread, of which only its filled context is read.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderThread {
    pub id: String,
    /// The session it runs in, while it has one.
    #[serde(default)]
    pub provider_session_id: Option<String>,
    /// The thread of the app it talks for.
    #[serde(default)]
    pub app_thread_id: Option<String>,
    pub updated_at: String,
    #[serde(default)]
    pub context_usage: Option<ContextUsage>,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub first_run_ordinal: Option<u32>,
    #[serde(default)]
    pub last_run_ordinal: Option<u32>,
    #[serde(default)]
    pub owner_node_id: Option<String>,
    #[serde(default)]
    pub native_thread_ref: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub pending_background_tasks: Vec<BackgroundTask>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    /// The parts of it, for an agent that says them.
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub cached_input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub reasoning_output_tokens: Option<u64>,
    #[serde(default)]
    pub breakdown: crate::details_card::Breakdown,
}

/// Something the agent waits for: an approval or an answer.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RuntimeRequest {
    pub id: String,
    /// `command`, `file-change`, `user_input`, …
    pub kind: String,
    /// `pending`, `resolved`, `expired` or `cancelled`.
    pub status: String,
    pub response_capability: ResponseCapability,
    pub created_at: Option<String>,
    pub decision: Option<String>,
    /// Of an answered question: its words, and what was answered.
    pub answers: serde_json::Value,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ResponseCapability {
    /// `live`, `message` or `not_resumable`.
    #[serde(rename = "type")]
    pub kind: String,
    pub supports_feedback: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleItem {
    pub visibility: String,
    /// The thread the row is of, which a fork has from another.
    #[serde(default)]
    pub source_thread_id: Option<String>,
    pub item: TurnItem,
}

/// `GET /api/orchestration/threads/<id>/history`: the rows before a cursor.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub items: Vec<VisibleItem>,
    pub next_cursor: Option<String>,
    pub has_more_history: bool,
    /// Of the page's subagent rows.
    #[serde(default)]
    pub subagents: Vec<crate::thread::agent::Record>,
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
    pub ordinal: i64,
    pub provider_thread_id: Option<String>,
    pub status: String,
    pub active_attempt_id: Option<String>,
    pub user_message_id: Option<String>,
    pub requested_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    /// Whether the run waits for a word from the user, as after Stop.
    pub queue_held: Option<bool>,
    /// Its place among the runs that wait, once one was moved.
    pub queue_position: Option<i64>,
    /// How its worktree or branch is made before the agent starts, of a run that needs that.
    pub workspace_preparation: serde_json::Value,
    pub model_selection: Option<ModelSelection>,
    pub context_handoff_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Attempt {
    pub id: String,
    pub provider_turn_id: Option<String>,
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
    /// The thread it is a row of.
    pub thread_id: String,
    pub updated_at: Option<String>,
    /// Of a Stop that the provider did not confirm in time.
    pub unresponsive_at: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub ordinal: i64,
    pub status: String,
    pub title: Option<String>,
    /// `declined` for a call the user refused.
    pub tool_non_execution_kind: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,

    // Messages, reasoning and plans.
    /// The message this item shows, by which a search names it.
    pub message_id: Option<String>,
    pub text: Option<String>,
    pub markdown: Option<String>,
    pub streaming: bool,
    pub input_intent: Option<String>,
    pub attachments: Option<Vec<Value>>,
    /// What a message carries beside its text and files: diff comments, quoted text, and so on.
    pub context: Value,
    /// The failed run whose message this one sends again.
    pub retry_of_run_id: Option<String>,

    // Approvals and questions; `prompt` above is what an approval is about.
    pub request_id: Option<String>,
    pub request_kind: Option<String>,
    pub reason: Option<String>,
    pub app_name: Option<String>,
    pub options: Option<Vec<ApprovalOption>>,
    pub questions: Option<Vec<Question>>,
    /// `message`: the answer can also come after the turn ended.
    pub response_mode: Option<String>,
    pub question_answer: Value,

    // Which item of the provider this is, to find the files an approval is about.
    pub provider_turn_id: Option<String>,
    pub provider_thread_id: Option<String>,
    pub native_item_ref: Option<NativeRef>,
    pub changes: Option<Vec<FileOperation>>,

    // Tools. `input` is text for a command and any JSON for other tools.
    pub tool_name: Option<String>,
    pub input: Value,
    pub description: Option<String>,
    pub output: Value,
    /// The picture file a tool looked at.
    pub viewed_image_path: Option<String>,
    /// The output, or a subagent's result, is not sent until it is asked for.
    pub output_omitted: Option<bool>,
    pub result_omitted: Option<bool>,
    pub exit_code: Option<i64>,
    pub file_name: Option<String>,
    pub operation: Option<String>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub diff_str: Option<String>,
    pub pattern: Option<String>,
    pub patterns: Option<Vec<String>>,
    pub prompt: Option<String>,
    pub result: Option<String>,

    // Work that can go on after its turn.
    pub monitor: Option<bool>,
    pub origin: Option<String>,

    // What finished work tells (`notification`), with `summary` below. Values, since other kinds
    // use the names too.
    pub outcome: Value,
    pub detail: Value,

    // A compaction of the context.
    pub before_token_count: Option<u64>,
    pub after_token_count: Option<u64>,
    pub summary: Option<String>,
    // Subagents, with `result` above.
    pub subagent_id: Option<String>,
    pub child_thread_id: Option<String>,
    pub remote_child: Option<crate::thread::agent::Remote>,
    pub progress: Option<String>,
    pub provider_instance_id: Option<String>,
    pub driver: Option<String>,
    // Where a fork came from.
    pub source: Option<ForkSource>,
    pub target_thread_id: Option<String>,

    // A secret that is asked for (`secret_request`), with `reason` above.
    pub label: Option<String>,
    pub placeholder: Option<String>,
    pub url: Option<String>,
    pub delivery: Option<String>,
    /// The named values, when it asks for more than one.
    pub fields: Value,
    pub secret_status: Option<String>,

    // A thread the agent asks to move (`handoff_request`).
    pub handoff_status: Option<String>,
    pub accepted_label: Option<String>,
    #[serde(default)]
    pub continuation_prompt: Value,
    pub environment_id: Option<String>,
    pub project_id: Option<String>,

    // A machine the agent asks to be linked to (`link_request`), with `url` and `reason` above.
    pub link_status: Option<String>,
    pub requested_access: Option<String>,
    pub linked_label: Option<String>,
    pub linked_access: Option<String>,
    pub hint: Option<String>,

    // Notices.
    pub message: Option<String>,
    /// `info`, `warning` or `error`.
    pub level: Option<String>,
    /// A server that needs a sign-in, with `provider_thread_id` above.
    pub mcp_sign_in: Value,
    /// How often the provider has tried again, on an `error` item.
    pub retry: Value,

    // Who sent a message, when it was not the user.
    pub created_by: Option<String>,
    pub creation_source: Option<String>,
    pub scheduled_task_id: Option<String>,
    pub sender_thread_id: Option<String>,
    pub linked_sender: Value,
    /// The message started the agent anew.
    pub fresh_context: Option<bool>,
    /// Why a `/compact` was sent by itself: `onReturn` or `beforeCacheExpires`.
    pub idle_compaction: Option<String>,
    /// The message is the script of a workflow, or is said not to be.
    pub workflow_script: Option<bool>,
    /// An object on an `error` item, words on a card that failed.
    pub failure: Value,
    pub steps: Option<Vec<Step>>,
}

/// The other end of a fork: a turn of a thread, or the agent's own conversation.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ForkSource {
    #[serde(rename = "type")]
    pub kind: String,
    pub thread_id: String,
    /// The turn a fork was made at.
    pub run_id: Option<String>,
    /// What a `notification` tells of, which its `source` names: a command, a monitor and so on.
    #[serde(rename = "kind")]
    pub work: String,
    /// The subagent's thread a `notification` is about.
    pub child_thread_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct NativeRef {
    pub driver: String,
    pub native_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FileOperation {
    pub path: String,
    pub operation: Option<String>,
    /// Where a moved file was.
    #[serde(rename = "oldPath")]
    pub old_path: Option<String>,
    #[serde(rename = "fileType")]
    pub file_type: Option<String>,
    #[serde(rename = "mimeType")]
    pub mime_type: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApprovalOption {
    /// `accept`, `acceptForSession`, `acceptAlways`, `decline` or `cancel`.
    pub decision: String,
    pub label: String,
    pub warning: Option<String>,
    pub scope: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Question {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<Choice>,
    pub multi_select: Option<bool>,
    pub min_selections: Option<usize>,
    pub allow_custom_answer: Option<bool>,
    pub initial_answer: Option<String>,
    pub required: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Choice {
    pub label: String,
    pub description: String,
    /// What is answered; the label if there is none.
    pub value: Option<String>,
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
