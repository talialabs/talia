//! One thread: upstream's `state/orchestrationV2Projection.ts`, reduced to what is drawn.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use crate::time::{Millis, optional};
use crate::wire::{
    Attempt, ContextUsage, DeltaTarget, HistoryPage, ProviderThread, ProviderTurn, Run, TextDelta,
    ThreadItem, ThreadSnapshot, TurnItem, VisibleItem,
};

/// A thread as it is now. Everything that did not change since the last one is the same `Arc`.
#[derive(Clone, Debug)]
pub struct ThreadView {
    pub id: String,
    /// In the order of the conversation.
    pub items: Arc<[Arc<Item>]>,
    pub runs: Arc<[RunTimes]>,
    pub older: Older,
    /// False until the first snapshot is there.
    pub loaded: bool,
    /// Why there is nothing to show.
    pub problem: Option<String>,
    /// How full the agent's context is, once it has said.
    pub context: Option<ContextUsage>,
}

/// The turns before those that are loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Older {
    None,
    More,
    Loading,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunTimes {
    pub id: String,
    pub status: RunStatus,
    pub started: Option<Millis>,
    pub completed: Option<Millis>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    /// Its message waits for the turn before it.
    Held,
    Running,
    Completed,
    Interrupted,
    Failed,
    RolledBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub run: Option<String>,
    pub status: Status,
    pub started: Option<Millis>,
    pub completed: Option<Millis>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    User {
        text: String,
        attachments: usize,
    },
    /// Markdown.
    Assistant {
        text: String,
        streaming: bool,
    },
    Reasoning {
        text: String,
        streaming: bool,
    },
    /// Markdown.
    Plan {
        text: String,
        streaming: bool,
    },
    Tool(Tool),
    Todo(Vec<(String, Status)>),
    /// The user stopped the turn.
    Stopped(String),
    Error(String),
    Notice(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub kind: ToolKind,
    /// `Ran command`, `Edited`, …, or the tool's own name.
    pub title: String,
    /// The command, the file, the pattern.
    pub subject: String,
    /// What it answered, cut to [`LONGEST_OUTPUT`].
    pub output: String,
    pub lines: Option<(i64, i64)>,
    pub exit_code: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Command,
    Edit,
    Search,
    Web,
    Agent,
    Other,
}

/// A row shows the beginning of an output; keeping megabytes of it would only cost memory.
pub const LONGEST_OUTPUT: usize = 20_000;

fn cut(mut text: String) -> String {
    if text.len() > LONGEST_OUTPUT {
        text.truncate(text.floor_char_boundary(LONGEST_OUTPUT));
        text.push_str("\n…");
        text.shrink_to_fit();
    }
    text
}

fn as_text(value: Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => cut(text),
        value => {
            // Content blocks of an MCP tool, as the providers write them.
            let blocks = value.as_array().or_else(|| value["content"].as_array());
            let texts: Vec<&str> = blocks
                .into_iter()
                .flatten()
                .filter_map(|block| block["text"].as_str())
                .collect();
            cut(if texts.is_empty() {
                talia_json::stringify(&value)
            } else {
                texts.join("\n")
            })
        }
    }
}

/// The one input a person recognises a call by.
fn subject_of(input: &Value) -> String {
    const NAMES: [&str; 9] = [
        "command",
        "file_path",
        "path",
        "pattern",
        "query",
        "url",
        "prompt",
        "description",
        "task",
    ];
    let Some(fields) = input.as_object() else {
        return input.as_str().unwrap_or_default().to_owned();
    };
    let named = NAMES
        .iter()
        .filter_map(|name| fields.get(*name)?.as_str())
        .next();
    named.unwrap_or_default().to_owned()
}

impl Status {
    fn read(status: &str) -> Self {
        match status {
            "completed" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" | "interrupted" | "superseded" => Self::Cancelled,
            _ => Self::Running,
        }
    }
}

/// None for items that have no row: checkpoints, and what this client does not know.
fn kind(item: &mut TurnItem) -> Option<Kind> {
    let text = |field: &mut Option<String>| field.take().unwrap_or_default();
    let streaming = item.streaming;
    let tool = |kind, title: &str, subject, output, lines, exit_code| {
        Some(Kind::Tool(Tool {
            kind,
            title: title.to_owned(),
            subject,
            output,
            lines,
            exit_code,
        }))
    };
    match item.kind.as_str() {
        "user_message" => Some(Kind::User {
            text: text(&mut item.text),
            attachments: item.attachments.as_ref().map_or(0, Vec::len),
        }),
        "assistant_message" => Some(Kind::Assistant {
            text: text(&mut item.text),
            streaming,
        }),
        "reasoning" => Some(Kind::Reasoning {
            text: text(&mut item.text),
            streaming,
        }),
        "proposed_plan" => Some(Kind::Plan {
            text: text(&mut item.markdown),
            streaming,
        }),
        "command_execution" => tool(
            ToolKind::Command,
            "Ran command",
            as_text(item.input.take()),
            as_text(item.output.take()),
            None,
            item.exit_code,
        ),
        "file_change" => tool(
            ToolKind::Edit,
            "Edited",
            text(&mut item.file_name),
            cut(text(&mut item.diff_str)),
            Some((
                item.additions.unwrap_or_default(),
                item.deletions.unwrap_or_default(),
            )),
            None,
        ),
        "file_search" => tool(
            ToolKind::Search,
            "Searched files",
            text(&mut item.pattern),
            String::new(),
            None,
            None,
        ),
        "web_search" => tool(
            ToolKind::Web,
            "Searched the web",
            item.patterns.take().unwrap_or_default().join(", "),
            String::new(),
            None,
            None,
        ),
        "subagent" => {
            let subject = item.title.take().or_else(|| item.prompt.take());
            tool(
                ToolKind::Agent,
                "Subagent",
                subject.unwrap_or_default(),
                cut(text(&mut item.result)),
                None,
                None,
            )
        }
        "dynamic_tool" => {
            let name = item.tool_name.take().or_else(|| item.title.take());
            tool(
                ToolKind::Other,
                name.as_deref().unwrap_or("Tool"),
                subject_of(&item.input),
                as_text(item.output.take()),
                None,
                None,
            )
        }
        "todo_list" => {
            let steps = item.steps.take().unwrap_or_default().into_iter();
            let status = |status: &str| match status {
                "pending" => Status::Cancelled,
                status => Status::read(status),
            };
            Some(Kind::Todo(
                steps
                    .map(|step| (step.text, status(&step.status)))
                    .collect(),
            ))
        }
        "run_interrupt_result" => Some(Kind::Stopped(text(&mut item.message))),
        "error" => Some(Kind::Error(
            item.failure
                .take()
                .map_or_else(String::new, |it| it.message),
        )),
        "system_notice" => Some(Kind::Notice(text(&mut item.message))),
        "compaction" => Some(Kind::Notice("The context was compacted.".to_owned())),
        // Their cards are not built; the web app answers them.
        "approval_request" if item.status != "completed" => Some(Kind::Notice(format!(
            "Waits for your approval in the web app. {}",
            text(&mut item.prompt)
        ))),
        "user_input_request" if item.status != "completed" => Some(Kind::Notice(
            "Asks you something in the web app.".to_owned(),
        )),
        _ => None,
    }
}

/// An item with what decides about its place.
#[derive(Clone, Debug)]
struct Entry {
    ordinal: i64,
    /// False for a row that a fork has from its source.
    local: bool,
    wire: Wire,
    item: Option<Arc<Item>>,
}

/// What upstream's rules of visibility look at.
#[derive(Clone, Debug)]
struct Wire {
    id: String,
    kind: String,
    status: String,
    run: Option<String>,
    node: Option<String>,
    queued: bool,
}

impl Entry {
    fn new(mut item: TurnItem, local: bool) -> Self {
        let kind = kind(&mut item);
        let wire = Wire {
            id: item.id.clone(),
            kind: item.kind,
            status: item.status,
            run: item.run_id,
            node: item.node_id,
            queued: item.input_intent.as_deref() == Some("queued_turn"),
        };
        Self {
            ordinal: item.ordinal,
            local,
            item: kind.map(|kind| {
                Arc::new(Item {
                    id: item.id,
                    run: wire.run.clone(),
                    status: Status::read(&wire.status),
                    started: optional(item.started_at.as_ref()),
                    completed: optional(item.completed_at.as_ref()),
                    kind,
                })
            }),
            wire,
        }
    }
}

/// The stream does not fit what is known: the thread has to be read anew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap(pub String);

pub struct ThreadFold {
    id: String,
    sequence: Option<i64>,
    entries: Vec<Entry>,
    runs: Vec<Run>,
    attempts: Vec<Attempt>,
    agents: Vec<ProviderThread>,
    turns: Vec<ProviderTurn>,
    cursor: Option<String>,
    older: Older,
    problem: Option<String>,
}

impl ThreadFold {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            sequence: None,
            entries: Vec::new(),
            runs: Vec::new(),
            attempts: Vec::new(),
            agents: Vec::new(),
            turns: Vec::new(),
            cursor: None,
            older: Older::None,
            problem: None,
        }
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn sequence(&self) -> Option<i64> {
        self.sequence
    }

    /// The next stream starts with a snapshot.
    pub fn forget_place(&mut self) {
        self.sequence = None;
    }

    pub fn set_problem(&mut self, problem: String) {
        self.problem = Some(problem);
    }

    /// Whether the view changed.
    ///
    /// # Errors
    /// [`Gap`] when the thread has to be read anew.
    pub fn apply(&mut self, item: ThreadItem) -> Result<bool, Gap> {
        match item {
            ThreadItem::Snapshot(snapshot) => {
                self.restore(*snapshot);
                Ok(true)
            }
            ThreadItem::Event { sequence, event } => {
                if !self.is_new(sequence) {
                    return Ok(false);
                }
                self.event(&event.kind, event.payload)
            }
            ThreadItem::TextDelta(delta) => {
                if !self.is_new(delta.sequence) {
                    return Ok(false);
                }
                self.text(&delta)
            }
            ThreadItem::Synchronized | ThreadItem::Other => Ok(false),
        }
    }

    fn is_new(&mut self, sequence: i64) -> bool {
        let new = self.sequence.is_some_and(|known| sequence > known);
        if new {
            self.sequence = Some(sequence);
        }
        new
    }

    fn restore(&mut self, snapshot: ThreadSnapshot) {
        let ThreadSnapshot {
            snapshot_sequence,
            projection,
            history_cursor,
            has_more_history,
        } = snapshot;
        self.sequence = Some(snapshot_sequence);
        self.problem = None;
        self.runs = projection.runs;
        self.attempts = projection.attempts;
        self.agents = projection.provider_threads;
        self.turns = projection.provider_turns;
        self.entries = projection
            .visible_turn_items
            .into_iter()
            .map(visible)
            .collect();
        // Those that are not visible now can become so, such as a queued message.
        for item in projection.turn_items {
            if !self.entries.iter().any(|entry| entry.wire.id == item.id) {
                self.insert(Entry::new(item, true));
            }
        }
        self.cursor = history_cursor.filter(|_| has_more_history == Some(true));
        self.older = if self.cursor.is_some() {
            Older::More
        } else {
            Older::None
        };
    }

    fn insert(&mut self, entry: Entry) {
        let later = |other: &Entry| {
            other.local && (other.ordinal, &other.wire.id) > (entry.ordinal, &entry.wire.id)
        };
        // New items come last, so look from the end.
        let mut index = self.entries.len();
        for (at, other) in self.entries.iter().enumerate().rev() {
            if later(other) {
                index = at;
            } else if other.local {
                break;
            }
        }
        self.entries.insert(index, entry);
    }

    fn event(&mut self, kind: &str, payload: Value) -> Result<bool, Gap> {
        fn read<T: for<'a> Deserialize<'a>>(payload: Value) -> Result<T, Gap> {
            serde_json::from_value(payload).map_err(|error| Gap(error.to_string()))
        }
        match kind {
            "turn-item.updated" => {
                let item = read::<TurnItem>(payload)?;
                let known = self
                    .entries
                    .iter()
                    .rposition(|entry| entry.wire.id == item.id);
                let entry = Entry::new(item, true);
                match known {
                    Some(index)
                        if self.entries[index].local
                            && self.entries[index].ordinal == entry.ordinal =>
                    {
                        self.entries[index] = entry;
                    }
                    Some(index) => {
                        self.entries.remove(index);
                        self.insert(entry);
                    }
                    None if self.is_unloaded(&entry) => return Ok(false),
                    None => self.insert(entry),
                }
                Ok(true)
            }
            "run.created" | "run.updated" => {
                let run = read::<Run>(payload)?;
                match self.runs.iter().rposition(|old| old.id == run.id) {
                    Some(index) => self.runs[index] = run,
                    None => self.runs.push(run),
                }
                Ok(true)
            }
            "provider-thread.updated" => {
                let agent = read::<ProviderThread>(payload)?;
                match self.agents.iter().position(|old| old.id == agent.id) {
                    Some(index) => self.agents[index] = agent,
                    None => self.agents.push(agent),
                }
                Ok(true)
            }
            "provider-turn.updated" => {
                let turn = read::<ProviderTurn>(payload)?;
                match self.turns.iter().rposition(|old| old.id == turn.id) {
                    Some(index) => self.turns[index] = turn,
                    None => self.turns.push(turn),
                }
                Ok(true)
            }
            "run-attempt.created" | "run-attempt.updated" => {
                let attempt = read::<Attempt>(payload)?;
                match self.attempts.iter().rposition(|old| old.id == attempt.id) {
                    Some(index) => self.attempts[index] = attempt,
                    None => self.attempts.push(attempt),
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// An update of a row on a page that is not loaded (upstream's
    /// `shouldDropMissingPartialTurnItem`).
    fn is_unloaded(&self, entry: &Entry) -> bool {
        let unfinished = |id: &String| {
            let run = self.runs.iter().rfind(|run| run.id == *id);
            run.is_some_and(|run| matches!(run_status(run), RunStatus::Held | RunStatus::Running))
        };
        let oldest = self.entries.iter().filter(|entry| entry.local);
        let oldest = oldest.map(|entry| entry.ordinal).min();
        self.cursor.is_some()
            && !entry.wire.run.as_ref().is_some_and(unfinished)
            && oldest.is_some_and(|oldest| entry.ordinal < oldest)
    }

    fn text(&mut self, delta: &TextDelta) -> Result<bool, Gap> {
        let misfit = || Gap(format!("text that does not fit item {}", delta.id));
        let item = match delta.target {
            DeltaTarget::TurnItem => &delta.id,
            // Messages and plans are drawn from their items.
            DeltaTarget::Message | DeltaTarget::Plan => match &delta.mirror_item_id {
                Some(item) => item,
                None => return Ok(false),
            },
        };
        let entry = self
            .entries
            .iter_mut()
            .rfind(|entry| entry.wire.id == *item)
            .ok_or_else(|| Gap("text for an unknown item".to_owned()))?;
        let item = Arc::make_mut({ entry.item.as_mut() }.ok_or_else(misfit)?);
        let (Kind::Assistant { text, streaming }
        | Kind::Reasoning { text, streaming }
        | Kind::Plan { text, streaming }) = &mut item.kind
        else {
            return Err(misfit());
        };
        let known = if text.is_ascii() {
            text.len()
        } else {
            text.encode_utf16().count()
        };
        if !*streaming || known != delta.offset {
            return Err(misfit());
        }
        text.push_str(&delta.chunk);
        if delta.done {
            *streaming = false;
            item.status = Status::Done;
            "completed".clone_into(&mut entry.wire.status);
        }
        Ok(true)
    }

    /// The cursor to ask for older rows with. None when there are none, or they are under way.
    pub fn load_older(&mut self) -> Option<String> {
        if !matches!(self.older, Older::More | Older::Failed) {
            return None;
        }
        self.older = Older::Loading;
        self.cursor.clone()
    }

    pub fn older_failed(&mut self) {
        self.older = Older::Failed;
    }

    /// Puts a page before the rows that are there. `cursor` is what it was asked with: after a new
    /// snapshot the page does not belong here any more.
    pub fn add_older(&mut self, cursor: &str, page: HistoryPage) -> bool {
        if self.cursor.as_deref() != Some(cursor) {
            return false;
        }
        let mut older: Vec<Entry> = page.items.into_iter().map(visible).collect();
        older.retain(|new| !self.entries.iter().any(|old| old.wire.id == new.wire.id));
        older.append(&mut self.entries);
        self.entries = older;
        self.cursor = page.next_cursor.filter(|_| page.has_more_history);
        self.older = if self.cursor.is_some() {
            Older::More
        } else {
            Older::None
        };
        true
    }

    /// Upstream's `shared/orchestrationV2Timeline.ts`.
    fn is_visible(&self, entry: &Entry) -> bool {
        if !entry.local {
            return true;
        }
        let Some(run_id) = &entry.wire.run else {
            return true;
        };
        let run = self.runs.iter().rfind(|run| run.id == *run_id);
        match run.map(run_status) {
            Some(RunStatus::RolledBack) => return false,
            Some(RunStatus::Held) if entry.wire.queued => return false,
            _ => {}
        }
        if entry.wire.kind != "run_interrupt_result" {
            return true;
        }
        // A word in between ends an attempt too; only a stop that was asked for is shown.
        let superseded = self.attempts.iter().any(|attempt| {
            attempt.run_id == *run_id
                && Some(&attempt.root_node_id) == entry.wire.node.as_ref()
                && attempt.status == "superseded"
        });
        !superseded
            || self.entries.iter().any(|other| {
                other.wire.kind == "run_interrupt_request"
                    && other.wire.status != "cancelled"
                    && other.wire.run.as_ref() == Some(run_id)
            })
    }

    #[must_use]
    pub fn view(&self) -> ThreadView {
        let items = self.entries.iter().filter_map(|entry| {
            let item = entry.item.as_ref()?;
            self.is_visible(entry).then(|| Arc::clone(item))
        });
        ThreadView {
            id: self.id.clone(),
            items: items.collect(),
            runs: self.runs.iter().map(run_times).collect(),
            older: self.older,
            loaded: self.sequence.is_some() || !self.entries.is_empty(),
            problem: self.problem.clone(),
            context: self.context(),
        }
    }

    /// What the newest turn says about the context (`latestProviderTurnTokenUsage`), else what the
    /// newest agent says of itself. A thread can have had several agents.
    fn context(&self) -> Option<ContextUsage> {
        { self.turns.iter() }
            .filter_map(|turn| turn.token_usage.as_ref())
            .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
            .map(|usage| usage.context)
            .or_else(|| {
                { self.agents.iter() }
                    .filter(|agent| agent.context_usage.is_some())
                    .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
                    .and_then(|agent| agent.context_usage)
            })
    }
}

fn visible(row: VisibleItem) -> Entry {
    let local = row.visibility == "local";
    Entry::new(row.item, local)
}

fn run_status(run: &Run) -> RunStatus {
    match run.status.as_str() {
        "queued" => RunStatus::Held,
        "cancelled" if run.started_at.is_none() => RunStatus::Held,
        "preparing" | "starting" | "running" | "waiting" => RunStatus::Running,
        "interrupted" | "cancelled" => RunStatus::Interrupted,
        "failed" => RunStatus::Failed,
        "rolled_back" => RunStatus::RolledBack,
        _ => RunStatus::Completed,
    }
}

fn run_times(run: &Run) -> RunTimes {
    RunTimes {
        id: run.id.clone(),
        status: run_status(run),
        started: optional(run.started_at.as_ref()).or(optional(run.requested_at.as_ref())),
        completed: optional(run.completed_at.as_ref()),
    }
}

#[cfg(test)]
mod tests;
