//! What still runs beside the conversation: background commands, monitors and subagents
//! (upstream's `derivePendingBackgroundWork`, `deriveThreadPendingBackgroundTasks` and
//! `presentPendingBackgroundWork`), and what a finished one says.
//!
//! The thread's row carries the list while no run is live. While one is, the server leaves it out and
//! it is made from the thread's items, as the web app does.

pub mod action;

use std::sync::Arc;

use serde_json::{Value, json};

use self::action::{Action, Need};
use crate::inline_scripts;
use crate::thread::agent::Report;
use crate::time::{Millis, millis};
use crate::wire::{BackgroundTask, TurnItem};

/// An accepted Stop that did not end the work is offered again after this.
pub const STOP_AGAIN_AFTER: Millis = 10_000;
/// The web app's words when a Stop is refused without any.
pub const STOP_FAILED: &str = "Failed to stop background work.";

const WATCH: &str = "pull-request-watch:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Subagent,
    Command,
    Monitor,
    Task,
}

impl Kind {
    fn read(kind: &str) -> Self {
        match kind {
            "subagent" => Self::Subagent,
            "command" => Self::Command,
            "monitor" => Self::Monitor,
            _ => Self::Task,
        }
    }

    #[must_use]
    pub fn noun(self) -> &'static str {
        match self {
            Self::Subagent => "subagent",
            Self::Command => "command",
            Self::Monitor => "monitor",
            Self::Task => "background task",
        }
    }

    fn a_noun(self) -> &'static str {
        match self {
            Self::Subagent => "a subagent",
            Self::Command => "a command",
            Self::Monitor => "a monitor",
            Self::Task => "a background task",
        }
    }

    /// Commands and monitors are as often a dev server as a wait.
    fn holds(self) -> bool {
        matches!(self, Self::Subagent | Self::Task)
    }
}

/// One entry of `pendingBackgroundTasks`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Task {
    pub id: String,
    pub kind: Option<Kind>,
    pub command: Option<String>,
    pub description: Option<String>,
    /// The turn item that shows it.
    pub item: Option<String>,
    /// The provider's id of that item, when it is not the task's.
    pub native: Option<String>,
    pub child: Option<String>,
    pub awaited: bool,
    /// Only the user can finish it.
    pub needs_user: bool,
    /// Since when, as the server wrote it: marked again, it is another time.
    pub needs_user_at: Option<String>,
    /// And how, where the agent said it.
    pub action: Option<Action>,
}

/// Gives each task that waits for the user the time since when, which an event of the server leaves
/// out though its lists have it (`attribute_tasks` in `talia-fold`): `before` is what the agent had,
/// `at` when the event was.
pub(crate) fn stamp(tasks: &mut [BackgroundTask], before: &[BackgroundTask], at: Option<&str>) {
    let waits =
        |task: &&mut BackgroundTask| task.needs_user_action && task.needs_user_action_at.is_none();
    for task in tasks.iter_mut().filter(waits) {
        // Another thing to do is another wait.
        let same = |old: &&BackgroundTask| {
            old.task_id == task.task_id
                && old.needs_user_action
                && old.user_action == task.user_action
        };
        let since = before.iter().rfind(same);
        let since = since.and_then(|old| old.needs_user_action_at.clone());
        task.needs_user_action_at = since.or_else(|| at.map(str::to_owned));
    }
}

impl Task {
    #[must_use]
    pub fn read(raw: &BackgroundTask) -> Option<Self> {
        let text = |said: Option<&str>| {
            let said = said?.trim();
            (!said.is_empty()).then(|| said.to_owned())
        };
        Some(Self {
            id: text(Some(&raw.task_id))?,
            kind: Some(Kind::read(&raw.kind)),
            command: raw.command.clone(),
            description: text(raw.description.as_deref()),
            item: text(raw.item_id.as_deref()),
            native: text(raw.native_item_id.as_deref()),
            child: text(raw.child_thread_id.as_deref()),
            awaited: raw.awaited,
            needs_user: raw.needs_user_action,
            needs_user_at: raw.needs_user_action_at.clone(),
            action: { raw.user_action.as_ref() }
                .filter(|_| raw.needs_user_action)
                .and_then(Action::read),
        })
    }

    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind.unwrap_or(Kind::Task)
    }

    #[must_use]
    pub fn is_watch(&self) -> bool {
        self.id.starts_with(WATCH)
    }

    fn holds(&self) -> bool {
        self.awaited || self.kind().holds()
    }
}

/// The tasks of a thread's row.
#[must_use]
pub fn roster(raw: &[BackgroundTask]) -> Vec<Task> {
    raw.iter().filter_map(Task::read).collect()
}

/// A turn item that can go on after its turn: a command, a tool of the server or a subagent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    pub id: String,
    /// `command_execution`, `dynamic_tool` or `subagent`.
    pub what: String,
    pub status: String,
    pub run: Option<String>,
    pub native: Option<String>,
    pub title: Option<String>,
    /// Of a command.
    pub command: Option<String>,
    pub tool: Option<String>,
    pub persistent: bool,
    pub monitor: bool,
    pub prompt: Option<String>,
    pub child: Option<String>,
    pub subagent: Option<String>,
    pub app_owned: bool,
    /// What a subagent last said of itself.
    pub progress: Option<String>,
    pub started: Option<Millis>,
}

impl Piece {
    pub(crate) fn of(item: &TurnItem) -> Option<Self> {
        if !matches!(
            item.kind.as_str(),
            "command_execution" | "dynamic_tool" | "subagent"
        ) {
            return None;
        }
        let native = item.native_item_ref.as_ref();
        Some(Self {
            id: item.id.clone(),
            what: item.kind.clone(),
            status: item.status.clone(),
            run: item.run_id.clone(),
            native: native.and_then(|native| native.native_id.clone()),
            title: item.title.clone(),
            command: (item.kind == "command_execution")
                .then(|| item.input.as_str().map(str::to_owned))
                .flatten(),
            tool: item.tool_name.clone(),
            persistent: item.input.get("persistent") == Some(&Value::Bool(true)),
            monitor: item.monitor == Some(true),
            prompt: item.prompt.clone(),
            child: item.child_thread_id.clone(),
            subagent: item.subagent_id.clone(),
            app_owned: item.origin.as_deref() == Some("app_owned"),
            progress: item.progress.clone(),
            started: item.started_at.as_deref().and_then(millis),
        })
    }

    fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "running" | "waiting")
    }

    /// The name the work list knows it by.
    fn key(&self) -> &str {
        self.native
            .as_deref()
            .filter(|id| !id.is_empty())
            .unwrap_or(&self.id)
    }

    fn task_id(&self) -> &str {
        match &self.subagent {
            Some(id) if self.what == "subagent" && self.app_owned => id,
            _ => self.key(),
        }
    }

    fn task(&self) -> Task {
        let trimmed = |text: &Option<String>| {
            let text = text.as_deref()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let described = trimmed(&self.title).or_else(|| match self.what.as_str() {
            "command_execution" => trimmed(&self.command),
            "dynamic_tool" => trimmed(&self.tool),
            _ => trimmed(&self.prompt),
        });
        let id = self.task_id().to_owned();
        Task {
            native: (id != self.key()).then(|| self.id.clone()),
            id,
            kind: Some(match self.what.as_str() {
                "subagent" => Kind::Subagent,
                "command_execution" if self.monitor => Kind::Monitor,
                "command_execution" => Kind::Command,
                _ => Kind::Task,
            }),
            description: described,
            child: self.child.clone(),
            ..Task::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunState {
    pub id: String,
    pub ordinal: i64,
    pub status: String,
}

/// What a thread's fold knows of work that can go on after a turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    pub pieces: Vec<Arc<Piece>>,
    /// The work each agent behind the thread reports, by the agent's thread.
    pub agents: Vec<(String, Vec<Task>)>,
    pub active_agent: Option<String>,
    pub runs: Vec<RunState>,
}

impl Work {
    /// The piece that shows a task: the item it names, else the one of its provider's id.
    fn piece(&self, task: &Task) -> Option<&Piece> {
        let pieces = { self.pieces.iter() }.map(Arc::as_ref);
        if let Some(item) = &task.item {
            return pieces.rev().find(|piece| piece.id == *item);
        }
        let key = task.native.as_deref().unwrap_or(&task.id);
        pieces.rev().find(|piece| {
            piece.key() == key
                || piece.id == key
                || (task.kind() == Kind::Subagent && piece.subagent.as_deref() == Some(&*task.id))
        })
    }

    /// Work left by earlier runs, as far as the loaded rows say.
    #[must_use]
    pub fn derive(&self) -> Vec<Task> {
        // Not `waiting`: the agent's turn is over, only the checkpoint is being saved.
        let live: Vec<&str> = { self.runs.iter() }
            .filter(|run| {
                matches!(
                    run.status.as_str(),
                    "queued" | "preparing" | "starting" | "running"
                )
            })
            .map(|run| run.id.as_str())
            .collect();
        let latest = { self.runs.iter() }
            .filter(|run| !live.contains(&run.id.as_str()))
            .max_by_key(|run| run.ordinal);
        let Some(latest) = latest else {
            return Vec::new();
        };
        if !matches!(
            latest.status.as_str(),
            "cancelled" | "completed" | "failed" | "interrupted" | "waiting"
        ) {
            return Vec::new();
        }
        let in_live =
            |run: &Option<String>| { run.as_deref() }.is_some_and(|run| live.contains(&run));
        // The agent's list is not tied to a run: a live run's own work is not behind it.
        let foreground: Vec<&str> = { self.pieces.iter() }
            .filter(|piece| in_live(&piece.run))
            .filter_map(|piece| piece.native.as_deref())
            .collect();
        let mut tasks: Vec<Task> = Vec::new();
        let agents = { self.agents.iter() }.filter(|(agent, _)| {
            { self.active_agent.as_deref() }.is_none_or(|active| active == agent)
        });
        for task in agents.flat_map(|(_, tasks)| tasks) {
            if !foreground.contains(&task.id.as_str()) && !tasks.iter().any(|t| t.id == task.id) {
                tasks.push(task.clone());
            }
        }
        let rolled_back = |run: &Option<String>| {
            { self.runs.iter() }
                .any(|old| run.as_deref() == Some(&old.id) && old.status == "rolled_back")
        };
        let pieces = { self.pieces.iter() }.filter(|piece| {
            piece.is_active()
                && !(piece.what == "dynamic_tool" && piece.persistent)
                && !in_live(&piece.run)
                && !rolled_back(&piece.run)
        });
        for piece in pieces {
            if !tasks.iter().any(|task| task.id == piece.task_id()) {
                tasks.push(piece.task());
            }
        }
        // Messages to one child thread are one agent.
        let mut children: Vec<String> = Vec::new();
        tasks.retain(|task| match &task.child {
            Some(child) if task.kind() == Kind::Subagent => {
                let new = !children.contains(child);
                children.push(child.clone());
                new
            }
            _ => true,
        });
        tasks
    }
}

/// One task with what the loaded rows add to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub task: Task,
    /// What it is called in a line: its description, else its kind.
    pub label: String,
    /// The command as it reads, without the shell around it.
    pub command: Option<String>,
    pub started: Option<Millis>,
    pub waiting: bool,
    /// The label is the command itself.
    pub label_is_command: bool,
    /// The item whose output can be followed.
    pub output: Option<String>,
    /// What its details say of how it stands; a running item says it by its time alone.
    pub status: Option<&'static str>,
    /// Since when its details count.
    pub counting: Option<Millis>,
    pub progress: Option<String>,
    /// The thread of a subagent, which its entry opens.
    pub child: Option<String>,
}

impl Shown {
    fn new(task: Task, work: &Work) -> Self {
        let piece = work.piece(&task);
        let command = task
            .command
            .clone()
            .or_else(|| piece.and_then(|piece| piece.command.clone()));
        let label = match (&task.description, task.kind()) {
            (Some(said), Kind::Subagent) => subagent_title(said),
            (Some(said), Kind::Command | Kind::Monitor) => command_text(said),
            (Some(said), Kind::Task) => said.clone(),
            (None, kind) => kind.noun().to_owned(),
        };
        let label = if label.trim().is_empty() {
            task.kind().noun().to_owned()
        } else {
            label
        };
        let child = { task.child.clone() }.or_else(|| piece.and_then(|piece| piece.child.clone()));
        let label_is_command = { piece.and_then(|piece| piece.command.as_deref()) }
            .is_some_and(|command| command_text(command) == label);
        let running = piece.filter(|piece| piece.status == "running");
        let waiting = piece.is_some_and(|piece| piece.status == "waiting") || task.holds();
        let counting = piece
            .filter(|piece| piece.is_active())
            .and_then(|piece| piece.started);
        let ticks = running.is_some() && !waiting && counting.is_some();
        Self {
            status: (!ticks).then_some(if waiting { "Waiting" } else { "Running" }),
            counting,
            waiting,
            label,
            command: command.as_deref().map(command_text),
            started: piece.and_then(|piece| piece.started),
            label_is_command,
            child,
            output: running
                .filter(|piece| piece.what == "command_execution")
                .map(|piece| piece.id.clone()),
            progress: piece
                .filter(|piece| piece.what == "subagent")
                .and_then(|piece| piece.progress.as_deref())
                .map(|said| said.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|said| !said.is_empty()),
            task,
        }
    }

    /// The heading of its details: the description where it says more than the command.
    #[must_use]
    pub fn heading(&self) -> Option<String> {
        let said = self.task.description.as_deref();
        let command = self.task.command.as_deref().map(str::trim);
        match said {
            Some(said) if Some(said) != command && Some(command_text(said)) != self.command => {
                Some(said.to_owned())
            }
            _ if self.command.is_some() => None,
            _ => Some(self.task.kind().noun().to_owned()),
        }
    }

    /// The details say more than the line does.
    #[must_use]
    pub fn adds_to_line(&self) -> bool {
        let command = self.command.as_deref();
        { self.task.description.as_deref() }
            .is_some_and(|said| Some(said) != command && said != self.label)
            || command.is_some_and(|command| command != self.label)
            || self.task.child.is_some()
    }
}

/// One line over the message field.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// "Action required", which stands apart from the thread's own work.
    pub for_user: bool,
    pub title: String,
    pub detail: Option<String>,
    /// In the order they are listed.
    pub tasks: Vec<Shown>,
}

impl Line {
    /// Each thing the user has to do, in the order they are listed.
    #[must_use]
    pub fn needs(&self) -> Vec<Need> {
        action::needs(&self.tasks)
    }

    /// Since when the only task runs.
    #[must_use]
    pub fn started(&self) -> Option<Millis> {
        match &*self.tasks {
            [only] => only.started,
            _ => None,
        }
    }

    /// "Details" says something the line does not.
    #[must_use]
    pub fn has_details(&self) -> bool {
        match &*self.tasks {
            [only] => {
                only.adds_to_line()
                    || only.output.is_some()
                    // The web app measures whether the line is cut off.
                    || only.label.chars().count() > 60
            }
            _ => true,
        }
    }

    /// Commands and monitors only, which have the terminal's sign.
    #[must_use]
    pub fn all_commands(&self) -> bool {
        self.tasks
            .iter()
            .all(|shown| shown.task.kind() != Kind::Subagent)
    }
}

/// The turn that finished background work started, as one line and what it opens to
/// (`describeWake`, `wakeText`).
#[derive(Clone, Debug, PartialEq)]
pub struct Wake {
    pub words: String,
    /// `command`, `monitor`, `subagent`, `delegated_task`, `background_task` or `system`.
    pub source: String,
    pub failed: bool,
    /// The server's own line, by which the message that woke the agent is found.
    pub summary: String,
    pub body: String,
    /// The subagent's thread it can open.
    pub child: Option<String>,
    /// How the work ended, as the server says it.
    pub outcome: String,
    /// The delegated tasks it reports, where it names them.
    pub tasks: Option<Vec<String>>,
    /// What is known of the subagent it tells of, once the thread's records are read.
    pub report: Option<Box<Report>>,
    /// The pull requests a watch tells of.
    pub pulls: Vec<PullNews>,
}

/// What a watch tells of one pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullNews {
    pub number: u64,
    /// The phrases after its number, and whether each tells of a failure.
    pub facts: Vec<(String, bool)>,
    /// Its checks and comments, from the message.
    pub detail: Option<String>,
}

impl Wake {
    #[must_use]
    pub fn of(source: &str, outcome: &str, summary: &str, detail: Option<&str>) -> Self {
        let source = match source {
            "background_command" => "command",
            source => source,
        };
        let pulls = match source {
            "monitor" => pull_news(summary),
            _ => Vec::new(),
        };
        let words = match pulls.len() {
            0 | 1 => woke(source, outcome, summary, detail),
            _ => Some(several(&pulls)),
        };
        Self {
            words: words.unwrap_or_else(|| summary.to_owned()),
            source: source.to_owned(),
            failed: outcome == "failed",
            summary: summary.to_owned(),
            body: { detail.filter(|detail| !detail.trim().is_empty()) }
                .unwrap_or(summary)
                .to_owned(),
            child: None,
            outcome: outcome.to_owned(),
            tasks: None,
            report: None,
            pulls,
        }
    }
}

/// The server's summary in a person's words. None where it has no shape that is known, such as a
/// report of several.
fn woke(source: &str, outcome: &str, summary: &str, detail: Option<&str>) -> Option<String> {
    if source == "monitor" && summary.starts_with('#') {
        return pull_request(summary);
    }
    let (name, verbs): (&str, &[&str]) = match source {
        "command" => ("Command", &[]),
        "subagent" => ("Subagent", &[]),
        "monitor" => ("Monitor", &[]),
        "background_task" => ("Background task", &[]),
        "delegated_task" => (
            "Delegated task",
            &["finished", "failed", "stopped", "has a question"],
        ),
        _ => return None,
    };
    let delegated = !verbs.is_empty();
    let verbs = if delegated {
        verbs
    } else {
        &[
            "finished",
            "failed",
            "was stopped",
            "updated",
            "reported new output",
        ]
    };
    let (rest, exit) = match summary
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once(" (exit "))
    {
        Some((rest, code)) if !delegated => match code.parse::<i64>() {
            Ok(code) => (rest, Some(code)),
            Err(_) => (summary, None),
        },
        _ => (summary, None),
    };
    let what = verbs
        .iter()
        .find_map(|verb| rest.strip_suffix(verb)?.strip_suffix(' '))?;
    // The noun of another kind of work, when the summary's shape is not this source's.
    let nouns = if delegated {
        &[name][..]
    } else {
        &["Command", "Subagent", "Monitor", "Background task"]
    };
    let labelled = nouns.iter().find_map(|noun| what.strip_prefix(noun))?;
    let subject = match labelled {
        "" => None,
        labelled => Some(labelled.strip_prefix(" \"")?.strip_suffix('"')?),
    };
    // The full label the summary cut, when the detail has it.
    let subject = subject.map(|label| {
        let first = detail.and_then(|detail| detail.trim().lines().next());
        match (label.strip_suffix('…'), first.map(str::trim)) {
            (Some(cut), Some(first)) if first.starts_with(cut) => first,
            _ => label,
        }
    });
    let ended = match outcome {
        "failed" => "failed",
        "cancelled" => "stopped",
        "updated" if delegated => "has a question",
        "updated" => "reported",
        _ => "finished",
    };
    let mut words = format!("{name} {ended}");
    if let Some(code) = exit.filter(|code| *code != 0) {
        words.push_str(&format!(" (exit {code})"));
    }
    if let Some(subject) = subject.filter(|subject| !subject.is_empty()) {
        words.push_str(": ");
        words.push_str(subject);
    }
    Some(words)
}

/// The sections of a watch's summary, `#12: checks failed; #13: merged`; none when one of them
/// has another shape (`pullRequestSections`).
fn pull_news(summary: &str) -> Vec<PullNews> {
    let section = |part: &str| {
        let (number, facts) = part.strip_prefix('#')?.split_once(": ")?;
        let fact = |fact: &str| match fact {
            "checks finished" => ("checks still failing".to_owned(), true),
            "checks await approval" => ("checks need approval".to_owned(), false),
            "checks failed" | "merge conflict" | "removed from merge queue" => {
                (fact.to_owned(), true)
            }
            fact => (fact.to_owned(), false),
        };
        Some(PullNews {
            number: number.parse().ok()?,
            facts: facts.split(", ").map(fact).collect(),
            detail: None,
        })
    };
    let sections: Option<Vec<PullNews>> = summary.split("; ").map(section).collect();
    sections.unwrap_or_default()
}

/// Several pull requests read as a count per fact.
fn several(pulls: &[PullNews]) -> String {
    const COUNTS: [(&[&str], &str, &str); 10] = [
        (
            &["checks failed", "checks still failing"],
            "failed",
            "failed",
        ),
        (&["merge conflict"], "with conflicts", "with conflicts"),
        (
            &["removed from merge queue"],
            "out of the merge queue",
            "out of the merge queue",
        ),
        (&["rebase required"], "needs a rebase", "need a rebase"),
        (&["checks need approval"], "needs approval", "need approval"),
        (&["new comments"], "with new comments", "with new comments"),
        (&["checks passed"], "passed", "passed"),
        (&["no checks reported"], "without checks", "without checks"),
        (&["merged"], "merged", "merged"),
        (&["closed"], "closed", "closed"),
    ];
    let counts = COUNTS.iter().filter_map(|(facts, one, more)| {
        let has = |pull: &&PullNews| {
            { pull.facts.iter() }.any(|(fact, _)| facts.contains(&fact.as_str()))
        };
        let count = pulls.iter().filter(has).count();
        let words = if count == 1 { one } else { more };
        (count > 0).then(|| format!("{count} {words}"))
    });
    let counts = counts.collect::<Vec<_>>().join(", ");
    let head = format!("{} pull requests", pulls.len());
    if counts.is_empty() {
        head
    } else {
        format!("{head}: {counts}")
    }
}

/// The list of checks and comments under one pull request (`wakePullRequestDetail`).
#[must_use]
pub fn pull_detail(told: &str, number: u64) -> Option<String> {
    let head = format!("Update on pull request #{number} ");
    let mut lines = told.lines().skip_while(|line| !line.starts_with(&head));
    lines.next()?;
    let listed = lines
        .take_while(|line| !line.starts_with("Update on pull request #"))
        .filter(|line| line.trim_start_matches(' ').starts_with("- ") && !line.starts_with("   "));
    let listed = listed.collect::<Vec<_>>().join("\n");
    (!listed.is_empty()).then_some(listed)
}

/// The update of one watched pull request; several keep the server's words.
fn pull_request(summary: &str) -> Option<String> {
    let (number, facts) = summary.strip_prefix('#')?.split_once(": ")?;
    if summary.contains("; ") || number.parse::<u64>().is_err() {
        return None;
    }
    let facts: Vec<&str> = facts.split(", ").collect();
    if let Some(end) = facts
        .iter()
        .find(|fact| matches!(**fact, "merged" | "closed"))
    {
        return Some(format!("#{number} {end}"));
    }
    let facts: Vec<&str> = { facts.into_iter() }
        .map(|fact| match fact {
            "checks finished" => "checks still failing",
            "checks await approval" => "checks need approval",
            fact => fact,
        })
        .collect();
    Some(format!("#{number}: {}", facts.join(", ")))
}

/// The time a line counts: tenths for the first ten seconds (`formatLiveDuration`).
#[must_use]
pub fn elapsed(length: Millis) -> String {
    let length = length.max(0);
    if length >= 10_000 {
        return crate::time::duration(length);
    }
    format!("{}.{}s", length / 1_000, length / 100 % 10)
}

/// The time in the details (`formatElapsedSeconds`).
#[must_use]
pub fn elapsed_seconds(length: Millis) -> String {
    let seconds = length.max(0) / 1_000;
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds}s"),
        (0, minutes, seconds) => format!("{minutes}m {seconds:02}s"),
        (hours, minutes, _) => format!("{hours}h {minutes:02}m"),
    }
}

/// The two lines: what only the user can finish, and the rest.
#[must_use]
pub fn lines(tasks: Vec<Task>, work: &Work) -> (Option<Line>, Option<Line>) {
    let (user, own): (Vec<Task>, Vec<Task>) = tasks.into_iter().partition(|task| task.needs_user);
    (line(user, work, true), line(own, work, false))
}

fn line(tasks: Vec<Task>, work: &Work, for_user: bool) -> Option<Line> {
    if tasks.is_empty() {
        return None;
    }
    let mut tasks: Vec<Shown> = { tasks.into_iter() }
        .map(|task| Shown::new(task, work))
        .collect();
    tasks.sort_by_key(|shown| {
        (
            !shown.task.needs_user,
            match shown.task.kind() {
                Kind::Subagent => 0,
                Kind::Command => 1,
                Kind::Monitor => 2,
                Kind::Task => 3,
            },
        )
    });
    let waiting = tasks.iter().any(|shown| shown.task.holds());
    let doing = if waiting { "Waiting" } else { "Running" };
    let title = match &*tasks {
        _ if for_user => match action::needs(&tasks).len() {
            0 | 1 => "Action required".to_owned(),
            count => format!("{count} actions required"),
        },
        [only] if only.label == only.task.kind().noun() => {
            let on = if waiting { " on" } else { "" };
            format!("{doing}{on} {}", only.task.kind().a_noun())
        }
        [only] if only.label_is_command || only.label.contains('\n') => {
            format!("{doing} {}", only.label)
        }
        [only] => format!("{doing} · {}", only.label),
        many => {
            let on = if waiting { " on" } else { "" };
            format!("{doing}{on} {}", counted(many))
        }
    };
    let detail = match &*tasks {
        // Without a word of the agent's they are listed as the rest is.
        _ if for_user && tasks.iter().all(|shown| shown.task.action.is_none()) => {
            Some(named(&tasks))
        }
        _ if for_user => {
            let words = action::needs(&tasks).into_iter().map(|need| need.words);
            Some(words.collect::<Vec<_>>().join(" \u{b7} "))
        }
        [only] => only.progress.clone(),
        many => { many.iter() }
            .rev()
            .find_map(|one| Some(format!("{}: {}", one.label, one.progress.as_deref()?)))
            .or_else(|| Some(named(many))),
    };
    Some(Line {
        for_user,
        title,
        detail,
        tasks,
    })
}

/// `2 commands and 1 monitor`.
fn counted(tasks: &[Shown]) -> String {
    let mut counts: Vec<(Kind, usize)> = Vec::new();
    for shown in tasks {
        let kind = shown.task.kind();
        match counts.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, count)) => *count += 1,
            None => counts.push((kind, 1)),
        }
    }
    let parts: Vec<String> = { counts.into_iter() }
        .map(|(kind, count)| {
            let many = if count == 1 { "" } else { "s" };
            format!("{count} {}{many}", kind.noun())
        })
        .collect();
    joined(&parts)
}

fn joined(parts: &[String]) -> String {
    match parts {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => parts.concat(),
    }
}

/// The labels in a row; several watched pull requests read as one.
fn named(tasks: &[Shown]) -> String {
    let watches: Vec<&Shown> = { tasks.iter() }
        .filter(|shown| shown.task.is_watch() && shown.task.id.contains('#'))
        .collect();
    if tasks.len() < 2 || watches.len() < 2 {
        let labels: Vec<&str> = tasks.iter().map(|shown| shown.label.as_str()).collect();
        return labels.join(", ");
    }
    let number = |shown: &Shown| {
        let at = shown.task.id.rfind('#').unwrap_or_default();
        shown.task.id[at..].to_owned()
    };
    let mut numbers: Vec<String> = watches.iter().map(|one| number(one)).collect();
    let mut unique = numbers.clone();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() != numbers.len() {
        numbers = { watches.iter() }
            .map(|one| one.task.id[WATCH.len()..].to_owned())
            .collect();
    }
    let first = &watches[0].task.id;
    let labels: Vec<String> = { tasks.iter() }
        .filter_map(|shown| {
            if shown.task.id == *first {
                Some(format!("Watching pull requests {}", joined(&numbers)))
            } else {
                let watch = watches.iter().any(|one| one.task.id == shown.task.id);
                (!watch).then(|| shown.label.clone())
            }
        })
        .collect();
    labels.join(", ")
}

/// Upstream's `formatSubagentDisplayTitle`.
fn subagent_title(title: &str) -> String {
    let title = match title.get(..9) {
        Some(head) if head.eq_ignore_ascii_case("subagent:") => title[9..].trim_start(),
        _ => title,
    };
    let path = title.strip_prefix("/root/").map(|path| {
        let path = path.strip_suffix('/').unwrap_or(path);
        path.rsplit('/').next().unwrap_or(path)
    });
    let words: Vec<String> = { path.unwrap_or_default() }
        .split(|c: char| c == '_' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut letters = word.chars();
            { letters.next() }.map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        })
        .collect();
    if words.is_empty() {
        title.to_owned()
    } else {
        words.join(" ")
    }
}

/// The language a command's words are coloured as (`commandHighlightLanguage`): PowerShell when it
/// names PowerShell or starts as its scripts do, else the shell's. The web app looks for those
/// signs in the later parts of a command too; this only at its start.
#[must_use]
pub fn command_language(command: &str) -> &'static str {
    let command = command.trim();
    let called = command.strip_prefix('&').unwrap_or(command).trim_start();
    let program = match called.strip_prefix(['"', '\'']) {
        Some(quoted) => quoted.split(['"', '\'']).next(),
        None => called.split_whitespace().next(),
    };
    let program = program.unwrap_or_default();
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let variable = ["$env:", "$global:", "$local:", "$script:"];
    let powershell = matches!(name, "powershell" | "pwsh")
        || command.starts_with('&') && !command.starts_with("&>") && !called.is_empty()
        || variable.iter().any(|one| {
            command
                .get(..one.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(one))
        });
    if powershell { "powershell" } else { "sh" }
}

/// A command without the `bash -lc '…'` around it, and with its control characters visible
/// (`commandDisplayText`).
#[must_use]
pub fn command_text(command: &str) -> String {
    let command = command.trim();
    let script = inline_scripts::wrapped(command);
    { script.as_deref().unwrap_or(command).chars() }
        .map(|c| match c {
            '\t' | '\n' | '\r' => c,
            '\u{7f}' => '␡',
            c if c < ' ' => char::from_u32(0x2400 + u32::from(c)).unwrap_or(c),
            c => c,
        })
        .collect()
}

/// Stops the thread's run and what it left running (`thread.stop`, the web app's Stop).
#[must_use]
pub fn stop(thread: &str) -> Value {
    json!({"type": "thread.stop", "threadId": thread})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::ThreadFold;

    fn task(raw: Value) -> Task {
        Task::read(&serde_json::from_value(raw).unwrap()).unwrap()
    }

    fn command(id: &str, description: &str) -> Task {
        task(
            json!({"taskId": id, "kind": "command", "description": description,
            "command": "sleep 100"}),
        )
    }

    fn title_of(tasks: Vec<Task>) -> String {
        lines(tasks, &Work::default()).1.unwrap().title
    }

    /// As the server's own fold has it (`another_thing_to_do_is_another_wait` in `talia-fold`).
    #[test]
    fn a_wait_for_the_user_keeps_its_time() {
        let marked = |lists: &[Value]| -> Vec<Option<String>> {
            let mut before: Vec<BackgroundTask> = Vec::new();
            let each = lists.iter().enumerate().map(|(index, more)| {
                let mut task = json!({"taskId": "a", "kind": "command"});
                let fields = more.as_object().unwrap().clone();
                task.as_object_mut().unwrap().extend(fields);
                let mut now: Vec<BackgroundTask> = serde_json::from_value(json!([task])).unwrap();
                stamp(&mut now, &before, Some(&format!("event {index}")));
                before = now;
                before[0].needs_user_action_at.clone()
            });
            each.collect()
        };
        let at = |time: &str| Some(time.to_owned());
        let asks = |words: &str| json!({"needsUserAction": true, "userAction": {"action": words}});
        let said = json!({"needsUserAction": true, "needsUserActionAt": "earlier",
            "userAction": {"action": "Sign in"}});
        assert_eq!(
            marked(&[said, asks("Sign in"), asks("Press Allow")]),
            [at("earlier"), at("earlier"), at("event 2")]
        );
        assert_eq!(
            marked(&[asks("Sign in"), json!({}), asks("Sign in")]),
            [at("event 0"), None, at("event 2")]
        );
    }

    #[test]
    fn a_commands_words_are_coloured_as_the_shell_it_is_of() {
        for (command, language) in [
            ("cargo test -p core", "sh"),
            ("pwsh -NoProfile -Command Get-Date", "powershell"),
            (
                "\"C:\\Program Files\\PowerShell\\pwsh.exe\" -c 1",
                "powershell",
            ),
            ("& \"tool.exe\" run", "powershell"),
            ("$env:RUST_LOG='debug'; cargo run", "powershell"),
            ("&> out.log make", "sh"),
            ("echo pwsh", "sh"),
        ] {
            assert_eq!(command_language(command), language, "{command}");
        }
    }

    #[test]
    fn a_line_says_what_runs_as_the_web_app_does() {
        assert_eq!(title_of(vec![command("a", "Sleep")]), "Running · Sleep");
        let bare = task(json!({"taskId": "a", "kind": "monitor"}));
        assert_eq!(title_of(vec![bare]), "Running a monitor");
        let awaited = task(json!({"taskId": "a", "kind": "command", "awaited": true}));
        assert_eq!(title_of(vec![awaited]), "Waiting on a command");
        let agent = task(json!({"taskId": "s", "kind": "subagent",
            "description": "/root/look_around"}));
        assert_eq!(title_of(vec![agent.clone()]), "Waiting · Look Around");
        let watched = task(json!({"taskId": "w", "kind": "monitor", "description": "Logs"}));
        let two = vec![watched, command("b", "Build"), command("c", "Serve")];
        let (user, own) = lines(two, &Work::default());
        let own = own.unwrap();
        assert!(user.is_none());
        assert_eq!(own.title, "Running 2 commands and 1 monitor");
        assert_eq!(own.detail.as_deref(), Some("Build, Serve, Logs"));
        let many = vec![agent, command("b", "Build")];
        assert_eq!(title_of(many), "Waiting on 1 subagent and 1 command");
    }

    #[test]
    fn what_only_the_user_can_finish_has_a_line_of_its_own() {
        let signing = task(json!({"taskId": "a", "kind": "command", "awaited": true,
            "needsUserAction": true, "description": "Sign in"}));
        let (user, own) = lines(vec![signing, command("b", "Build")], &Work::default());
        let user = user.unwrap();
        assert_eq!(
            (user.title.as_str(), user.detail.as_deref()),
            ("Action required", Some("Sign in"))
        );
        assert_eq!(own.unwrap().title, "Running · Build");
    }

    #[test]
    fn the_agents_sentence_stands_for_the_work_that_waits() {
        let wait = |id: &str, action: &str| {
            task(json!({"taskId": id, "kind": "command", "awaited": true,
                "needsUserAction": true, "description": "gh run watch",
                "userAction": {"action": action}}))
        };
        let move_ = || wait("a", "Approve the move");
        // One request for two commands is one thing to do.
        let (user, _) = lines(
            vec![move_(), wait("b", "Approve the move")],
            &Work::default(),
        );
        let user = user.unwrap();
        assert_eq!(user.title, "Action required");
        assert_eq!(user.detail.as_deref(), Some("Approve the move"));
        assert_eq!(user.needs()[0].tasks, ["a", "b"]);
        let (user, _) = lines(vec![move_(), wait("b", "Sign in")], &Work::default());
        let user = user.unwrap();
        assert_eq!(user.title, "2 actions required");
        assert_eq!(
            user.detail.as_deref(),
            Some("Approve the move \u{b7} Sign in")
        );
    }

    fn piece(id: &str, status: &str, run: &str) -> Arc<Piece> {
        Arc::new(Piece {
            id: format!("item:{id}"),
            what: "command_execution".into(),
            status: status.into(),
            run: Some(run.into()),
            native: Some(id.into()),
            command: Some("bash -lc 'make serve'".into()),
            started: Some(5),
            ..Piece::default()
        })
    }

    fn run(id: &str, ordinal: i64, status: &str) -> RunState {
        RunState {
            id: id.into(),
            ordinal,
            status: status.into(),
        }
    }

    #[test]
    fn earlier_work_stays_listed_while_a_later_run_is_live() {
        let work = Work {
            pieces: vec![
                piece("old", "running", "one"),
                piece("new", "running", "two"),
                piece("done", "completed", "one"),
            ],
            agents: vec![
                ("agent".into(), vec![command("kept", "Sleep")]),
                ("other".into(), vec![command("gone", "Sleep")]),
            ],
            active_agent: Some("agent".into()),
            runs: vec![run("one", 1, "completed"), run("two", 2, "running")],
        };
        let tasks = work.derive();
        let ids: Vec<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids, ["kept", "old"]);
        let own = lines(tasks, &work).1.unwrap();
        let old = &own.tasks[1];
        assert_eq!(old.label, "make serve");
        assert_eq!(old.started, Some(5));
        assert_eq!(old.output.as_deref(), Some("item:old"));
        // Nothing is behind the thread before its first run ended.
        let first = Work {
            runs: vec![run("one", 1, "running")],
            ..work
        };
        assert_eq!(first.derive(), []);
    }

    #[test]
    fn what_has_ended_is_told_as_the_web_app_tells_it() {
        let told = |source, outcome, summary| Wake::of(source, outcome, summary, None).words;
        assert_eq!(
            told("command", "completed", "Command \"Build the app\" finished"),
            "Command finished: Build the app"
        );
        assert_eq!(
            told("command", "failed", "Command \"make\" failed (exit 2)"),
            "Command failed (exit 2): make"
        );
        assert_eq!(
            told("monitor", "updated", "Monitor \"Logs\" reported new output"),
            "Monitor reported: Logs"
        );
        assert_eq!(
            told("monitor", "cancelled", "Monitor was stopped"),
            "Monitor stopped"
        );
        assert_eq!(
            told("monitor", "updated", "#12: checks finished, new comments"),
            "#12: checks still failing, new comments"
        );
        assert_eq!(
            told("command", "completed", "2 commands finished"),
            "2 commands finished"
        );
        let cut = Wake::of(
            "subagent",
            "completed",
            "Subagent \"Look at th…\" finished",
            Some("Look at the files\nthen report"),
        );
        assert_eq!(cut.words, "Subagent finished: Look at the files");
        assert_eq!(cut.body, "Look at the files\nthen report");
    }

    #[test]
    fn a_watch_of_several_pull_requests_is_counted() {
        let summary = "#4: checks failed, new comments; #5: merged; #6: checks finished";
        let wake = Wake::of("monitor", "updated", summary, None);
        assert_eq!(
            wake.words,
            "3 pull requests: 2 failed, 1 with new comments, 1 merged"
        );
        assert_eq!(
            wake.pulls[2].facts,
            [("checks still failing".to_owned(), true)]
        );
        let told = "Update on pull request #4 of acme:\n- unit: failed\n  - one test\n     deep\n\
                    more\nUpdate on pull request #5 of acme:\nIt was merged.";
        let listed = Some("- unit: failed\n  - one test".to_owned());
        assert_eq!(pull_detail(told, 4), listed);
        assert_eq!(pull_detail(told, 5), None);
    }

    #[test]
    fn a_command_is_shown_without_its_shell() {
        assert_eq!(command_text("/bin/zsh -lc 'pnpm dev'"), "pnpm dev");
        assert_eq!(command_text("bash -c \"ls\""), "ls");
        assert_eq!(command_text("bash -lc 'a' 'b'"), "bash -lc 'a' 'b'");
        assert_eq!(command_text("echo \u{1b}[1m"), "echo ␛[1m");
    }

    #[test]
    fn the_server_reads_the_stop() {
        let mut sent = stop("thread");
        sent["commandId"] = json!("command:test");
        let read: talia_contracts_rpc::OrchestrationV2Command =
            serde_json::from_value(sent).unwrap();
        assert!(
            matches!(
                read,
                talia_contracts_rpc::OrchestrationV2Command::ThreadStop(_)
            ),
            "{read:?}"
        );
    }

    /// What `wakeMessageBody` shows: the message that woke the agent, when it has the output.
    #[test]
    fn an_ended_command_opens_to_the_output_it_was_told_with() {
        let summary = "Command \"Serve\" failed";
        let told = "Serve failed.\n\nOutput tail:\nport 4000 is taken";
        let item = json!({"id": "woke", "type": "notification", "runId": "r", "status": "completed",
            "source": {"kind": "command"}, "outcome": "failed", "summary": summary});
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "runs": [], "turnItems": [],
            "messages": [{"id": "m", "role": "user", "runId": "r", "text": told,
                "notification": {"summary": summary}}],
            "visibleTurnItems": [{"position": 0, "visibility": "local", "item": item}],
        }});
        let mut fold = ThreadFold::new("t");
        fold.apply(serde_json::from_value(snapshot).unwrap())
            .unwrap();
        let view = fold.view();
        let Some(crate::thread::Kind::Wake(wake)) = view.items.first().map(|item| &item.kind)
        else {
            panic!("no wake row: {:?}", view.items);
        };
        assert_eq!(wake.body, told);
    }
}
