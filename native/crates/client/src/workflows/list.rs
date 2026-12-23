//! The runs as the page lists them, and what a row or a header says of one
//! (`workflows.ts`, `workflowInbox.logic.ts`, `WorkflowRunProgress.tsx`).

use std::cmp::Reverse;
use std::sync::Arc;

use serde_json::Value;

use super::{Question, Run, Snapshot, Status};
use crate::time::Millis;

/// Past this long without a change, a run that says it is working is worth a second look.
const QUIET: Millis = 15 * 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub description: Option<String>,
    /// The server refuses it without a reason.
    pub require_reason: bool,
}

/// What a question shows. A part that is missing or of another shape is left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub title: String,
    pub choices: Vec<Choice>,
    pub body: Option<String>,
    pub links: Vec<(String, String)>,
}

#[must_use]
pub fn asked(question: &Question) -> Asked {
    let request = &question.request;
    let text = |value: &Value| {
        let text = value.as_str()?;
        (!text.trim().is_empty()).then(|| text.to_owned())
    };
    let details = request["choiceDetails"].as_array();
    let choices = request["choices"].as_array().into_iter().flatten();
    let links = request["links"].as_array().into_iter().flatten();
    Asked {
        title: text(&request["title"]).unwrap_or_else(|| question.name.clone()),
        choices: choices
            .filter_map(Value::as_str)
            .map(|value| {
                let detail = details
                    .into_iter()
                    .flatten()
                    .find(|detail| detail["value"] == value);
                Choice {
                    value: value.to_owned(),
                    description: detail.and_then(|detail| text(&detail["description"])),
                    require_reason: detail.is_some_and(|detail| detail["requireReason"] == true),
                }
            })
            .collect(),
        body: text(&request["data"]["body"]),
        links: links
            .filter_map(|link| {
                let url = link["url"].as_str()?;
                let web = url.starts_with("https://") || url.starts_with("http://");
                web.then(|| Some((text(&link["label"])?, url.to_owned())))
                    .flatten()
            })
            .collect(),
    }
}

/// A run with the runs it invoked and its open questions.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub run: Arc<Run>,
    /// In the order they started.
    pub children: Vec<Node>,
    pub questions: Vec<Arc<Question>>,
}

impl Node {
    /// The run of `workflows.get`, with the runs it invoked.
    #[must_use]
    pub fn of_detail(detail: &super::Detail) -> Self {
        let id = &detail.run.id;
        let own = |question: &&Arc<Question>| question.run_id == *id;
        Self {
            run: Arc::clone(&detail.run),
            children: nodes(&detail.children, &detail.questions),
            questions: detail.questions.iter().filter(own).cloned().collect(),
        }
    }

    pub(super) fn needs_person(&self) -> bool {
        !self.questions.is_empty()
            || self.run.status == Status::Paused
            || self.children.iter().any(Self::needs_person)
    }

    fn first_question(&self) -> Option<&Arc<Question>> {
        self.questions
            .first()
            .or_else(|| self.children.iter().find_map(Self::first_question))
    }

    /// This run or one it invoked is of the workflow (`workflowRunInvolves`).
    #[must_use]
    pub fn involves(&self, workflow: &str) -> bool {
        self.run.workflow == workflow || self.children.iter().any(|child| child.involves(workflow))
    }

    /// This run or one it invoked.
    #[must_use]
    pub fn find(&self, run_id: &str) -> Option<&Node> {
        if self.run.id == run_id {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(run_id))
    }

    /// The runs below this one, parents before the runs they invoked.
    fn below(&self) -> Vec<&Node> {
        let mut all = Vec::new();
        for child in &self.children {
            all.push(child);
            all.extend(child.below());
        }
        all
    }
}

/// The pieces of work: each run nothing invoked, with what it invoked under it.
#[must_use]
pub fn nodes(runs: &[Arc<Run>], questions: &[Arc<Question>]) -> Vec<Node> {
    fn node(run: &Arc<Run>, runs: &[Arc<Run>], questions: &[Arc<Question>]) -> Node {
        let mut children: Vec<&Arc<Run>> = runs
            .iter()
            .filter(|child| child.parent.as_deref() == Some(run.id.as_str()))
            .collect();
        children.sort_by_key(|child| child.started);
        Node {
            run: Arc::clone(run),
            children: children
                .into_iter()
                .map(|child| node(child, runs, questions))
                .collect(),
            questions: questions
                .iter()
                .filter(|question| question.run_id == run.id)
                .cloned()
                .collect(),
        }
    }
    let listed = |id: &str| runs.iter().any(|run| run.id == id);
    runs.iter()
        .filter(|run| !run.parent.as_deref().is_some_and(listed))
        .map(|run| node(run, runs, questions))
        .collect()
}

/// A row of the list: a whole piece of work, or under "Needs you" one open question.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: String,
    /// The run the row is.
    pub run_id: String,
    pub run: Option<Arc<Run>>,
    /// The question it is decided by.
    pub ask: Option<Arc<Question>>,
}

impl Row {
    #[must_use]
    pub fn title(&self) -> String {
        match (&self.run, &self.ask) {
            (Some(run), _) => run.title.clone(),
            (None, Some(ask)) => asked(ask).title,
            (None, None) => self.run_id.clone(),
        }
    }

    fn matches(&self, words: &[String]) -> bool {
        if words.is_empty() {
            return true;
        }
        let mut hay = String::new();
        if let Some(ask) = &self.ask {
            hay.push_str(&asked(ask).title);
        }
        if let Some(run) = &self.run {
            for part in [&run.title, &run.workflow].into_iter().chain(&run.tags) {
                hay.push(' ');
                hay.push_str(part);
            }
        }
        let hay = hay.to_lowercase();
        words.iter().all(|word| hay.contains(word))
    }
}

fn words(filter: &str) -> Vec<String> {
    filter
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// All runs: what waits on a person, what is under way, what is over, each newest change first.
/// Gives the rows and how many skipped runs there are, which are left out unless asked for.
#[must_use]
pub fn all_rows(snapshot: &Snapshot, filter: &str, show_skipped: bool) -> (Vec<Row>, usize) {
    let skipped = |node: &Node| node.run.status == Status::Skipped && node.run.parent.is_none();
    let mut all = nodes(&snapshot.runs, &snapshot.questions);
    let count = all.iter().filter(|node| skipped(node)).count();
    all.retain(|node| show_skipped || !skipped(node));
    all.sort_by_key(|node| {
        let rank = if node.needs_person() {
            0
        } else if node.run.ended.is_none() {
            1
        } else {
            2
        };
        (rank, Reverse(node.run.updated))
    });
    let words = words(filter);
    let rows = all
        .into_iter()
        .map(|node| Row {
            key: format!("run:{}", node.run.id),
            run_id: node.run.id.clone(),
            ask: node.first_question().cloned(),
            run: Some(node.run),
        })
        .filter(|row| row.matches(&words))
        .collect();
    (rows, count)
}

/// The open questions, the one that waits longest first.
#[must_use]
pub fn question_rows(snapshot: &Snapshot, filter: &str) -> Vec<Row> {
    let words = words(filter);
    let mut rows: Vec<Row> = snapshot
        .questions
        .iter()
        .map(|question| Row {
            key: question.key(),
            run_id: question.run_id.clone(),
            run: snapshot.run(&question.run_id).cloned(),
            ask: Some(Arc::clone(question)),
        })
        .filter(|row| row.matches(&words))
        .collect();
    by_asked(&mut rows);
    rows
}

/// The open questions, with the ones answered here still in their places.
#[must_use]
pub fn question_queue<'a>(
    snapshot: &Snapshot,
    answered: impl Iterator<Item = &'a Row>,
    filter: &str,
) -> Vec<Row> {
    let words = words(filter);
    let mut rows = question_rows(snapshot, "");
    let kept: Vec<Row> = answered
        .filter(|row| rows.iter().all(|open| open.key != row.key))
        .cloned()
        .collect();
    rows.extend(kept);
    rows.retain(|row| row.matches(&words));
    by_asked(&mut rows);
    rows
}

fn by_asked(rows: &mut [Row]) {
    rows.sort_by(|one, other| {
        let asked = |row: &Row| row.ask.as_ref().map(|ask| ask.asked);
        (asked(one), &one.key).cmp(&(asked(other), &other.key))
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// It waits on a person.
    Input,
    Failed,
    Working,
    Quiet,
    Done,
}

/// A run's state as one word.
#[must_use]
pub fn state(node: &Node) -> (&'static str, Tone) {
    const INPUT: (&str, Tone) = ("Needs you", Tone::Input);
    const WORKING: (&str, Tone) = ("Working", Tone::Working);
    if !node.questions.is_empty() {
        return INPUT;
    }
    let run = &node.run;
    match run.status {
        Status::Paused => ("Paused", Tone::Failed),
        Status::Running | Status::Waiting => {
            if node.children.iter().any(Node::needs_person) {
                return INPUT;
            }
            if run.status == Status::Running {
                return WORKING;
            }
            let detail = run.detail.as_deref().unwrap_or("");
            if detail.starts_with("agent ") {
                WORKING
            } else if detail.starts_with("sleep ") {
                ("Sleeping", Tone::Quiet)
            } else if detail.starts_with("queue ") {
                ("Queued", Tone::Quiet)
            } else {
                ("Waiting", Tone::Quiet)
            }
        }
        Status::Completed => ("Done", Tone::Done),
        Status::Stopped => ("Stopped", Tone::Quiet),
        Status::Skipped => ("Skipped", Tone::Quiet),
        Status::Cancelled => ("Cancelled", Tone::Quiet),
    }
}

/// What a row says a run is doing, and since when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phase {
    pub text: String,
    pub tone: Tone,
    pub since: Millis,
    /// Working, but quiet for long.
    pub stalled: bool,
}

#[must_use]
pub fn phase(node: &Node, now: Millis) -> Phase {
    let run = &node.run;
    let (word, tone) = state(node);
    let ended = run.ended.is_some();
    let step = run.progress.step.as_ref();
    // Only while it works: a queued or sleeping run says so, not the step it last ran.
    let on = step.filter(|_| !ended && tone == Tone::Working);
    let changed = run.updated.max(step.map_or(0, |step| step.started));
    let stalled = !ended && tone == Tone::Working && now - changed > QUIET;
    Phase {
        text: match on {
            _ if stalled => "may be stalled".to_owned(),
            Some(step) => step.name.replace(['-', '_'], " "),
            None => word.to_owned(),
        },
        tone: if stalled { Tone::Input } else { tone },
        since: match (run.ended, on) {
            (Some(ended), _) => ended,
            (None, Some(step)) => step.started,
            (None, None) => run.updated,
        },
        stalled,
    }
}

/// A workflow's mark: two letters and one of five colours, the same every time.
#[must_use]
pub fn chip(name: &str) -> (String, usize) {
    let parts: Vec<&str> = name
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    let letters: String = match parts.as_slice() {
        [first, second, ..] => first
            .chars()
            .take(1)
            .chain(second.chars().take(1))
            .collect(),
        [only] => only.chars().take(2).collect(),
        [] => name.chars().take(2).collect(),
    };
    let hash = name
        .chars()
        .fold(0_u32, |hash, letter| (hash * 31 + u32::from(letter)) % 9973);
    (
        letters.to_uppercase(),
        usize::try_from(hash % 5).unwrap_or(0),
    )
}

/// A result as lines a person can read: a sentence, or the fields of an object.
#[must_use]
pub fn result_lines(result: &Value) -> Vec<(Option<String>, String)> {
    let written = |value: &Value| match value.as_str() {
        Some(text) => text.to_owned(),
        None => talia_json::stringify(value),
    };
    match result {
        Value::Null => Vec::new(),
        Value::Object(fields) => fields
            .iter()
            .map(|(label, value)| (Some(label.clone()), written(value)))
            .collect(),
        other => vec![(None, written(other))],
    }
}

/// What a run touched, its subject first, each once.
#[must_use]
pub fn touched<'a>(
    node: &'a Node,
    references: &'a [super::Reference],
) -> Vec<&'a super::Reference> {
    let mut all: Vec<&super::Reference> = Vec::new();
    for reference in node.run.subject.iter().chain(references) {
        if !all
            .iter()
            .any(|one| one.kind == reference.kind && one.key == reference.key)
        {
            all.push(reference);
        }
    }
    all
}

/// What stands beside a run (`workflowInboxLinks`).
#[derive(Debug, Default)]
pub struct Links<'a> {
    /// Issues, pull requests and threads, which the app shows itself; the subject first.
    pub in_app: Vec<&'a super::Reference>,
    /// What only opens on the web: what it is called, and its address.
    pub external: Vec<(String, String)>,
}

/// The links of a run: what it is about, what it and the run that asks have touched, and the
/// links its question carries. Each once.
#[must_use]
pub fn links<'a>(
    subject: Option<&'a super::Reference>,
    references: impl IntoIterator<Item = &'a super::Reference>,
    asked: &[(String, String)],
) -> Links<'a> {
    let mut all: Vec<&super::Reference> = Vec::new();
    for reference in subject.into_iter().chain(references) {
        if !all.iter().any(|one| one.same(reference)) {
            all.push(reference);
        }
    }
    let (in_app, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|one| one.opens_in_app());
    let mut covered: Vec<&str> = in_app.iter().filter_map(|one| one.url.as_deref()).collect();
    let mut external = Vec::new();
    let others = (rest.iter())
        .filter_map(|one| Some((one.label(), one.url.as_deref()?)))
        .chain((asked.iter()).map(|(label, url)| (label.clone(), url.as_str())));
    for (label, url) in others {
        if !covered.contains(&url) {
            covered.push(url);
            external.push((label, url.to_owned()));
        }
    }
    Links { in_app, external }
}

/// The runs `node` invoked: the detail reaches past the list's window, and the list's copies are
/// newer.
#[must_use]
pub fn children<'a>(node: &'a Node, detail: &'a [Arc<Run>]) -> Vec<&'a Arc<Run>> {
    let mut all: Vec<&Arc<Run>> = node.children.iter().map(|child| &child.run).collect();
    all.extend(
        detail
            .iter()
            .filter(|run| node.below().iter().all(|one| one.run.id != run.id)),
    );
    all
}

/// The open row one step on from `from`, answered ones passed over; it stays put at either end.
/// From nowhere it starts at that end (`workflowInboxStep`).
#[must_use]
pub fn step<'a>(
    rows: &'a [Row],
    from: Option<&str>,
    forward: bool,
    is_open: impl Fn(&str) -> bool,
) -> Option<&'a Row> {
    let open: Vec<&Row> = (rows.iter())
        .filter(|row| is_open(&row.key) || Some(row.key.as_str()) == from)
        .collect();
    let last = open.len().checked_sub(1)?;
    let at = from.and_then(|from| open.iter().position(|row| row.key == from));
    let next = match at {
        Some(at) if forward => (at + 1).min(last),
        Some(at) => at.saturating_sub(1),
        None if forward => 0,
        None => last,
    };
    Some(open[next])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn snapshot() -> Snapshot {
        let run = |id: &str, status: &str, parent: Option<&str>, updated: &str| {
            json!({"runId": id, "workflow": "release-notes", "version": 1, "title": id,
                "status": status, "detail": null, "result": null, "pauses": 0, "retired": false,
                "resumesAt": null, "parentRunId": parent, "parentStep": null,
                "startedAt": updated, "updatedAt": updated,
                "endedAt": (status == "completed" || status == "skipped").then_some(updated)})
        };
        let mut snapshot = Snapshot::default();
        snapshot.apply(&json!({"workflows": [], "runs": [
            run("done", "completed", None, "2026-12-22T12:00:00.000Z"),
            run("running", "running", None, "2026-12-22T11:00:00.000Z"),
            run("parent", "waiting", None, "2026-12-22T09:00:00.000Z"),
            run("child", "waiting", Some("parent"), "2026-12-22T09:00:00.000Z"),
            run("skipped", "skipped", None, "2026-12-22T08:00:00.000Z"),
        ], "questions": [{"runId": "child", "name": "ship",
            "request": {"title": "Ship it?", "choices": ["Ship", "Hold"],
                "choiceDetails": [{"value": "Hold", "requireReason": true}]},
            "askedAt": "2026-12-22T09:00:00.000Z", "thread": null}]}));
        snapshot
    }

    #[test]
    fn what_waits_on_a_person_comes_first_and_skipped_runs_are_counted() {
        let (rows, skipped) = all_rows(&snapshot(), "", false);
        let ids: Vec<&str> = rows.iter().map(|row| row.run_id.as_str()).collect();
        assert_eq!(ids, ["parent", "running", "done"]);
        assert_eq!(skipped, 1);
        assert!(rows[0].ask.is_some());
        assert_eq!(all_rows(&snapshot(), "", true).0.len(), 4);
        assert_eq!(all_rows(&snapshot(), "ship", false).0.len(), 1);
        assert_eq!(all_rows(&snapshot(), "release nothing", false).0.len(), 0);
    }

    #[test]
    fn a_question_below_makes_the_piece_of_work_need_you() {
        let snapshot = snapshot();
        let all = nodes(&snapshot.runs, &snapshot.questions);
        let parent = all.iter().find(|node| node.run.id == "parent").unwrap();
        assert_eq!(state(parent), ("Needs you", Tone::Input));
        let rows = question_rows(&snapshot, "");
        assert_eq!(rows.len(), 1);
        let asked = asked(rows[0].ask.as_ref().unwrap());
        assert_eq!(asked.title, "Ship it?");
        assert!(asked.choices[1].require_reason);
    }

    #[test]
    fn a_chip_has_two_letters() {
        assert_eq!(chip("release-notes").0, "RN");
        assert_eq!(chip("ship").0, "SH");
        assert_eq!(chip("ship"), chip("ship"));
    }

    #[test]
    fn what_the_app_shows_stands_apart_from_what_the_web_does_and_each_once() {
        let read = |value: serde_json::Value| super::super::Reference::read(&value).unwrap();
        let pull = read(
            json!({"kind": "pullRequest", "key": "p", "url": "https://h/p/4",
            "address": {"projectId": "p1", "host": "h", "repository": "a/b", "number": 4}}),
        );
        let issue = read(json!({"kind": "issue", "key": "i", "url": null, "address":
            {"projectId": "p1", "tracker": "linear", "host": "", "scope": "ENG", "key": "E-1"}}));
        let thread = read(json!({"kind": "thread", "key": "t", "address": {"threadId": "t1"}}));
        let page = read(json!({"kind": "url", "key": "u", "title": "Notes",
            "url": "https://h/notes", "address": {}}));
        let more = [pull.clone(), issue, thread, page];
        let asked = [
            ("The pull request".to_owned(), "https://h/p/4".to_owned()),
            ("Logs".to_owned(), "https://h/logs".to_owned()),
        ];
        let links = links(Some(&pull), &more, &asked);
        let kinds: Vec<&str> = links.in_app.iter().map(|one| one.kind.as_str()).collect();
        assert_eq!(kinds, ["pullRequest", "issue", "thread"]);
        let labels: Vec<&str> = (links.external.iter())
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(labels, ["Notes", "Logs"]);
        assert_eq!(pull.pull().map(|one| one.number), Some(4));
        assert!(links.in_app[1].issue().is_some());
    }
}
