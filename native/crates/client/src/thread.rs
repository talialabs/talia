//! One thread: upstream's `state/orchestrationV2Projection.ts`, reduced to what is drawn.

pub mod agent;
pub mod agent_model;
mod continuation;
mod latest;
mod limit;
pub mod panel;
pub mod task_line;

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

pub use self::continuation::Continuation;

use self::agent::Agent;
use crate::background::{self, Piece, RunState, Wake, Work};
use crate::changes::{self, Checkpoint};
use crate::context_handoff;
use crate::details_card::tasks;
use crate::events::{self, Author, Failure};
use crate::forks;
use crate::forks::lineage;
use crate::guest_share::Share;
use crate::mcp_sign_in;
use crate::other_tools;
use crate::output::called_with;
use crate::own_words;
use crate::pictures;
use crate::requests::{Approval, Asked, Decision, File, Reply, Waiting, given};
use crate::rewind::{self, Facts, Mark, Scope, ThreadRecord};
use crate::secret;
use crate::time::{Millis, optional};
use crate::timeline::Stamp;
use crate::tool_sentences;
use crate::turns::banners::{self, Interrupt, RunStop};
use crate::turns::compact;
use crate::turns::resume;
use crate::unloaded::Unloaded;
use crate::wire::{
    Attempt, ContextUsage, DeltaTarget, FileOperation, ForkSource, HistoryPage, Node,
    ProviderThread, ProviderTurn, Run, RuntimeRequest, Sent, TextDelta, ThreadItem, ThreadSnapshot,
    TurnItem, VisibleItem,
};
use crate::workflows::tool::Workflow;
use crate::{handoff_request, link_request};

/// What is said in place of a thread that the server no longer has.
pub const GONE: &str = "This thread is no longer available.";

/// How large the pictures are that an answer names, by [`pictures::size_key`].
pub type Sizes = Arc<HashMap<String, (u32, u32)>>;

/// A thread as it is now. Everything that did not change since the last one is the same `Arc`.
#[derive(Clone, Debug)]
pub struct ThreadView {
    pub id: String,
    /// In the order of the conversation.
    pub items: Arc<[Arc<Item>]>,
    pub runs: Arc<[RunTimes]>,
    pub older: Older,
    /// Why they did not come, also while they are asked for again.
    pub older_why: Option<Arc<Unloaded>>,
    /// False until the first snapshot is there.
    pub loaded: bool,
    /// The server has not yet said that this copy has everything.
    pub behind: bool,
    /// It is this computer's copy still. For a moment that is not [`Self::behind`]: before the server is asked.
    pub copied: bool,
    /// Why there is nothing to show.
    pub problem: Option<String>,
    /// The server has said that the thread was archived or deleted.
    pub put_away: bool,
    /// Messages that wait for the running turn to end, the next first.
    pub queued: Arc<[Queued]>,
    /// How full the agent's context is, once it has said.
    pub context: Option<ContextUsage>,
    /// The workflows the agent runs itself, in the order they started.
    pub workflows: Arc<[Arc<Workflow>]>,
    /// What the server records of each subagent the thread has started.
    pub subagents: Arc<[Arc<agent::Record>]>,
    /// What the turns changed.
    pub turns: Arc<[changes::Turn]>,
    /// What editing an earlier message looks at.
    pub rewind: Arc<Facts>,
    /// What can still run after its turn. [`Work::derive`] makes the list of it.
    pub work: Arc<Work>,
    /// What a fork from an answer needs to know beside it. See [`crate::forks::point`].
    pub origins: Arc<forks::Origins>,
    /// The Stop the provider has not finished yet.
    pub stop: Option<RunStop>,
    /// What "Resume" does, while the thread offers it.
    pub continuation: Option<Continuation>,
    /// The steps of the agent's latest task list, where it wrote one.
    pub tasks: Option<Arc<[tasks::Step]>>,
    /// The line of the task list over the message field, when it has one.
    pub task_line: Option<task_line::TaskLine>,
    /// What deciding whether to offer a compaction looks at.
    pub resume: resume::Facts,
    /// When each item was made and ended, for how long its turn took.
    pub stamps: Arc<crate::timeline::Stamps>,
    /// How large the pictures are that an answer names, by the answer.
    pub sizes: Arc<HashMap<String, Sizes>>,
    /// Of a subagent that its provider's program runs, which has no turns: how it does.
    pub alone: Option<agent::Alone>,
    /// The guest's link, from when it is made until somebody ends it.
    pub shared: Option<Share>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queued {
    pub run: String,
    /// The id of the message that waits.
    pub message: String,
    pub text: String,
    /// What it carries, as the server stores it.
    pub attachments: Vec<Value>,
    /// A guest's message the owner can take away, not rewrite.
    pub editable: bool,
    /// It waits for the user since a turn was stopped, and does not follow on the next one.
    pub held: bool,
    /// It is to go into the turn that is at work, and does not wait for the end of that.
    pub joins: Option<Joins>,
}

impl Queued {
    /// Whether it is a command, which the server runs as a turn of its own (`isSlashCommand`).
    #[must_use]
    pub fn is_command(&self) -> bool {
        let Some(rest) = self.text.trim().strip_prefix('/') else {
            return false;
        };
        let name = rest.split(char::is_whitespace).next().unwrap_or_default();
        let fits = |one: char| one.is_ascii_alphanumeric() || matches!(one, '_' | ':' | '-');
        self.attachments.is_empty() && !name.is_empty() && name.chars().all(fits)
    }
}

/// When a message goes into the turn that it was sent to before that was ready for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joins {
    /// Once the agent has begun the turn.
    Later,
    /// The agent is at the turn: at once, unless the message cannot go into one.
    Now,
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
    /// A stop was asked for in the run, or landed in it (`interruptedRunIds`), whatever became of
    /// the run: that of a stopped subagent stands in a turn that goes on to its end.
    pub stop_asked: bool,
    /// The thread stands at a usage limit with this run (`usageLimitRunId`): the rows that said so
    /// are left out, so the run has to say it.
    pub limited: bool,
    /// Its workspace could not be prepared, or was stopped while it was, and that can be tried
    /// again.
    pub retry_preparation: bool,
    /// The provider's turn is over while the run still settles (`turnEnded`).
    pub ended: bool,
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

/// How a message reached a turn that was already running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Steer {
    /// Sent into it.
    Sent,
    /// Queued first, then sent into it.
    Promoted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Done,
    Failed,
    Cancelled,
}

/// How a message that did not come to its end ended, in the words of the web's rows
/// (`UserMessageProjectedStatus`, `AssistantStatusNote`). A superseded one says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Failed,
    Interrupted,
    Cancelled,
}

impl Ending {
    fn read(status: &str) -> Option<Self> {
        match status {
            "failed" => Some(Self::Failed),
            "interrupted" => Some(Self::Interrupted),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Failed => "Failed",
            Self::Interrupted => "Interrupted",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub run: Option<String>,
    pub status: Status,
    /// Set where it was cut off.
    pub ending: Option<Ending>,
    pub started: Option<Millis>,
    pub completed: Option<Millis>,
    pub kind: Kind,
    /// Of a user's or the agent's message.
    pub message: Option<String>,
}

impl Item {
    /// What a quote names it by. A text sent with `send_to_user` has no message of its own.
    #[must_use]
    pub fn quoted_as(&self) -> Option<&str> {
        match self.kind {
            Kind::SentMessage(_) => Some(&self.id),
            _ => self.message.as_deref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// The app of an MCP server that a call shows, after the call's own row.
    App(Box<crate::mcp_frame::Shown>),
    User {
        /// Set on a message sent into a running turn.
        steer: Option<Steer>,
        text: String,
        /// Its pictures and files, as the server stores them.
        attachments: Vec<Value>,
        /// As the server stores it, `null` for a message without one.
        context: Value,
        /// It is a failed run's message sent again, which the conversation does not show twice.
        retried: bool,
        author: Author,
        /// The agent started anew with it.
        fresh: bool,
        /// Whether it is a workflow's script, where the server says.
        script: Option<bool>,
        /// It went to another model or effort than the message before it.
        switch: Option<Box<crate::wire::ModelSwitch>>,
    },
    /// Markdown.
    Assistant {
        text: String,
        streaming: bool,
    },
    Reasoning {
        text: String,
        streaming: bool,
        /// The server sent only its beginning, and the rest is to be asked for.
        cut: bool,
    },
    /// Markdown.
    Plan {
        text: String,
        streaming: bool,
    },
    Tool(Tool),
    /// A subagent the agent started.
    Agent(Box<Agent>),
    Approval(Approval),
    Question(Asked),
    /// The agent asks for a secret.
    Secret(Box<secret::Request>),
    /// A server the agent needs a sign-in for.
    McpSignIn(Box<mcp_sign_in::Asked>),
    /// The agent asks to move its thread to another machine.
    Handoff(Box<handoff_request::Asked>),
    /// The work went on from a summary, with another agent or another model.
    ContextHandoff(Box<context_handoff::Line>),
    /// The agent asks for a link to another machine.
    Link(Box<link_request::Asked>),
    Todo(Vec<(String, Status)>),
    /// The user stopped the turn.
    Stopped(String),
    Error(Failure),
    Notice {
        words: String,
        /// It only tells; it warns of nothing.
        info: bool,
        /// How often the turn said it.
        count: u32,
        /// Its heading, when it has one that says more than the words.
        title: Option<String>,
        /// It says that a server needs a sign-in: it stays in its place, where one can answer.
        sign_in: bool,
        /// That sign-in, where this client can begin it.
        asks: Option<Box<mcp_sign_in::Asked>>,
    },
    /// A thread the agent made.
    Created {
        thread: String,
        title: Option<String>,
    },
    /// Something this client has no screen for: a card, or a kind it does not know. The agent may
    /// wait for it while the item runs.
    Unshown,
    /// A page the agent showed with `html_render`.
    Page(Box<crate::html::Page>),
    /// A widget for a phone's home screen that the agent saved.
    HomeWidget,
    /// Markdown the agent sent with `send_to_user`: its own words, and never a turn's answer.
    SentMessage(String),
    Wake(Wake),
    /// The context was compacted, or could not be.
    Compaction {
        /// What stands on its line.
        words: String,
        /// The provider's reason, when it failed and gave one.
        failure: Option<String>,
        /// It is under way: the working line says so, and no line of its own shows yet.
        running: bool,
        /// Under way, and nobody's message waits for it: its line shows, and no working line.
        ahead: bool,
    },
    /// Where a fork was made: the other thread, and whether this one comes from it.
    Fork {
        thread: String,
        from: bool,
    },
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
    /// What it was called with, for a tool the app knows nothing about.
    pub args: Vec<(String, String)>,
    /// The server left something out that an open row asks for.
    pub omitted: bool,
    /// What the agent says a command does. See [`crate::titles`].
    pub description: String,
    /// The user refused the call.
    pub declined: bool,
    /// How many pictures its answer holds, as far as the answer is here.
    pub pictures: usize,
    /// The picture file it looked at.
    pub viewed: Option<String>,
    /// Of a file change that says more than the one file: see [`crate::work::changed`].
    pub changes: Vec<FileOperation>,
    /// Of a search of the web.
    pub found: Vec<Found>,
    /// Of a tool of the server itself: see [`crate::tool_sentences`].
    pub own: Option<Box<crate::tool_sentences::Call>>,
    /// Of a tool of another server: see [`crate::other_tools`].
    pub other: Option<Box<crate::other_tools::Another>>,
}

/// One thing a search of the web found, or the page a fetch asked for: then the snippet is what it
/// answered, or why it failed. What was not said is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

impl Found {
    fn read(results: &Value) -> Vec<Self> {
        let words = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
        let all = results.as_array().into_iter().flatten();
        all.map(|one| Self {
            title: words(&one["title"]),
            url: words(&one["url"]),
            snippet: cut(words(&one["snippet"])),
        })
        .collect()
    }

    /// What it is called where it is a line.
    #[must_use]
    pub fn name(&self) -> &str {
        match (&*self.title, &*self.url) {
            ("", "") => "Search result",
            ("", url) => url,
            (title, _) => title,
        }
    }
}

/// Why a search of files failed: it stands as the one thing it found (`fileSearchFailureText`).
fn search_failure(status: &str, results: &Value) -> Option<String> {
    let [only] = results.as_array()?.as_slice() else {
        return None;
    };
    if status != "failed" || !only["line"].is_null() || !only["column"].is_null() {
        return None;
    }
    let said = only["preview"].as_str()?.trim();
    let error: Option<serde_json::Map<String, Value>> = serde_json::from_str(said).ok();
    let message = error.filter(|error| error.len() == 1);
    let message = message
        .as_ref()
        .and_then(|error| error.get("message")?.as_str());
    let words = message.map(str::trim).filter(|message| !message.is_empty());
    Some(words.unwrap_or(said).to_owned()).filter(|words| !words.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Command,
    Edit,
    Search,
    Web,
    Other,
}

/// A row shows the beginning of an output; keeping megabytes of it would only cost memory.
pub const LONGEST_OUTPUT: usize = 20_000;

impl ThreadView {
    /// How large the picture is that the answer `item` names by `source`, where the server says it.
    #[must_use]
    pub fn picture_size(&self, item: &str, source: &str) -> Option<(u32, u32)> {
        let told = self.sizes.get(item)?;
        told.get(&pictures::size_key(source)).copied()
    }

    /// The server has no such thread: there is nothing to read here and nobody to write to.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        !self.loaded && self.problem.as_deref() == Some(GONE)
    }
}

/// Whether a text ends here because no more of it is kept.
#[must_use]
pub fn cut_short(text: &str) -> bool {
    text.len() > LONGEST_OUTPUT && text.ends_with("\n…")
}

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

/// None for items that have no row, all of which ask the user nothing.
fn kind(item: &mut TurnItem, local: bool) -> Option<Kind> {
    let text = |field: &mut Option<String>| field.take().unwrap_or_default();
    let streaming = item.streaming;
    let omitted = item.output_omitted == Some(true) || item.result_omitted == Some(true);
    let declined = item.tool_non_execution_kind.as_deref() == Some("declined");
    // A search is told by the words its provider gave it.
    let words = match item.kind.as_str() {
        "file_search" | "web_search" => item.title.take(),
        _ => item.description.take(),
    };
    let description = words.unwrap_or_default();
    let description = description.trim().to_owned();
    let tool = |kind, title: &str, subject, output, lines, exit_code| {
        Some(Kind::Tool(Tool {
            kind,
            title: title.to_owned(),
            subject,
            output,
            lines,
            exit_code,
            args: Vec::new(),
            omitted,
            description: description.clone(),
            declined,
            pictures: 0,
            viewed: None,
            changes: Vec::new(),
            found: Vec::new(),
            own: None,
            other: None,
        }))
    };
    match item.kind.as_str() {
        "user_message" => {
            let (author, shown) = events::author(item);
            Some(Kind::User {
                steer: match item.input_intent.as_deref() {
                    Some("steer") => Some(Steer::Sent),
                    Some("promoted_queued_to_steer") => Some(Steer::Promoted),
                    _ => None,
                },
                text: shown.unwrap_or_else(|| text(&mut item.text)),
                attachments: item.attachments.take().unwrap_or_default(),
                context: item.context.take(),
                retried: item.retry_of_run_id.is_some(),
                author,
                fresh: item.fresh_context == Some(true),
                script: item.workflow_script,
                switch: item.model_switch.take().map(Box::new),
            })
        }
        "assistant_message" => Some(Kind::Assistant {
            text: text(&mut item.text),
            streaming,
        }),
        "reasoning" => Some(Kind::Reasoning {
            text: text(&mut item.text),
            streaming,
            cut: item.text_omitted == Some(true),
        }),
        "proposed_plan" => Some(Kind::Plan {
            text: text(&mut item.markdown),
            streaming,
        }),
        "command_execution" => tool(
            ToolKind::Command,
            "Ran command",
            match item.input.take() {
                Value::String(command) => cut(background::command_text(&command)),
                input => as_text(input),
            },
            as_text(item.output.take()),
            None,
            item.exit_code,
        ),
        "file_change" => {
            let changes = item.changes.take().unwrap_or_default();
            let mut edit = tool(
                ToolKind::Edit,
                "Edited",
                text(&mut item.file_name),
                cut(text(&mut item.diff_str)),
                (item.additions.is_some() || item.deletions.is_some()).then(|| {
                    (
                        item.additions.unwrap_or_default(),
                        item.deletions.unwrap_or_default(),
                    )
                }),
                None,
            );
            if let Some(Kind::Tool(tool)) = &mut edit {
                tool.changes = changes;
            }
            edit
        }
        "file_search" => tool(
            ToolKind::Search,
            "Searched files",
            text(&mut item.pattern),
            search_failure(&item.status, &item.results).map_or_else(String::new, cut),
            None,
            None,
        ),
        "web_search" => {
            let patterns = item.patterns.take().unwrap_or_default().join(", ");
            let title = "Searched the web";
            let mut search = tool(ToolKind::Web, title, patterns, String::new(), None, None);
            if let Some(Kind::Tool(tool)) = &mut search {
                tool.found = Found::read(&item.results);
            }
            search
        }
        "subagent" => Some(Kind::Agent(Box::new(Agent {
            id: text(&mut item.subagent_id),
            app_owned: item.origin.as_deref() == Some("app_owned"),
            thread: item.child_thread_id.take(),
            title: agent::title(
                item.title
                    .as_deref()
                    .filter(|one| !one.is_empty())
                    .unwrap_or("Subagent"),
            ),
            result: agent::head(&text(&mut item.result)),
            progress: agent::head(&text(&mut item.progress)),
            instance: text(&mut item.provider_instance_id),
            driver: text(&mut item.driver),
            model: String::new(),
            selection: None,
            turn: item.provider_turn_id.clone(),
            state: agent::State::read(&item.status),
            interrupted: item.status == "interrupted",
            stop: None,
            remote: item.remote_child.take(),
        }))),
        "dynamic_tool" => {
            let name = item.tool_name.take().or_else(|| item.title.clone());
            let shows = |name: &str| {
                let thread = item.thread_id.as_str();
                crate::html::of(name, &item.output, &item.status, thread)
            };
            if let Some(page) = name.as_deref().and_then(shows) {
                return Some(Kind::Page(Box::new(page)));
            }
            let saved =
                |name: &str| crate::html::saved_home_widget(name, &item.output, &item.status);
            if name.as_deref().is_some_and(saved) {
                return Some(Kind::HomeWidget);
            }
            let sent = |name: &str| crate::sent_message::of(name, &item.output, &item.status);
            if let Some(text) = name.as_deref().and_then(sent) {
                return Some(Kind::SentMessage(text));
            }
            let viewed = item.viewed_image_path.take();
            let viewed = viewed.as_deref().and_then(pictures::viewed_path);
            // A file that was looked at is shown itself, not the copy in the answer.
            let pictures = match viewed {
                Some(_) => 0,
                None => pictures::output_images(&item.output),
            };
            let named = name.as_deref().filter(|name| !name.is_empty());
            let named = named.or(item.title.as_deref());
            let skill = named.and_then(|name| other_tools::skill(name, &item.input));
            let own = named.and_then(|name| {
                let status = item.status.as_str();
                tool_sentences::read(name, status, declined, &item.input, &item.output)
            });
            let other = named
                .filter(|_| own.is_none())
                .and_then(|name| other_tools::read(name, item.title.as_deref(), &item.tool_source));
            let other = match skill {
                Some((skill, _)) => Some(Box::new(other_tools::Another {
                    heading: Some(format!("Skill: {skill}")),
                    source: other.and_then(|other| other.source),
                })),
                None => other,
            };
            let args = called_with(named, &item.input);
            Some(Kind::Tool(Tool {
                own,
                other,
                pictures,
                viewed: viewed.map(str::to_owned),
                kind: ToolKind::Other,
                title: name.unwrap_or_else(|| "Tool".to_owned()),
                subject: subject_of(&item.input),
                output: as_text(if pictures > 0 {
                    pictures::without_images(&item.output)
                } else {
                    item.output.take()
                }),
                lines: None,
                exit_code: None,
                args,
                // A long input is sent as a summary of it.
                omitted: omitted || item.input.get("truncated").is_some(),
                description: String::new(),
                declined,
                changes: Vec::new(),
                found: Vec::new(),
            }))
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
        "error" => Some(Kind::Error(Failure::of(
            item.title.as_deref(),
            &item.status,
            &item.failure,
            &item.retry,
        ))),
        "system_notice" => Some(match mcp_sign_in::read(item) {
            Some((asked, true)) => Kind::McpSignIn(Box::new(asked)),
            asked => {
                let server = item.mcp_sign_in["server"].as_str();
                let words = events::notice_words(&text(&mut item.message), server);
                let title = item.title.take().map(|title| title.trim().to_owned());
                Kind::Notice {
                    title: title.filter(|title| !title.is_empty() && *title != words.trim()),
                    sign_in: server.is_some(),
                    asks: asked.map(|(asked, _)| Box::new(asked)),
                    info: item.level.as_deref() == Some("info"),
                    words,
                    count: 1,
                }
            }
        }),
        "thread_created" => Some(Kind::Created {
            thread: item.target_thread_id.take()?,
            title: item.title.take().filter(|title| !title.is_empty()),
        }),
        // Upstream's `V2LifecycleRow`: a turn of another thread began this one, or else this is
        // the thread a fork of the agent's conversation went to.
        "fork" => {
            let source = item.source.take()?;
            let from = source.kind == "run";
            let other = if from {
                Some(source.thread_id)
            } else {
                item.target_thread_id.take()
            };
            Some(Kind::Fork {
                thread: other?,
                from,
            })
        }
        "compaction" => {
            let summary = item.summary.take().map(|words| words.trim().to_owned());
            let failed = item.status == "failed";
            Some(Kind::Compaction {
                words: compact::words(
                    &item.status,
                    item.before_token_count,
                    item.after_token_count,
                ),
                failure: summary.filter(|words| failed && !words.is_empty()),
                running: compact::is_active(&item.status),
                ahead: false,
            })
        }
        "notification" => {
            let source = item.source.as_ref();
            let mut wake = Wake::of(
                source.map_or("", |source| &source.work),
                item.outcome.as_str().unwrap_or_default(),
                item.summary.as_deref().unwrap_or_default(),
                item.detail.as_str(),
            );
            let subagent = |source: &&ForkSource| {
                matches!(source.work.as_str(), "subagent" | "delegated_task")
            };
            if let Some(source) = source.filter(subagent) {
                wake.child.clone_from(&source.child_thread_id);
                wake.tasks = (source.work == "delegated_task").then(|| source.task_ids.clone());
            }
            Some(Kind::Wake(wake))
        }
        "approval_request" => Some(Kind::Approval(Approval {
            request: text(&mut item.request_id),
            what: text(&mut item.request_kind),
            // Whole: it is what a person approves.
            prompt: text(&mut item.prompt),
            reason: text(&mut item.reason),
            app: text(&mut item.app_name),
            still_asks: item.full_access_override.take(),
            options: item.options.take(),
            files: Vec::new(),
            waiting: Waiting::default(),
        })),
        "user_input_request" => {
            let questions = item.questions.take().unwrap_or_default();
            Some(Kind::Question(Asked {
                request: text(&mut item.request_id),
                given: given(&questions, &item.question_answer),
                files: crate::requests::files(&item.question_answer),
                questions,
                message: item.response_mode.as_deref() == Some("message"),
                waiting: Waiting::default(),
            }))
        }
        "handoff" => Some(Kind::ContextHandoff(Box::new(context_handoff::of(item)))),
        "checkpoint" | "run_interrupt_request" => None,
        "secret_request" => Some(match secret::read(item, local) {
            Some(asked) => Kind::Secret(Box::new(asked)),
            None => Kind::Unshown,
        }),
        "handoff_request" => Some(match handoff_request::read(item, local) {
            Some(asked) => Kind::Handoff(Box::new(asked)),
            None => Kind::Unshown,
        }),
        "link_request" => Some(match link_request::read(item, local) {
            Some(asked) => Kind::Link(Box::new(asked)),
            None => Kind::Unshown,
        }),
        // A kind that is newer than this app, or a status of a card that is.
        _ => Some(Kind::Unshown),
    }
}

/// The preparation of a run's workspace, which the web app gives no row: the command that ran it,
/// however it ended, and what a stop of it took back (`turnItemIsWorkspacePreparation`). A failure
/// of it stays, with its Retry. Upstream shows one with `deferredWork`, which is never asked for.
fn preparation_step(item: &TurnItem) -> bool {
    match (item.kind.as_str(), item.status.as_str()) {
        ("command_execution", _) => item.input == "Preparing workspace",
        ("run_interrupt_request" | "run_interrupt_result", "cancelled") => true,
        ("error", "cancelled") => item.failure["code"] == "workspace_preparation_failed",
        _ => false,
    }
}

/// An item with what decides about its place.
#[derive(Clone, Debug)]
struct Entry {
    ordinal: i64,
    /// False for a row that a fork has from its source.
    local: bool,
    /// The thread such a row is of.
    source: Option<String>,
    wire: Wire,
    /// Its id and times, for [`ThreadView::stamps`].
    stamp: (Arc<str>, Stamp),
    item: Option<Arc<Item>>,
    /// The app the call shows, as an item of its own.
    app: Option<Arc<Item>>,
    /// Of an item that can go on after its turn.
    piece: Option<Arc<Piece>>,
    /// Of a task list.
    list: Option<Arc<task_line::List>>,
    /// It says that a usage limit stopped its turn.
    limit: bool,
}

/// An item that says the preparation of a run's workspace stopped, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Preparation {
    Failed,
    Interrupted,
}

impl Preparation {
    fn of(item: &TurnItem) -> Option<Self> {
        match (item.kind.as_str(), item.status.as_str()) {
            ("error", "failed") if item.failure["code"] == "workspace_preparation_failed" => {
                Some(Self::Failed)
            }
            ("command_execution", "interrupted") if item.input == "Preparing workspace" => {
                Some(Self::Interrupted)
            }
            _ => None,
        }
    }
}

/// What upstream's rules of visibility look at.
#[derive(Clone, Debug)]
struct Wire {
    id: String,
    kind: String,
    status: String,
    run: Option<String>,
    node: Option<String>,
    /// The provider's turn it came in.
    turn: Option<String>,
    /// It is part of another item.
    parented: bool,
    /// Of a failed turn's error.
    refusal: Option<Box<limit::Refusal>>,
    queued: bool,
    preparation: Option<Preparation>,
    /// The message began its turn.
    starts: bool,
    /// The agent's thread that wrote it.
    agent: Option<String>,
    /// The provider's own item, which an approval and its file changes share.
    native: Option<Native>,
    /// What a file change changes.
    files: Vec<File>,
    /// Of a request to stop: when it was asked, and whether it went unanswered.
    asked: Option<Millis>,
    /// Of an answer, where the server says any.
    sizes: Option<Sizes>,
    /// Only the beginning of the text is here.
    text_omitted: bool,
    unresponsive: bool,
    /// The message is a `/compact` and nothing else.
    compacts: bool,
    /// Of one that was sent by itself.
    idle: Option<resume::Reason>,
    /// Of a compaction that finished.
    compacted: Option<resume::Compacted>,
}

#[derive(Clone, Debug, PartialEq)]
struct Native {
    driver: String,
    id: String,
    turn: Option<String>,
    thread: Option<String>,
}

impl Native {
    fn of(item: &TurnItem) -> Option<Self> {
        let reference = item.native_item_ref.as_ref()?;
        Some(Self {
            driver: reference.driver.clone(),
            id: reference.native_id.clone()?,
            turn: item.provider_turn_id.clone(),
            thread: item.provider_thread_id.clone(),
        })
    }
}

fn files(item: &TurnItem) -> Vec<File> {
    if item.kind != "file_change" {
        return Vec::new();
    }
    let file = |path: &str, operation: &Option<String>| File {
        item: item.id.clone(),
        path: path.to_owned(),
        operation: operation.clone().unwrap_or_default(),
        added: None,
        removed: None,
    };
    match &item.changes {
        Some(changes) if changes.len() > 1 => changes
            .iter()
            .map(|change| file(&change.path, &change.operation))
            .collect(),
        _ => vec![File {
            added: item.additions,
            removed: item.deletions,
            ..file(
                item.file_name.as_deref().unwrap_or_default(),
                &item.operation,
            )
        }],
    }
}

/// The app of a call, as the web app's timeline puts it after the call (`mcpAppFromToolItem`).
fn shown_app(item: &TurnItem) -> Option<crate::mcp_frame::Shown> {
    if item.kind != "dynamic_tool" {
        return None;
    }
    let name = item.tool_name.as_deref()?;
    Some(crate::mcp_frame::Shown {
        app: crate::mcp_frame::of(name, &item.output)?,
        thread: item.thread_id.clone(),
        item: item.id.clone(),
        side: None,
    })
}

/// `mediaSizes` of an answer.
fn sizes(told: &Value) -> Option<Sizes> {
    let side = |size: &Value, name: &str| {
        let side = size[name]
            .as_u64()
            .and_then(|side| u32::try_from(side).ok());
        side.filter(|side| *side > 0)
    };
    let one = |(key, size): (&String, &Value)| {
        Some((key.clone(), (side(size, "width")?, side(size, "height")?)))
    };
    let told = told.as_object()?;
    Some(Arc::new(told.iter().filter_map(one).collect()))
}

impl Entry {
    fn new(mut item: TurnItem, local: bool) -> Self {
        let (native, files) = (Native::of(&item), files(&item));
        let preparation = Preparation::of(&item);
        // Compared with what the session says, so as it came.
        let refusal = limit::Refusal::of(&item);
        own_words::rename_in_item(&mut item);
        let (idle, compacted) = (resume::reason(&item), compacted(&item));
        let attached = item.attachments.as_ref().is_some_and(|all| !all.is_empty());
        let text = item.text.as_deref().unwrap_or_default();
        let compacts = item.kind == "user_message" && compact::is_command(text, attached);
        let piece = Piece::of(&item).map(Arc::new);
        let app = shown_app(&item);
        let stamp = (Arc::from(item.id.as_str()), Stamp::of(&item));
        let list = task_list(&item);
        let limit = item.kind == "error" && item.failure["class"] == "usage_limit";
        let kind = if preparation_step(&item) {
            None
        } else {
            kind(&mut item, local)
        };
        let message = item.message_id.take();
        let interrupt = item.kind == "run_interrupt_request";
        let asked = item.started_at.as_ref().or(item.updated_at.as_ref());
        let wire = Wire {
            preparation,
            asked: asked
                .filter(|_| interrupt)
                .and_then(|at| crate::time::millis(at)),
            sizes: sizes(&item.media_sizes),
            text_omitted: item.text_omitted == Some(true),
            unresponsive: interrupt && item.unresponsive_at.is_some(),
            id: item.id.clone(),
            kind: item.kind,
            status: item.status,
            run: item.run_id,
            node: item.node_id,
            turn: item.provider_turn_id,
            parented: item.parent_item_id.is_some(),
            refusal,
            queued: item.input_intent.as_deref() == Some("queued_turn"),
            starts: matches!(
                item.input_intent.as_deref(),
                Some("turn_start" | "queued_turn")
            ),
            agent: item.provider_thread_id,
            native,
            files,
            idle,
            compacts,
            compacted,
        };
        let app = app.map(|app| {
            Arc::new(Item {
                id: format!("mcp-app:{}", item.id),
                run: wire.run.clone(),
                status: Status::read(&wire.status),
                ending: Ending::read(&wire.status),
                started: optional(item.started_at.as_ref()),
                completed: optional(item.completed_at.as_ref()),
                kind: Kind::App(Box::new(app)),
                message: None,
            })
        });
        Self {
            app,
            stamp,
            ordinal: item.ordinal,
            local,
            source: None,
            item: kind.map(|kind| {
                Arc::new(Item {
                    id: item.id,
                    run: wire.run.clone(),
                    status: Status::read(&wire.status),
                    ending: Ending::read(&wire.status),
                    started: optional(item.started_at.as_ref()),
                    completed: optional(item.completed_at.as_ref()),
                    kind,
                    message,
                })
            }),
            wire,
            piece,
            list,
            limit,
        }
    }
}

impl Entry {
    fn is_cut(&self) -> bool {
        let kind = self.item.as_ref().map(|item| &item.kind);
        matches!(kind, Some(Kind::Reasoning { cut: true, .. }))
    }

    /// A thought that was written out here stays whole when the server sends only its beginning at its
    /// end. Other words than those that were here are a correction, and win (`reasoningPreviewMatches`).
    fn keep_thought(&mut self, before: &Self) {
        if !self.wire.text_omitted {
            return;
        }
        let (Some(new), Some(old)) = (&mut self.item, &before.item) else {
            return;
        };
        let (Kind::Reasoning { text: start, .. }, Kind::Reasoning { text: whole, .. }) =
            (&new.kind, &old.kind)
        else {
            return;
        };
        let on_one_line = |words: &str| words.split_whitespace().collect::<Vec<_>>().join(" ");
        let begins = on_one_line(start.strip_suffix('…').unwrap_or(start));
        let begins = on_one_line(whole).starts_with(&begins);
        if begins && whole.len() > start.len() {
            let whole = whole.clone();
            if let Kind::Reasoning { text, cut, .. } = &mut Arc::make_mut(new).kind {
                (*text, *cut) = (whole, before.is_cut());
            }
        }
    }
}

/// The steps of a `todo_list` item as the line over the message field reads them.
fn task_list(item: &TurnItem) -> Option<Arc<task_line::List>> {
    if item.kind != "todo_list" {
        return None;
    }
    let steps = item.steps.iter().flatten().map(|step| tasks::Step {
        id: step.id.clone(),
        text: step.text.clone(),
        status: match step.status.as_str() {
            "running" => tasks::Progress::Running,
            "completed" => tasks::Progress::Completed,
            _ => tasks::Progress::Pending,
        },
        duration_ms: step.duration_ms,
    });
    Some(Arc::new(task_line::List {
        plan: item.plan_id.clone().unwrap_or_else(|| item.id.clone()),
        steps: steps.collect(),
    }))
}

/// What an open row can ask the server for.
pub(crate) struct Fetchable {
    /// The output of a command, which can be followed.
    pub command: bool,
    /// The server left something of the item out.
    pub omitted: bool,
    /// Changes when the item ends, after which it is worth asking once more.
    pub revision: String,
}

/// The stream does not fit what is known: the thread has to be read anew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap(pub String);

/// What the queue needs of a message.
struct Said {
    text: String,
    attachments: Vec<Value>,
    editable: bool,
}

pub struct ThreadFold {
    id: String,
    /// What is here came from the copy on this computer.
    copied: bool,
    sequence: Option<i64>,
    /// The run of the server that `sequence` is of, as in the list ([`crate::shell::ShellFold`]).
    log: Option<String>,
    entries: Vec<Entry>,
    runs: Vec<Run>,
    attempts: Vec<Attempt>,
    nodes: HashMap<String, Node>,
    agents: Vec<ProviderThread>,
    active_agent: Option<String>,
    sessions: Vec<forks::Session>,
    transfers: Vec<lineage::Transfer>,
    turns: Vec<ProviderTurn>,
    checkpoints: Vec<Checkpoint>,
    record: ThreadRecord,
    scopes: Vec<Scope>,
    /// What a rewind looks at, until something of it changes.
    facts: OnceCell<Arc<Facts>>,
    requests: HashMap<String, RuntimeRequest>,
    workflows: Vec<Arc<Workflow>>,
    plans: Vec<tasks::Plan>,
    subagents: HashMap<String, Arc<agent::Record>>,
    /// The user's messages: their text and how many pictures, by id.
    /// The user's messages, without what tasks and watches send by themselves.
    said: HashMap<String, Said>,
    /// What woke the agent with a command's last output, by turn and the server's line.
    tails: HashMap<(String, String), String>,
    cursor: Option<String>,
    older: Older,
    older_why: Option<Arc<Unloaded>>,
    problem: Option<String>,
    put_away: bool,
    /// Asked for, and not yet heard to be complete.
    behind: bool,
}

impl ThreadFold {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            copied: false,
            sequence: None,
            log: None,
            entries: Vec::new(),
            runs: Vec::new(),
            said: HashMap::new(),
            tails: HashMap::new(),
            attempts: Vec::new(),
            nodes: HashMap::new(),
            agents: Vec::new(),
            active_agent: None,
            sessions: Vec::new(),
            transfers: Vec::new(),
            turns: Vec::new(),
            checkpoints: Vec::new(),
            record: ThreadRecord::default(),
            scopes: Vec::new(),
            facts: OnceCell::new(),
            requests: HashMap::new(),
            workflows: Vec::new(),
            plans: Vec::new(),
            subagents: HashMap::new(),
            cursor: None,
            older: Older::None,
            older_why: None,
            problem: None,
            put_away: false,
            behind: false,
        }
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The thread's own name, once its snapshot is here.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.record.title
    }

    #[must_use]
    pub fn sequence(&self) -> Option<i64> {
        self.sequence
    }

    /// The run of the server that [`ThreadFold::sequence`] is of (`eventLogId`).
    pub(crate) fn log(&self) -> Option<&str> {
        self.log.as_deref()
    }

    /// The server, or the copy, says of which run it is.
    pub(crate) fn is_of(&mut self, log: Option<String>) {
        self.log = log.or(self.log.take());
    }

    pub(crate) fn fetchable(&self, item: &str) -> Option<Fetchable> {
        let entry = self.entries.iter().rfind(|entry| entry.wire.id == item)?;
        let item = entry.item.as_ref()?;
        let (command, omitted) = match &item.kind {
            Kind::Tool(tool) => (
                tool.kind == ToolKind::Command,
                // A change never carries its diff unless it failed, and a read file's lines are
                // only in a whole answer.
                tool.omitted
                    || tool.kind == ToolKind::Edit
                    || crate::work::action(tool) == crate::work::Action::Read,
            ),
            Kind::Reasoning { .. } => (false, entry.wire.text_omitted),
            _ => return None,
        };
        Some(Fetchable {
            command,
            omitted,
            revision: match item.status {
                Status::Running => "live".to_owned(),
                _ => format!("{:?}", item.completed),
            },
        })
    }

    /// Nothing is known of it yet.
    pub(crate) fn is_untouched(&self) -> bool {
        self.sequence.is_none() && self.entries.is_empty() && self.problem.is_none()
    }

    /// No turn is being started or run (`shouldPersistThread`).
    pub(crate) fn is_settled(&self) -> bool {
        { self.runs.iter() }
            .all(|run| !matches!(run.status.as_str(), "preparing" | "starting" | "running"))
    }

    /// The next stream starts with a snapshot.
    pub fn forget_place(&mut self) {
        self.sequence = None;
    }

    /// After a kept thread was put in: it is shown, and the next subscription asks for what is new
    /// since, where the copy is `whole`, and otherwise for all of it.
    pub(crate) fn set_copied(&mut self, whole: bool) {
        self.copied = true;
        if !whole {
            self.forget_place();
        }
    }

    /// The server has not said yet that what is here is so.
    pub(crate) fn is_copied(&self) -> bool {
        self.copied
    }

    /// A question waits whose row is not here (upstream's `hasMissingPendingQuestionCard`).
    pub(crate) fn lacks_a_question(&self) -> bool {
        let asked = |id: &str| {
            let mut items = { self.entries.iter() }.filter_map(|entry| entry.item.as_ref());
            items.any(|item| matches!(&item.kind, Kind::Question(asked) if asked.request == id))
        };
        { self.requests.values() }
            .filter(|request| request.kind == "user_input" && request.status == "pending")
            .any(|request| !asked(&request.id))
    }

    /// A subagent is at work. It can end on the server without an event that would be sent again, so
    /// upstream does not go on from such a copy (`forceSnapshot`).
    pub(crate) fn has_live_subagent(&self) -> bool {
        { self.subagents.values() }.any(|record| crate::turns::compact::is_active(&record.status))
    }

    /// Empties a fold that holds the copy, where the server does not send the thread.
    pub(crate) fn drop_copy(&mut self) {
        if self.copied {
            *self = Self::new(std::mem::take(&mut self.id));
        }
    }

    pub fn set_problem(&mut self, problem: String) {
        self.problem = Some(problem);
    }

    /// The stream is asked for anew: until it says so, what is here may lack the latest.
    pub(crate) fn await_sync(&mut self) {
        self.behind = true;
    }

    /// The stream that had failed is back.
    pub(crate) fn clear_problem(&mut self) {
        self.problem = None;
    }

    /// Whether the view changed.
    ///
    /// # Errors
    /// [`Gap`] when the thread has to be read anew.
    pub fn apply(&mut self, item: ThreadItem) -> Result<bool, Gap> {
        // Text that comes in changes nothing that a rewind looks at.
        if !matches!(item, ThreadItem::TextDelta(_)) {
            self.facts.take();
        }
        match item {
            ThreadItem::Snapshot(snapshot) => {
                self.restore(*snapshot);
                Ok(true)
            }
            ThreadItem::Event { sequence, event } => {
                if !self.is_new(sequence) {
                    return Ok(false);
                }
                self.event(&event.kind, event.payload, event.occurred_at.as_deref())
            }
            ThreadItem::TextDelta(delta) => {
                if !self.is_new(delta.sequence) {
                    return Ok(false);
                }
                self.text(&delta)
            }
            ThreadItem::Synchronized { event_log_id } => {
                self.is_of(event_log_id);
                self.copied = false;
                Ok(std::mem::take(&mut self.behind))
            }
            ThreadItem::Other => Ok(false),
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
            event_log_id,
            projection,
            history_cursor,
            has_more_history,
        } = snapshot;
        self.sequence = Some(snapshot_sequence);
        self.is_of(event_log_id);
        self.copied = false;
        self.problem = None;
        self.runs = projection.runs;
        self.said.clear();
        self.tails.clear();
        for message in projection.messages {
            self.hear(message);
        }
        self.attempts = projection.attempts;
        let nodes = projection.nodes.into_iter();
        self.nodes = nodes.map(|node| (node.id.clone(), node)).collect();
        self.agents = projection.provider_threads;
        self.active_agent = projection.thread.active_provider_thread_id.clone();
        self.sessions = projection.provider_sessions;
        self.transfers = projection.context_transfers;
        self.turns = projection.provider_turns;
        self.workflows = (projection.subagents.iter())
            .filter_map(Workflow::read)
            .map(Arc::new)
            .collect();
        self.checkpoints = projection.checkpoints;
        self.plans = projection.plans;
        self.record = projection.thread;
        self.put_away = self.record.archived_at.is_some() || self.record.deleted_at.is_some();
        self.scopes = projection.checkpoint_scopes;
        self.subagents.clear();
        let records = (projection.subagents.iter())
            .filter_map(|value| agent::Record::deserialize(value).ok());
        self.note(records.collect());
        self.requests = projection
            .runtime_requests
            .into_iter()
            .map(|request| (request.id.clone(), request))
            .collect();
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
        self.older_why = None;
        self.older = if self.cursor.is_some() {
            Older::More
        } else {
            Older::None
        };
        self.join();
    }

    fn note(&mut self, records: Vec<agent::Record>) {
        let records = records.into_iter().map(|mut record| {
            own_words::rename_in_record(&mut record);
            (record.id.clone(), Arc::new(record))
        });
        self.subagents.extend(records);
    }

    /// Puts into each approval and question where its request stands, and into each subagent's
    /// row what its record says.
    fn join(&mut self) {
        for index in 0..self.entries.len() {
            let Some(item) = &self.entries[index].item else {
                continue;
            };
            let kind = match &item.kind {
                Kind::Approval(approval) => {
                    let mut new = approval.clone();
                    new.waiting = self.waiting(&approval.request);
                    if new.what == "file-change" && new.waiting.pending {
                        new.files = self.files_of(index);
                    }
                    (new != *approval).then_some(Kind::Approval(new))
                }
                Kind::Question(asked) => {
                    let waiting = self.waiting(&asked.request);
                    (waiting != asked.waiting).then(|| {
                        Kind::Question(Asked {
                            waiting,
                            ..asked.clone()
                        })
                    })
                }
                Kind::Agent(agent) => self.subagents.get(&agent.id).and_then(|record| {
                    let mut new = agent.clone();
                    new.told(record);
                    (new != *agent).then_some(Kind::Agent(new))
                }),
                Kind::Wake(wake) if wake.child.is_some() => {
                    let records = self.subagents.values().map(|record| &**record);
                    let report = agent::report(records, wake, item.started.or(item.completed));
                    let report = report.map(Box::new);
                    (report != wake.report).then(|| {
                        Kind::Wake(Wake {
                            report,
                            ..wake.clone()
                        })
                    })
                }
                _ => None,
            };
            if let (Some(kind), Some(item)) = (kind, &mut self.entries[index].item) {
                Arc::make_mut(item).kind = kind;
            }
        }
    }

    fn waiting(&self, request: &str) -> Waiting {
        let Some(request) = self.requests.get(request) else {
            return Waiting::default();
        };
        let capability = &request.response_capability;
        Waiting {
            pending: request.status == "pending",
            reply: match capability.kind.as_str() {
                "live" if capability.supports_feedback == Some(true) => Reply::LiveFeedback,
                "live" => Reply::Live,
                "message" => Reply::Message,
                _ => Reply::Lost,
            },
            since: optional(request.created_at.as_ref()),
            decision: request.decision.as_deref().and_then(Decision::read),
        }
    }

    /// The changes of the provider's item that the approval at `index` is about.
    fn files_of(&self, index: usize) -> Vec<File> {
        let Some(native) = &self.entries[index].wire.native else {
            return Vec::new();
        };
        self.entries
            .iter()
            .filter(|entry| entry.wire.native.as_ref() == Some(native))
            .flat_map(|entry| entry.wire.files.iter().cloned())
            .collect()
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

    fn event(&mut self, kind: &str, payload: Value, at: Option<&str>) -> Result<bool, Gap> {
        fn read<T: for<'a> Deserialize<'a>>(payload: Value) -> Result<T, Gap> {
            serde_json::from_value(payload).map_err(|error| Gap(error.to_string()))
        }
        match kind {
            "turn-item.updated" => {
                let item = read::<TurnItem>(payload)?;
                let joins = matches!(
                    item.kind.as_str(),
                    "approval_request" | "user_input_request" | "file_change" | "subagent"
                );
                let known = self
                    .entries
                    .iter()
                    .rposition(|entry| entry.wire.id == item.id);
                let mut entry = Entry::new(item, true);
                if let Some(index) = known {
                    entry.keep_thought(&self.entries[index]);
                }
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
                if joins {
                    self.join();
                }
                Ok(true)
            }
            "subagent.updated" => {
                // Read twice: a row's record, and the workflow where it is one.
                let workflow = Workflow::read(&payload).map(Arc::new);
                let record = read::<agent::Record>(payload)?;
                self.note(vec![record]);
                self.join();
                if let Some(workflow) = workflow {
                    match self.workflows.iter_mut().find(|old| old.id == workflow.id) {
                        Some(old) => *old = workflow,
                        None => self.workflows.push(workflow),
                    }
                }
                Ok(true)
            }
            "runtime-request.updated" => {
                let request = read::<RuntimeRequest>(payload)?;
                self.requests.insert(request.id.clone(), request);
                self.join();
                Ok(true)
            }
            "plan.updated" => {
                let plan = read::<tasks::Plan>(payload)?;
                match self.plans.iter_mut().find(|old| old.id == plan.id) {
                    Some(old) => *old = plan,
                    None => self.plans.push(plan),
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
            "message.updated" => {
                let message = read::<Sent>(payload)?;
                self.hear(message);
                Ok(true)
            }
            // Each carries the whole record.
            "thread.created"
            | "thread.metadata-updated"
            | "thread.runtime-mode-updated"
            | "thread.interaction-mode-updated"
            | "thread.model-selection-updated"
            | "thread.provider-switched"
            | "thread.guest-share-updated" => {
                self.record = read::<ThreadRecord>(payload)?;
                self.active_agent = self.record.active_provider_thread_id.clone();
                Ok(true)
            }
            "thread.deleted" | "thread.archived" | "thread.unarchived" => {
                self.put_away = kind != "thread.unarchived";
                if let Some(agent) = payload.get("activeProviderThreadId") {
                    self.active_agent = agent.as_str().map(str::to_owned);
                }
                Ok(true)
            }
            "checkpoint-scope.created" => {
                let scope = read::<Scope>(payload)?;
                match self.scopes.iter().position(|old| old.id == scope.id) {
                    Some(index) => self.scopes[index] = scope,
                    None => self.scopes.push(scope),
                }
                Ok(true)
            }
            "provider-thread.updated" => {
                let mut agent = read::<ProviderThread>(payload)?;
                // A conversation of this thread's own becomes the one it goes on with; one that a
                // queued message only holds a place for does not.
                let held = agent.status.as_deref() == Some("not_loaded")
                    && agent.first_run_ordinal.is_none()
                    && agent.native_thread_ref.is_none()
                    && agent.provider_session_id.is_none();
                if agent.app_thread_id.as_ref() == Some(&self.id) && !held {
                    self.record.active_provider_thread_id = Some(agent.id.clone());
                }
                let known = self.agents.iter().position(|old| old.id == agent.id);
                let before = known.map_or(&[][..], |one| {
                    self.agents[one].pending_background_tasks.as_slice()
                });
                background::stamp(&mut agent.pending_background_tasks, before, at);
                match known {
                    Some(index) => self.agents[index] = agent,
                    None => self.agents.push(agent),
                }
                Ok(true)
            }
            "provider-session.attached" | "provider-session.updated" => {
                self.learn(read::<forks::Session>(payload)?);
                Ok(true)
            }
            "provider-session.detached" => {
                let id = payload["providerSessionId"].as_str().unwrap_or_default();
                let known = self.sessions.len();
                self.sessions.retain(|session| session.id != id);
                Ok(self.sessions.len() != known)
            }
            "context-transfer.created" | "context-transfer.updated" => {
                let transfer = read::<lineage::Transfer>(payload)?;
                match self.transfers.iter().position(|old| old.id == transfer.id) {
                    Some(index) => self.transfers[index] = transfer,
                    None => self.transfers.push(transfer),
                }
                Ok(true)
            }
            "provider-turn.updated" => {
                let turn = read::<ProviderTurn>(payload)?;
                match self.turns.iter().rposition(|old| old.id == turn.id) {
                    Some(index) => self.turns[index] = turn.after(&self.turns[index]),
                    None => self.turns.push(turn),
                }
                Ok(true)
            }
            "checkpoint.captured" => {
                let checkpoint = read::<Checkpoint>(payload)?;
                let known = { self.checkpoints.iter() }.rposition(|old| old.id == checkpoint.id);
                match known {
                    Some(index) => self.checkpoints[index] = checkpoint,
                    None => self.checkpoints.push(checkpoint),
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
            "node.updated" => {
                let node = read::<Node>(payload)?;
                let known = self.nodes.get(&node.id) == Some(&node);
                if !known {
                    self.nodes.insert(node.id.clone(), node);
                }
                Ok(!known)
            }
            _ => {
                // An event of the thread itself can move it to another agent.
                let agent = payload.get("activeProviderThreadId");
                match agent.filter(|_| kind.starts_with("thread.")) {
                    Some(agent) => {
                        self.active_agent = agent.as_str().map(str::to_owned);
                        Ok(true)
                    }
                    None => Ok(false),
                }
            }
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
        | Kind::Reasoning {
            text, streaming, ..
        }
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

    pub fn older_failed(&mut self, why: Unloaded) {
        self.older = Older::Failed;
        self.older_why = Some(Arc::new(why));
    }

    /// The connection on which they were asked for is gone: they can be asked for on the next one.
    /// Why they failed before is still said. True when that is so.
    pub fn older_lost(&mut self) -> bool {
        let lost = matches!(self.older, Older::Loading | Older::Failed);
        if lost {
            self.older = Older::More;
        }
        lost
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
        self.facts.take();
        self.note(page.subagents);
        self.older_why = None;
        self.cursor = page.next_cursor.filter(|_| page.has_more_history);
        self.older = if self.cursor.is_some() {
            Older::More
        } else {
            Older::None
        };
        self.join();
        true
    }

    /// Upstream's `shared/orchestrationV2Timeline.ts`.
    fn is_visible(&self, entry: &Entry, starting: Option<&str>) -> bool {
        if !entry.local {
            return true;
        }
        let Some(run_id) = &entry.wire.run else {
            return true;
        };
        let run = self.runs.iter().rfind(|run| run.id == *run_id);
        match run.map(run_status) {
            Some(RunStatus::RolledBack) => return false,
            Some(RunStatus::Held) if entry.wire.queued && starting != Some(run_id) => return false,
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

    /// A run sent while nothing ran, which the server queues for the moment the turn before
    /// takes to store its checkpoint. It is about to start, so for the user it does not wait.
    /// (The web lists it in the queue for that moment.)
    fn starting(&self) -> Option<&str> {
        let mut waiting = self.runs.iter().filter(|run| run.status == "queued");
        let run = waiting.next().filter(|_| waiting.next().is_none())?;
        let asked = run.requested_at.as_ref()?;
        let after_the_others = self.runs.iter().all(|other| {
            run_status(other) != RunStatus::Running
                && (other.started_at.is_none()
                    || other
                        .completed_at
                        .as_ref()
                        .is_some_and(|done| done <= asked))
        });
        (run.queue_held != Some(true) && after_the_others).then_some(run.id.as_str())
    }

    /// What the user wrote for the runs that wait, as the web lists them.
    fn queued(&self, starting: Option<&str>) -> Arc<[Queued]> {
        let waiting = { self.runs.iter() }
            .filter(|run| run.status == "queued" && starting != Some(run.id.as_str()));
        let mut waiting: Vec<&Run> = waiting.collect();
        waiting.sort_by_key(|run| (run.queue_position.unwrap_or(run.ordinal), run.ordinal));
        let listed = waiting.into_iter().filter_map(|run| {
            let said = self.said.get(run.user_message_id.as_ref()?)?;
            Some(Queued {
                run: run.id.clone(),
                message: run.user_message_id.clone().unwrap_or_default(),
                text: said.text.clone(),
                attachments: said.attachments.clone(),
                editable: said.editable,
                held: run.queue_held == Some(true),
                joins: self.joins(run),
            })
        });
        listed.collect()
    }

    fn joins(&self, waiting: &Run) -> Option<Joins> {
        let to = waiting.steer_when_ready_run_id.as_ref()?;
        if waiting.queue_held == Some(true) {
            return None;
        }
        let run = self.runs.iter().find(|run| run.id == *to)?;
        match run.status.as_str() {
            "preparing" | "starting" => Some(Joins::Later),
            "running" if !self.turn_ended(run) => {
                let attempt = run.active_attempt_id.as_ref();
                let runs = { self.turns.iter() }.any(|turn| {
                    attempt.is_some()
                        && turn.run_attempt_id.as_ref() == attempt
                        && turn.status == "running"
                });
                Some(if runs { Joins::Now } else { Joins::Later })
            }
            _ => None,
        }
    }

    fn learn(&mut self, session: forks::Session) {
        match self.sessions.iter().position(|old| old.id == session.id) {
            Some(index) => self.sessions[index] = session,
            None => self.sessions.push(session),
        }
    }

    /// The run that is at work (`resolveActiveThreadRun`).
    fn active_run(&self) -> Option<&Run> {
        self.runs.iter().rfind(|run| {
            matches!(
                run.status.as_str(),
                "preparing" | "starting" | "running" | "waiting"
            )
        })
    }

    /// Whether another program can go on with the conversation (`threadSupportsProviderHandoff`).
    fn hands_over(&self) -> bool {
        let active = self.active_run();
        let agents = || self.agents.iter();
        let current = self.record.active_provider_thread_id.as_ref();
        let agent = active
            .and_then(|run| run.provider_thread_id.as_ref())
            .or(current);
        let own = |agent: &&ProviderThread| agent.app_thread_id.as_ref() == Some(&self.id);
        let agent = agent
            .and_then(|id| agents().find(|agent| agent.id == *id))
            .or_else(|| agents().find(|one| own(one) && one.provider_session_id.is_some()));
        let mut sessions = self.sessions.iter();
        let session = match agent.and_then(|agent| agent.provider_session_id.as_ref()) {
            Some(id) => sessions.find(|session| session.id == *id),
            None => {
                sessions.rfind(|session| !matches!(session.status.as_str(), "stopped" | "error"))
            }
        };
        if let Some(session) = session {
            let able = session.capabilities.as_ref();
            return able.is_some_and(|able| able.sessions.supports_provider_switching_via_handoff);
        }
        if active.is_some() {
            return false;
        }
        // Without a session the server hands over what it has kept, of the agent it was with.
        let instance = &self.record.model_selection.instance_id;
        self.record.history_origin.as_deref() == Some("v1_import")
            || self.runs.is_empty()
            || agents().filter(own).any(|agent| {
                Some(&agent.id) == current && agent.provider_instance_id.as_ref() == Some(instance)
            })
    }

    fn lineage_sessions(&self) -> lineage::Sessions {
        let at_work = self.active_run();
        lineage::Sessions {
            at_work: at_work.and_then(|run| run.provider_thread_id.clone()),
            agents: { self.agents.iter() }
                .map(|agent| {
                    let session = agent.provider_session_id.clone();
                    (agent.id.clone(), agent.app_thread_id.clone(), session)
                })
                .collect(),
            sessions: { self.sessions.iter() }
                .map(|session| (session.id.clone(), session.status.clone()))
                .collect(),
        }
    }

    /// Of an answer whose session is not known, the server decides.
    fn origins(&self) -> forks::Origins {
        let instance = &self.record.provider_instance_id;
        let session = self.sessions.iter();
        let session = { session }.rfind(|one| one.provider_instance_id == *instance);
        let mut origins = forks::Origins {
            driver: session.map(|one| one.driver.clone()),
            takes_none: session
                .filter(|one| {
                    let able = one.capabilities.as_ref();
                    able.is_some_and(|able| !able.turns.takes_messages())
                })
                .map(|one| one.provider_instance_id.clone()),
            hands_over: self.hands_over(),
            transfers: self.transfers.clone(),
            merge_run: lineage::merge_run(&self.runs).map(str::to_owned),
            sessions: self.lineage_sessions(),
            ..forks::Origins::default()
        };
        for entry in &self.entries {
            // An answer is forked from, and a file change's diff is asked for.
            let answer = entry.wire.kind == "assistant_message";
            if !answer && entry.wire.kind != "file_change" {
                continue;
            }
            if !entry.local {
                if let Some(source) = &entry.source {
                    origins
                        .inherited
                        .insert(entry.wire.id.clone(), source.clone());
                }
                continue;
            }
            if !answer {
                continue;
            }
            let session = entry.wire.agent.as_ref().and_then(|agent| {
                let agent = self.agents.iter().find(|known| known.id == *agent)?;
                agent.provider_session_id.as_ref()
            });
            let session = session.and_then(|id| self.sessions.iter().find(|one| one.id == *id));
            let capabilities = session.and_then(|session| session.capabilities.as_ref());
            if capabilities.is_some_and(|capabilities| !capabilities.can_fork()) {
                origins.unforkable.insert(entry.wire.id.clone());
            }
        }
        origins
    }

    fn hear(&mut self, message: Sent) {
        // `wakeMessageBody`, `wakePullRequestDetail`: of a command the message with its output is
        // shown, of a watch what it lists.
        if let (Some(run), Some(summary)) =
            (&message.run_id, message.notification["summary"].as_str())
            && (message.text.contains("\nOutput tail:\n")
                || message.notification["source"]["kind"] == "monitor")
        {
            let body = message.text.trim().to_owned();
            // The row it is looked up by has the words as they are shown.
            let summary = own_words::said(summary).into_owned();
            self.tails.insert((run.clone(), summary), body);
        }
        let by_itself = !message.delegated_completion.is_null() || !message.notification.is_null();
        if message.role == "user" && !by_itself {
            let said = Said {
                editable: message.context["guest"].is_null(),
                text: message.text,
                attachments: message.attachments.clone(),
            };
            self.said.insert(message.id, said);
        }
    }

    #[must_use]
    pub fn view(&self) -> ThreadView {
        let starting = self.starting();
        let compactions = self.compaction_runs();
        let shown = |item: &Arc<Item>| {
            if let Kind::ContextHandoff(line) = &item.kind {
                return Some(context_handoff::filled(item, line, &self.runs));
            }
            match item.run.as_deref().and_then(|run| compactions.get(run)) {
                Some(of) => named(item, of),
                None => Some(self.with_tail(item)),
            }
        };
        let stops: HashSet<&str> = (self.entries.iter())
            .filter(|entry| {
                let kind = entry.wire.kind.as_str();
                matches!(kind, "run_interrupt_request" | "run_interrupt_result")
                    && entry.wire.status != "cancelled"
                    && self.is_visible(entry, starting)
            })
            .filter_map(|entry| entry.wire.run.as_deref())
            .collect();
        let (limited, repeats) = limit::repeats(
            &self.runs,
            &self.entries,
            &self.sessions,
            &self.record.provider_instance_id,
        );
        let items = (self.entries.iter())
            .filter(|entry| self.is_visible(entry, starting) && !repeats.contains(&entry.wire.id))
            .flat_map(|entry| {
                let item = entry.item.as_ref().and_then(shown);
                item.into_iter().chain(entry.app.clone())
            });
        ThreadView {
            id: self.id.clone(),
            items: once(items).into(),
            runs: { self.runs.iter() }
                .map(|run| RunTimes {
                    stop_asked: stops.contains(run.id.as_str()),
                    limited: limited.as_deref() == Some(run.id.as_str()),
                    retry_preparation: self.retries_preparation(run),
                    ended: run_status(run) == RunStatus::Running && self.turn_ended(run),
                    ..run_times(run)
                })
                .collect(),
            queued: self.queued(starting),
            older: self.older,
            older_why: self.older_why.clone(),
            loaded: self.sequence.is_some() || !self.entries.is_empty(),
            behind: self.behind,
            copied: self.copied,
            problem: self.problem.clone(),
            put_away: self.put_away,
            context: self.context(),
            workflows: self.workflows.clone().into(),
            subagents: {
                let mut all: Vec<_> = self.subagents.values().cloned().collect();
                all.sort_by(|one, two| one.id.cmp(&two.id));
                all.into()
            },
            turns: changes::turns(&self.checkpoints).into(),
            rewind: Arc::clone(self.facts.get_or_init(|| Arc::new(self.rewind_facts()))),
            work: Arc::new(self.work()),
            origins: Arc::new(self.origins()),
            stop: self.run_stop(),
            continuation: self.continuation(),
            tasks: self.tasks(),
            task_line: self.task_line(),
            resume: self.resume(),
            stamps: Arc::new(self.stamps()),
            sizes: Arc::new(self.sizes()),
            alone: agent::Alone::of(self.nodes.values()),
            shared: Share::read(&self.record.guest_share),
        }
    }

    /// The turns that only compact the context: someone typed `/compact`, or the server asked.
    fn compaction_runs(&self) -> HashMap<&str, CompactionRun> {
        let mut found: HashMap<&str, CompactionRun> = { self.entries.iter() }
            .filter(|entry| entry.wire.compacts)
            .filter_map(|entry| {
                let reason = entry.wire.idle;
                let id = entry.wire.run.as_deref()?;
                let run = self.runs.iter().rfind(|run| run.id == id);
                let status = run.map_or(RunStatus::Completed, |run| run_times(run).status);
                Some((
                    id,
                    CompactionRun {
                        reason,
                        status,
                        said: false,
                    },
                ))
            })
            .collect();
        if !found.is_empty() {
            for entry in &self.entries {
                let run = entry.wire.run.as_deref();
                let run = run.and_then(|run| found.get_mut(run));
                if let Some(run) = run {
                    run.said |= entry.wire.kind == "compaction";
                }
            }
        }
        found
    }

    fn resume(&self) -> resume::Facts {
        // The rows of a fork's source count too, as they are all in the conversation.
        let compaction = { self.entries.iter() }
            .filter(|entry| self.is_visible(entry, None))
            .filter_map(|entry| entry.wire.compacted.clone())
            .collect();
        let source = resume::Source {
            record: &self.record,
            runs: &self.runs,
            attempts: &self.attempts,
            turns: &self.turns,
            agents: &self.agents,
            active_agent: self.active_agent.as_deref(),
            transfers: &self.transfers,
            compaction,
        };
        resume::facts(&source, &self.requests)
    }

    fn tasks(&self) -> Option<Arc<[tasks::Step]>> {
        let runs = self.runs.iter().map(|run| tasks::Run {
            id: &run.id,
            ordinal: run.ordinal,
            status: &run.status,
        });
        tasks::latest(&self.plans, &runs.collect::<Vec<_>>()).map(Into::into)
    }

    fn task_line(&self) -> Option<task_line::TaskLine> {
        let of_run = |entry: &&Entry, run: &str| entry.wire.run.as_deref() == Some(run);
        task_line::of(
            &self.runs,
            |run| {
                let error = self.entries.iter().rfind(|entry| {
                    entry.wire.kind == "error"
                        && entry.wire.status == "failed"
                        && of_run(entry, &run.id)
                        && entry.wire.node == run.root_node_id
                });
                error.is_some_and(|entry| entry.limit)
            },
            |run| {
                let mut entries = self.entries.iter().rev();
                entries
                    .find(|entry| entry.list.is_some() && of_run(entry, run))
                    .and_then(|entry| entry.list.as_deref())
            },
        )
    }

    /// Whether the provider has ended the newest turn of a run (`latestProviderTurnForAttempt`).
    fn turn_ended(&self, run: &Run) -> bool {
        let attempt = run.active_attempt_id.as_ref();
        let turns = { self.turns.iter() }
            .filter(|turn| attempt.is_some() && turn.run_attempt_id.as_ref() == attempt);
        let newest = turns.max_by_key(|turn| turn.ordinal);
        newest.is_some_and(|turn| !matches!(&*turn.status, "" | "pending" | "running"))
    }

    /// `workspacePreparationRetryRunIds`: the run prepares a workspace, stopped before the agent
    /// started, and the item that says so is here.
    fn retries_preparation(&self, run: &Run) -> bool {
        let preparation = &run.workspace_preparation;
        let stopped = match run.status.as_str() {
            _ if preparation.is_null() => return false,
            "failed" => Preparation::Failed,
            "interrupted" if run.started_at.is_none() && preparation["type"] == "worktree" => {
                Preparation::Interrupted
            }
            _ => return false,
        };
        { self.entries.iter() }.any(|entry| {
            entry.wire.preparation == Some(stopped) && entry.wire.run.as_ref() == Some(&run.id)
        })
    }

    fn rewind_facts(&self) -> Facts {
        let mut facts = Facts {
            thread: self.record.clone(),
            scopes: self.scopes.clone(),
            marks: self.checkpoints.iter().map(Mark::of).collect(),
            agents: self.agents.clone(),
            turns: self.turns.clone(),
            attempts: self.attempts.clone(),
            runs: self.runs.clone(),
            ..Facts::default()
        };
        let starting = self.starting();
        facts.starting = starting.is_some();
        facts.starting_messages = (self.runs.iter())
            .filter(|run| {
                starting == Some(run.id.as_str())
                    || matches!(run.status.as_str(), "preparing" | "starting")
            })
            .filter_map(|run| run.user_message_id.clone())
            .collect();
        facts.sequence = self.sequence.unwrap_or_default();
        let said = { self.entries.iter() }
            .filter(|entry| entry.local && self.is_visible(entry, starting))
            .filter_map(|entry| {
                // A turn that a notification woke has no message of the user, and counts as one
                // all the same. A reply that was taken back does not.
                let by_user = match entry.item.as_ref().map(|item| &item.kind) {
                    Some(Kind::User { .. }) => true,
                    Some(Kind::Assistant { text, .. })
                        if !(text.is_empty() && entry.wire.status == "cancelled") =>
                    {
                        false
                    }
                    _ if entry.wire.kind == "notification" => false,
                    _ => return None,
                };
                Some(rewind::Said {
                    item: &entry.wire.id,
                    run: entry.wire.run.as_deref()?,
                    by_user,
                    starts: entry.wire.starts,
                })
            });
        let said: Vec<rewind::Said> = said.collect();
        facts.targets = rewind::targets(&facts, &said, self.cursor.is_some());
        facts
    }

    /// An ended command's row opens to the output it was told with, a watched pull request's to
    /// its list of checks and comments.
    fn with_tail(&self, item: &Arc<Item>) -> Arc<Item> {
        if let (Kind::Wake(wake), Some(run)) = (&item.kind, &item.run)
            && (wake.source == "command" || !wake.pulls.is_empty())
            && let Some(told) = self.tails.get(&(run.clone(), wake.summary.clone()))
        {
            let mut wake = wake.clone();
            if wake.pulls.is_empty() {
                wake.body.clone_from(told);
            }
            for pull in &mut wake.pulls {
                pull.detail = background::pull_detail(told, pull.number);
            }
            let mut item = Item::clone(item);
            item.kind = Kind::Wake(wake);
            return Arc::new(item);
        }
        Arc::clone(item)
    }

    /// The attempt an item was made in, as far as the nodes above it are known (`resolveAttempt`).
    fn attempt_of<'a>(
        &self,
        wire: &Wire,
        roots: &HashMap<&str, &'a Attempt>,
    ) -> Option<&'a Attempt> {
        let run = wire.run.as_deref()?;
        let of = |node: &str| { roots.get(node).copied() }.filter(|attempt| attempt.run_id == run);
        let mut node = wire.node.as_deref()?;
        // A chain that leads back to itself ends too.
        for _ in 0..=self.nodes.len() {
            if let Some(attempt) = of(node) {
                return Some(attempt);
            }
            let above = self.nodes.get(node)?;
            if let Some(attempt) = of(&above.root_node_id) {
                return Some(attempt);
            }
            node = above.parent_node_id.as_deref()?;
        }
        None
    }

    fn sizes(&self) -> HashMap<String, Sizes> {
        let told = |entry: &Entry| Some((entry.wire.id.clone(), entry.wire.sizes.clone()?));
        self.entries.iter().filter_map(told).collect()
    }

    /// Each item's times, and the superseded attempt it was made in: that of its node, or of the
    /// provider's turn it came in.
    fn stamps(&self) -> crate::timeline::Stamps {
        let superseded: Vec<_> = (self.attempts.iter())
            .filter(|attempt| attempt.status == "superseded")
            .map(|attempt| {
                let of = crate::timeline::Superseded {
                    id: attempt.id.clone(),
                    ended: attempt
                        .completed_at
                        .as_deref()
                        .and_then(crate::time::millis),
                };
                (attempt, Arc::new(of))
            })
            .collect();
        let roots: HashMap<_, _> = (self.attempts.iter())
            .map(|attempt| (attempt.root_node_id.as_str(), attempt))
            .collect();
        (self.entries.iter())
            .map(|entry| {
                let (id, mut stamp) = entry.stamp.clone();
                let wire = &entry.wire;
                let made_in = self.attempt_of(wire, &roots);
                stamp.made_in = made_in.map(|attempt| attempt.attempt_ordinal);
                stamp.attempt = { superseded.iter() }
                    .find(|(attempt, _)| {
                        wire.run.as_ref() == Some(&attempt.run_id)
                            && (made_in.is_some_and(|made_in| made_in.id == attempt.id)
                                || wire.turn.is_some() && wire.turn == attempt.provider_turn_id)
                    })
                    .map(|(_, of)| Arc::clone(of));
                (id, stamp)
            })
            .collect()
    }

    fn continuation(&self) -> Option<Continuation> {
        let stopped = limit::stopped_short(
            &self.runs,
            &self.entries,
            &self.sessions,
            &self.record.provider_instance_id,
        );
        let source = continuation::Source {
            runs: &self.runs,
            attempts: &self.attempts,
            turns: &self.turns,
            agents: &self.agents,
            sessions: &self.sessions,
            asking: (self.requests.values()).any(|request| request.status == "pending"),
        };
        continuation::of(&source, stopped)
    }

    fn run_stop(&self) -> Option<RunStop> {
        let items = self.entries.iter().filter(|entry| entry.local);
        banners::run_stop(
            &self.runs,
            items.map(|entry| Interrupt {
                kind: &entry.wire.kind,
                status: &entry.wire.status,
                run: entry.wire.run.as_deref(),
                asked: entry.wire.asked,
                unresponsive: entry.wire.unresponsive,
            }),
        )
    }

    fn work(&self) -> Work {
        let agents = self.agents.iter().filter_map(|agent| {
            let tasks = background::roster(&agent.pending_background_tasks);
            (!tasks.is_empty()).then(|| (agent.id.clone(), tasks))
        });
        Work {
            pieces: { self.entries.iter() }
                .filter(|entry| entry.local)
                .filter_map(|entry| entry.piece.clone())
                .collect(),
            agents: agents.collect(),
            active_agent: self.active_agent.clone(),
            runs: { self.runs.iter() }
                .map(|run| RunState {
                    id: run.id.clone(),
                    ordinal: run.ordinal,
                    status: run.status.clone(),
                })
                .collect(),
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

fn compacted(item: &TurnItem) -> Option<resume::Compacted> {
    if item.kind != "compaction" || item.status != "completed" {
        return None;
    }
    let at = item.completed_at.as_ref().or(item.updated_at.as_ref())?;
    Some(resume::Compacted {
        after: item.after_token_count,
        at: crate::time::millis(at)?,
        agent: item.provider_thread_id.clone(),
    })
}

struct CompactionRun {
    /// Of one that nobody typed.
    reason: Option<resume::Reason>,
    status: RunStatus,
    /// The server has its own row for the compaction.
    said: bool,
}

/// A row of such a turn: the `/compact` itself is not shown, and the line of the compaction says
/// why it was made (`deriveMessagesTimelineRows`).
fn named(item: &Arc<Item>, run: &CompactionRun) -> Option<Arc<Item>> {
    let under_way = matches!(run.status, RunStatus::Running | RunStatus::Held);
    // Only one that holds back a message is said by the working line.
    let ahead = under_way && run.reason != Some(resume::Reason::OnReturn);
    let compacting = { run.reason }.map_or("Compacting context", resume::Reason::compacting);
    let kind = match &item.kind {
        // One that somebody typed is a message still: only its row is another
        // (`timeline::compaction_rows`).
        Kind::User { .. } if run.reason.is_none() => return Some(Arc::clone(item)),
        Kind::User { .. } => {
            if run.said {
                return None;
            }
            Kind::Compaction {
                words: compact::asked_words(run.status, compacting).to_owned(),
                failure: None,
                running: under_way,
                ahead,
            }
        }
        // The line of the compaction says that it was stopped.
        Kind::Stopped(_) if run.said => return None,
        Kind::Compaction {
            words,
            failure,
            running,
            ..
        } => Kind::Compaction {
            words: match (words.strip_prefix("Context compacted"), run.reason) {
                (Some(counts), Some(reason)) => format!("{}{counts}", reason.title()),
                (None, _) if *running && ahead => compacting.to_owned(),
                _ => words.clone(),
            },
            failure: failure.clone(),
            running: *running,
            ahead: *running && ahead,
        },
        _ => return Some(Arc::clone(item)),
    };
    let mut item = Item::clone(item);
    if matches!(item.kind, Kind::User { .. }) {
        item.status = compact::asked_status(run.status);
    }
    item.kind = kind;
    Some(Arc::new(item))
}

/// A notice that a turn repeats is one row that counts (`deduplicateSystemNotices`).
fn once(items: impl Iterator<Item = Arc<Item>>) -> Vec<Arc<Item>> {
    let mut out: Vec<Arc<Item>> = Vec::new();
    let mut said: HashMap<(Option<String>, bool, String), usize> = HashMap::new();
    for item in items {
        let Kind::Notice {
            words, info, asks, ..
        } = &item.kind
        else {
            out.push(item);
            continue;
        };
        let key = (item.run.clone(), *info, words.trim().to_owned());
        // Outside a turn only what follows right after is the same notice.
        let first = said.get(&key).copied();
        let first = first.filter(|&at| item.run.is_some() || at + 1 == out.len());
        match first {
            Some(at) => {
                let first = Arc::make_mut(&mut out[at]);
                if let Kind::Notice {
                    count, asks: held, ..
                } = &mut first.kind
                {
                    *count += 1;
                    // A sign-in from before the last of them does not answer it.
                    if asks.is_some() {
                        held.clone_from(asks);
                    }
                }
            }
            None => {
                said.insert(key, out.len());
                out.push(item);
            }
        }
    }
    out
}

fn visible(row: VisibleItem) -> Entry {
    let local = row.visibility == "local";
    let mut entry = Entry::new(row.item, local);
    entry.source = row.source_thread_id.filter(|_| !local);
    entry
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
        stop_asked: false,
        limited: false,
        retry_preparation: false,
        ended: false,
    }
}

#[cfg(test)]
mod tests;
