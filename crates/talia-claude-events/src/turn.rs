//! What is known of one turn (`ActiveClaudeTurnContext`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use talia_claude_cli::Message;
use talia_contracts::{
    ContextBreakdownEntry, OrchestrationV2Actor, OrchestrationV2CreationSource,
    OrchestrationV2ExecutionNodeKind,
};
use talia_model::*;
use talia_provider::StartTurn;

use crate::api::{ProcessId, Steer, Turn};
use crate::items::{Common, NodeOf, Status, Strong, Weak, item_id, native_ref, non_blank};
use crate::session::EchoMode;
use crate::tools::ToolCall;
use crate::usage::{ContextUsage, LedgerUsage};

/// A line of the CLI with what was worked out when it arrived.
#[derive(Clone)]
pub(crate) struct Frame {
    pub message: Arc<Message>,
    /// For a `result`: what the process's token counts grew by.
    pub growth: Option<LedgerUsage>,
    /// For a `result`: it named a context window not known before.
    pub new_window: bool,
    /// When a `result` was kept for a later turn: its failure is told from then.
    pub buffered_at: Option<Timestamp>,
    /// A `task_notification` that ended its subagent before it was replayed.
    pub applied: bool,
}

/// A text block being streamed, or streamed.
#[derive(Clone, Debug)]
pub(crate) struct StreamedText {
    pub started_at: Timestamp,
    pub interrupted: bool,
    /// Set when the block stops; its snapshot only corrects it.
    pub text: Option<String>,
}

/// A reply of the main agent.
#[derive(Clone, Debug)]
pub(crate) struct Reply {
    pub item: String,
    pub text: String,
    pub started_at: Timestamp,
}

#[derive(Default)]
pub(crate) struct AssistantState {
    /// The text of a result that no message showed.
    pub fallback_text: String,
    pub earlier_fallback_text: String,
    pub fallback_item: String,
    pub emitted: HashSet<String>,
    pub stream_blocks: HashMap<u64, String>,
    pub next_block: HashMap<String, usize>,
    pub snapshot_block: HashMap<String, usize>,
    pub items: IndexMap<String, StreamedText>,
    pub last_reply: Option<Reply>,
    pub notices: HashSet<String>,
    /// Messages that stopped without a whole message following.
    pub abandoned: IndexSet<String>,
}

pub(crate) struct ReasoningBlock {
    pub started_at: Timestamp,
    pub ordinal: u64,
    pub text: String,
}

pub(crate) struct LastThinking {
    pub message_id: String,
    pub item: String,
    pub text: String,
    pub follows_thinking: bool,
}

#[derive(Default)]
pub(crate) struct ReasoningState {
    pub message_id: Option<String>,
    pub stream_blocks: HashMap<u64, String>,
    pub next_block: HashMap<String, usize>,
    pub snapshot_block: HashMap<String, usize>,
    pub snapshots: HashSet<String>,
    pub last: Option<LastThinking>,
    pub blocks: HashMap<String, ReasoningBlock>,
    pub cut_off: bool,
}

pub(crate) struct StreamUsage {
    pub message_id: String,
    pub requested_at: Option<Timestamp>,
    pub usage: Option<Value>,
}

pub(crate) struct StreamedTool {
    pub id: String,
    pub name: String,
    pub json: String,
}

/// The item of a compaction that runs.
#[derive(Clone)]
pub(crate) struct Compaction {
    pub native_id: String,
    pub ordinal: u64,
    pub status: Status,
    pub title: &'static str,
    pub started_at: Timestamp,
    pub completed_at: Option<Timestamp>,
    pub updated_at: Timestamp,
    pub summary: Option<String>,
}

pub(crate) struct Retry {
    pub retry: ProviderRetry,
    pub failure: ProviderFailure,
    pub started_at: Timestamp,
    pub last_attempt_at: Timestamp,
    pub ordinal: u64,
}

pub(crate) struct AssistantLimit {
    pub kind: Option<String>,
    pub reset_at: Option<Timestamp>,
}

pub(crate) struct TurnState {
    pub id: ProviderTurnId,
    /// `turn:<attempt>`.
    pub native_turn_id: String,
    pub native_thread_id: String,
    pub process: ProcessId,
    pub turn: Turn,
    pub started_at: Timestamp,
    /// The uuid of the last whole message of the main agent.
    pub cursor: Option<String>,
    ordinals: HashMap<String, u64>,
    pub plan_ids: HashMap<String, PlanId>,
    pub assistant: AssistantState,
    pub reasoning: ReasoningState,
    pub stream_usage: Option<StreamUsage>,
    pub compaction_tokens: Option<u64>,
    /// What Claude said fills its window, for the usage its result repeats.
    pub breakdown: Option<Vec<ContextBreakdownEntry>>,
    pub tool_calls: IndexMap<String, ToolCall>,
    pub stream_tools: HashMap<u64, StreamedTool>,
    /// The main agent's calls without a result, with the message each came in
    /// (`unresolvedToolUseBatches`).
    pub unresolved_calls: IndexMap<String, String>,
    pub compaction: Option<Compaction>,
    pub ignored_tasks: HashSet<String>,
    pub announced_limits: HashSet<String>,
    pub authentication_failure: Option<String>,
    pub rejected_limits: IndexSet<String>,
    pub limit_resets: IndexMap<String, Option<Timestamp>>,
    pub assistant_limit: Option<AssistantLimit>,
    /// Set while the last compaction failed, with Claude's error.
    pub compaction_failure: Option<Option<String>>,
    pub native_title: Option<String>,
    /// Usage of the parts a steer ended, which the last result leaves out.
    pub segment_usage: Vec<Value>,
    pub segment_ledger: Option<LedgerUsage>,
    pub steers_closed: bool,
    pub root_models: IndexSet<String>,
    pub subagent_tasks: IndexSet<String>,
    pub subagents_by_tool_use: HashMap<String, String>,
    pub echo_confirmed: bool,
    pub prompt_started: bool,
    pub gated_before_echo: usize,
    pub held: Vec<Frame>,
    pub pending_steers: IndexMap<String, Steer>,
    pub steer_uuids: HashSet<String>,
    /// What a pending steer with notes replaced in `app_context`.
    pub notes_before_steer: HashMap<String, Option<IndexMap<String, String>>>,
    /// A result whose turn stays open while Claude still holds a steer.
    pub held_result: Option<Frame>,
    pub executed_model: Option<String>,
    pub budget_failure: Option<ProviderFailure>,
    pub unanswered_since: Option<Timestamp>,
    pub retry: Option<Retry>,
    pub interrupted: bool,
    /// A line of the main agent came: Claude opened the turn of this wake.
    pub wake_started: bool,
    /// When a continuation without such a line ends.
    pub wake_deadline: Option<Timestamp>,
    pub steered: bool,
    /// The model the CLI moved to in this turn.
    pub switched_model: Option<String>,
    pub goal_checked: bool,
    /// The echo mode of its process, kept for when that is gone.
    pub last_echo: Option<EchoMode>,
    pub app_context: Option<IndexMap<String, String>>,
    /// The turn has ended; it may still be the one late lines belong to.
    pub ended: bool,
    pub completed: bool,
}

/// Work Claude did by itself: a wake, not a prompt of a person.
pub(crate) fn is_continuation(input: &StartTurn) -> bool {
    input.message.created_by == OrchestrationV2Actor::Agent.as_str()
        && input.message.creation_source == OrchestrationV2CreationSource::Provider.as_str()
}

impl TurnState {
    pub fn new(
        turn: Turn,
        id: ProviderTurnId,
        native_turn_id: String,
        native_thread_id: String,
        process: ProcessId,
        started_at: Timestamp,
    ) -> Self {
        let input = &turn.input;
        Self {
            id,
            native_turn_id,
            native_thread_id,
            process,
            started_at,
            cursor: None,
            ordinals: HashMap::new(),
            plan_ids: HashMap::new(),
            assistant: AssistantState {
                fallback_item: format!("assistant:{}", input.run_id),
                ..Default::default()
            },
            reasoning: Default::default(),
            stream_usage: None,
            compaction_tokens: None,
            breakdown: None,
            tool_calls: IndexMap::new(),
            stream_tools: HashMap::new(),
            unresolved_calls: IndexMap::new(),
            compaction: None,
            ignored_tasks: HashSet::new(),
            announced_limits: HashSet::new(),
            authentication_failure: None,
            rejected_limits: IndexSet::new(),
            limit_resets: IndexMap::new(),
            assistant_limit: None,
            compaction_failure: None,
            native_title: None,
            segment_usage: Vec::new(),
            segment_ledger: Some(LedgerUsage::default()),
            steers_closed: false,
            root_models: IndexSet::new(),
            subagent_tasks: IndexSet::new(),
            subagents_by_tool_use: HashMap::new(),
            echo_confirmed: is_continuation(input) || input.resume,
            prompt_started: false,
            gated_before_echo: 0,
            held: Vec::new(),
            pending_steers: IndexMap::new(),
            steer_uuids: HashSet::new(),
            notes_before_steer: HashMap::new(),
            held_result: None,
            executed_model: None,
            budget_failure: None,
            unanswered_since: None,
            retry: None,
            interrupted: false,
            wake_started: false,
            wake_deadline: None,
            steered: false,
            switched_model: None,
            goal_checked: false,
            last_echo: None,
            app_context: None,
            ended: false,
            completed: false,
            turn,
        }
    }

    pub fn input(&self) -> &StartTurn {
        &self.turn.input
    }

    /// `resolveItemOrdinal`.
    pub fn ordinal(&mut self, native_item_id: &str) -> u64 {
        if let Some(known) = self.ordinals.get(native_item_id) {
            return *known;
        }
        let base = u64::try_from(self.input().provider_turn_ordinal).unwrap_or(0) * 100;
        let ordinal = base + self.ordinals.len() as u64 + 1;
        self.ordinals.insert(native_item_id.to_owned(), ordinal);
        ordinal
    }

    pub fn item_count(&self) -> usize {
        self.ordinals.len()
    }

    /// The common fields of an item under the turn's root node, finished at
    /// `now`. Callers change what differs.
    pub fn common(&self, native_item_id: &str, now: Timestamp) -> Common {
        let input = self.input();
        Common {
            id: item_id(native_item_id),
            thread_id: input.thread_id.clone(),
            run_id: Some(input.run_id.clone()),
            node_id: Some(input.root_node_id.clone()),
            provider_thread_id: Some(input.provider_thread.id.clone()),
            provider_turn_id: Some(self.id.clone()),
            native: Some(native_ref(native_item_id, Strong)),
            ordinal: 0,
            status: Status::Completed,
            title: None,
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            non_execution: None,
            icon: None,
            source: None,
        }
    }

    pub fn node_of<'a>(
        &self,
        native_item_id: &'a str,
        kind: OrchestrationV2ExecutionNodeKind,
        status: Status,
        started_at: Timestamp,
        completed_at: Option<Timestamp>,
    ) -> NodeOf<'a> {
        let input = self.input();
        NodeOf {
            native_item_id,
            thread_id: input.thread_id.clone(),
            run_id: Some(input.run_id.clone()),
            parent: Some(input.root_node_id.clone()),
            root: input.root_node_id.clone(),
            kind,
            status,
            provider_thread_id: Some(input.provider_thread.id.clone()),
            provider_turn_id: Some(self.id.clone()),
            started_at,
            completed_at,
        }
    }

    /// `providerTurnPayload`.
    pub fn record(&self, status: Status, completed_at: Option<Timestamp>) -> ProviderTurn {
        let input = self.input();
        ProviderTurn {
            id: self.id.clone(),
            provider_thread_id: input.provider_thread.id.clone(),
            node_id: input.root_node_id.clone(),
            run_attempt_id: Some(input.attempt_id.clone()),
            native_turn_ref: Some(native_ref(
                self.cursor.as_deref().unwrap_or(&self.native_turn_id),
                Weak,
            )),
            native_thread_ref: None,
            ordinal: u64::try_from(input.provider_turn_ordinal).unwrap_or(0),
            status: status.into(),
            started_at: Some(self.started_at),
            completed_at,
            token_usage: None,
            turn_token_usage: None,
            model: self.executed_model.as_deref().and_then(non_blank).map(Some),
            prompt_dropped: None,
        }
    }

    /// The usage to repeat when the size of the context window becomes known.
    pub fn measured_context(&self) -> Option<ContextUsage> {
        self.stream_usage
            .as_ref()
            .and_then(|stream| stream.usage.clone())
            .map(ContextUsage::Request)
            .or(self.compaction_tokens.map(ContextUsage::Tokens))
    }

    /// The CLI goes on under another session id.
    pub fn adopt_native_thread(&mut self, native_thread_id: &str) {
        self.native_thread_id = native_thread_id.to_owned();
        adopt_native_thread(&mut self.turn.input.provider_thread, native_thread_id);
    }
}

/// `adoptProviderThread`.
pub(crate) fn adopt_native_thread(thread: &mut ProviderThread, native_thread_id: &str) {
    thread.native_thread_ref = Some(native_ref(native_thread_id, Strong));
    thread.native_conversation_head_ref = None;
}
