//! The rows of the panel "Subagents": every one the thread has started, the working ones first,
//! as the web app's `deriveThreadSubagentsOverview` and `resolvePanelSubagentStopTarget` have it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::agent::{self, Record, Remote, State, Stop};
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

/// A thread on a linked environment, as far as this app is connected there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Elsewhere {
    pub title: Option<String>,
    /// It is at work, and not only waiting on a thread.
    pub working: bool,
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
    /// Where its thread is, when that is a linked environment.
    pub remote: Option<Remote>,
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
    /// When it last changed, which a row that is not at work says.
    pub updated: Option<Millis>,
    /// One line of what came of it, or of what it is doing.
    pub preview: Option<String>,
    /// What the footer counts it as: a workflow that is over counts as its agent's thread that
    /// works again.
    pub counted: State,
    /// The phases and agents of a workflow's row.
    pub plan: Option<Box<Plan>>,
}

/// What a workflow's row has under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub workflow: Arc<Workflow>,
    /// The subagent threads under an agent's thread, by that thread, in order; depth from 1.
    pub under: BTreeMap<String, Vec<Line>>,
    /// Something in it is at work: the row starts open then.
    pub busy: bool,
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

/// What the threads of workflows' agents have started, by thread: the rows, and whether any is busy.
type Built = HashMap<String, (Vec<Line>, bool)>;

/// One that the thread itself owns.
struct Own<'a> {
    key: String,
    thread: Option<&'a str>,
    record: Option<&'a Record>,
    /// Over by its record, and its thread on a linked environment is at work again.
    reopened: bool,
}

struct Known<'a> {
    workflows: &'a [Arc<Workflow>],
    children: HashMap<&'a str, Child<'a>>,
    /// Subagent threads by the thread above them.
    below: HashMap<&'a str, Vec<&'a str>>,
    /// Native subagents by the subagent that launched them.
    launched: HashMap<&'a str, Vec<usize>>,
    own: Vec<Own<'a>>,
    elsewhere: &'a dyn Fn(&Remote) -> Option<Elsewhere>,
}

/// A status in a row's words (`threadRelationshipStatusLabel`).
#[must_use]
pub fn status_label(state: State) -> &'static str {
    match state {
        State::Completed => "Done",
        _ => state.label(),
    }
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
        let remote = record.and_then(|record| record.remote_child.as_ref());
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
        // What the record says of an earlier run is not said of the one at work now.
        let told = record.filter(|_| again.is_none() && !own.reopened);
        let state = if own.reopened {
            State::Running
        } else if let Some((_, child)) = again {
            status(child.status)
        } else if let Some(record) = record {
            status(&record.status)
        } else {
            child.map_or(State::Idle, |child| status(child.status))
        };
        let active = state.is_live();
        // The record's own times, unless its thread's are the newer.
        let started = match told {
            Some(record) => at(record.started_at.as_ref()),
            None if active => child.and_then(|child| child.since),
            None if record.is_some() => child.and_then(|child| child.run.started),
            None => child.and_then(|child| child.run.started.or(child.created)),
        };
        let completed = match told {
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
                    reopened: false,
                };
                under.push(self.node(&shell_only, depth + 1, seen));
            }
        }
        sort(&mut under);

        let there = remote.and_then(|remote| (self.elsewhere)(remote));
        let recorded = named(record.and_then(|record| record.title.as_deref()));
        let title = match remote {
            // A thread elsewhere is named by itself or by its task, not by what it was asked.
            Some(_) => named(there.as_ref().and_then(|there| there.title.as_deref()))
                .or(recorded)
                .map(str::to_owned),
            None => named(workflow.and_then(|one| one.name.as_deref()))
                .or_else(|| named(child.map(|child| child.title)))
                .or(recorded)
                .map(str::to_owned)
                .or_else(|| {
                    let prompt = record.and_then(|record| record.prompt.as_deref());
                    named(prompt).map(|_| prompt_title(prompt.unwrap_or_default()))
                }),
        };
        let title = title.unwrap_or_else(|| "Subagent".to_owned());
        Node {
            busy: active || under.iter().any(|node| node.busy),
            sorted,
            line: Line {
                key: own.key.clone(),
                depth,
                record: record.map(|record| record.id.clone()),
                reran: again.is_some(),
                thread: own.thread.map(str::to_owned),
                remote: remote.cloned(),
                title: agent::title(&title),
                status: state,
                parked: record.is_some_and(|record| record.parked == Some(true)),
                active,
                children: under.len(),
                stop: self.stop(record, own.thread, active),
                started,
                completed,
                updated: (child.and_then(|child| child.updated).or(completed))
                    .or_else(|| record.and_then(|record| at(record.updated_at.as_ref())))
                    .or_else(|| record.and_then(|record| at(record.started_at.as_ref()))),
                preview: record
                    .filter(|_| again.is_none() && !own.reopened)
                    .and_then(|record| preview(record, state))
                    .unwrap_or_else(|| child.and_then(|child| compact(child.said?))),
                counted: state,
                plan: workflow.map(|workflow| {
                    Box::new(Plan {
                        workflow: Arc::clone(workflow),
                        under: BTreeMap::new(),
                        busy: false,
                    })
                }),
            },
            under,
        }
    }

    /// The threads under each agent of the workflows' rows (`workflowMemberDescendants`), and
    /// what a row's own agents make of it.
    fn fill(
        &self,
        node: &mut Node,
        root: bool,
        seen: &mut HashSet<&'a str>,
        built: &mut Built,
    ) {
        for under in &mut node.under {
            self.fill(under, false, seen, built);
        }
        let Some(plan) = node.line.plan.as_mut() else {
            return;
        };
        let mut at_work: Option<State> = None;
        let mut under_busy = false;
        for member in plan.workflow.members() {
            let Some(thread) = member.child_thread.as_deref() else {
                continue;
            };
            let own = (self.children.get(thread))
                .map(|child| status(child.status))
                .filter(|state| state.is_live());
            // One that only waits to start says less than one at work.
            if own.is_some() && (at_work.is_none() || at_work == Some(State::Queued)) {
                at_work = own;
            }
            // Two workflows that name one thread both show what it has started.
            let (lines, busy) = built.entry(thread.to_owned()).or_insert_with(|| {
                let mut nodes = Vec::new();
                for &below in self.below.get(thread).into_iter().flatten() {
                    if !seen.contains(below) {
                        let shell_only = Own {
                            key: format!("thread:{below}"),
                            thread: Some(below),
                            record: None,
                            reopened: false,
                        };
                        nodes.push(self.node(&shell_only, 1, seen));
                    }
                }
                sort(&mut nodes);
                let busy = nodes.iter().any(|node| node.busy);
                let mut lines = Vec::new();
                for node in nodes {
                    flatten(node, &mut lines);
                }
                (lines, busy)
            });
            under_busy |= *busy;
            if !lines.is_empty() {
                plan.under.insert(thread.to_owned(), lines.clone());
            }
        }
        if !node.line.active {
            node.line.counted = at_work.unwrap_or(node.line.status);
        }
        if root {
            node.busy |= at_work.is_some() || under_busy;
        }
        plan.busy = node.busy;
    }

    fn stop(&self, record: Option<&Record>, thread: Option<&str>, active: bool) -> Option<Target> {
        if let Some(record) = record {
            if record.workflow.is_some() {
                let task = record.native_task_ref.as_ref();
                let named = task.is_some_and(|task| {
                    { task["nativeId"].as_str() }.is_some_and(|id| !id.is_empty())
                });
                let mut all = self.workflows.iter();
                if named && all.any(|one| one.id == record.id && one.stoppable()) {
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

/// The tasks that went to linked environments, one for each thread there: the one that shows the
/// thread's live state (`isPreferredRemoteSubagent`), and whether the thread is at work again
/// although that task is over (`useReopenedRemoteTasks`). `all`: with the runs taken back.
fn linked<'a>(
    all: &'a [Arc<Record>],
    kept: &[&'a Record],
    elsewhere: &dyn Fn(&Remote) -> Option<Elsewhere>,
) -> Vec<Own<'a>> {
    let named = |record: &'a Record| {
        let remote = record.remote_child.as_ref()?;
        let there = (remote.environment_id.as_str(), remote.thread_id.as_str());
        record.child_thread_id.is_none().then_some((remote, there))
    };
    // A follow-up is a task of its own: only a thread's newest one shows that it works again.
    let mut seen = HashSet::new();
    let mut reopened = HashSet::new();
    for record in all.iter().rev() {
        let Some((remote, there)) = named(record) else {
            continue;
        };
        if seen.insert(there)
            && record.completed_at.is_some()
            && elsewhere(remote).is_some_and(|there| there.working)
        {
            reopened.insert(record.id.as_str());
        }
    }
    let rank = |record: &'a Record| {
        let again = reopened.contains(record.id.as_str());
        let state = if again {
            State::Running
        } else {
            status(&record.status)
        };
        let live = match state {
            State::Queued => 1,
            state if state.is_live() => 2,
            _ => 0,
        };
        let started = record.started_at.as_ref().filter(|_| !again);
        let began = at(started.or(record.updated_at.as_ref()));
        (live, began, at(record.updated_at.as_ref()), &record.id)
    };
    let mut chosen: BTreeMap<(&str, &str), &Record> = BTreeMap::new();
    for &record in kept {
        let Some((_, there)) = named(record) else {
            continue;
        };
        if (chosen.get(&there)).is_none_or(|known| rank(record) >= rank(known)) {
            chosen.insert(there, record);
        }
    }
    (chosen.into_iter())
        .map(|((environment, thread), record)| Own {
            key: format!("remote:{environment}:{thread}"),
            thread: None,
            record: Some(record),
            reopened: reopened.contains(record.id.as_str()),
        })
        .collect()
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
/// `elsewhere`: what a linked environment says of a task's thread there, if this app is connected.
#[must_use]
pub fn overview(
    current: &str,
    records: &[Arc<Record>],
    rolled_back: &HashSet<&str>,
    workflows: &[Arc<Workflow>],
    children: &[Child],
    elsewhere: &dyn Fn(&Remote) -> Option<Elsewhere>,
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

    // A workflow's agents are under its own row, which does not list them here. A record that a
    // later one of its thread speaks for has no row, so its agents have their own.
    let has_row = |workflow: &&Arc<Workflow>| {
        let spoken = by_thread.iter().filter(|(thread, _)| !gone.contains(*thread));
        let threadless = { kept.iter() }.filter(|record| record.child_thread_id.is_none());
        let mut records = spoken.map(|(_, record)| *record).chain(threadless.copied());
        records.any(|record| record.id == workflow.id)
    };
    let members = (workflows.iter().filter(has_row))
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
                reopened: false,
            });
        }
    }
    for &thread in below.get(current).into_iter().flatten() {
        if !seen.contains(thread) && !by_thread.contains_key(thread) && !lost.contains(thread) {
            own.push(Own {
                key: format!("thread:{thread}"),
                thread: Some(thread),
                record: None,
                reopened: false,
            });
        }
    }
    for &record in &kept {
        if record.child_thread_id.is_none() && record.remote_child.is_none() {
            own.push(Own {
                key: format!("subagent:{}", record.id),
                thread: None,
                record: Some(record),
                reopened: false,
            });
        }
    }
    own.extend(linked(records, &kept, elsewhere));
    own.sort_by(|one, two| one.key.cmp(&two.key));

    // What a task on a linked machine launched is that machine's to list.
    let launchers: HashSet<&str> = (own.iter())
        .filter_map(|one| one.record)
        .filter(|record| record.remote_child.is_none())
        .map(|record| record.id.as_str())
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
        elsewhere,
    };
    let mut roots = Vec::new();
    for (index, one) in known.own.iter().enumerate() {
        if !nested.contains(&index) && one.thread.is_none_or(|thread| !seen.contains(thread)) {
            roots.push(known.node(one, 0, &mut seen));
        }
    }
    let mut built = Built::new();
    for root in &mut roots {
        known.fill(root, true, &mut seen, &mut built);
    }
    sort(&mut roots);
    let mut lines = Vec::new();
    for root in roots {
        flatten(root, &mut lines);
    }
    lines
}

/// The rows, and those under the agents of their workflows.
/// The rows, and those under the agents of their workflows.
#[must_use]
pub fn every(lines: &[Line]) -> Vec<&Line> {
    fn add<'a>(lines: &'a [Line], all: &mut Vec<&'a Line>) {
        for line in lines {
            all.push(line);
            for under in line.plan.iter().flat_map(|plan| plan.under.values()) {
                add(under, all);
            }
        }
    }
    let mut all = Vec::new();
    add(lines, &mut all);
    all
}

/// `summarizeSubagentStatuses`, and how many there are.
#[must_use]
pub fn summary(lines: &[Line]) -> (String, String) {
    let mut all = every(lines);
    let mut keys = HashSet::new();
    all.retain(|line| keys.insert(&line.key));
    let count = |states: &[State]| {
        let all = all.iter();
        all.filter(|line| states.contains(&line.counted)).count()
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
    let s = if all.len() == 1 { "" } else { "s" };
    (said.join(" · "), format!("{} subagent{s}", all.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflows::tool::Member;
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
        #[serde(default)]
        plan: Option<PlanRow>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct PlanRow {
        busy: bool,
        phases: Vec<PhaseRow>,
        unphased: Vec<MemberRow>,
        under: BTreeMap<String, Vec<Row>>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct PhaseRow {
        title: String,
        settled: usize,
        running: bool,
        word: String,
        took: Option<String>,
        long: Option<String>,
        members: Vec<MemberRow>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct MemberRow {
        label: String,
        said: String,
        cached: bool,
        thread: Option<String>,
        took: Option<String>,
        long: Option<String>,
        detail: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        records: Vec<serde_json::Value>,
        rolled_back: Vec<String>,
        threads: Vec<Thread>,
        rows: Vec<Row>,
        summary: String,
        total: usize,
        #[serde(default)]
        elsewhere: BTreeMap<String, There>,
    }

    #[derive(Deserialize)]
    struct There {
        title: Option<String>,
        working: bool,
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
            plan: line.plan.as_deref().map(plan_row),
        }
    }

    fn plan_row(plan: &Plan) -> PlanRow {
        // The moment the expected rows were made for.
        let now = millis("2026-12-01T10:06:40.000Z").expect("a time");
        let took = |time: Option<Millis>| time.map(agent::elapsed_compact);
        let long = |time: Option<Millis>| time.map(agent::elapsed);
        let member = |one: &Member| MemberRow {
            label: one.label.clone(),
            said: status_label(one.state.shown()).to_owned(),
            cached: one.cached,
            thread: one.child_thread.clone(),
            took: took(one.elapsed(now)),
            long: long(one.elapsed(now)),
            detail: one.card(),
        };
        PlanRow {
            busy: plan.busy,
            phases: (plan.workflow.phases.iter())
                .map(|phase| PhaseRow {
                    title: phase.title.clone(),
                    settled: phase.settled(),
                    running: phase.running(),
                    word: phase.word().to_owned(),
                    took: took(phase.elapsed(now)),
                    long: long(phase.elapsed(now)),
                    members: phase.members.iter().map(member).collect(),
                })
                .collect(),
            unphased: plan.workflow.unphased.iter().map(member).collect(),
            under: (plan.under.iter())
                .map(|(thread, lines)| (thread.clone(), lines.iter().map(row).collect()))
                .collect(),
        }
    }

    /// The web app's rows say each status as it is on the wire.
    fn stated(rows: &mut [Row]) {
        for row in rows {
            row.status = format!("{:?}", State::read(&row.status));
            for under in row.plan.iter_mut().flat_map(|plan| plan.under.values_mut()) {
                stated(under);
            }
        }
    }

    /// The web app's own rows of made-up records and threads (`tests/upstream/subagents_panel.mjs`).
    fn as_the_web_app(expected: &str, least: usize) {
        let cases: Vec<Case> = serde_json::from_str(expected).expect("the expected rows");
        assert!(cases.len() >= least);
        for (index, case) in cases.into_iter().enumerate() {
            let workflows: Vec<Arc<Workflow>> = (case.records.iter())
                .filter_map(Workflow::read)
                .map(Arc::new)
                .collect();
            let records: Vec<Arc<Record>> = (case.records.into_iter())
                .map(|one| Arc::new(serde_json::from_value(one).expect("a record")))
                .collect();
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
            let elsewhere = |remote: &Remote| {
                let key = format!("{}:{}", remote.environment_id, remote.thread_id);
                case.elsewhere.get(&key).map(|there| Elsewhere {
                    title: there.title.clone(),
                    working: there.working,
                })
            };
            let lines = overview(
                "t0",
                &records,
                &rolled_back,
                &workflows,
                &children,
                &elsewhere,
            );
            let mut rows = case.rows;
            stated(&mut rows);
            let made: Vec<Row> = lines.iter().map(row).collect();
            assert_eq!(made, rows, "case {index}");
            let (counts, total) = summary(&lines);
            let s = if case.total == 1 { "" } else { "s" };
            assert_eq!(total, format!("{} subagent{s}", case.total), "case {index}");
            if case.total > 0 {
                assert_eq!(counts, case.summary, "case {index}");
            }
        }
    }

    #[test]
    fn rows_as_the_web_app_makes_them() {
        let expected = include_str!("../../tests/upstream/expected/subagents-panel.json");
        as_the_web_app(expected, 400);
    }

    #[test]
    fn workflows_rows_as_the_web_app_makes_them() {
        let expected = include_str!("../../tests/upstream/expected/subagents-workflows.json");
        as_the_web_app(expected, 200);
    }

    #[test]
    fn a_linked_environments_tasks_are_listed_as_the_web_app_lists_them() {
        let expected = include_str!("../../tests/upstream/expected/subagents-linked.json");
        as_the_web_app(expected, 200);
    }
}
