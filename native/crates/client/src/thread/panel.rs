//! The rows of the panel "Subagents": every one the thread has started, the working ones first,
//! as the web app's `deriveThreadSubagentsOverview` and `resolvePanelSubagentStopTarget` have it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::agent::{self, Record, State, Stop};
use crate::time::{Millis, millis};
use crate::workflows::tool::Workflow;

/// What the list of threads says of a subagent's thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct Child<'a> {
    pub id: &'a str,
    pub parent: &'a str,
    pub title: &'a str,
    /// Of the run that is at work, or else of the thread.
    pub status: &'a str,
    pub created: Option<Millis>,
    pub updated: Option<Millis>,
    /// When the running turn began.
    pub since: Option<Millis>,
    /// Its latest run.
    pub run: LatestRun,
    /// What the agent last wrote in it.
    pub said: Option<&'a str>,
    /// The agent's own program runs it, so there is no thread of the server's to stop.
    pub provider: bool,
}

/// When a thread's latest run was asked for, began and ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LatestRun {
    pub requested: Option<Millis>,
    pub started: Option<Millis>,
    pub completed: Option<Millis>,
}

/// What a row's Stop stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A whole workflow.
    Workflow { id: String },
    /// One subagent of a run.
    Run { id: String, stop: Stop },
    /// Whatever runs in its thread.
    Thread { thread: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub key: String,
    pub depth: usize,
    /// The server's record of it, where there is one.
    pub record: Option<String>,
    /// Its thread worked again after what that record says.
    pub reran: bool,
    /// Its own thread, where it has one.
    pub thread: Option<String>,
    pub title: String,
    /// What it is doing; [`Line::shown`] is what the row says.
    pub status: State,
    /// Idle and kept alive.
    pub parked: bool,
    pub active: bool,
    /// Those it started itself.
    pub children: usize,
    pub stop: Option<Target>,
    pub started: Option<Millis>,
    pub completed: Option<Millis>,
    /// One line of what came of it, or of what it is doing.
    pub preview: Option<String>,
    /// When it last changed.
    pub updated: Option<Millis>,
    /// The workflow it coordinates, whose agents stand under it.
    pub workflow: Option<String>,
    /// It or one under it is at work.
    pub busy: bool,
    /// The linked server it runs on.
    pub remote: Option<String>,
}

impl Line {
    /// A parked agent is idle but alive: its row says it waits.
    #[must_use]
    pub fn shown(&self) -> State {
        if self.status == State::Idle && self.parked {
            State::Waiting
        } else {
            self.status
        }
    }
}

struct Node {
    line: Line,
    busy: bool,
    sorted: Millis,
    under: Vec<Node>,
}

/// One that the thread itself owns.
struct Own<'a> {
    key: String,
    thread: Option<&'a str>,
    record: Option<&'a Record>,
}

struct Known<'a> {
    workflows: &'a [Arc<Workflow>],
    children: HashMap<&'a str, Child<'a>>,
    /// Subagent threads by the thread above them.
    below: HashMap<&'a str, Vec<&'a str>>,
    /// Native subagents by the subagent that launched them.
    launched: HashMap<&'a str, Vec<usize>>,
    own: Vec<Own<'a>>,
}

/// `normalizeSubagentStatus`, and with it what a thread's status says of a subagent.
fn status(word: &str) -> State {
    match word {
        "preparing" | "starting" | "queued" => State::Queued,
        "in_progress" => State::Running,
        "blocked" => State::Waiting,
        "error" => State::Failed,
        "rolled_back" => State::Stopped,
        "idle" | "pending" | "running" | "waiting" | "completed" | "failed" | "cancelled"
        | "interrupted" => State::read(word),
        _ => State::Idle,
    }
}

fn at(time: Option<&String>) -> Option<Millis> {
    time.and_then(|time| millis(time))
}

fn named(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

/// `promptTitle`.
fn prompt_title(prompt: &str) -> String {
    if prompt.encode_utf16().count() <= 80 {
        return prompt.to_owned();
    }
    let mut units = 0;
    let cut: String = (prompt.chars())
        .take_while(|one| {
            units += one.len_utf16();
            units <= 77
        })
        .collect();
    format!("{cut}...")
}

/// `subagentDetailPreview`, then the panel's own `formatCompactPreview`. The row cuts the line to
/// its width, so the 280 the web cuts at is not repeated here. The outer `None` is a record that
/// says nothing; one that says only what is not shown keeps the thread's words away too.
fn preview(record: &Record, state: State) -> Option<Option<String>> {
    let (result, progress) = (record.result.as_deref(), record.progress.as_deref());
    let (first, then) = if state.is_over() {
        (result, progress)
    } else {
        (progress, result)
    };
    let detail = named(first).or_else(|| named(then))?;
    Some(compact(
        &agent::head(detail)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    ))
}

/// `formatCompactPreview`: without the note on the model, links as their words, no signs of weight.
fn compact(raw: &str) -> Option<String> {
    let linked = without_addresses(without_model_note(raw));
    let cleaned: String = (linked.chars())
        .filter(|sign| !matches!(sign, '*' | '`' | '#'))
        .collect();
    let cleaned = cleaned.trim();
    agent::card_detail(if cleaned.is_empty() { raw } else { cleaned })
}

/// The server's `Requested model …; the provider reported running ….` before what was done.
fn without_model_note(text: &str) -> &str {
    let lower = text.to_ascii_lowercase();
    let note = || -> Option<usize> {
        let asked = "requested model ";
        let rest = lower.strip_prefix(asked)?;
        let semicolon = rest.find([';', '\n'])?;
        if semicolon == 0 || !rest[semicolon..].starts_with(';') {
            return None;
        }
        let after = rest[semicolon + 1..].trim_start();
        let name = after.strip_prefix("the provider reported running ")?;
        let line = &name[..name.find('\n').unwrap_or(name.len())];
        let stop = (line.match_indices('.').map(|(at, _)| at)).find(|&at| {
            let next = name[at + 1..].chars().next();
            at > 0 && next.is_none_or(char::is_whitespace)
        })?;
        Some(lower.len() - name.len() + stop + 1)
    };
    match note() {
        Some(end) => text[end..].trim_start(),
        None => text,
    }
}

/// `[words](address)` as its words, also where the text was cut inside the address.
fn without_addresses(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let inside = &rest[open + 1..];
        let link = inside
            .find(']')
            .filter(|&close| close > 0)
            .and_then(|close| {
                let address = inside[close + 1..].strip_prefix('(')?;
                let after = match address.find(|sign: char| sign == ')' || sign.is_whitespace()) {
                    Some(end) => address[end..].strip_prefix(')')?,
                    None => "",
                };
                Some((&inside[..close], after))
            });
        out.push_str(&rest[..open]);
        if let Some((words, after)) = link {
            out.push_str(words);
            rest = after;
        } else {
            out.push('[');
            rest = inside;
        }
    }
    out.push_str(rest);
    out
}

impl<'a> Known<'a> {
    fn node(&self, own: &Own<'a>, depth: usize, seen: &mut HashSet<&'a str>) -> Node {
        if let Some(thread) = own.thread {
            seen.insert(thread);
        }
        let child = own.thread.and_then(|id| self.children.get(id));
        let record = own.record;
        let workflow = record.and_then(|record| {
            let mut all = self.workflows.iter();
            all.find(|one| one.id == record.id)
        });
        // A thread that went to work again, or ran again since, speaks for a record that is over.
        let again = record.zip(child).filter(|(record, child)| {
            let since = [&record.completed_at, &record.updated_at, &record.started_at];
            let since = since.into_iter().find_map(|time| at(time.as_ref()));
            let ran = child.run.requested.max(child.run.started);
            record.workflow.is_none()
                && !status(&record.status).is_live()
                && (status(child.status).is_live() || (ran.is_some() && ran > since))
        });
        let state = if let Some((_, child)) = again {
            status(child.status)
        } else if let Some(record) = record {
            status(&record.status)
        } else {
            child.map_or(State::Idle, |child| status(child.status))
        };
        let active = state.is_live();
        // The record's own times, unless its thread's are the newer.
        let kept = record.filter(|_| again.is_none());
        let started = match kept {
            Some(record) => at(record.started_at.as_ref()),
            None if active => child.and_then(|child| child.since),
            None if record.is_some() => child.and_then(|child| child.run.started),
            None => child.and_then(|child| child.run.started.or(child.created)),
        };
        let completed = match kept {
            _ if active => None,
            Some(record) => at(record.completed_at.as_ref()),
            None => child.and_then(|child| child.run.completed),
        };
        let updated = record
            .filter(|_| again.is_none())
            .and_then(|record| at(record.updated_at.as_ref()));
        let sorted = [
            started,
            completed,
            updated,
            child.and_then(|child| child.updated),
            child.and_then(|child| child.created),
        ];
        let sorted = sorted.into_iter().flatten().max().unwrap_or_default();

        let mut under = Vec::new();
        let launched = record.and_then(|record| self.launched.get(record.id.as_str()));
        for &index in launched.into_iter().flatten() {
            let nested = &self.own[index];
            if nested.thread.is_none_or(|thread| !seen.contains(thread)) {
                under.push(self.node(nested, depth + 1, seen));
            }
        }
        let below = own.thread.and_then(|thread| self.below.get(thread));
        for &thread in below.into_iter().flatten() {
            if !seen.contains(thread) {
                let shell_only = Own {
                    key: format!("thread:{thread}"),
                    thread: Some(thread),
                    record: None,
                };
                under.push(self.node(&shell_only, depth + 1, seen));
            }
        }
        sort(&mut under);

        let title = named(workflow.and_then(|one| one.name.as_deref()))
            .or_else(|| named(child.map(|child| child.title)))
            .or_else(|| named(record.and_then(|record| record.title.as_deref())))
            .map(str::to_owned)
            .or_else(|| {
                let prompt = record.and_then(|record| record.prompt.as_deref());
                named(prompt).map(|_| prompt_title(prompt.unwrap_or_default()))
            })
            .unwrap_or_else(|| "Subagent".to_owned());
        let working = |id: &str| {
            let child = self.children.get(id);
            child.is_some_and(|child| status(child.status).is_live())
        };
        // The threads of a workflow's agents count too, though they are not listed here.
        let members = { workflow.into_iter() }.flat_map(|workflow| workflow.members());
        let mut threads = members.filter_map(|member| member.child_thread.as_deref());
        let busy = active || under.iter().any(|node| node.busy) || threads.any(working);
        let changed = child.and_then(|child| child.updated).or(completed);
        Node {
            busy,
            sorted,
            line: Line {
                key: own.key.clone(),
                depth,
                record: record.map(|record| record.id.clone()),
                reran: again.is_some(),
                thread: own.thread.map(str::to_owned),
                title: agent::title(&title),
                status: state,
                parked: record.is_some_and(|record| record.parked == Some(true)),
                active,
                children: under.len(),
                stop: self.stop(record, own.thread, active),
                started,
                completed,
                preview: record
                    .filter(|_| again.is_none())
                    .and_then(|record| preview(record, state))
                    .unwrap_or_else(|| child.and_then(|child| compact(child.said?))),
                updated: changed.or(updated).or(started),
                workflow: workflow.map(|workflow| workflow.id.clone()),
                busy,
                remote: { record.and_then(|record| record.remote_child.as_ref()) }
                    .map(|remote| remote.label.clone()),
            },
            under,
        }
    }

    fn stop(&self, record: Option<&Record>, thread: Option<&str>, active: bool) -> Option<Target> {
        if let Some(record) = record {
            if record.workflow.is_some() {
                let mut all = self.workflows.iter();
                if all.any(|one| one.id == record.id && one.stoppable()) {
                    let id = record.id.clone();
                    return Some(Target::Workflow { id });
                }
            } else if status(&record.status).is_live()
                && let Some(stop) = record.stop()
            {
                let id = record.id.clone();
                return Some(Target::Run { id, stop });
            }
            if record.origin == "provider_native" {
                return None;
            }
        }
        let own = |thread: &&str| (self.children.get(thread)).is_some_and(|child| !child.provider);
        let thread = thread.filter(|thread| active && own(thread))?;
        Some(Target::Thread {
            thread: thread.to_owned(),
        })
    }
}

fn sort(nodes: &mut [Node]) {
    nodes.sort_by(|one, two| {
        (two.busy.cmp(&one.busy))
            .then(two.sorted.cmp(&one.sorted))
            .then_with(|| one.line.key.cmp(&two.line.key))
    });
}

fn flatten(node: Node, lines: &mut Vec<Line>) {
    lines.push(node.line);
    for under in node.under {
        flatten(under, lines);
    }
}

/// The record that speaks for each subagent thread: the running one, else the latest.
fn latest<'a>(records: &[&'a Record]) -> HashMap<&'a str, &'a Record> {
    let running = |one: &Record| {
        let state = status(&one.status);
        state.is_live() && state != State::Queued
    };
    let order = |one: &Record| at(one.started_at.as_ref().or(one.updated_at.as_ref()));
    let mut latest: HashMap<&str, &Record> = HashMap::new();
    for &record in records {
        let Some(thread) = record.child_thread_id.as_deref() else {
            continue;
        };
        let taken =
            latest
                .get(thread)
                .is_none_or(|known| match (running(known), running(record)) {
                    (true, false) => false,
                    (false, true) => true,
                    _ => order(record) >= order(known),
                });
        if taken {
            latest.insert(thread, record);
        }
    }
    latest
}

/// The threads a record stands for: its own, and those of a workflow's agents.
fn threads_of(record: &Record) -> impl Iterator<Item = &str> {
    let plan = record.workflow.as_ref();
    let agents = plan.and_then(|plan| plan["agents"].as_array());
    let members = agents.into_iter().flatten();
    (record.child_thread_id.as_deref().into_iter())
        .chain(members.filter_map(|one| one["childThreadId"].as_str()))
}

/// The panel's rows for `current`. `rolled_back`: the runs that were taken back. `children`: every
/// subagent thread the list of threads has, so that one that is over and not there is gone.
#[must_use]
pub fn overview(
    current: &str,
    records: &[Arc<Record>],
    rolled_back: &HashSet<&str>,
    workflows: &[Arc<Workflow>],
    children: &[Child],
) -> Vec<Line> {
    let taken_back = |record: &Record| {
        let run = record.run_id.as_deref();
        run.is_some_and(|run| rolled_back.contains(run))
    };
    let kept: Vec<&Record> = (records.iter())
        .map(Arc::as_ref)
        .filter(|record| !taken_back(record))
        .collect();
    let mut lost: HashSet<&str> = (records.iter())
        .filter(|record| taken_back(record))
        .flat_map(|record| threads_of(record))
        .collect();
    for thread in kept.iter().flat_map(|record| threads_of(record)) {
        lost.remove(thread);
    }

    let by_thread = latest(&kept);
    let shells: HashMap<&str, Child> = children.iter().map(|one| (one.id, *one)).collect();
    let gone: HashSet<&str> = (by_thread.iter())
        .filter(|(thread, record)| {
            !shells.contains_key(**thread) && !status(&record.status).is_live()
        })
        .map(|(thread, _)| *thread)
        .collect();
    let mut below: HashMap<&str, Vec<&str>> = HashMap::new();
    for one in children {
        if !gone.contains(one.id) && one.parent != one.id {
            below.entry(one.parent).or_default().push(one.id);
        }
    }

    // A workflow's agents are under its own row, which does not list them here.
    let members = (workflows.iter())
        .flat_map(|workflow| workflow.members())
        .filter_map(|member| member.child_thread.as_deref());
    let mut seen: HashSet<&str> = members.chain([current]).collect();

    let mut own = Vec::new();
    for (&thread, &record) in &by_thread {
        if !gone.contains(thread) && !seen.contains(thread) {
            own.push(Own {
                key: format!("thread:{thread}"),
                thread: Some(thread),
                record: Some(record),
            });
        }
    }
    for &thread in below.get(current).into_iter().flatten() {
        if !seen.contains(thread) && !by_thread.contains_key(thread) && !lost.contains(thread) {
            own.push(Own {
                key: format!("thread:{thread}"),
                thread: Some(thread),
                record: None,
            });
        }
    }
    for &record in &kept {
        if record.child_thread_id.is_none() {
            own.push(Own {
                key: format!("subagent:{}", record.id),
                thread: None,
                record: Some(record),
            });
        }
    }
    own.sort_by(|one, two| one.key.cmp(&two.key));

    let launchers: HashSet<&str> = (own.iter())
        .filter_map(|one| Some(one.record?.id.as_str()))
        .collect();
    let mut launched: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut nested = HashSet::new();
    for (index, one) in own.iter().enumerate() {
        let parent = one
            .record
            .filter(|record| record.origin == "provider_native");
        let parent = parent.and_then(|record| record.parent_node_id.as_deref());
        if let Some(parent) = parent.filter(|parent| launchers.contains(parent)) {
            launched.entry(parent).or_default().push(index);
            nested.insert(index);
        }
    }
    let known = Known {
        workflows,
        children: shells,
        below,
        launched,
        own,
    };
    let mut roots = Vec::new();
    for (index, one) in known.own.iter().enumerate() {
        if !nested.contains(&index) && one.thread.is_none_or(|thread| !seen.contains(thread)) {
            roots.push(known.node(one, 0, &mut seen));
        }
    }
    sort(&mut roots);
    let mut lines = Vec::new();
    for root in roots {
        flatten(root, &mut lines);
    }
    lines
}

/// `summarizeSubagentStatuses`, and how many there are.
#[must_use]
pub fn summary(lines: &[Line]) -> (String, String) {
    let count = |states: &[State]| {
        let all = lines.iter();
        all.filter(|line| states.contains(&line.status)).count()
    };
    let counts = [
        (
            count(&[State::Queued, State::Running, State::Waiting]),
            "working",
        ),
        (count(&[State::Completed]), "done"),
        (count(&[State::Failed]), "failed"),
        (count(&[State::Stopped]), "stopped"),
        (count(&[State::Idle]), "idle"),
    ];
    let said: Vec<String> = (counts.iter())
        .filter(|(count, _)| *count > 0)
        .map(|(count, word)| format!("{count} {word}"))
        .collect();
    let s = if lines.len() == 1 { "" } else { "s" };
    (said.join(" · "), format!("{} subagent{s}", lines.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Thread {
        id: String,
        parent: String,
        title: String,
        status: String,
        created: Option<Millis>,
        updated: Option<Millis>,
        since: Option<Millis>,
        requested: Option<Millis>,
        ran: Option<Millis>,
        completed: Option<Millis>,
        said: Option<String>,
        provider: bool,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Row {
        key: String,
        depth: usize,
        thread: Option<String>,
        title: String,
        status: String,
        active: bool,
        children: usize,
        stop: Option<String>,
        started: Option<Millis>,
        completed: Option<Millis>,
        updated: Option<Millis>,
        preview: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        records: Vec<Record>,
        rolled_back: Vec<String>,
        threads: Vec<Thread>,
        rows: Vec<Row>,
        summary: String,
        total: usize,
    }

    fn row(line: &Line) -> Row {
        Row {
            key: line.key.clone(),
            depth: line.depth,
            thread: line.thread.clone(),
            title: line.title.clone(),
            status: format!("{:?}", line.status),
            active: line.active,
            children: line.children,
            stop: line.stop.as_ref().map(|stop| match stop {
                Target::Workflow { id } => format!("workflow:{id}"),
                Target::Run { id, .. } => format!("subagent:{id}"),
                Target::Thread { thread } => format!("thread:{thread}"),
            }),
            started: line.started,
            completed: line.completed,
            updated: line.updated,
            preview: line.preview.clone(),
        }
    }

    /// The web app's own rows of made-up records and threads (`tests/upstream/subagents_panel.mjs`).
    #[test]
    fn rows_as_the_web_app_makes_them() {
        let expected = include_str!("../../tests/upstream/expected/subagents-panel.json");
        let cases: Vec<Case> = serde_json::from_str(expected).expect("the expected rows");
        assert!(cases.len() > 300);
        for (index, case) in cases.into_iter().enumerate() {
            let records: Vec<Arc<Record>> = case.records.into_iter().map(Arc::new).collect();
            let rolled_back = case.rolled_back.iter().map(String::as_str).collect();
            let children: Vec<Child> = (case.threads.iter())
                .map(|one| Child {
                    id: &one.id,
                    parent: &one.parent,
                    title: &one.title,
                    status: &one.status,
                    created: one.created,
                    updated: one.updated,
                    since: one.since,
                    run: LatestRun {
                        requested: one.requested,
                        started: one.ran,
                        completed: one.completed,
                    },
                    said: one.said.as_deref(),
                    provider: one.provider,
                })
                .collect();
            let lines = overview("t0", &records, &rolled_back, &[], &children);
            let mut rows = case.rows;
            for row in &mut rows {
                row.status = format!("{:?}", State::read(&row.status));
            }
            let made: Vec<Row> = lines.iter().map(row).collect();
            assert_eq!(made, rows, "case {index}");
            if case.total > 0 {
                assert_eq!(summary(&lines).0, case.summary, "case {index}");
            }
            assert_eq!(lines.len(), case.total, "case {index}");
        }
    }

    #[test]
    fn a_workflow_is_busy_while_the_thread_of_one_of_its_agents_is() {
        let record = |value| Arc::new(serde_json::from_value::<Record>(value).expect("a record"));
        let flow = serde_json::json!({"id": "w", "status": "completed", "threadId": "t0",
            "origin": "provider_native", "driver": "claudeAgent",
            "workflow": {"name": "look", "phases": [], "agents": [
                {"index": 0, "label": "read", "state": "completed", "childThreadId": "t1"}]}});
        let away = serde_json::json!({"id": "far", "status": "running", "threadId": "t0",
            "origin": "app_owned", "driver": "codex", "title": "Far",
            "remoteChild": {"environmentId": "e", "threadId": "t9", "label": "Harbour box"}});
        let workflows: Vec<_> = Workflow::read(&flow).into_iter().map(Arc::new).collect();
        let records = [record(flow), record(away)];
        let mut child = Child {
            id: "t1",
            parent: "elsewhere",
            title: "Read",
            status: "running",
            ..Child::default()
        };
        let made = |child: Child| overview("t0", &records, &HashSet::new(), &workflows, &[child]);
        let find = |lines: &[Line], title: &str| {
            let mut all = lines.iter();
            all.find(|line| line.title == title).cloned().expect(title)
        };
        let lines = made(child);
        let row = find(&lines, "look");
        assert_eq!(row.workflow.as_deref(), Some("w"));
        assert!(row.busy && !row.active);
        let far = find(&lines, "Far");
        assert_eq!(far.remote.as_deref(), Some("Harbour box"));
        assert_eq!((far.workflow, far.thread), (None, None));
        child.status = "completed";
        assert!(!find(&made(child), "look").busy);
    }
}
