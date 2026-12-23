//! One turn of Codex: what upstream keeps in `ActiveCodexTurnContext` and in a
//! dozen maps beside it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use talia_model::*;
use talia_provider::{StartTurn, TurnMessage};

use super::again::{Again, Attempts};
use super::failure::{LatestFailure, Retry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Active,
    /// It completed, and a command or an image of it still runs.
    Settled,
    /// It ended while a Stop is under way, which clears it away.
    Over,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Position {
    pub ordinal: i64,
    pub started_at: Timestamp,
}

/// A command that runs.
#[derive(Clone, Debug)]
pub(crate) struct Command {
    pub command: String,
    pub output: Option<String>,
    pub process: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct Answer {
    pub id: String,
    pub text: String,
    pub interrupted: bool,
}

/// `imageTurns`.
#[derive(Default)]
pub(super) struct Images {
    /// The arguments of the calls that run.
    pub running: IndexMap<String, Value>,
    /// Pictures no message shows yet.
    pub saved: IndexMap<String, String>,
    pub pending: bool,
    pub answer: Option<Answer>,
}

/// A steer Codex has not recorded yet.
#[derive(Clone, Debug)]
pub(crate) struct PendingSteer {
    pub thread: ThreadId,
    pub run: RunId,
    pub message: MessageId,
    pub words: Arc<TurnMessage>,
}

pub(super) struct Turn {
    pub phase: Phase,
    pub native: String,
    pub native_thread: String,
    pub input: Arc<StartTurn>,
    /// Where its records go.
    pub thread: ThreadId,
    pub run: Option<RunId>,
    pub provider_thread: ProviderThread,
    /// The native thread of the subagent whose turn it is. Such a turn is no
    /// run's.
    pub subagent: Option<String>,
    pub id: ProviderTurnId,
    pub ordinal: i64,
    pub node: NodeId,
    /// The parent of its items' nodes.
    pub parent_node: NodeId,
    pub root_node: NodeId,
    pub started_at: Timestamp,
    /// Codex took the turn and has not begun it.
    pub queued: bool,
    /// Whether Codex still has to record the prompt; `None` when it got none.
    pub prompt: Option<bool>,
    pub positions: IndexMap<String, Position>,
    /// The `phase` Codex gave its messages.
    pub phases: HashMap<String, String>,
    pub async_messages: HashSet<String>,
    pub latest_message: Option<String>,
    /// Final answers that are being written, and the texts of those written.
    pub final_answers: IndexSet<String>,
    pub final_texts: HashSet<String>,
    pub file_changes: IndexMap<String, Value>,
    /// What an approval says each running change does.
    pub change_kinds: HashMap<String, Value>,
    pub searches: IndexMap<String, Value>,
    pub commands: IndexMap<String, Command>,
    pub tools: IndexMap<String, Value>,
    /// Calls whose app is being read (`pendingMcpAppCaptures`). Their rows
    /// stay running until then.
    pub captures: IndexMap<String, Value>,
    pub images: Images,
    /// The context's size when a compaction began.
    pub compactions: IndexMap<String, Option<u64>>,
    pub context_used: Option<u64>,
    /// Commands shown as cancelled whose result may still arrive.
    pub unknown: HashSet<String>,
    /// Commands whose end asked for a new turn.
    pub offered: HashSet<String>,
    pub denials: HashMap<String, String>,
    pub hook_stop: Option<String>,
    pub failure: Option<LatestFailure>,
    pub retry: Option<Retry>,
    /// How many times it got over an error.
    pub recovered: u32,
    /// The model wrote something (`modelOutputSinceLateInterrupt`).
    pub model_output: bool,
    pub attempts: Attempts,
    /// It failed and is tried again soon.
    pub again: Option<Again>,
    /// The speed that was chosen while it ran.
    pub service_tier: Option<String>,
    pub steers: IndexMap<String, PendingSteer>,
    /// The last steer Codex recorded.
    pub last_steer: Option<Arc<TurnMessage>>,
    pub carried_recorded: bool,
    /// A Stop is under way.
    pub interrupting: bool,
}

impl Turn {
    pub fn new(
        input: Arc<StartTurn>,
        native: &str,
        native_thread: &str,
        started_at: Timestamp,
    ) -> Self {
        Self {
            phase: Phase::Active,
            native: native.to_owned(),
            native_thread: native_thread.to_owned(),
            thread: input.thread_id.clone(),
            run: Some(input.run_id.clone()),
            provider_thread: input.provider_thread.clone(),
            subagent: None,
            id: derive::provider_turn(&crate::adapter::driver(), native),
            ordinal: input.provider_turn_ordinal,
            node: input.root_node_id.clone(),
            parent_node: input.root_node_id.clone(),
            root_node: input.root_node_id.clone(),
            started_at,
            queued: false,
            prompt: None,
            positions: IndexMap::new(),
            phases: HashMap::new(),
            async_messages: HashSet::new(),
            latest_message: None,
            final_answers: IndexSet::new(),
            final_texts: HashSet::new(),
            file_changes: IndexMap::new(),
            change_kinds: HashMap::new(),
            searches: IndexMap::new(),
            commands: IndexMap::new(),
            tools: IndexMap::new(),
            captures: IndexMap::new(),
            images: Images::default(),
            compactions: IndexMap::new(),
            context_used: None,
            unknown: HashSet::new(),
            offered: HashSet::new(),
            denials: HashMap::new(),
            hook_stop: None,
            failure: None,
            retry: None,
            recovered: 0,
            model_output: false,
            attempts: Attempts::default(),
            again: None,
            service_tier: None,
            steers: IndexMap::new(),
            last_steer: None,
            carried_recorded: false,
            interrupting: false,
            input,
        }
    }

    /// What the terminal event of the turn needs.
    pub fn outline(&self) -> Self {
        let input = Arc::clone(&self.input);
        let mut told = Self::new(input, &self.native, &self.native_thread, self.started_at);
        told.failure.clone_from(&self.failure);
        told.hook_stop.clone_from(&self.hook_stop);
        told.attempts = self.attempts;
        told.model_output = self.model_output;
        told.service_tier.clone_from(&self.service_tier);
        told.last_steer.clone_from(&self.last_steer);
        told
    }

    /// `resolveItemPosition`: items keep the place and time they first had.
    pub fn position(&mut self, item: &str, started_at: Timestamp) -> Position {
        if let Some(position) = self.positions.get(item) {
            return *position;
        }
        let count = i64::try_from(self.positions.len()).unwrap_or(i64::MAX);
        let position = Position {
            ordinal: self.ordinal * 100 + count + 1,
            started_at,
        };
        self.positions.insert(item.to_owned(), position);
        position
    }

    /// `turnHasRetainedBackgroundWork`.
    pub fn has_background_work(&self) -> bool {
        !self.commands.is_empty()
            || !self.captures.is_empty()
            || !self.images.running.is_empty()
            || !self.images.saved.is_empty()
            || self.tools.values().any(is_persistent)
    }

    /// Whether a finished turn has nothing more to wait for.
    pub fn is_idle(&self) -> bool {
        !self.has_background_work() && self.unknown.is_empty()
    }
}

/// `isPersistentCodexDynamicTool`: it goes on after its turn.
pub(super) fn is_persistent(item: &Value) -> bool {
    item["arguments"]["persistent"] == Value::Bool(true)
}
