//! One fold for a whole turn, however often it was steered: "One line per finished turn"
//! (`oneFoldPerTurn`) and "Fold each turn's work" (`turnWorkFoldEnabled`). The latter is as `deriveTurnFolds` of the web app's `MessagesTimeline.logic.ts` makes
//! it, with `deriveTurns` of `MessagesTimeline.turns.ts` and the rules of `turnFoldReplies.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use regex::Regex;

mod attempts;

use super::times::{Phase, Report, Stamps, stamp};
use super::{Calls, Folds, Row, agents_in_sight, edited, shown_state};
use crate::changes;
use crate::question_words;
use crate::requests::{Approval, Reply};
use crate::thread::agent::State;
use crate::thread::{Item, Kind, RunStatus, RunTimes, Status, ThreadView, Tool, ToolKind};
use crate::time::{Millis, clock, duration};
use crate::work;

/// How a turn that is over ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Worked,
    Stopped,
    Failed,
    /// The provider refused for a usage limit.
    Limited,
}

impl Ending {
    /// Why one went wrong is read without opening anything (`turnFoldStartsOpen`).
    #[must_use]
    pub fn starts_open(self) -> bool {
        matches!(self, Self::Failed | Self::Limited)
    }
}

/// What the line of a turn's fold tells beside its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnEnd {
    pub ending: Ending,
    /// There is something to open.
    pub foldable: bool,
    /// Why it failed, under the line.
    pub said: Option<String>,
    /// What stopped it, where that was not the user.
    pub interrupted: Option<String>,
    /// When a usage limit ends.
    pub reset: Option<Millis>,
    /// What woke the agent for this turn; the note itself is the first row inside.
    pub woken: Option<String>,
}

/// Under the line of a turn a usage limit ended: what was said, and when it can be tried again
/// (`TurnFoldRetryNotice`).
#[must_use]
pub fn retry_after(said: Option<&str>, reset: Millis, now: Millis) -> String {
    let said = said.map_or_else(String::new, |said| format!("{said} "));
    let zone = jiff::tz::TimeZone::system();
    let zone = { zone.iana_name() }.map_or_else(String::new, |zone| format!(" ({zone})"));
    format!("{said}Retry after {}{zone}.", clock(reset, now))
}

/// The line of a running turn as the head of its work (`applyWorkingWindow`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    pub key: String,
    /// All of the work shows, not only its end.
    pub open: bool,
    /// Some of it is left out, or could be.
    pub foldable: bool,
    /// The lines added and removed so far.
    pub diff: Option<(u64, u64)>,
    /// What is wrong at the moment, told on the line.
    pub trouble: Option<Trouble>,
}

/// The one thing that the "Working" line says beside its time (`WorkingBarSlot`), the most urgent
/// first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// An approval waits, in the row of this item.
    Approval { row: String, words: String },
    /// A question waits, in words without the signs of Markdown.
    Question(String),
    /// The provider is trying a dropped connection again.
    Reconnecting,
    /// The last run of the tests failed, with how many of them where it says.
    TestsFailed(Option<u64>),
    /// The worktree of the turn could not be set up. Its card scrolls away as work arrives.
    SetupFailed,
}

impl Trouble {
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Approval { words, .. } | Self::Question(words) => words.clone(),
            Self::SetupFailed => "Setup failed".to_owned(),
            Self::Reconnecting => "Reconnecting".to_owned(),
            Self::TestsFailed(None) => "Tests failed".to_owned(),
            Self::TestsFailed(Some(1)) => "1 test failed".to_owned(),
            Self::TestsFailed(Some(count)) => format!("{count} tests failed"),
        }
    }
}

/// `pendingApprovalSlotLabel`.
fn approve(approval: &Approval) -> String {
    let what = match approval.what.as_str() {
        "command" => {
            let is_variable = |word: &str| {
                word.split_once('=').is_some_and(|(name, _)| {
                    name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
                        && name
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                })
            };
            let words = approval.prompt.split_whitespace();
            let words: Vec<&str> = words.filter(|word| !is_variable(word)).take(2).collect();
            match words.is_empty() {
                true => "command".to_owned(),
                false => words.join(" "),
            }
        }
        "file-read" => "file read".to_owned(),
        "file-change" => "file change".to_owned(),
        "mcp-elicitation" if approval.app.is_empty() => "app access".to_owned(),
        "mcp-elicitation" => approval.app.clone(),
        _ => "permission".to_owned(),
    };
    format!("Approve {what}")
}

/// What of the thread waits for the user (`timelinePendingRequest`): an approval before a question.
/// One that a message may answer later counts only while the thread is listed as asking.
pub(super) fn waits(thread: &ThreadView, asks: bool) -> Option<Trouble> {
    let approval = thread.items.iter().find_map(|item| match &item.kind {
        Kind::Approval(approval) if approval.waiting.pending => Some(Trouble::Approval {
            row: item.id.clone(),
            words: approve(approval),
        }),
        _ => None,
    });
    approval.or_else(|| {
        let questions = thread.items.iter().filter_map(|item| match &item.kind {
            Kind::Question(asked) if asked.waiting.pending => Some(asked),
            _ => None,
        });
        let asked = questions.min_by_key(|asked| asked.waiting.since)?;
        let blocks = asks || asked.waiting.reply != Reply::Message;
        let question = asked.questions.first().filter(|_| blocks)?;
        Some(Trouble::Question(question_words::line(&question.question)))
    })
}

/// `commandRunsTests`.
static TESTS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"(?i)(?:^|[\s;&|(/])(?:vitest|jest|pytest|mocha|ava|rspec|phpunit|ctest|playwright\s+test|(?:bun|deno|go|cargo|dotnet|mix|swift|npm|pnpm|yarn|vp)\s+(?:run\s+)?test(?::\S+)?|(?:npm|pnpm|yarn|bun)\s+(?:run\s+)?t(?:est)?)(?:$|[\s;&|)])",
    )
});

/// A provider trying again comes before failed tests; the latest test run decides those.
fn trouble(thread: &ThreadView, taken: &[Arc<Item>]) -> Option<Trouble> {
    let error = { taken.iter().rev() }.find(|item| matches!(item.kind, Kind::Error(_)));
    if error.is_some_and(|item| stamp(&thread.stamps, item).retrying) {
        return Some(Trouble::Reconnecting);
    }
    let tests = taken.iter().rev().find(|item| {
        matches!(&item.kind, Kind::Tool(tool)
            if tool.kind == ToolKind::Command && matches(&TESTS, &tool.subject))
    })?;
    (tests.status != Status::Running && work::failed(tests))
        .then(|| Trouble::TestsFailed(stamp(&thread.stamps, tests).failed_tests))
}

/// What of the running turn's work is opened, by its run.
#[must_use]
pub fn history_key(run: &str) -> String {
    format!("work:{run}")
}

/// How much of the end of the work shows while it is closed, and about what a row takes of it
/// (`WORKING_WINDOW_COLLAPSED_HEIGHT`).
const SHUT: usize = 220;
const STEP: usize = 30;
const LINE: usize = 22;
/// About how many characters a line of the conversation holds.
const ACROSS: usize = 80;

fn height(item: &Item) -> usize {
    match &item.kind {
        Kind::Assistant { text, .. } => {
            let lines = text.lines().map(|line| length(line) / ACROSS + 1);
            16 + LINE * lines.sum::<usize>()
        }
        _ => STEP,
    }
}

/// The work of a running turn, taken out of `rows` to stand under its line.
pub(super) struct Window {
    /// The row its line comes before.
    pub at: usize,
    pub rows: Vec<Row>,
    pub history: History,
    /// Nothing at its end moves, so the agent is thinking.
    pub thinking: bool,
}

/// What a running turn has done goes under its line, which moves below the last word that was
/// sent into the turn. What it says last, and what one can act on, stays where it is.
pub(super) fn window(
    rows: &mut Vec<Row>,
    thread: &ThreadView,
    run: &str,
    (open, asking): (&HashSet<String>, &HashSet<String>),
    elsewhere: &HashMap<&str, Option<&str>>,
) -> Window {
    // The turn under way begins at the last word, or wake, that did not arrive during a turn.
    let mut seen: HashSet<&str> = HashSet::new();
    let mut begins = vec![];
    let mut mid = HashSet::new();
    let mut replies = HashSet::new();
    let mut last_reply = None;
    for item in thread.items.iter() {
        // A steer not read yet is below the work, and has ended no reply (`rows_folded`).
        if matches!(item.kind, Kind::User { steer: Some(_), .. }) && item.status == Status::Running
        {
            continue;
        }
        let run = run_of(item, elsewhere);
        let again = run.is_some_and(|run| !seen.insert(run));
        let within = match item.kind {
            Kind::User { .. } => steers(&thread.stamps, item, again),
            _ => again,
        };
        match item.kind {
            Kind::User { .. } | Kind::Wake(_) if !within => {
                begins.push(item.id.as_str());
                last_reply = None;
            }
            Kind::User { .. } => {
                mid.insert(item.id.as_str());
                replies.extend(last_reply.take());
            }
            Kind::Wake(_) => {
                mid.insert(item.id.as_str());
            }
            Kind::Assistant { .. } => last_reply = Some(item.id.as_str()),
            _ => {}
        }
    }
    let begins: HashSet<&str> = begins.into_iter().collect();
    let item_of = |row: &Row| match row {
        Row::Item(item) | Row::Answer(item) => Some(Arc::clone(item)),
        _ => None,
    };
    let start = { rows.iter() }
        .rposition(|row| item_of(row).is_some_and(|item| begins.contains(item.id.as_str())))
        .map_or(0, |at| at + 1);
    // Runs that woke the agent during this answer belong to it.
    let mut runs: HashSet<Option<String>> = { rows[start..].iter().filter_map(item_of) }
        .map(|item| item.run.clone())
        .collect();
    runs.insert(Some(run.to_owned()));
    runs.remove(&None);

    let mut taken: Vec<Arc<Item>> = Vec::new();
    let mut before_prompt = 0;
    for item in rows[start..].iter().filter_map(item_of) {
        if mid.contains(item.id.as_str()) {
            before_prompt = taken.len();
            continue;
        }
        if !runs.contains(&item.run)
            || replies.contains(item.id.as_str())
            || stamp(&thread.stamps, &item).attempt.is_some()
        {
            continue;
        }
        let takes = match &item.kind {
            Kind::Tool(_) | Kind::Todo(_) | Kind::Assistant { .. } => true,
            Kind::Reasoning {
                text, streaming, ..
            } => *streaming || !text.trim().is_empty(),
            Kind::Approval(approval) => !approval.waiting.pending,
            Kind::Question(asked) => !asked.waiting.pending,
            Kind::Error(error) => !error.failed,
            Kind::Agent(agent) => shown_state(agent, asking) != State::Waiting,
            _ => false,
        };
        if takes {
            taken.push(item);
        }
    }
    // The answer as it forms stays out, unless more has happened since it.
    let answering = taken.len() > before_prompt && { taken.last() }.is_some_and(|last| {
        matches!(last.kind, Kind::Assistant { .. })
            && rows
                .iter()
                .rev()
                .find_map(item_of)
                .is_some_and(|row| row.id == last.id)
    });
    let live = taken.last().is_some_and(|last| {
        last.status == Status::Running
            || matches!(
                last.kind,
                Kind::Assistant {
                    streaming: true,
                    ..
                } | Kind::Reasoning {
                    streaming: true,
                    ..
                }
            )
    });
    if answering {
        taken.pop();
    }
    let trouble = trouble(thread, &taken);
    let diff = taken.iter().fold((0, 0), |sum, item| match &item.kind {
        Kind::Tool(Tool {
            lines: Some((added, removed)),
            ..
        }) => (
            sum.0 + u64::try_from(*added).unwrap_or(0),
            sum.1 + u64::try_from(*removed).unwrap_or(0),
        ),
        _ => sum,
    });
    let ids: HashSet<&str> = taken.iter().map(|item| item.id.as_str()).collect();
    rows.retain(|row| item_of(row).is_none_or(|item| !ids.contains(item.id.as_str())));
    // Its line stands under the last word sent in, else at the head of the turn.
    let at = { rows.iter() }
        .rposition(|row| {
            matches!(row, Row::Fold { key, .. } if key.starts_with(attempts::KEY))
                || item_of(row).is_some_and(|item| {
                    let id = item.id.as_str();
                    begins.contains(id)
                        || mid.contains(id)
                        || stamp(&thread.stamps, &item).attempt.is_some()
                })
        })
        .map_or(0, |at| at + 1);

    let key = history_key(run);
    let is_open = open.contains(&key);
    let mut taken_height = 0;
    let fit = { taken.iter().rev() }
        .take_while(|item| {
            taken_height += height(item);
            taken_height <= SHUT
        })
        .count()
        .max(1)
        .min(taken.len());
    let cut = taken.len() - fit;
    if !is_open {
        taken.drain(..cut);
    }
    Window {
        at,
        rows: taken.into_iter().map(Row::Item).collect(),
        history: History {
            key,
            open: is_open,
            foldable: is_open || cut > 0,
            diff: (diff != (0, 0)).then_some(diff),
            trouble,
        },
        thinking: !answering && !live,
    }
}

/// Which of `rows` a fold of a turn has the key of.
#[must_use]
pub fn key_of(run: &str) -> String {
    format!("turn-fold:{run}")
}

#[derive(Default)]
struct Turn<'a> {
    /// None for what was imported without turns.
    run: Option<&'a str>,
    /// What a runless turn is known by.
    boundary: usize,
    prompt: Option<usize>,
    entries: Vec<usize>,
    reply: Option<usize>,
    streaming: bool,
    started: Option<Millis>,
    anchor: usize,
    /// Before which of `entries` a word was sent into the turn.
    steers: Vec<usize>,
    /// Where each run of a subagent's wake begins in `entries`, and its run.
    wakes: Vec<(usize, &'a str)>,
}

struct Turns<'a> {
    turns: Vec<Turn<'a>>,
    latest_boundary: Option<usize>,
    /// The last reply before a word sent into the turn, which "Fold each turn's work" keeps in
    /// sight.
    steer_replies: HashSet<usize>,
    /// Wakes whose result the turn they joined shows already.
    completed: HashSet<usize>,
}

/// A word sent into a turn under way, which begins none (`timelineEntryIsSteer`). Where nothing
/// says how it was sent, its turn having begun already does.
fn steers(stamps: &Stamps, item: &Item, again: bool) -> bool {
    match stamps.contains_key(item.id.as_str()) {
        true => matches!(item.kind, Kind::User { steer: Some(_), .. }),
        false => again,
    }
}

/// Whether an item belongs to a turn (`timelineEntryTurnId`): a message of the agent, a step it
/// took, or a card of its own.
fn member(item: &Item) -> bool {
    !matches!(
        item.kind,
        Kind::User { .. }
            | Kind::Plan { .. }
            | Kind::Page(_)
            | Kind::App(_)
            | Kind::HomeWidget
            | Kind::SentMessage(_)
            | Kind::McpSignIn(_)
            | Kind::Wake(_)
            | Kind::ContextHandoff(_)
    )
}

/// The items of another turn than the one whose run they name, by their ids, with the run of that
/// turn. The report of a subagent that goes on later keeps its place and folds with the turn it
/// stands in (`groupTimelineEntriesByTurn`). The line of a context handoff comes right before the
/// message whose turn makes it and is of no turn.
#[must_use]
pub fn elsewhere(thread: &ThreadView) -> HashMap<&str, Option<&str>> {
    let mut begins: HashMap<&str, usize> = HashMap::new();
    let mut boundaries: HashSet<usize> = HashSet::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for (index, item) in thread.items.iter().enumerate() {
        let again = { item.run.as_deref() }.is_some_and(|run| !seen.insert(run));
        let boundary = match item.kind {
            Kind::User { .. } => !steers(&thread.stamps, item, again),
            Kind::Wake(_) => true,
            _ => false,
        };
        if boundary {
            boundaries.insert(index);
            if let Some(run) = item.run.as_deref() {
                begins.entry(run).or_insert(index);
            }
        }
    }
    let mut found = HashMap::new();
    let mut response: Option<Option<&str>> = None;
    for (index, item) in thread.items.iter().enumerate() {
        let run = item.run.as_deref();
        if boundaries.contains(&index) {
            // A wake that arrives while its turn runs begins nothing.
            if run.is_none_or(|run| begins.get(run) == Some(&index)) {
                response = Some(run);
            }
            continue;
        }
        let early = { run.and_then(|run| begins.get(run)) }.is_some_and(|&at| at > index);
        if matches!(item.kind, Kind::ContextHandoff(_)) {
            found.insert(item.id.as_str(), response.flatten());
        } else if early
            && member(item)
            && let Some(response) = response
        {
            found.insert(item.id.as_str(), response);
        }
    }
    found
}

/// Gives each of `items` the run of the turn it stands in ([`elsewhere`]).
pub(super) fn stand(items: &mut [Arc<Item>], elsewhere: &HashMap<&str, Option<&str>>) {
    for item in items {
        if let Some(run) = elsewhere.get(item.id.as_str())
            && item.run.as_deref() != *run
        {
            Arc::make_mut(item).run = run.map(str::to_owned);
        }
    }
}

/// The run of the turn that `item` stands in ([`elsewhere`]).
#[must_use]
#[expect(clippy::implicit_hasher, reason = "there is one map")]
pub fn run_of<'a>(item: &'a Item, elsewhere: &HashMap<&str, Option<&'a str>>) -> Option<&'a str> {
    let moved = elsewhere.get(item.id.as_str()).copied();
    moved.unwrap_or(item.run.as_deref())
}

/// Which run launched each subagent, by its id and by its thread
/// (`createSubagentWakeMatcher`).
#[derive(Default)]
struct Launched<'a> {
    tasks: HashMap<&'a str, &'a str>,
    threads: HashMap<&'a str, &'a str>,
}

impl Launched<'_> {
    /// Whether all that a notification reports was launched by `run`.
    fn by(&self, report: &Report, run: &str) -> bool {
        if matches!(report.outcome.as_str(), "updated" | "unknown") {
            return false;
        }
        match report.of.as_str() {
            "delegated_task" => {
                !report.tasks.is_empty()
                    && (report.tasks.iter()).all(|task| self.tasks.get(task.as_str()) == Some(&run))
            }
            "subagent" => {
                let from = report.run.as_deref().or_else(|| {
                    let child = report.child.as_deref()?;
                    self.threads.get(child).copied()
                });
                from == Some(run)
            }
            _ => false,
        }
    }
}

/// `separate` are the runs whose wakes stand on their own: the running one, and the latest
/// unless it completed (`separateSubagentWakeRunIds`). None: every wake does, also one that a fork
/// inherited.
fn turns<'a>(
    shown: &'a [Arc<Item>],
    stamps: &Stamps,
    separate: Option<&HashSet<&str>>,
) -> Turns<'a> {
    let key = |run: Option<&'a str>, boundary: usize| match run {
        Some(run) => (Some(run), 0),
        None => (None, boundary),
    };
    // The last reply of each turn (`deriveTerminalAssistantMessageIds`).
    let mut terminal = HashMap::new();
    let mut responses = 0;
    for (index, item) in shown.iter().enumerate() {
        match item.kind {
            Kind::User { .. } => responses += 1,
            Kind::Assistant { .. } if !stamp(stamps, item).aside => {
                terminal.insert(key(item.run.as_deref(), responses), index);
            }
            _ => {}
        }
    }
    let terminal: HashSet<usize> = terminal.into_values().collect();

    let mut turns: Vec<Turn> = Vec::new();
    let mut by_key: HashMap<(Option<&str>, usize), usize> = HashMap::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut steer_replies = HashSet::new();
    let mut latest_boundary = None;
    // The turn under way: its run, and the boundary that began it.
    let mut response: Option<(Option<&str>, usize)> = None;
    let mut opened = None;
    let mut pending: Option<(Option<Millis>, usize)> = None;
    let mut last_reply = None;
    let mut launched = Launched::default();
    // The turn a woken run folds into.
    let mut joined: HashMap<&str, &str> = HashMap::new();
    let mut completed = HashSet::new();
    let mut previous: Option<&str> = None;
    for (index, item) in shown.iter().enumerate() {
        let run = item.run.as_deref();
        let again = run.is_some_and(|run| !seen.insert(run));
        let user = matches!(item.kind, Kind::User { .. });
        let wake = matches!(item.kind, Kind::Wake(_));
        let next = (index + 1 < shown.len()).then_some(index + 1);
        // One that arrives while its turn runs begins nothing, nor does a word sent into it.
        let within = match user {
            true => steers(stamps, item, again),
            false => again,
        };
        let report = (stamps.get(item.id.as_str()))
            .and_then(|stamp| stamp.report.as_deref())
            .filter(|_| wake);
        let mut joins = false;
        if let (Some(previous), Some(run), Some(report)) = (previous, run, report)
            && run != previous
            && separate.is_some_and(|separate| !separate.contains(run))
            && launched.by(report, previous)
        {
            joins = true;
            joined.insert(run, previous);
            if report.outcome == "completed" && report.of == "delegated_task" {
                completed.insert(index);
            }
        }
        if (user || wake) && !within && !joins {
            pending = next.map(|next| (stamp(stamps, item).created, next));
            response = Some((run, index));
            opened = Some(index);
            latest_boundary = Some(index);
            last_reply = None;
            previous = run;
            continue;
        }
        if user || (wake && !(joins && !within)) {
            if user {
                steer_replies.extend(last_reply.take());
            }
            let turn = run.or(response.and_then(|(run, _)| run));
            let turn = turn
                .and_then(|run| by_key.get(&(Some(joined.get(run).copied().unwrap_or(run)), 0)));
            if let Some(&turn) = turn
                && user
            {
                let at = turns[turn].entries.len();
                turns[turn].steers.push(at);
            }
            if let Some(next) = next {
                match (turn, &mut pending) {
                    // With one line for each finished turn it stands where the turn began.
                    (Some(&turn), _) if separate.is_some() => turns[turn].anchor = next,
                    (Some(_), _) => {}
                    (None, Some(pending)) => pending.1 = next,
                    (None, None) => {}
                }
            }
            continue;
        }
        // Narration, and what was superseded, is no answer to keep for a word sent in.
        if matches!(item.kind, Kind::Assistant { .. }) {
            let at = stamp(stamps, item);
            if at.phase != Phase::Commentary && at.attempt.is_none() {
                last_reply = Some(index);
            }
        }
        // What the server says of itself is of no turn for the way of `refurnish`
        // (`timelineEntryFoldRunId`): it stays in sight and adds no time.
        let notice = separate.is_none() && matches!(item.kind, Kind::Notice { .. });
        if notice || !(member(item) || joins) {
            continue;
        }
        let turn = match (run, response) {
            (Some(run), _) => (Some(joined.get(run).copied().unwrap_or(run)), 0),
            (None, Some((None, boundary))) => (None, boundary),
            _ => continue,
        };
        let at = *by_key.entry(turn).or_insert_with(|| {
            let created = stamp(stamps, item).created;
            let (started, anchor) = pending.take().unwrap_or((created, index));
            turns.push(Turn {
                run: turn.0,
                boundary: turn.1,
                prompt: opened,
                started: started.or(created),
                anchor,
                ..Turn::default()
            });
            turns.len() - 1
        });
        let turn = &mut turns[at];
        if let Some(own) = run
            && turn.run != Some(own)
            && turn.wakes.last().is_none_or(|&(_, run)| run != own)
        {
            turn.wakes.push((turn.entries.len(), own));
        }
        previous = turn.run;
        if let (Kind::Agent(agent), Some(run)) = (&item.kind, turn.run) {
            launched.tasks.insert(&agent.id, run);
            if let Some(thread) = &agent.thread {
                launched.threads.insert(thread, run);
            }
        }
        turn.entries.push(index);
        if let Kind::Assistant { streaming, .. } = item.kind {
            turn.streaming |= streaming;
            if terminal.contains(&index) {
                turn.reply = Some(index);
            }
        }
    }
    Turns {
        turns,
        latest_boundary,
        steer_replies,
        completed,
    }
}

/// One entry of a turn, as far as which replies stay in sight depends on it
/// (`TurnFoldReplyEntry`).
enum Said<'a> {
    Reply(usize, &'a str, Phase),
    /// A reply sent while the turn went on, which stays in sight and ends nothing.
    Aside(usize),
    Steer,
    Wake,
    Answer,
    Pause,
    Reasoning,
    Work(Option<&'a str>),
}

/// The tool a call is of, for a tool this app has no line of its own for.
fn tool_name(item: &Item) -> Option<&str> {
    match &item.kind {
        Kind::Tool(tool) if tool.kind == ToolKind::Other => Some(&tool.title),
        _ => None,
    }
}

fn said<'a>(stamps: &Stamps, index: usize, item: &'a Item) -> Said<'a> {
    match &item.kind {
        // An empty reply says nothing (`isBlankSettledReply`).
        Kind::Assistant {
            text,
            streaming: false,
        } if text.trim().is_empty() => Said::Reasoning,
        Kind::Assistant { text, .. } => {
            let at = stamp(stamps, item);
            match at.aside {
                true => Said::Aside(index),
                false => Said::Reply(index, text, at.phase),
            }
        }
        Kind::Reasoning { .. } => Said::Reasoning,
        Kind::Question(asked) if !asked.given.is_empty() => Said::Answer,
        Kind::Question(_)
        | Kind::Approval(_)
        | Kind::Secret(_)
        | Kind::Link(_)
        | Kind::Handoff(_) => Said::Pause,
        _ => Said::Work(tool_name(item)),
    }
}

fn pattern(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static RICH: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?m)(^#{1,6}\s+\S|^```|^\|.+\|\s*$)"));
static LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?m)^\s*(?:[-*+]|[0-9]+\.)\s+\S"));
static QUESTION_TOOL: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)(?:^|[\s._:/-])(?:askuserquestion|ask_question)$"));
static PAUSE_TOOL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(r"(?i)(?:^|[\s._:/-])(?:askuserquestion|ask_question|request_secret)$")
});
static HOUSEKEEPING_TOOL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"(?i)(?:^|[._:/-])(?:watch_pull_request|unwatch_pull_request|link_pull_requests?|link_issue|t3_background_wait|taskstop|manage_task|t3_preview_close|preview_close|device_close|t3_thread_organize)$",
    )
});
static NARRATION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:now )?(?:let me|i(?:['’]ll| will| am|['’]m) (?:now |going to )?(?:check|read|look|inspect|run|search|edit|update|fix|test|verify|start|open|create|write|build|investigate|fetch|pull|push|commit|wait|watch|review|compare|trace|find|grep|scan|query|continue|proceed|try|clean|kill|stop)|i(?:['’]m| am) (?:now |still |currently )?(?:checking|reading|looking|inspecting|running|searching|editing|updating|fixing|testing|verifying|starting|opening|creating|writing|building|investigating|fetching|pulling|pushing|committing|waiting|watching|reviewing|comparing|tracing|finding|grepping|scanning|querying|continuing|proceeding|trying|cleaning|killing|stopping))\b",
    )
});
static ANSWER_OPENER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:now )?let me\s+(?:just |briefly )?(?:take a (?:moment|second) to )?(?:know|be (?:clear|honest|direct|upfront|explicit)|summari[sz]e|explain|clarify|recap|answer|restate|reiterate)\b",
    )
});

fn matches(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(text))
}

/// As the web app counts the length of a text.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_interim(text: &str) -> bool {
    length(text) < 320
        && !text.contains("\n\n")
        && !matches(&RICH, text)
        && !matches(&LIST, text)
        && matches(&NARRATION, text.trim())
        && !matches(&ANSWER_OPENER, text.trim())
}

/// A short sign-off with no headings, code, tables or real list.
fn is_thin(text: &str) -> bool {
    let listed = LIST.as_ref().map_or(0, |list| list.find_iter(text).count());
    length(text) <= 260 && !matches(&RICH, text) && listed < 2
}

/// The reply reached by walking back from `end`, past thoughts and what `skip` accepts.
fn reply_before<'a>(
    entries: &[Said<'a>],
    end: usize,
    mut skip: impl FnMut(&Said) -> bool,
) -> Option<(usize, &'a str, Phase)> {
    for entry in entries[..end].iter().rev() {
        if matches!(entry, Said::Reasoning | Said::Aside(_)) || skip(entry) {
            continue;
        }
        return match *entry {
            Said::Reply(index, text, phase) => Some((index, text, phase)),
            _ => None,
        };
    }
    None
}

/// A turn's entries as the rules of its replies see them, words sent in and wakes marked.
fn told<'a>(turn: &Turn, mut of: impl FnMut(usize) -> Said<'a>) -> Vec<Said<'a>> {
    let mut entries = Vec::with_capacity(turn.entries.len());
    let mut steers = turn.steers.iter().peekable();
    for (position, &at) in turn.entries.iter().enumerate() {
        while steers.next_if(|&&steer| steer <= position).is_some() {
            entries.push(Said::Steer);
        }
        if turn.wakes.iter().any(|&(start, _)| start == position) {
            entries.push(Said::Wake);
        }
        entries.push(of(at));
    }
    entries.extend(steers.map(|_| Said::Steer));
    entries
}

/// The replies a closed turn shows besides its last one (`selectRetainedTurnFoldAssistantIds`):
/// the one before an answered question, the one a word sent in answered, and an answer that a
/// short sign-off followed. Only with `all`, for "Fold each turn's work", may a step stand between
/// that answer and the sign-off: the `refurnish` fork, which the other way follows, has none there.
fn retained(entries: &[Said], kept: &mut HashSet<usize>, all: bool) {
    let asks = |entry: &Said, of: &LazyLock<Option<Regex>>| matches!(entry, Said::Work(Some(name)) if matches(of, name));
    for (at, entry) in entries.iter().enumerate() {
        match entry {
            Said::Aside(index) => {
                kept.insert(*index);
            }
            Said::Answer => {
                let reply = reply_before(entries, at, |skipped| asks(skipped, &QUESTION_TOOL));
                if let Some((index, _, phase)) = reply
                    && phase != Phase::Commentary
                {
                    kept.insert(index);
                }
            }
            Said::Steer => {
                let mut paused = false;
                let reply = reply_before(entries, at, |skipped| {
                    let pause =
                        matches!(skipped, Said::Pause | Said::Answer) || asks(skipped, &PAUSE_TOOL);
                    paused |= pause;
                    pause
                });
                if let Some((index, text, phase)) = reply
                    && phase != Phase::Commentary
                {
                    let text = text.trim();
                    if paused || (length(text) >= 120 && !is_interim(text)) {
                        kept.insert(index);
                    }
                }
            }
            Said::Wake => {
                if let Some((index, text, phase)) = reply_before(entries, at, |_| false)
                    && phase != Phase::Commentary
                {
                    let text = text.trim();
                    if length(text) >= 120 && !is_interim(text) {
                        kept.insert(index);
                    }
                }
            }
            _ => {}
        }
    }
    let last = entries
        .iter()
        .rposition(|entry| matches!(entry, Said::Reply(..)));
    let Some(last) = last else { return };
    let Said::Reply(_, sign_off, _) = entries[last] else {
        return;
    };
    let sign_off = sign_off.trim();
    if !is_thin(sign_off) {
        return;
    }
    let (mut housekeeping, mut steps) = (0, 0);
    let reply = reply_before(entries, last, |skipped| match skipped {
        Said::Wake => true,
        Said::Reply(_, text, _) => length(text.trim()) < 180,
        skipped if asks(skipped, &HOUSEKEEPING_TOOL) => {
            housekeeping += 1;
            housekeeping <= 4
        }
        Said::Work(_) => {
            steps += 1;
            all && steps <= 1
        }
        _ => false,
    });
    let Some((index, text, Phase::Unsaid)) = reply else {
        return;
    };
    let text = text.trim();
    if steps > 0 && length(text) < 400 {
        return;
    }
    if length(text) * 2 >= length(sign_off) * 3 && !is_interim(text) {
        kept.insert(index);
    }
}

/// The small batches of subagents, and any other batch, that still have one at work or one that
/// asks (`liveSubagentCardEntryIds` without a limit).
fn live_agents(shown: &[Arc<Item>], asking: &HashSet<String>) -> HashSet<usize> {
    let agent = |item: &Item| match &item.kind {
        Kind::Agent(agent) => Some((item.run.clone(), agent.turn.clone())),
        _ => None,
    };
    let mut seen = HashSet::new();
    let mut at = 0;
    for batch in shown.chunk_by(|one, next| agent(one).is_some() && agent(one) == agent(next)) {
        let live = batch.iter().any(|item| match &item.kind {
            Kind::Agent(agent) => {
                let state = shown_state(agent, asking);
                state.is_live() || state == State::Waiting
            }
            _ => false,
        });
        if live {
            seen.extend(at..at + batch.len());
        }
        at += batch.len();
    }
    seen
}

/// `turnFoldLabel`, with the time as `formatWorkingDuration` writes it.
fn label(ending: Ending, took: Option<Millis>) -> String {
    let took = took.map(|took| {
        let seconds = took.max(0) / 1_000;
        match (seconds / 3_600, seconds / 60 % 60, seconds % 60) {
            (0, 0, seconds) => format!("{seconds}s"),
            (hours, 0, seconds @ 1..) if hours > 0 => format!("{hours}h {seconds}s"),
            _ => duration(seconds * 1_000),
        }
    });
    let (long, short) = match ending {
        Ending::Stopped => ("Stopped at", "Stopped"),
        Ending::Failed => ("Failed after", "Failed"),
        Ending::Limited => ("Limited at", "Limited"),
        Ending::Worked => ("Worked for", "Worked"),
    };
    took.map_or_else(|| short.to_owned(), |took| format!("{long} {took}"))
}

/// Whether an item says that the user stopped the turn (`RUN_STOPPED_BY_USER_REASON`), and nothing
/// else did.
#[must_use]
pub fn by_user(why: &str) -> bool {
    why == "Stopped by user"
}

/// Why a turn was stopped, as its items say.
fn reasons<'a>(shown: &'a [Arc<Item>], run: Option<&'a str>) -> impl Iterator<Item = &'a str> {
    shown.iter().filter_map(move |item| match &item.kind {
        Kind::Stopped(why) if run.is_some() && item.run.as_deref() == run => Some(&**why),
        _ => None,
    })
}

/// Whether the turn says that it was the user who stopped it (`userStoppedRuns`). Without a word
/// of it something else did, as a restart of its server.
pub(super) fn stopped_by_user(shown: &[Arc<Item>], run: Option<&str>) -> bool {
    reasons(shown, run).any(by_user)
}

struct Fold {
    hidden: HashSet<usize>,
    /// Out of sight also when open: the line says them.
    closing: HashSet<usize>,
    anchor: usize,
    key: String,
    label: String,
    open: bool,
    diff: Option<(u64, u64)>,
    end: TurnEnd,
}

/// Why a turn's run ended, from its own items and, where `by_run`, the run's status.
fn ending_of(shown: &[Arc<Item>], turn: &Turn, run: Option<&RunTimes>, by_run: bool) -> Ending {
    let of_run =
        || { shown.iter() }.filter(|item| turn.run.is_some() && item.run.as_deref() == turn.run);
    let errors = || {
        turn.entries.iter().filter_map(|&at| match &shown[at].kind {
            Kind::Error(error) if error.failed => Some(error),
            _ => None,
        })
    };
    if run.is_some_and(|run| run.limited) {
        return Ending::Limited;
    }
    let status = run.filter(|_| by_run).map(|run| run.status);
    if status == Some(RunStatus::Failed) || errors().next().is_some() {
        return if errors().any(|error| error.limit) {
            Ending::Limited
        } else {
            Ending::Failed
        };
    }
    let stopped = of_run().any(|item| matches!(item.kind, Kind::Stopped(_)));
    if stopped || status == Some(RunStatus::Interrupted) {
        Ending::Stopped
    } else {
        Ending::Worked
    }
}

#[expect(clippy::too_many_lines, reason = "one rule after the other")]
fn fold_of(
    thread: &ThreadView,
    shown: &[Arc<Item>],
    turns: &Turns,
    turn: &Turn,
    (kept, live): (&HashSet<usize>, &HashSet<usize>),
    open: &HashSet<String>,
    (calls, folds): (Calls, Folds),
) -> Option<Fold> {
    // Only "Fold each turn's work" folds away what has always stayed in sight.
    let all = folds == Folds::TurnsAndRunning;
    let run = turn.run;
    let times = run.and_then(|id| thread.runs.iter().rfind(|times| times.id == id));
    let latest = { thread.runs.iter() }.rfind(|times| times.status != RunStatus::Held);
    let is_latest = run.is_some() && run == latest.map(|times| times.id.as_str());
    let ending = ending_of(shown, turn, times, is_latest || !all);
    let failed = matches!(ending, Ending::Failed | Ending::Limited);
    let compaction = |at: usize| matches!(shown[at].kind, Kind::Compaction { .. });
    let last_compaction = turn
        .entries
        .iter()
        .rev()
        .copied()
        .find(|&at| compaction(at));
    let reply_at = turn
        .reply
        .and_then(|reply| turn.entries.iter().position(|&at| at == reply));
    // Its workspace can be prepared again: the row with that button stays.
    let again = times.is_some_and(|times| times.retry_preparation);

    let mut hidden = HashSet::new();
    let mut closing = HashSet::new();
    let (mut failure, mut notice, mut reset) = (None, None, None);
    for (position, &at) in turn.entries.iter().enumerate() {
        let item = &shown[at];
        if Some(at) == turn.reply || (all && turns.steer_replies.contains(&at)) {
            continue;
        }
        // Else the rows that say how it ended stay, and the line only names it.
        if failed && all {
            match &item.kind {
                Kind::Error(error) if error.failed && !again => {
                    failure = Some(error.detail.clone()).filter(|words| !words.is_empty());
                    reset = error.reset_at.filter(|_| error.limit);
                    hidden.insert(at);
                    closing.insert(at);
                    continue;
                }
                Kind::Notice {
                    words,
                    sign_in: false,
                    ..
                } => {
                    notice = Some(words.clone());
                    hidden.insert(at);
                    closing.insert(at);
                    continue;
                }
                _ => {}
            }
            // Other things that went wrong stay; the rest folds away.
            if matches!(item.kind, Kind::Error(_)) {
                continue;
            }
        }
        let interrupt = matches!(item.kind, Kind::Stopped(_));
        let step = matches!(
            item.kind,
            Kind::Tool(_)
                | Kind::Reasoning { .. }
                | Kind::Approval(_)
                | Kind::Question(_)
                | Kind::Todo(_)
                | Kind::Error(_)
                | Kind::Notice { .. }
                | Kind::Compaction { .. }
                | Kind::Wake(_)
                | Kind::Unshown
        );
        // The closed line says that the user stopped the turn; any other end is said in its place.
        if interrupt && !all {
            if !again && matches!(&item.kind, Kind::Stopped(why) if by_user(why)) {
                hidden.insert(at);
                closing.insert(at);
            }
            continue;
        }
        let trailing = interrupt || (step && item.status != Status::Running && !work::failed(item));
        let after = reply_at.is_some_and(|reply| position > reply);
        if !compaction(at) && after && !trailing {
            continue;
        }
        let stays = Some(at) == last_compaction
            || (!all
                && matches!(item.kind, Kind::Error(_) | Kind::Compaction { .. }))
            || matches!(
                item.kind,
                Kind::Fork { .. } | Kind::Secret(_)
                    | Kind::Handoff(_)
                    | Kind::Link(_)
                    // One can answer it: "Sign in", "Turn off".
                    | Kind::Notice { sign_in: true, .. }
            )
            // Else its card under the answer stays.
            || (super::is_created(item) && (all || turn.reply.is_none()))
            || live.contains(&at)
            || kept.contains(&at)
            || matches!(&item.kind, Kind::Error(error) if error.failed)
            || matches!(&item.kind, Kind::Question(asked) if !asked.given.is_empty())
            // What is waited for cannot be folded away.
            || matches!(&item.kind, Kind::Approval(approval) if approval.waiting.pending)
            || matches!(&item.kind, Kind::Question(asked) if asked.waiting.pending)
            || (item.status == Status::Running && matches!(item.kind, Kind::Unshown));
        if stays {
            continue;
        }
        hidden.insert(at);
        if interrupt && !failed {
            closing.insert(at);
        }
    }
    let hides_work =
        { hidden.iter() }.any(|&at| !compaction(at) && (all || !closing.contains(&at)));
    // With "Fold each turn's work" a reply still has its line when there was no work to open.
    if !hides_work && (!all || turn.reply.is_none() || calls == Calls::HideAll) {
        return None;
    }
    let &last = turn.entries.last()?;

    // A card of a subagent that came after the answer adds no time.
    let late = |position: usize, at: usize| {
        reply_at.is_some_and(|reply| position > reply) && matches!(shown[at].kind, Kind::Agent(_))
    };
    let last_in_time = turn
        .entries
        .iter()
        .enumerate()
        .rev()
        .find(|&(position, &at)| !late(position, at))
        .map_or(last, |(_, &at)| at);
    let end_of = |item: &Item| {
        let at = stamp(&thread.stamps, item);
        match item.kind {
            // A card counts from when it came.
            Kind::Stopped(_) | Kind::Agent(_) => at.created,
            _ => at.end,
        }
    };
    let stopped_at = { turn.entries.iter() }
        .filter(|&&at| matches!(shown[at].kind, Kind::Stopped(_)))
        .filter_map(|&at| stamp(&thread.stamps, &shown[at]).created)
        .max();
    let reply_end = turn
        .reply
        .and_then(|at| stamp(&thread.stamps, &shown[at]).updated);
    let turn_end = [end_of(&shown[last_in_time]), reply_end, stopped_at];
    let turn_end = turn_end.into_iter().flatten().max();
    // Each run that woke the agent counts for itself: the wait before it is not work.
    let spans: Vec<(Option<&str>, usize, Option<Millis>)> = std::iter::once((run, 0, turn.started))
        .chain(turn.wakes.iter().map(|&(from, run)| {
            let at = turn.entries.get(from);
            let created = at.and_then(|&at| stamp(&thread.stamps, &shown[at]).created);
            (Some(run), from, created.or(turn.started))
        }))
        .collect();
    let took = (spans.iter().enumerate()).try_fold(0, |total, (nth, &(run, from, start))| {
        let ran = latest
            .filter(|latest| Some(latest.id.as_str()) == run)
            .and_then(|latest| Some(latest.completed? - latest.started?));
        let span = ran.or_else(|| {
            let end = match spans.get(nth + 1) {
                None => turn_end,
                Some(&(_, next, _)) => (from..next)
                    .filter(|&position| !late(position, turn.entries[position]))
                    .filter_map(|position| end_of(&shown[turn.entries[position]]))
                    .max()
                    .or(start),
            };
            Some(end? - start?)
        });
        Some(total + span?)
    });

    let diff =
        run.and_then(|run| changes::lines(&thread.turns, run).or_else(|| edited(thread, run)));

    // What started the turn goes inside, when nothing stands between it and the fold.
    let waits = turn.entries.iter().any(|&at| match &shown[at].kind {
        Kind::Approval(approval) => approval.waiting.pending,
        Kind::Question(asked) => asked.waiting.pending,
        _ => false,
    });
    // A delegated task's word of its progress stays where it is (`turnFoldWake`).
    let progress = |at: usize| {
        (stamp(&thread.stamps, &shown[at]).report)
            .is_some_and(|report| report.of == "delegated_task" && report.outcome == "updated")
    };
    let woken = turn.prompt.filter(|&at| {
        all && !failed
            && !waits
            && at + 1 == turn.anchor
            && matches!(shown[at].kind, Kind::Wake(_))
            && !progress(at)
    });
    let foldable = hidden.iter().any(|at| !closing.contains(at)) || woken.is_some();
    let woken = woken.map(|at| {
        hidden.insert(at);
        match &shown[at].kind {
            Kind::Wake(wake) => wake.words.clone(),
            _ => String::new(),
        }
    });
    let stopped = stopped_by_user(shown, run);
    let interrupted = (ending == Ending::Stopped && !stopped)
        .then(|| { reasons(shown, run) }.last().map(str::to_owned))
        .flatten();
    let key = match run {
        Some(run) => key_of(run),
        None => key_of(&shown[turn.boundary].id),
    };
    // One whose work was opened while it ran folds into an open line.
    let watched = run.is_some_and(|run| open.contains(&history_key(run)));
    let is_open = open.contains(&key) != (all && (watched || ending.starts_open()));
    // Opened, the way of `refurnish` also shows where the user stopped it.
    if !all {
        closing.clear();
    }
    Some(Fold {
        hidden,
        closing,
        anchor: turn.anchor,
        // Else what went wrong is told by its own row, and the line is like any other.
        label: match all {
            true => label(ending, took),
            false => super::fold_label(took, stopped, false),
        },
        key,
        open: is_open,
        diff,
        end: TurnEnd {
            ending: if all { ending } else { Ending::Worked },
            foldable,
            said: failure.or(notice),
            interrupted,
            reset,
            woken,
        },
    })
}

/// The rows of the conversation, without the line of a running turn.
pub(super) fn rows(
    rows: &mut Vec<Row>,
    thread: &ThreadView,
    shown: &[Arc<Item>],
    open: &HashSet<String>,
    asking: &HashSet<String>,
    calls: Calls,
    folds_as: Folds,
) {
    let all = folds_as == Folds::TurnsAndRunning;
    let latest = { thread.runs.iter() }.rfind(|times| times.status != RunStatus::Held);
    // What wakes the agent stays in sight in the other way, so each wake begins a turn.
    let separate: Option<HashSet<&str>> = all.then(|| {
        { latest.into_iter() }
            .filter(|times| times.status != RunStatus::Completed)
            .map(|times| times.id.as_str())
            .collect()
    });
    let found = turns(shown, &thread.stamps, separate.as_ref());
    let mut folds: Vec<Fold> = Vec::new();
    // Under a turn stands a card for each thread it made, by the last item of the turn.
    let mut cards: HashMap<usize, Vec<Row>> = HashMap::new();
    let mut only_cards: HashSet<usize> = HashSet::new();
    // "Zen" has nothing to fold.
    if calls != Calls::Zen {
        // The turn under way, and what has woken it, is not folded.
        let running = latest.filter(|times| all && times.status == RunStatus::Running);
        let mut unfolded: HashSet<&str> = HashSet::new();
        if let Some(running) = running {
            unfolded.insert(&running.id);
            let from = found.latest_boundary.map_or(0, |at| at + 1);
            unfolded.extend(shown[from..].iter().filter_map(|item| item.run.as_deref()));
        }
        // Replies before a word sent in, and before a sign-off; hidden calls count as work.
        let index: HashMap<&str, usize> = { shown.iter().enumerate() }
            .map(|(at, item)| (item.id.as_str(), at))
            .collect();
        let mut kept = HashSet::new();
        let hides = shown.len() != thread.items.len();
        // The way of `refurnish` goes by the whole turn alone.
        if all || !hides {
            for turn in &found.turns {
                let entries = told(turn, |at| said(&thread.stamps, at, &shown[at]));
                retained(&entries, &mut kept, all);
            }
        }
        if hides {
            let mut items = thread.items.to_vec();
            if !all {
                stand(&mut items, &elsewhere(thread));
            }
            let whole = turns(&items, &thread.stamps, separate.as_ref());
            for turn in &whole.turns {
                let entries = told(turn, |at| {
                    let item = &items[at];
                    let known = index.get(item.id.as_str()).copied();
                    said(&thread.stamps, known.unwrap_or(usize::MAX), item)
                });
                retained(&entries, &mut kept, all);
            }
        }
        kept.extend(attempts::answers(thread, shown));
        let mut live = live_agents(shown, asking);
        if !all {
            let seen = agents_in_sight(shown, asking);
            live.extend({ index.iter() }.filter_map(|(id, at)| seen.contains(id).then_some(*at)));
        }
        for turn in &found.turns {
            let at_work = turn.run.is_some_and(|run| unfolded.contains(run));
            if at_work || turn.streaming {
                continue;
            }
            if let Some((reply, &last)) = turn.reply.zip(turn.entries.last()).filter(|_| !all) {
                let created = { turn.entries.iter() }
                    .copied()
                    .filter(|&at| super::is_created(&shown[at]));
                // What was made after the answer has only its card.
                only_cards.extend(created.clone().filter(|&at| at > reply));
                let made: Vec<Row> = created.map(|at| super::card(&shown[at])).collect();
                if !made.is_empty() {
                    cards.insert(last, made);
                }
            }
            folds.extend(fold_of(
                thread,
                shown,
                &found,
                turn,
                (&kept, &live),
                open,
                (calls, folds_as),
            ));
        }
    }

    // An open turn's work from before its line moves under it (`gatherOpenFoldWork`).
    let mut moved: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut lines: HashMap<usize, &Fold> = HashMap::new();
    let mut collapsed: HashSet<usize> = HashSet::new();
    for fold in &folds {
        let mut before: Vec<usize> = Vec::new();
        if fold.open {
            before = { fold.hidden.iter() }
                .copied()
                .filter(|at| *at < fold.anchor)
                .collect();
            before.sort_unstable();
        }
        lines.insert(before.first().copied().unwrap_or(fold.anchor), fold);
        collapsed.extend(if fold.open {
            &fold.closing
        } else {
            &fold.hidden
        });
        if !before.is_empty() {
            moved.insert(fold.anchor, before);
        }
    }
    let gathered: HashSet<usize> = moved.values().flatten().copied().collect();
    let mut order = Vec::with_capacity(shown.len());
    for at in 0..shown.len() {
        if gathered.contains(&at) {
            continue;
        }
        order.extend(moved.remove(&at).into_iter().flatten());
        order.push(at);
    }
    let replaced = match all {
        true => attempts::folds(thread, shown, open, asking),
        false => attempts::Folds::default(),
    };
    for at in order {
        'item: {
            if let Some(fold) = lines.get(&at) {
                rows.push(Row::Fold {
                    key: fold.key.clone(),
                    label: fold.label.clone(),
                    open: fold.open,
                    diff: fold.diff,
                    turn: Some(Box::new(fold.end.clone())),
                });
            }
            if collapsed.contains(&at) || only_cards.contains(&at) {
                break 'item;
            }
            if let Some(line) = replaced.lines.get(&at) {
                rows.push(line.clone());
            }
            if calls != Calls::Zen && found.completed.contains(&at) {
                break 'item;
            }
            if replaced.shut.contains(&at) {
                break 'item;
            }
            // What a retry sends again is above already, under the failed run.
            if matches!(shown[at].kind, Kind::User { retried: true, .. }) {
                break 'item;
            }
            rows.push(Row::Item(Arc::clone(&shown[at])));
        }
        rows.extend(cards.remove(&at).into_iter().flatten());
    }
    if !all {
        words_before_lines(rows, &thread.stamps);
    }
}

/// What was sent into a turn right after its closed line goes above it, with what began the turn.
/// Opened, every word stands where it was sent.
fn words_before_lines(rows: &mut [Row], stamps: &Stamps) {
    for at in 1..rows.len() {
        let above = match (&rows[at - 1], &rows[at]) {
            (
                Row::Fold {
                    key,
                    open: false,
                    turn: Some(_),
                    ..
                },
                Row::Item(item),
            ) if matches!(item.kind, Kind::User { .. }) => match &item.run {
                Some(run) => *key == key_of(run),
                None => steers(stamps, item, false),
            },
            _ => false,
        };
        if above {
            rows.swap(at - 1, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::rows_folded;
    use super::*;
    use crate::thread::ThreadFold;

    fn thread(case: &Value) -> ThreadView {
        let items = case["items"].as_array().unwrap();
        let visible: Vec<Value> = items
            .iter()
            .enumerate()
            .map(|(position, item)| {
                json!({"position": position, "visibility": "local", "sourceThreadId": "t",
                    "sourceItemId": item["id"], "item": item})
            })
            .collect();
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "runs": case["runs"], "attempts": case["attempts"], "turnItems": items,
            "visibleTurnItems": visible}});
        let mut fold = ThreadFold::new("t");
        fold.apply(serde_json::from_value(snapshot).unwrap())
            .unwrap();
        fold.view()
    }

    /// As `turn_fold.mjs` writes the web app's rows.
    fn told(rows: &[Row]) -> Vec<Value> {
        rows.iter()
            .filter_map(|row| match row {
                Row::Item(item) | Row::Answer(item) | Row::Member(item) => Some(json!(item.id)),
                Row::Fold {
                    key,
                    label,
                    open,
                    turn: None,
                    ..
                } if key.starts_with(attempts::KEY) => Some(json!({
                    "attempt": key.trim_start_matches(attempts::KEY),
                    "label": label,
                    "open": open,
                })),
                Row::Fold {
                    key,
                    label,
                    open,
                    diff,
                    turn: Some(end),
                } => Some(json!({
                    "fold": key.trim_start_matches("turn-fold:"),
                    "label": label,
                    "ending": format!("{:?}", end.ending).to_lowercase(),
                    "open": open,
                    "foldable": end.foldable,
                    "woken": end.woken.is_some(),
                    "said": end.said,
                    "diff": diff.map(|(added, removed)| [added, removed]),
                })),
                _ => None,
            })
            .collect()
    }

    /// Upstream's own cases, and one with an app.
    #[test]
    fn an_approval_is_named_by_what_it_would_run() {
        for (what, prompt, app, words) in [
            ("command", "git push origin main", "", "Approve git push"),
            ("command", "CI=1 bun test", "", "Approve bun test"),
            ("command", "", "", "Approve command"),
            ("file-change", "", "", "Approve file change"),
            ("mcp-elicitation", "", "Calendar", "Approve Calendar"),
            ("permission", "", "", "Approve permission"),
        ] {
            let approval = Approval {
                request: "r".into(),
                what: what.into(),
                prompt: prompt.into(),
                reason: String::new(),
                app: app.into(),
                options: None,
                still_asks: None,
                files: Vec::new(),
                waiting: Default::default(),
            };
            assert_eq!(approve(&approval), words);
        }
    }

    fn cases() -> Vec<Value> {
        let cases = include_str!("../../tests/upstream/expected/turn_fold.json");
        serde_json::from_str(cases).unwrap()
    }

    /// What is running has the same rows with one line for each finished turn, opened or not.
    #[test]
    fn a_running_turn_keeps_its_rows_with_one_line_for_each_finished_one() {
        let mut compared = 0;
        for case in cases() {
            let mut view = thread(&case);
            let Some(last) = view.runs.last().map(|run| run.id.clone()) else {
                continue;
            };
            let mut runs = view.runs.to_vec();
            let run = runs.last_mut().unwrap();
            (run.status, run.completed) = (RunStatus::Running, None);
            view.runs = runs.into();
            let before = view.runs.len() - 1;
            let groups = { view.items.iter() }.map(|item| format!("group:{}", item.id));
            let groups: HashSet<String> = groups.collect();
            for open in [HashSet::new(), groups] {
                for calls in [
                    Calls::All,
                    Calls::HideSuccessful,
                    Calls::HideAll,
                    Calls::Zen,
                ] {
                    let of = |folds| {
                        let rows = rows_folded(&view, &open, false, &HashSet::new(), calls, folds);
                        let first = rows.iter().position(|row| match row {
                            Row::Item(item) | Row::Answer(item) | Row::Live { item, .. } => {
                                item.run.as_deref() == Some(last.as_str())
                            }
                            Row::Working { .. } => true,
                            _ => false,
                        });
                        rows[if before == 0 { 0 } else { first.unwrap() }..].to_vec()
                    };
                    let today = of(Folds::Segments);
                    assert!(today.iter().any(|row| matches!(row, Row::Working { .. })));
                    assert_eq!(of(Folds::Turns), today, "{} {calls:?}", case["name"]);
                    compared += 1;
                }
            }
        }
        assert!(compared > 200, "{compared}");
    }

    /// No row that upstream keeps beside its folds goes.
    #[test]
    fn one_line_for_a_finished_turn_hides_nothing_that_was_never_folded() {
        for case in cases() {
            if case["running"] == true {
                continue;
            }
            let view = thread(&case);
            let of = |folds| {
                rows_folded(
                    &view,
                    &HashSet::new(),
                    false,
                    &HashSet::new(),
                    Calls::All,
                    folds,
                )
            };
            let rows = of(Folds::Turns);
            for row in of(Folds::Segments) {
                let Row::Item(item) = &row else { continue };
                let kept = matches!(
                    &item.kind,
                    Kind::Error(_) | Kind::Compaction { .. } | Kind::Wake(_) | Kind::User { .. }
                );
                if kept {
                    assert!(rows.contains(&row), "{}: {}", case["name"], item.id);
                }
            }
            // No turn has two lines.
            let lines: Vec<&str> = { rows.iter() }
                .filter(|row| matches!(row, Row::Fold { .. }))
                .map(Row::key)
                .collect();
            let once: HashSet<&&str> = lines.iter().collect();
            assert_eq!(once.len(), lines.len(), "{}: {lines:?}", case["name"]);
        }
    }

    #[test]
    fn a_turns_work_folds_as_the_web_app_folds_it() {
        for case in &cases() {
            let view = thread(case);
            if case["running"] == true {
                let rows = rows_folded(
                    &view,
                    &HashSet::new(),
                    false,
                    &HashSet::new(),
                    Calls::All,
                    Folds::TurnsAndRunning,
                );
                let trouble = rows.iter().find_map(|row| match row {
                    Row::Working { history, .. } => history.as_ref()?.trouble.clone(),
                    _ => None,
                });
                assert_eq!(
                    json!(trouble.as_ref().map(Trouble::words)),
                    case["trouble"],
                    "{}",
                    case["name"]
                );
                continue;
            }
            // Every group of steps is open, so that each step has a row.
            let groups = { view.items.iter() }.map(|item| format!("group:{}", item.id));
            let mut open: HashSet<String> = groups.collect();
            for (word, pressed) in [("rows", false), ("pressed", true)] {
                if pressed {
                    let runs = view.runs.iter().map(|run| key_of(&run.id));
                    open.extend(runs);
                    let attempts = case["attempts"].as_array().into_iter().flatten();
                    open.extend(
                        attempts
                            .map(|one| format!("{}{}", attempts::KEY, one["id"].as_str().unwrap())),
                    );
                }
                let labs = Folds::TurnsAndRunning;
                let rows = rows_folded(&view, &open, false, &HashSet::new(), Calls::All, labs);
                assert_eq!(
                    json!(told(&rows)),
                    case[word],
                    "{}: {word}",
                    case["name"].as_str().unwrap()
                );
            }
        }
    }

    /// The rows of the threads in `cases` as `refurnish` shows them, with the turns closed and, as
    /// "pressed", opened.
    fn compare(cases: &str, least: usize, folds: Folds, ways: &[(&str, Calls)]) {
        let cases: Vec<Value> = serde_json::from_str(cases).unwrap();
        assert!(cases.len() >= least, "{}", cases.len());
        let mut wrong = Vec::new();
        for case in &cases {
            // Each part of a steered turn has a line of its own then.
            let steered = case["name"].as_str().unwrap().contains("sent in");
            if steered && folds == Folds::Segments {
                continue;
            }
            let view = thread(case);
            let groups = { view.items.iter() }.map(|item| format!("group:{}", item.id));
            let mut open: HashSet<String> = groups.collect();
            for &(word, calls) in ways {
                if word == "pressed" {
                    open.extend(view.runs.iter().map(|run| key_of(&run.id)));
                }
                let rows = rows_folded(&view, &open, false, &HashSet::new(), calls, folds);
                let told: Vec<&str> = { rows.iter() }
                    .filter_map(|row| match row {
                        Row::Fold { label, .. } => Some(label.as_str()),
                        Row::Item(item) | Row::Answer(item) | Row::Member(item) => Some(&item.id),
                        _ => None,
                    })
                    .collect();
                if json!(told) != case[word] {
                    let name = &case["name"];
                    wrong.push(format!("{name}, {word}: {told:?}, not {}", case[word]));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Which replies stay beside the one line of a finished turn, and where the words sent into it
    /// stand, over the threads of `fold_replies.mjs`.
    #[test]
    fn a_finished_turn_keeps_the_replies_that_refurnish_keeps() {
        compare(
            include_str!("../../tests/upstream/expected/fold_replies.json"),
            40,
            Folds::Turns,
            &[
                ("rows", Calls::All),
                ("hideSuccessful", Calls::HideSuccessful),
                ("hideAll", Calls::HideAll),
                ("pressed", Calls::All),
            ],
        );
    }

    /// What the line says of a turn that the user, the server or something else ended, and what
    /// stays in sight beside it, over the threads of `turn_ends.mjs`.
    #[test]
    fn a_turn_ends_with_the_words_and_the_time_that_refurnish_gives_it() {
        let cases = include_str!("../../tests/upstream/expected/turn_ends.json");
        let ways = [("rows", Calls::All), ("pressed", Calls::All)];
        compare(cases, 14, Folds::Turns, &ways);
        // Closed, a turn nothing was sent into looks the same without "One line per finished turn".
        compare(cases, 14, Folds::Segments, &ways[..1]);
    }
}
