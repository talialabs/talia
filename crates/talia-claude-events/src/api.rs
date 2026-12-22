//! What the process side (`talia-claude`) and this crate say to each other.

use std::sync::Arc;

use indexmap::IndexMap;
use talia_contracts::OrchestrationV2Notification;
use talia_model::*;
use talia_prims::Random;
use talia_provider::{AdapterEvent, StartTurn};

/// What one call produced. Send the events on in order, then do the actions.
#[must_use]
#[derive(Debug, Default)]
pub struct Step {
    pub events: Vec<AdapterEvent>,
    pub actions: Vec<Action>,
}

/// Something only the process side can do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Close the CLI of this process. Its exit still has to be reported with
    /// [`crate::ClaudeEvents::process_exited`].
    CloseProcess(ProcessId),
    /// Claude was silent for too long: interrupt and close the CLI, as for a
    /// stop of the user. If it does not exit in ten seconds, kill it and report
    /// its exit; the turn then ends with the failure it had.
    StopTurn {
        process: ProcessId,
        turn: ProviderTurnId,
    },
    /// Ask the CLI to stop one background task (`query.stopTask`).
    StopTask { process: ProcessId, task_id: String },
    /// The first `init` of a process: the session exists on disk from here on.
    SessionStarted {
        process: ProcessId,
        native_thread_id: String,
    },
    /// The CLI moved to another session id. Keys the process side holds by
    /// native thread id move with it.
    NativeThreadMoved { from: String, to: String },
    /// An `init` lists this MCP server as connected: an earlier report of its
    /// failure is over.
    McpConnected { process: ProcessId, server: String },
    /// `init` listed servers that were not ready, and the turn has a result:
    /// ask the CLI for their state now (`mcpServerStatus`).
    CheckMcpStartup {
        process: ProcessId,
        thread: ThreadId,
        provider_thread: ProviderThreadId,
    },
    /// The CLI went on with another model than the thread picked, and the
    /// thread follows it. `selection` is the thread's with that model; its
    /// effort and settings are not yet the ones that run.
    ModelSwitched {
        process: ProcessId,
        selection: Box<ModelSelection>,
    },
    /// The raw `rate_limit_info` of a `rate_limit_event`.
    UsageLimits(serde_json::Value),
    /// The turn ended. A selection change that waited for it can be applied.
    TurnSettled {
        process: ProcessId,
        turn: ProviderTurnId,
        completed: bool,
    },
    /// A command runs, and prints to a file of the CLI's. Show what it prints as
    /// [`AdapterEvent::CommandOutput`] until its node is no longer running; the
    /// last of it comes before that.
    TailOutput {
        process: ProcessId,
        node: NodeId,
        thread: ThreadId,
        item: TurnItemId,
        session_id: String,
        task_id: String,
    },
    /// Claude goes on by itself, because work it left in the background ended:
    /// ask for a run whose message comes from the provider. That run's turn gets
    /// the lines that wait. When it is refused, or ends without starting, call
    /// [`crate::ClaudeEvents::retire_wake`].
    OfferWake {
        native_thread_id: String,
        token: u64,
        thread: ThreadId,
        provider_thread: ProviderThreadId,
        /// The text of the message.
        detail: Option<String>,
        notification: Option<Box<OrchestrationV2Notification>>,
    },
    /// A call started while a steer waits to be read. See
    /// [`crate::ClaudeEvents::calls_before_steer`].
    SteerWaits { process: ProcessId },
    /// Claude dropped this steer unread, and it is sent again as the next turn.
    /// Its attachments and notes no longer count.
    SteerDropped { prompt_uuid: String },
    /// The conversation was compacted: notes sent earlier are gone from it.
    Compacted { native_thread_id: String },
}

/// One run of the CLI. A message of a process that was replaced is recognised
/// by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProcessId(pub(crate) u64);

/// Claude's `permissionMode`, as the CLI spells it.
pub type PermissionMode = String;

/// What a CLI was started with.
#[derive(Clone, Debug)]
pub struct OpenedProcess {
    pub native_thread_id: String,
    /// Started with `--resume`.
    pub resumed: bool,
    pub permission_mode: PermissionMode,
}

/// One prompt, or a continuation that sends none.
#[derive(Clone, Debug)]
pub struct Turn {
    pub input: StartTurn,
    /// The uuid of the prompt's line on stdin; `None` when nothing is sent.
    /// Claude echoes it, so it has to be fresh.
    pub prompt_uuid: Option<String>,
    /// What `resolveAutoCompactWindow` gave: a number as text, or `""`.
    pub auto_compact_window: String,
    /// Whether the turn's policy asked for `bypassPermissions` and the process
    /// runs with less. A notice says so once per thread.
    pub bypass_downgraded: bool,
    /// Whether the turn's policy asks for the permission mode `auto`.
    pub wants_auto_mode: bool,
}

/// A message sent into the running turn.
#[derive(Clone, Debug)]
pub struct Steer {
    pub turn: ProviderTurnId,
    pub prompt_uuid: String,
    pub message_id: MessageId,
    pub text: String,
    pub requeued_if_unread: bool,
    /// Bytes and PDF pages it adds to [`crate::ClaudeEvents::attachments_used`].
    pub attachments: (u64, u64),
    /// The notes it carries, as for [`crate::ClaudeEvents::app_context_offered`].
    pub app_context: Option<IndexMap<String, String>>,
}

/// Why a CLI ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessExit {
    /// `None` when stdout ended without an error.
    pub failure: Option<ProcessFailure>,
}

/// A failed run of the CLI, in the parts the turn's failure is worded from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessFailure {
    /// How it exited (the SDK's `telemetryMessage`), without a full stop:
    /// `Claude Code process exited with code 1`.
    pub status: Option<String>,
    /// Upstream's `knownProviderFailureMessage` of the cause, used without a
    /// `status`.
    pub known_message: Option<String>,
    /// The SDK's `errorClass`.
    pub code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum TurnError {
    /// Upstream's reason `previous_turn_active`.
    #[error("Claude provider turn {0} is still active.")]
    PreviousTurnActive(ProviderTurnId),
    #[error("Claude provider turn {0} is not the active turn.")]
    NotActive(ProviderTurnId),
    #[error("Claude provider turn {0} ended before the steer was sent.")]
    EndedBeforeSteer(ProviderTurnId),
    #[error("Claude provider query ended before the turn could start.")]
    ProcessEnded,
}

/// What the adapter knows about models (`ClaudeModelCatalog.ts`). The defaults
/// know none.
pub trait Models: Send + Sync {
    /// `resolveClaudeModelSlug`: the catalog's slug of a slug or alias.
    fn slug(&self, model: &str) -> String {
        model.to_owned()
    }
    /// `resolveClaudeReportedModelSlug`: the same for a model id the CLI names.
    fn reported_slug(&self, model: &str) -> String {
        model.to_owned()
    }
    /// `resolveClaudeCatalogContextWindowTokens`.
    fn context_window(&self, _selection: &ModelSelection) -> Option<u64> {
        None
    }
    /// `compileClaudeModelSelection(…).apiModelId`.
    fn api_model_id(&self, selection: &ModelSelection) -> String {
        selection.model.as_str().to_owned()
    }
    /// Whether the model has an effort option of this value.
    fn offers_effort(&self, _model: &str, _effort: &str) -> bool {
        false
    }
    /// The display name, where a notice names a model.
    fn name(&self, model: &str) -> String {
        model.to_owned()
    }
}

/// [`Models`] without a catalog.
pub struct NoModels;

impl Models for NoModels {}

/// One task of Claude's task list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedTask {
    pub id: String,
    pub text: String,
    /// `pending`, `running` or `completed`.
    pub status: String,
}

/// Where a read of a transcript file ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TranscriptCursor {
    pub offset: u64,
    /// The file that was read: its device and inode.
    pub file: Option<(u64, u64)>,
}

/// The whole lines of a transcript after a cursor.
#[derive(Clone, Debug)]
pub struct TranscriptRead {
    pub contents: String,
    /// Below the cursor's offset when a replaced or shortened file was read
    /// again from the start.
    pub start: u64,
    pub cursor: TranscriptCursor,
    /// There was more than one read takes.
    pub truncated: bool,
}

/// Reads of files and settings, which this crate does not do itself. They are
/// called while a message is handled, so an implementation keeps them short.
/// The defaults find nothing.
pub trait Lookup: Send + Sync {
    /// The host of a custom `ANTHROPIC_BASE_URL` in the settings that apply in
    /// this folder (`customClaudeApiEndpointHost`).
    fn custom_api_host(&self, _cwd: Option<&str>) -> Option<String> {
        None
    }
    /// `claudeSignedOutMessage`.
    fn signed_out_message(&self) -> Option<String> {
        None
    }
    /// Which settings turned auto mode off here
    /// (`resolveClaudeModeAvailability(…).autoDisabledBy`).
    fn auto_mode_disabled_by(&self, _cwd: Option<&str>) -> Option<String> {
        None
    }
    /// Whether a subagent's thread is stored under its old, long id, which it
    /// keeps (`registerLegacySubagentThreads`).
    fn is_legacy_subagent_thread(&self, _thread: &ThreadId) -> bool {
        false
    }
    /// Claude's task list files of this session (`readClaudeTaskList`).
    fn task_list(&self, _cwd: Option<&str>, _native_thread_id: &str) -> Option<Vec<ListedTask>> {
        None
    }
    /// What Claude wrote into `agent-<agent>.jsonl` of this folder after
    /// `from` (`readWorkflowAgentTranscript`). Only a file inside Claude's own
    /// folder is read.
    /// The folder with the transcript of `agent`, which Claude names after
    /// the session and a project folder it picks itself
    /// (`findSubagentTranscriptDir`).
    fn subagent_transcripts(
        &self,
        _cwd: Option<&str>,
        _native_thread_id: &str,
        _agent: &str,
    ) -> Option<String> {
        None
    }

    /// The call that started `agent`, as the file beside its transcript in
    /// `folder` names it.
    fn agent_launch_call(&self, _cwd: Option<&str>, _folder: &str, _agent: &str) -> Option<String> {
        None
    }

    fn agent_transcript(
        &self,
        _cwd: Option<&str>,
        _folder: &str,
        _agent: &str,
        _from: TranscriptCursor,
    ) -> Option<TranscriptRead> {
        None
    }
}

/// [`Lookup`] that finds nothing.
pub struct NoLookup;

impl Lookup for NoLookup {}

/// One adapter session.
#[derive(Clone)]
pub struct Config {
    pub instance_id: ProviderInstanceId,
    /// The session as it was opened; its updates repeat it.
    pub session: ProviderSession,
    pub models: Arc<dyn Models>,
    pub lookup: Arc<dyn Lookup>,
    /// For ids that are not derived (plans).
    pub random: Arc<dyn Random>,
    /// The adapter's, shared by its sessions.
    pub memory: crate::Memory,
}
