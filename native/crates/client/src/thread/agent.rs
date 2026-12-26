//! A subagent's row, as the web app's `V2LifecycleRow` words it.

use serde::Deserialize;
use serde_json::Value;

use crate::background::Wake;
use crate::time::{self, Millis};
use crate::wire::ModelSelection;

/// How a subagent is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    Queued,
    #[default]
    Running,
    Waiting,
    Idle,
    Completed,
    Failed,
    Stopped,
}

impl State {
    pub(crate) fn read(status: &str) -> Self {
        match status {
            "pending" => Self::Queued,
            "waiting" => Self::Waiting,
            "idle" => Self::Idle,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" | "interrupted" => Self::Stopped,
            _ => Self::Running,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Waiting => "Waiting",
            Self::Idle => "Idle",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
        }
    }

    /// Still at it.
    #[must_use]
    pub fn is_live(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Waiting)
    }

    /// It will not go on.
    #[must_use]
    pub fn is_over(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Stopped)
    }
}

/// How a subagent does that has no turns of this server's own (`ProviderSubagentStatus`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alone {
    status: String,
    started: Option<Millis>,
    completed: Option<Millis>,
}

impl Alone {
    /// From the latest turn that belongs to no run (`deriveProviderSubagentStatus`).
    pub(crate) fn of<'a>(nodes: impl Iterator<Item = &'a crate::wire::Node>) -> Option<Self> {
        let at = |time: &Option<String>| time.as_deref().and_then(crate::time::millis);
        nodes
            .filter(|node| node.kind == "root_turn" && node.run_id.is_none())
            .map(|node| {
                let started = at(&node.started_at);
                // One that has not begun yet is the newest.
                let order = (started.is_none(), started, node.id.as_str());
                (order, node, started)
            })
            .max_by(|one, two| one.0.cmp(&two.0))
            .map(|(_, node, started)| Self {
                status: node.status.clone(),
                started,
                completed: at(&node.completed_at),
            })
    }

    /// Still at it.
    #[must_use]
    pub fn is_live(&self) -> bool {
        crate::turns::compact::is_active(&self.status)
    }

    /// "Working 12s", "Completed in 12s" (`formatProviderSubagentStatus`).
    #[must_use]
    pub fn words(&self, now: Millis) -> String {
        let label = match self.status.as_str() {
            "idle" => "Idle",
            "waiting" => "Waiting",
            "completed" => "Completed",
            "interrupted" => "Interrupted",
            "failed" => "Failed",
            "cancelled" | "rolled_back" => "Cancelled",
            _ => "Working",
        };
        let live = self.is_live();
        let end = match (live, label) {
            (true, _) => Some(now),
            (_, "Completed") => self.completed,
            _ => None,
        };
        let Some((start, end)) = self.started.zip(end) else {
            return label.to_owned();
        };
        let took = crate::time::duration(((end - start) / 1_000 * 1_000).max(1_000));
        if live {
            format!("{label} {took}")
        } else {
            format!("{label} in {took}")
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Agent {
    /// The server's record of it, which tells of its model.
    pub id: String,
    /// A task the server was asked to delegate, not a helper of the agent's own.
    pub app_owned: bool,
    /// Its own thread, once it has one.
    pub thread: Option<String>,
    pub title: String,
    pub result: String,
    pub progress: String,
    /// The account and the program that run it.
    pub instance: String,
    pub driver: String,
    /// Empty while unknown.
    pub model: String,
    /// What it was started with: its model and that model's options.
    pub selection: Option<ModelSelection>,
    /// The provider's turn that started it: those of one turn are one batch.
    pub turn: Option<String>,
    pub state: State,
    /// Stopped by an interrupt, which the hover text says instead of "Cancelled".
    pub interrupted: bool,
    /// What it can be stopped by while it is at work, if it can by itself.
    pub stop: Option<Stop>,
    /// Where it runs, when that is a linked environment: it has no thread here then.
    pub remote: Option<Remote>,
}

/// What stops one subagent of a run (`resolveSubagentStopTarget`). A workflow is stopped whole,
/// and has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    /// The thread that started it.
    pub parent: String,
    pub run: String,
    /// The server itself runs it, in a thread of its own that is stopped as well.
    pub own: bool,
}

/// The thread of a task that runs on a linked environment (`remoteChild`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Remote {
    pub environment_id: String,
    pub thread_id: String,
    /// What that environment is called.
    pub label: String,
}

/// What the server records about a subagent beside its row.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    pub id: String,
    pub status: String,
    pub child_thread_id: Option<String>,
    pub remote_child: Option<Remote>,
    pub progress: Option<String>,
    pub result: Option<String>,
    pub model: Option<String>,
    pub executed_model: Option<String>,
    pub model_selection: Option<ModelSelection>,
    pub provider_instance_id: Option<String>,
    pub thread_id: String,
    pub run_id: Option<String>,
    pub origin: String,
    pub driver: String,
    pub native_task_ref: Option<Value>,
    pub workflow: Option<Value>,
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub updated_at: Option<String>,
    pub parent_node_id: Option<String>,
    pub parked: Option<bool>,
}

impl Record {
    pub(crate) fn stop(&self) -> Option<Stop> {
        let own = self.origin == "app_owned" && self.child_thread_id.is_some();
        let task = self.native_task_ref.as_ref();
        let known = task.is_some_and(|task| {
            task["strength"] == "strong" && task["nativeId"].as_str().is_some()
        });
        let native = self.origin == "provider_native" && self.driver == "claudeAgent" && known;
        let run = self.run_id.clone()?;
        (self.workflow.is_none() && !self.thread_id.is_empty() && (own || native)).then(|| Stop {
            parent: self.thread_id.clone(),
            run,
            own,
        })
    }
}

impl Agent {
    /// What the record says wins, where it says anything.
    pub(crate) fn told(&mut self, record: &Record) {
        if !record.status.is_empty() {
            self.state = State::read(&record.status);
            self.interrupted = record.status == "interrupted";
        }
        if let Some(thread) = &record.child_thread_id {
            self.thread.get_or_insert_with(|| thread.clone());
        }
        if record.remote_child.is_some() {
            self.remote.clone_from(&record.remote_child);
        }
        if let Some(progress) = &record.progress {
            self.progress = head(progress);
        }
        if let Some(result) = &record.result {
            self.result = head(result);
        }
        if let Some(model) = record.executed_model.as_ref().or(record.model.as_ref()) {
            self.model.clone_from(model);
        }
        if record.model_selection.is_some() {
            self.selection.clone_from(&record.model_selection);
        }
        self.stop = record.stop();
    }

    /// The one line beside its name: what came of it once it is over, what it is doing before.
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        self.detail_at(self.state.is_over())
    }

    fn detail_at(&self, over: bool) -> Option<String> {
        let (first, then) = (self.result.trim(), self.progress.trim());
        let (first, then) = if over { (first, then) } else { (then, first) };
        card_detail(if first.is_empty() { then } else { first })
    }
}

/// What a notice that a subagent has ended shows of it (`SubagentNotificationLink`).
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub agent: Agent,
    pub started: Option<Millis>,
    pub completed: Option<Millis>,
    /// How it ended then. None once it was started again: the line is that of one at work.
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub label: &'static str,
    /// Of the outcome; none for one that says nothing about it.
    state: Option<State>,
}

impl Outcome {
    fn read(outcome: &str) -> Self {
        let (label, state) = match outcome {
            "completed" => ("Finished", Some(State::Completed)),
            "failed" => ("Failed", Some(State::Failed)),
            "cancelled" => ("Stopped", Some(State::Stopped)),
            "updated" => ("Updated", None),
            _ => ("Finished", None),
        };
        Self { label, state }
    }

    #[must_use]
    pub fn failed(self) -> bool {
        self.state == Some(State::Failed)
    }
}

impl Report {
    /// The one line beside its name.
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        let state = self.outcome.and_then(|outcome| outcome.state);
        self.agent
            .detail_at(state.unwrap_or(self.agent.state).is_over())
    }
}

/// The subagent a notice tells of, from the thread's records. `at`: when the notice came.
pub(crate) fn report<'a>(
    records: impl Iterator<Item = &'a Record>,
    wake: &Wake,
    at: Option<Millis>,
) -> Option<Report> {
    let child = wake.child.as_ref()?;
    // Several tasks can share one conversation; the notice names those it is about.
    let about = |record: &&Record| match &wake.tasks {
        Some(tasks) => tasks.contains(&record.id),
        None => record.child_thread_id.as_ref() == Some(child),
    };
    let first = |record: &&Record| (record.started_at.clone(), record.id.clone());
    let record = records.filter(about).min_by_key(first)?;
    let named = record.title.as_deref().filter(|title| !title.is_empty());
    let mut agent = Agent {
        id: record.id.clone(),
        app_owned: record.origin == "app_owned",
        thread: Some(child.clone()),
        title: title(named.unwrap_or("Subagent")),
        instance: record.provider_instance_id.clone().unwrap_or_default(),
        driver: record.driver.clone(),
        ..Agent::default()
    };
    agent.told(record);
    let millis = |at: &Option<String>| at.as_deref().and_then(time::millis);
    let started = millis(&record.started_at);
    let outcome = Outcome::read(&wake.outcome);
    // The provider can go on with an agent it has reported (`subagentResumedSince`).
    let since = started.zip(at).is_some_and(|(started, at)| started > at);
    let resumed = outcome.state.is_some() && (agent.state.is_live() || since);
    Some(Report {
        agent,
        started,
        completed: millis(&record.completed_at),
        outcome: (!resumed).then_some(outcome),
    })
}

/// The beginning of a text, of which a row shows one line.
pub(crate) fn head(text: &str) -> String {
    text[..text.floor_char_boundary(2_048)].to_owned()
}

/// `formatSubagentDisplayTitle`: without `Subagent:`, and a path of the agent's own as words.
#[must_use]
pub fn title(title: &str) -> String {
    let shown = match title.get(..9) {
        Some(start) if start.eq_ignore_ascii_case("subagent:") => title[9..].trim_start(),
        _ => title,
    };
    let path = shown.strip_prefix("/root/").and_then(|rest| {
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let parts: Vec<&str> = rest.split('/').collect();
        parts.iter().all(|part| !part.is_empty()).then_some(parts)
    });
    let Some(name) = path.and_then(|parts| parts.last().copied()) else {
        return shown.to_owned();
    };
    let spaced = name.replace('_', " ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let capital = |word: &&str| {
        let mut signs = word.chars();
        let first = signs.next().into_iter().flat_map(char::to_uppercase);
        first.chain(signs).collect::<String>()
    };
    let named = words.iter().map(capital).collect::<Vec<_>>().join(" ");
    if named.is_empty() {
        shown.to_owned()
    } else {
        named
    }
}

/// `subagentCardDetail`: markdown as the words it stands for, in one line.
#[must_use]
pub fn card_detail(detail: &str) -> Option<String> {
    if ended_note(detail) {
        return None;
    }
    let plain = plain(detail);
    let line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// The server's own note that a task ended, which says nothing of what it did.
pub(crate) fn ended_note(text: &str) -> bool {
    let ended = "child task ended with status";
    let start = text.get(..ended.len());
    let after = text.get(ended.len()..).and_then(|rest| rest.chars().next());
    start.is_some_and(|start| start.eq_ignore_ascii_case(ended)) && !after.is_some_and(word)
}

fn word(sign: char) -> bool {
    sign.is_ascii_alphanumeric() || sign == '_'
}

pub(crate) fn plain(markdown: &str) -> String {
    if !markdown.contains(['[', '#', '*', '`', '_', '-']) {
        return markdown.to_owned();
    }
    let linked = without_links(markdown);
    let lines: Vec<&str> = linked.split('\n').map(without_marker).collect();
    let text = lines.join("\n");
    // What stands between backticks is meant as it is written.
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some((before, code, after)) = code_span(rest) {
        out.push_str(&without_emphasis(&before.replace('`', "")));
        out.push_str(code);
        rest = after;
    }
    out.push_str(&without_emphasis(&rest.replace('`', "")));
    out
}

/// The first `` `code` `` of a text, with what is before and after it.
fn code_span(text: &str) -> Option<(&str, &str, &str)> {
    let mut from = 0;
    while let Some(open) = text[from..].find('`').map(|at| at + from) {
        let inside = &text[open + 1..];
        match inside.find(['`', '\n']) {
            Some(close) if close > 0 && inside.as_bytes()[close] == b'`' => {
                return Some((&text[..open], &inside[..close], &inside[close + 1..]));
            }
            _ => from = open + 1,
        }
    }
    None
}

/// `[words](address)` and `![words](address)` as the words. An address may hold one pair of
/// brackets of its own.
fn without_links(text: &str) -> String {
    let signs: Vec<char> = text.chars().collect();
    let link = |start: usize| -> Option<(usize, usize, usize)> {
        let open = start + usize::from(signs[start] == '!');
        if signs.get(open) != Some(&'[') {
            return None;
        }
        let close = (open + 1..signs.len()).find(|&at| signs[at] == ']')?;
        if close == open + 1 || signs.get(close + 1) != Some(&'(') {
            return None;
        }
        let mut at = close + 2;
        let mut inner = false;
        loop {
            match *signs.get(at)? {
                '\\' if !inner => at += 1,
                '\\' => {
                    signs.get(at + 1)?;
                    at += 1;
                }
                '(' if !inner => inner = true,
                ')' if inner => inner = false,
                ')' => return Some((open + 1, close, at + 1)),
                '(' => return None,
                _ => {}
            }
            at += 1;
        }
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < signs.len() {
        match link(at) {
            Some((from, to, end)) => {
                out.extend(&signs[from..to]);
                at = end;
            }
            None => {
                out.push(signs[at]);
                at += 1;
            }
        }
    }
    out
}

/// A line without the sign of a list or a heading before it.
fn without_marker(line: &str) -> &str {
    let blank = [' ', '\t'];
    let mut rest = line;
    let inner = rest.trim_start_matches(blank);
    if let Some(after) = inner.strip_prefix(['-', '*'])
        && after.starts_with(blank)
    {
        rest = after.trim_start_matches(blank);
    }
    let inner = rest.trim_start_matches(blank);
    let hashes = inner.len() - inner.trim_start_matches('#').len();
    let after = &inner[hashes..];
    let named = after.trim_start_matches(blank);
    if rest.len() - inner.len() <= 3
        && (1..=6).contains(&hashes)
        && after.starts_with(blank)
        && named.starts_with(|sign: char| !sign.is_whitespace())
    {
        rest = named;
    }
    rest
}

/// Takes away `**strong**` and `_stressed_` marks that hug words, which leaves globs, products and
/// snake_case alone.
fn without_emphasis(text: &str) -> String {
    let strong = unmarked(text, |signs, at| {
        let run = signs[at..].iter().take_while(|&&sign| sign == '*').count();
        let inside = |sign: char| !sign.is_whitespace() && sign != '*' && sign != '/';
        (2..=run.min(3)).rev().find_map(|long| {
            let from = at + long;
            if !signs.get(from).copied().is_some_and(inside) {
                return None;
            }
            let mut to = from + 1;
            while to + long <= signs.len() && signs[to - 1] != '\n' {
                if inside(signs[to - 1]) && signs[to..to + long] == signs[at..from] {
                    let after = signs.get(to + long).copied();
                    if !after.is_some_and(|sign| word(sign) || sign == '*' || sign == '/') {
                        return Some((from, to, to + long));
                    }
                }
                to += 1;
            }
            None
        })
    });
    unmarked(&strong, |signs, at| {
        let mark = signs[at];
        if mark != '*' && mark != '_' {
            return None;
        }
        let from = at + 1;
        let first = *signs.get(from)?;
        if !(first.is_alphanumeric() || matches!(first, '"' | '\'' | '(')) {
            return None;
        }
        // The words hold no mark of their own, so the next mark is the only one that can close.
        let to = (from..signs.len()).find(|&to| matches!(signs[to], '*' | '_' | '\n'))?;
        let last = signs[to - 1];
        let after = signs.get(to + 1).copied();
        let closes = to > from
            && signs[to] == mark
            && !last.is_whitespace()
            && last != '/'
            && !after.is_some_and(|sign| word(sign) || sign == '*' || sign == '/');
        closes.then_some((from, to, to + 1))
    })
}

/// Goes through `text` once. `marked` says whether marks begin at a place: where the words between
/// them begin and end, and where to go on. None begin after a word, `*`, `\` or `/`.
fn unmarked(
    text: &str,
    marked: impl Fn(&[char], usize) -> Option<(usize, usize, usize)>,
) -> String {
    let signs: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < signs.len() {
        let before = at.checked_sub(1).map(|at| signs[at]);
        let free = !before.is_some_and(|sign| word(sign) || matches!(sign, '*' | '\\' | '/'));
        match free.then(|| marked(&signs, at)).flatten() {
            Some((from, to, end)) => {
                out.extend(&signs[from..to]);
                at = end;
            }
            None => {
                out.push(signs[at]);
                at += 1;
            }
        }
    }
    out
}

/// The time a subagent has taken (`AgentElapsed`).
#[must_use]
pub fn elapsed(milliseconds: i64) -> String {
    let seconds = milliseconds.max(0) / 1_000;
    let minutes = seconds / 60;
    match (minutes / 60, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m {:02}s", seconds % 60),
        (hours, _) => format!("{hours}h {:02}m", minutes % 60),
    }
}

/// The same in a row's few letters (`formatCompactElapsedSeconds`): whole minutes under an hour,
/// and hours alone from ten of them on.
#[must_use]
pub fn elapsed_compact(milliseconds: i64) -> String {
    let seconds = milliseconds.max(0) / 1_000;
    match (seconds / 60, seconds / 3_600) {
        (0, _) => format!("{seconds}s"),
        (minutes, 0) => format!("{minutes}m"),
        (_, hours) if hours >= 10 => format!("{hours}h"),
        _ => elapsed(milliseconds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        input: String,
        title: String,
        detail: Option<String>,
    }

    /// The web app's own two functions on made-up texts (`tests/upstream/subagent-words.mjs`).
    #[test]
    fn words_as_the_web_app_makes_them() {
        let expected = include_str!("../../tests/upstream/expected/subagent-words.json");
        let cases: Vec<Case> = serde_json::from_str(expected).expect("the expected words");
        assert!(cases.len() > 20);
        for case in cases {
            assert_eq!(title(&case.input), case.title, "title of {:?}", case.input);
            let detail = card_detail(&case.input);
            assert_eq!(detail, case.detail, "detail of {:?}", case.input);
        }
    }

    #[test]
    fn the_line_is_the_result_once_it_is_over() {
        let mut agent = Agent {
            progress: "Reading the lamp".to_owned(),
            result: "**Trimmed** the wick".to_owned(),
            ..Agent::default()
        };
        assert_eq!(agent.detail().as_deref(), Some("Reading the lamp"));
        agent.told(&Record {
            status: "completed".to_owned(),
            executed_model: Some("opus".to_owned()),
            model: Some("sonnet".to_owned()),
            ..Record::default()
        });
        assert_eq!(agent.detail().as_deref(), Some("Trimmed the wick"));
        assert_eq!(
            (agent.state, agent.model.as_str()),
            (State::Completed, "opus")
        );
        agent.result.clear();
        assert_eq!(agent.detail().as_deref(), Some("Reading the lamp"));
    }

    #[test]
    fn what_stops_a_subagent_by_itself() {
        let mut record = Record {
            thread_id: "parent".to_owned(),
            run_id: Some("run".to_owned()),
            origin: "provider_native".to_owned(),
            driver: "claudeAgent".to_owned(),
            native_task_ref: Some(serde_json::json!({"strength": "strong", "nativeId": "task"})),
            ..Record::default()
        };
        assert_eq!(record.stop().map(|stop| stop.own), Some(false));
        record.driver = "codex".to_owned();
        assert_eq!(record.stop(), None);
        record.origin = "app_owned".to_owned();
        record.child_thread_id = Some("child".to_owned());
        assert_eq!(record.stop().map(|stop| stop.own), Some(true));
        record.workflow = Some(serde_json::json!({}));
        assert_eq!(record.stop(), None);
    }

    #[test]
    fn time_taken() {
        let said: Vec<String> = [-5, 5_400, 65_000, 3_725_000].map(elapsed).into();
        assert_eq!(said, ["0s", "5s", "1m 05s", "1h 02m"]);
    }
}
