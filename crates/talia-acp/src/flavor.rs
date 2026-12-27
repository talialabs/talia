//! What makes one agent different from the next: `AcpAdapterFlavor`.
//!
//! Every method has the answer of an agent without peculiarities.

use std::any::Any;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::Command;
use talia_contracts::ChatAttachment;
/// The state of a subagent.
pub use talia_contracts::OrchestrationV2SubagentStatus as SubagentStatus;
use talia_model::*;
use talia_provider::{OpenSession, RuntimePolicy};

use crate::error::AcpError;
use crate::js::Object;
use crate::model::ToolCall;
use crate::native::{Compaction, PromptStart, Steering, TurnFork};
use crate::policy::{Disposition, Policy};
use crate::runtime::{Runtime, Startup, model_option, offers};

/// What a tool call says about a subagent the agent started
/// (`AcpAdapterSubagentUpdate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentReport {
    /// The agent's id for the task.
    pub task: String,
    pub prompt: String,
    pub title: Option<String>,
    pub model: Option<String>,
    pub status: SubagentStatus,
    /// The subagent's own session, if it has one.
    pub session: Option<String>,
    pub result: Option<String>,
}

/// How the agent is started.
#[derive(Debug, Clone)]
pub struct Start {
    pub command: Command,
    pub auth_method: Option<String>,
    pub authenticate_eagerly: bool,
    pub client_info: Value,
    pub client_capabilities: Value,
    /// Kept until the agent has been started: what keeps its program there.
    pub keep: Option<Arc<dyn Any + Send + Sync>>,
}

/// What a permission card says beside the tool call.
#[derive(Debug, Clone, Default)]
pub struct Card {
    /// `command`, `file-read` or `file-change`.
    pub kind: Option<&'static str>,
    pub prompt: Option<String>,
}

/// Makes the agent's answer of what the user filled in, or of nothing.
pub type Respond = Box<dyn Fn(Option<&Object>) -> Value + Send>;

/// Whether a person opened the page an agent asks for.
pub type Consent = Pin<Box<dyn Future<Output = bool> + Send>>;

/// Questions to the user, and the agent's answer made of theirs. `None`
/// stands for a user who did not answer.
pub struct Form {
    pub questions: Vec<Value>,
    pub respond: Respond,
}

/// When messages sent into a running turn count as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Ignore,
    /// The step before the steer is over; what follows may be the answer to it.
    ReplyComplete,
    /// The agent has read what was sent.
    Release,
    /// The reply so far is an answer of its own.
    FinishReply,
}

/// What is known when an update may be such a boundary.
#[derive(Debug, Clone, Copy)]
pub struct BoundaryState {
    pub is_output: bool,
    pub pending_steers: bool,
    pub reply_complete: bool,
    pub known_call: bool,
}

/// What becomes of the reply before a message that is sent into the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queued {
    Nothing,
    /// It is an answer of its own.
    FinishReply,
    /// The agent may go on with it first.
    Defer,
}

pub trait SteerBoundary: Send {
    /// `answered`: the last reply says something and is not final yet.
    fn queued(&mut self, prompt_settled: bool, pending_steers: bool, answered: bool) -> Queued;
    fn update(&mut self, params: &Object, state: BoundaryState) -> Boundary;
    /// The agent asks for something: `request` is its permission request, and
    /// none a question of its own.
    fn permission(&mut self, _request: Option<&Object>, _state: BoundaryState) -> Boundary {
        Boundary::Ignore
    }
    /// The agent goes on with a reply that looked over (`onReplyResumed`).
    fn resumed(&mut self) {}
}

/// Rewrites the reports of one agent process into what other agents send.
pub trait Rewrite: Send {
    /// The parameters of a `session/update`. `false` drops it.
    fn update(&mut self, params: &mut Object) -> bool;
    /// The agent read a file through its client, or was refused. The update
    /// that says so, if the agent will not send one.
    fn read(&mut self, _path: &str, _served: bool) -> Option<Object> {
        None
    }
    /// The next prompt is about to be sent.
    fn prompted(&mut self) {}
    /// A notification of the agent's own (`registerExtensions`). Returns the
    /// subagent it says is over (`finishSubagent`).
    fn notified(&mut self, _method: &str, _params: &Value) -> Option<SubagentEnd> {
        None
    }
}

/// What a notification of the agent's own says of one of its sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionNotice {
    /// It has summarised its history, which then holds the instructions no
    /// more (`markSessionCompacted`).
    Compacted,
    /// It works on what it was asked (`reportForegroundWork`, "running").
    Working,
    /// It is done with that, whether or not it has answered the prompt.
    Idle,
}

/// A subagent the agent says is over, apart from any tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentEnd {
    /// The subagent's own session.
    pub session: String,
    pub status: SubagentStatus,
    pub result: Option<String>,
}

/// What the agent's record says became of a prompt (`AcpPromptOutcomeCheck`).
#[derive(Debug, Clone)]
pub enum PromptOutcome {
    /// The reply is complete, though the prompt was never answered.
    Completed,
    Failed(Box<PromptFault>),
}

/// A turn that failed behind an answer that said nothing of it.
#[derive(Debug, Clone)]
pub struct PromptFault {
    pub failure: ProviderFailure,
    /// The native thread cannot take another turn.
    pub broken: bool,
    /// What to send to have the turn go on.
    pub resume_with: Option<&'static str>,
}

/// Looks in the agent's record at what a prompt added to it.
#[async_trait]
pub trait OutcomeCheck: std::fmt::Debug + Send + Sync {
    /// `now` is absent for a prompt that is given up long after it went
    /// silent, where a time from now on means nothing.
    async fn check(&self, stop_reason: &str, now: Option<i64>) -> Option<PromptOutcome>;
    /// For the agent's check of a later prompt of the same turn.
    fn as_any(&self) -> &dyn Any;
}

/// Work that goes on beside a silent prompt (`AcpPromptBackgroundActivity`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundActivity {
    /// The prompt is not given up, though nothing is new.
    pub holds_deadline: bool,
    /// What is new among them since the last look puts the deadline off.
    pub progress: Vec<String>,
}

/// How long a command is waited for in silence once the prompt is answered.
pub const COMMAND_HOLD: Duration = Duration::from_secs(30 * 60);

/// A subagent that still lives beside a session, by the agent's own records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outliving {
    /// The call that launched it.
    pub task: String,
    /// Its own session.
    pub session: String,
    pub title: String,
    pub prompt: String,
    /// It waits to be woken and does nothing.
    pub parked: bool,
}

/// What is asked about the subagents that may outlive the prompt
/// (`subagentsOutlivingPrompt`).
#[derive(Debug, Clone, Default)]
pub struct ChildrenQuery {
    pub session: String,
    /// The calls that launched them.
    pub tasks: Vec<String>,
    /// The sessions of a call's workers, where they are known.
    pub sessions: HashMap<String, Vec<String>>,
    /// Only the workers above are looked at.
    pub parked_only: bool,
    /// The calls whose workers wait to be woken.
    pub parked: Vec<String>,
}

/// The calls whose subagents still work, wait to be woken, or are recorded as
/// killed or stopped. All are empty when the agent's records prove nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildrenAtWork {
    pub at_work: Vec<String>,
    pub parked: Vec<String>,
    pub ended: Vec<String>,
    /// The sessions of a call's workers, as far as they were learnt.
    pub workers: HashMap<String, Vec<String>>,
}

/// Whether the parameters of a `session/update` say that the call was cancelled.
pub type CancelCheck = fn(&Object) -> bool;

/// What a subagent's own record is asked for by (`readSubagentTranscript`).
#[derive(Debug, Clone)]
pub struct TranscriptQuery {
    /// The native session that started it.
    pub session: String,
    /// The call that started it.
    pub task: String,
    /// Its own native session, where the agent said one.
    pub child_session: Option<String>,
    pub title: Option<String>,
    pub prompt: String,
    /// The provider instance the agent runs as.
    pub instance: ProviderInstanceId,
    /// The session's other subagents, whose launches it must not be taken for.
    pub siblings: Vec<SiblingLaunch>,
    /// It is over, so whatever still runs in the record was cut off.
    pub finalize: bool,
}

#[derive(Debug, Clone)]
pub struct SiblingLaunch {
    pub task: String,
    pub title: Option<String>,
    pub prompt: String,
}

/// What a subagent said and did, as far as its record tells.
#[derive(Debug, Clone, Default)]
pub struct SubagentTranscript {
    /// In the order they are read. One with a known id replaces what it said.
    pub entries: Vec<TranscriptEntry>,
    /// The model it runs on, as the agent names it.
    pub model: Option<String>,
    /// The same as a choice of the catalogue, where the name alone is not one.
    pub model_selection: Option<ModelSelection>,
}

#[derive(Debug, Clone)]
pub struct TranscriptEntry {
    pub id: String,
    /// Which transcript it is from, where one call runs several subagents.
    pub child: Option<String>,
    pub created_at: Option<Timestamp>,
    pub content: EntryContent,
}

#[derive(Debug, Clone)]
pub enum EntryContent {
    Reasoning {
        title: String,
        text: String,
        running: bool,
    },
    Assistant(String),
    User(String),
    Error(String),
    Tool {
        call: Box<ToolCall>,
        /// It was cut off, which the protocol has no status for.
        interrupted: bool,
    },
}

#[async_trait]
pub trait Flavor: Send + Sync {
    fn driver(&self) -> &'static str;
    /// The name the agent is told it runs under.
    fn harness(&self) -> &'static str;
    fn capabilities(&self) -> ProviderCapabilities;
    fn continuation_key(&self, instance: &ProviderInstanceId) -> String {
        format!("{}:instance:{instance}", self.driver())
    }
    fn idle_timeout_ms(&self) -> Option<u64> {
        None
    }

    /// Finds the agent and says how to start it.
    async fn start(&self, session: &OpenSession, cwd: &str) -> Result<Start, AcpError>;
    /// Whether the agent that `command` starts has its commands run for it, each
    /// behind the thread's approval, and how (`clientTerminals`). It is told so.
    async fn client_terminals(&self, _command: &Command) -> Option<crate::terminals::Options> {
        None
    }
    fn prefer_resume(&self) -> bool {
        false
    }
    /// Whether the agent takes MCP servers over HTTP without saying so.
    fn accepts_http_mcp(&self) -> bool {
        false
    }
    /// Whether this server's tools are offered over HTTP to an agent that says
    /// it takes that (`mcpOverHttp`). The others reach them through
    /// `acp-mcp-bridge`, a command on standard input, which every agent takes:
    /// some say they take HTTP servers and drop them.
    fn mcp_over_http(&self) -> bool {
        false
    }
    /// Why the session `native` must not be reopened for work in `cwd`.
    async fn reopen_refusal(&self, _native: &str, _cwd: &str) -> Option<AcpError> {
        None
    }
    /// Whether the agent takes up cut-off work by itself when its session is
    /// reopened, so that a turn that continues it cancels that first
    /// (`cancelResumedSessionBeforeRestartContinuation`).
    fn cancels_resumed_work(&self) -> bool {
        false
    }
    /// The subagents of the session `native` that still live
    /// (`outlivingSubagentsAtWork`). Work of theirs is not cancelled.
    async fn outliving_subagents(&self, _native: &str) -> Vec<Outliving> {
        Vec::new()
    }
    /// Whether the agent says by itself when it works
    /// (`followAgentWorkState`), which only version 2 of the protocol does. No
    /// message of the user is then shown in a turn.
    fn follows_work_state(&self) -> bool {
        false
    }
    /// Whether the agent goes on after its prompt is answered: it waits for
    /// commands and subagents, and replies by itself
    /// (`deferFinalizeForBackgroundWork`, `enablePostSettleContinuation`).
    fn works_after_prompt(&self) -> bool {
        false
    }
    /// Whether what the agent says once a turn is over asks for a turn of its
    /// own (`enablePostSettleContinuation`). Those that work after their prompt
    /// do; some only do this.
    fn wakes_after_turn(&self) -> bool {
        self.works_after_prompt()
    }
    /// The session a notification of the agent's own is about, and what it says.
    fn session_notice(&self, _method: &str, _params: &Value) -> Option<(String, SessionNotice)> {
        None
    }
    /// Whether what the call started runs on after the prompt
    /// (`toolOutlivesPrompt`).
    fn outlives_prompt(&self, _call: &ToolCall) -> bool {
        false
    }
    /// Whether the call is a command that is given up when nothing is heard of
    /// it for [`COMMAND_HOLD`] (`postSettleCommandHold`).
    fn holds_as_command(&self, _call: &ToolCall) -> bool {
        false
    }
    /// Whether the agent can say which of those commands it waits for
    /// (`awaitBackgroundTasks`). A turn is held for the others no longer.
    fn awaits_background_tasks(&self) -> bool {
        false
    }
    /// Which of the subagents that may outlive the prompt still work.
    async fn children_at_work(&self, _query: ChildrenQuery) -> ChildrenAtWork {
        ChildrenAtWork::default()
    }
    /// Whether the call can wake, park or end such a subagent
    /// (`toolMayChangeOutlivingSubagents`).
    fn may_change_outliving(&self, _call: &ToolCall) -> bool {
        false
    }
    /// Whether a reply is queued or begun that has not said anything yet
    /// (`hasPendingReply`).
    async fn has_pending_reply(&self, _native: &str) -> bool {
        false
    }
    /// A prompt of which nothing is heard this long is given up
    /// (`promptInactivityTimeout`).
    fn inactivity_timeout(&self) -> Option<Duration> {
        None
    }
    /// How long after a reply ended an unanswered prompt is checked against
    /// the record (`unsettledReplyVerifyGrace`).
    fn reply_verify_grace(&self) -> Option<Duration> {
        None
    }
    /// Takes down where the prompt that is about to be sent begins
    /// (`watchPromptOutcome`). `turn` is the check of the turn's first prompt.
    async fn watch_prompt(
        &self,
        _native: &str,
        _turn: Option<&dyn OutcomeCheck>,
    ) -> Option<Arc<dyn OutcomeCheck>> {
        None
    }
    /// `readPromptBackgroundActivity`. `since` is when the agent's process
    /// started.
    async fn background_activity(&self, _native: &str, _since: i64) -> Option<BackgroundActivity> {
        None
    }
    /// The model that did the turn's work, by the agent's record
    /// (`executedModel`).
    async fn executed_model(&self, _native: &str) -> Option<String> {
        None
    }
    /// The `_meta` of a request that opens a session.
    fn session_meta(&self, _initialized: &Value) -> Option<Value> {
        None
    }

    /// A session is open, and says what the account offers.
    fn opened(&self, _runtime: &Runtime) {}
    /// What the first prompt of the process started by `command` goes through.
    fn startup(&self, _command: &Command) -> Option<Arc<dyn Startup>> {
        None
    }
    /// Why the release that greeted is not to be used, where it is not.
    fn refusal(&self, _initialized: &Value, _command: &Command) -> Option<String> {
        None
    }
    /// Why the agent must not work under this policy, in words for the user.
    /// Asked once it has greeted and before every turn. `asks`: it was offered
    /// to have its commands run for it, and speaks a version that has that.
    fn policy_refusal(
        &self,
        _policy: &RuntimePolicy,
        _initialized: &Value,
        _asks: bool,
    ) -> Option<String> {
        None
    }
    /// The agent changed what its session offers: a config option, its mode or
    /// its commands. `update` is the `update` of its notification.
    fn reconfigured(&self, _runtime: &Runtime, _update: &Value) {}

    /// The agent's request that queues a message into the running turn.
    fn steering(&self) -> Option<&dyn Steering> {
        None
    }
    /// The agent's request that shortens its history.
    fn compaction(&self) -> Option<&dyn Compaction> {
        None
    }
    /// How the agent forks from an earlier turn.
    fn turn_fork(&self) -> Option<&dyn TurnFork> {
        None
    }
    /// Set where a cancel or a steer waits for the agent to start the prompt.
    fn prompt_start(&self) -> Option<&dyn PromptStart> {
        None
    }
    /// Whether another message can be sent while a prompt runs.
    fn steers_with_prompt(&self, _initialized: &Value) -> bool {
        false
    }
    /// The `_meta` of a prompt sent into one that still runs
    /// (`steerPromptMeta`).
    fn steer_meta(&self) -> Option<Value> {
        None
    }
    fn steer_boundary(&self) -> Option<Box<dyn SteerBoundary>> {
        None
    }
    /// Whether the agent shortens its history when it gets `/compact`.
    fn compacts(&self) -> bool {
        self.compacts_by_command() || self.compaction().is_some()
    }
    /// Whether `/compact` is a prompt that only a session which lists the
    /// command `compact` understands (`compactViaAdvertisedCommand`).
    fn compacts_by_command(&self) -> bool {
        false
    }
    /// Whether commands in the background end with the agent's process. Then
    /// a release of its session ends them, and they keep it from idling out.
    fn background_tasks_end_with_process(&self) -> bool {
        false
    }
    /// Whether Stop starts the agent anew before the next turn.
    fn restarts_after_interrupt(&self) -> bool {
        false
    }
    /// Whether Stop closes the session, which ends what the agent still runs,
    /// and starts the agent anew (`closeSessionOnStop`).
    fn closes_session_on_stop(&self) -> bool {
        false
    }
    /// How the agent says that a call which failed during Stop was stopped
    /// (`isCancelledToolCall`). `None`: it does not say, and every such failure
    /// is taken to be Stop's doing.
    fn cancel_check(&self) -> Option<CancelCheck> {
        None
    }

    /// Refuses a turn whose model the session no longer offers
    /// (`validateModelSelection`). Asked before every turn.
    fn check_model(&self, _runtime: &Runtime, _selection: &ModelSelection) -> Result<(), AcpError> {
        Ok(())
    }

    async fn select_model(
        &self,
        runtime: &Runtime,
        selection: &ModelSelection,
    ) -> Result<(), AcpError> {
        let model = selection.model.as_str();
        let options = runtime.config_options();
        let Some(option) = model_option(&options).filter(|option| offers(option, model)) else {
            return Ok(());
        };
        let id = option["id"].as_str().unwrap_or("model").to_owned();
        runtime.set_config_option(&id, &json!(model)).await
    }
    /// The agent's mode for the thread's permission level.
    /// `offered`: the modes of the open session.
    fn mode_for_policy(
        &self,
        _policy: &RuntimePolicy,
        _offered: &[String],
    ) -> Option<&'static str> {
        None
    }
    /// Puts the session into the mode of the thread's permission level.
    async fn apply_mode(&self, runtime: &Runtime, policy: &RuntimePolicy) -> Result<(), AcpError> {
        match self.mode_for_policy(policy, &runtime.modes()) {
            Some(mode) => runtime.set_mode(mode).await,
            None => Ok(()),
        }
    }
    /// Whether a mode picked beside the model is applied: the agent's own
    /// option of the category, or the list of its session modes.
    fn mode_choices_allowed(&self, _policy: &RuntimePolicy) -> bool {
        false
    }
    /// Options that follow from the thread's permission level
    /// (`sessionConfigForPolicy`): each is set to its value where the session
    /// offers it.
    fn session_config(&self, _policy: &RuntimePolicy) -> Vec<(&'static str, &'static str)> {
        Vec::new()
    }
    /// Whether [`Self::select_model`] has dealt with this option of the
    /// selection, so that it is not set again (`ownedModelOptionIds`).
    fn owns_option(&self, _id: &str) -> bool {
        false
    }
    /// Whether the agent offers its models only after the session opened, and
    /// can switch among them all the same (`modelOptionArrivesLate`).
    fn model_option_arrives_late(&self) -> bool {
        false
    }
    fn permission(&self, policy: &Policy, request: &Object) -> Disposition {
        policy.permission(request)
    }
    /// `detail` is what the general card would say; `tracked` the tool call as
    /// the agent announced it.
    fn card(&self, _request: &Object, _detail: Option<&str>, _tracked: Option<&ToolCall>) -> Card {
        Card::default()
    }
    /// Whether a permission request may be answered with this option of its,
    /// by the user or without one (`answerablePermissionOptions`).
    fn answers_with(&self, _option: &Value) -> bool {
        true
    }
    /// The answers a card offers, when they are not the general ones.
    fn card_options(&self, _request: &Object) -> Option<Vec<Value>> {
        None
    }
    /// A permission request that asks the user something else.
    fn question(&self, _request: &Object) -> Option<Form> {
        None
    }
    /// The form of an elicitation, when the general reading would not fit.
    fn elicitation(&self, _params: &Object) -> Option<Form> {
        None
    }
    /// A page the agent asks a person to open before it goes on, of
    /// `elicitation/create` in the mode `url` (`onUrlElicitation`). `None`
    /// declines it at once.
    fn open_url(&self, _params: &Object) -> Option<Consent> {
        None
    }
    /// Reads a file for the agent. Runs on a blocking thread.
    fn read_file(&self, _params: &Object, _policy: &Policy) -> Option<Result<Value, AcpError>> {
        None
    }

    /// Whether the server's own tools are listed in part and found on demand
    /// (`t3-tool-exposure`).
    fn tool_exposure(&self) -> Option<&'static str> {
        None
    }
    /// A notification of the agent's own that says it is making a request
    /// again (`reportProviderRetry`): the native session and what went wrong.
    fn retry_notice(&self, _method: &str, _params: &Value) -> Option<(String, ProviderFailure)> {
        None
    }
    /// The row of a turn whose prompt the agent refused, when it says more
    /// than that the turn failed (`promptFailure`).
    fn prompt_failure(&self, _error: &AcpError) -> Option<ProviderFailure> {
        None
    }
    /// Whether a prompt failed so that only a new process can take the next
    /// one (`restartRuntimeAfterPromptError`).
    fn restarts_after(&self, _error: &AcpError) -> bool {
        false
    }
    /// Names of the MCP servers the agent loads from its own configuration,
    /// which a session is therefore not given.
    async fn loaded_mcp_servers(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }
    /// What this server is called in a session. Another name than the usual one
    /// where the agent loads a server of the person's that has it.
    fn own_mcp_server(&self) -> &'static str {
        talia_provider::MCP_SERVER
    }

    /// Whether the session was opened with the instructions about linking.
    fn session_carries_linking(&self, _initialized: &Value) -> bool {
        false
    }

    /// What rewrites the updates, made anew for each process.
    fn rewrite(&self) -> Option<Box<dyn Rewrite>> {
        None
    }
    fn normalize_call(&self, call: ToolCall) -> ToolCall {
        call
    }
    /// What a call says about a subagent; such a call is shown as the subagent
    /// and not as a tool call (`extractSubagentUpdate`). A subagent is no
    /// longer shown as working once the turn that started it ends
    /// (`subagentsIdleOnTurnCompletion`).
    fn subagent(&self, _call: &ToolCall) -> Option<SubagentReport> {
        None
    }
    /// Whether the calls that are subagents are read only of an agent that
    /// says its work (`isProvisionalSubagentTool`).
    fn subagents_need_work_state(&self) -> bool {
        false
    }
    /// Whether the agent keeps records of its subagents that their threads
    /// are written from.
    fn follows_subagents(&self) -> bool {
        false
    }
    /// What such a record holds now. Nothing where it cannot be read.
    async fn subagent_transcript(&self, _query: TranscriptQuery) -> SubagentTranscript {
        SubagentTranscript::default()
    }
    /// Whether a subagent that still works when a turn completes works on, and
    /// is kept until the agent says it is over. Agents with
    /// `subagentsIdleOnTurnCompletion` leave it idle instead.
    fn subagents_outlive_turns(&self) -> bool {
        false
    }
    /// Whether every reply ends with `usage_update`
    /// (`replyEndsWithUsageUpdate`).
    fn reply_ends_with_usage(&self) -> bool {
        false
    }

    /// The words of a message that begins a turn, as the agent wants them
    /// (`rewriteUserText`). They can turn into a command of its.
    fn rewrite_text(&self, _text: &str) -> Option<String> {
        None
    }
    /// The prompt for a message with files, or `None` for the general one.
    fn prompt_with_files(
        &self,
        _text: &str,
        _files: &[(ChatAttachment, PathBuf)],
        _initialized: &Value,
    ) -> Option<Result<Vec<Value>, AcpError>> {
        None
    }

    /// The way to sign in of [`crate::runtime::Listener::sign_in_method`].
    fn sign_in_method(&self, configured: &str, _initialized: &Value) -> String {
        configured.to_owned()
    }

    /// A failure in words for the user.
    fn failure(&self, _error: &AcpError) -> Option<String> {
        None
    }
    /// The code of such a failure, and whether trying again can help.
    fn failure_code(&self, _error: &AcpError) -> Option<(&'static str, bool)> {
        None
    }
    fn requires_sign_in(&self, error: &AcpError) -> bool {
        error.code() == Some(crate::error::AUTH_REQUIRED)
    }
    /// Whether `inputTokens` leaves out what was read from the cache.
    fn gemini_usage(&self) -> bool {
        false
    }
}

pub type SharedFlavor = Arc<dyn Flavor>;
