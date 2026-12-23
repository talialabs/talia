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
    /// Its own thread, where it has one.
    pub thread: Option<String>,
    pub title: String,
    pub status: State,
    pub active: bool,
    /// Those it started itself.
    pub children: usize,
    pub stop: Option<Target>,
    pub started: Option<Millis>,
    pub completed: Option<Millis>,
    /// One line of what came of it, or of what it is doing.
    pub preview: Option<String>,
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

/// `subagentDetailPreview`, as the panel cuts it down.
fn preview(record: &Record, state: State) -> Option<String> {
    let (result, progress) = (record.result.as_deref(), record.progress.as_deref());
    let (first, then) = if state.is_over() {
        (result, progress)
    } else {
        (progress, result)
    };
    let detail = named(first).or_else(|| named(then))?;
    agent::card_detail(&agent::head(detail))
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
        // A thread that went to work again speaks for a record that is over.
        let again = record.zip(child).filter(|(record, child)| {
            record.workflow.is_none()
                && !status(&record.status).is_live()
                && (status(child.status).is_live())
        });
        let state = if let Some((_, child)) = again {
            status(child.status)
        } else if let Some(record) = record {
            status(&record.status)
        } else {
            child.map_or(State::Idle, |child| status(child.status))
        };
        let active = state.is_live();
        let started = match record {
            Some(record) if again.is_none() => at(record.started_at.as_ref()),
            _ if active => child.and_then(|child| child.since),
            _ => child.and_then(|child| child.created),
        };
        let completed = record
            .filter(|_| !active)
            .and_then(|record| at(record.completed_at.as_ref()));
        let updated = record.and_then(|record| at(record.updated_at.as_ref()));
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
        // A parked agent is idle but alive.
        let parked = record.is_some_and(|record| record.parked == Some(true));
        let shown = if state == State::Idle && parked {
            State::Waiting
        } else {
            state
        };
        Node {
            busy: active || under.iter().any(|node| node.busy),
            sorted,
            line: Line {
                key: own.key.clone(),
                depth,
                thread: own.thread.map(str::to_owned),
                title: agent::title(&title),
                status: shown,
                active,
                children: under.len(),
                stop: self.stop(record, own.thread, active),
                started,
                completed,
                preview: record
                    .filter(|_| again.is_none())
                    .and_then(|record| preview(record, state)),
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
        let thread = thread.filter(|thread| active && self.children.contains_key(thread))?;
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
fn threads_of<'a>(record: &'a Record) -> impl Iterator<Item = &'a str> {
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
