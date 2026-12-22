//! What goes on beside a silent prompt, and which model did a turn's work
//! (`readAntigravityPromptBackgroundActivity` and
//! `readAntigravityExecutedModel`).

use std::path::Path;

use indexmap::IndexSet;
use talia_acp::flavor::BackgroundActivity;
use talia_acp::regex;
use talia_prims::js::trim;

use crate::records::{self, MAX_DETACHED_CHILDREN, Records, Step, TRANSCRIPT_BYTES, is_native_id};

regex!(
    TASK_STARTED,
    r"(?m)^Tool is running as a background task with task id: (\S+)$"
);
regex!(TASK_FINISHED, r#"^Task id "([^"]+)" finished with result:"#);
regex!(
    TASK_CANCELLED,
    r#"^(?:Created At: .*\nCompleted At: .*\n)*Task "([^"]+)" cancelled\.\s*$"#
);

/// How far a worker's transcript has come.
#[derive(Default)]
struct Progress {
    bytes: u64,
    last_step: Option<f64>,
    open_tool_call: bool,
    /// A command the worker started is still running, also while it is parked.
    running_command: bool,
    /// One with no time, which counts as progress and holds nothing.
    untimed_command: bool,
}

fn is_running(step: &Step) -> bool {
    let status = trim(step.status.as_deref().unwrap_or("")).to_uppercase();
    matches!(status.as_str(), "RUNNING" | "PENDING" | "IN_PROGRESS")
}

fn is_no_result(kind: &str) -> bool {
    matches!(
        kind,
        "PLANNER_RESPONSE" | "SYSTEM_MESSAGE" | "USER_INPUT" | "CHECKPOINT" | "ERROR_MESSAGE"
    )
}

/// The task that a system notice says is finished. The task sends the notice
/// itself, so its id is the sender; what follows can quote anything.
fn finished_task(content: &str) -> Option<&str> {
    let start = if content.starts_with("[Message] ") {
        0
    } else {
        content.find("\n[Message] ")? + 1
    };
    let header = content[start..].split('\n').next()?;
    let at = header.find(" content=")?;
    let sender = header[..at]
        .split(' ')
        .find_map(|field| field.strip_prefix("sender="))?;
    let task = TASK_FINISHED
        .captures(&header[at + " content=".len()..])?
        .get(1)?
        .as_str();
    (task == sender).then_some(task)
}

/// Whether a command that `agy` put in the background still runs. Its `RUNNING`
/// step is never written again; a notice or a cancel ends it.
fn has_live_task(records: &Records, steps: &[Step], since: i64) -> bool {
    let mut live = IndexSet::new();
    let mut calls: Vec<&str> = Vec::new();
    let mut result = 0;
    for step in steps {
        if step.kind == "CHECKPOINT" {
            continue;
        }
        // Results pair one to one with the planner's calls, in order.
        if is_no_result(&step.kind) {
            calls = match &step.tool_calls {
                Some(asked) if step.kind == "PLANNER_RESPONSE" => {
                    asked.iter().map(|(name, _)| name.as_str()).collect()
                }
                _ => Vec::new(),
            };
            result = 0;
            let content = step.content.as_deref();
            let notice = content.filter(|_| step.kind == "SYSTEM_MESSAGE");
            if let Some(task) = notice.and_then(finished_task) {
                live.shift_remove(task);
            }
            continue;
        }
        let call = calls.get(result).copied();
        result += 1;
        let Some(content) = step.content.as_deref() else {
            continue;
        };
        if call == Some("manage_task") {
            if let Some(task) = TASK_CANCELLED.captures(content).and_then(|it| it.get(1)) {
                live.shift_remove(task.as_str());
            }
            continue;
        }
        let new = records.step_time(step).is_some_and(|at| at >= since);
        if !is_running(step) || !new {
            continue;
        }
        if let Some(task) = TASK_STARTED.captures(content).and_then(|it| it.get(1)) {
            live.insert(task.as_str().to_owned());
        }
    }
    !live.is_empty()
}

/// `readWorkerTranscriptProgress`. `None` when it cannot be read.
fn progress(records: &Records, conversation: &str, since: i64) -> Option<Progress> {
    // A missing transcript gives a constant mark, which extends nothing.
    let Some(path) = records.transcript(conversation) else {
        return Some(Progress::default());
    };
    let mut file = records::open(&path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    let size = info.len();
    if size == 0 {
        return Some(Progress::default());
    }
    let tail = size.saturating_sub(TRANSCRIPT_BYTES);
    let start = tail.saturating_sub(1);
    let bytes = records::read_from(&mut file, start, size).ok()?;
    let mut line = 0;
    if tail > 0 {
        let Some(newline) = bytes.iter().position(|&byte| byte == b'\n') else {
            return Some(Progress {
                bytes: size,
                ..Progress::default()
            });
        };
        line = newline + 1;
    }
    let text = String::from_utf8_lossy(&bytes[line..]);
    let steps: Vec<Step> = text.split('\n').filter_map(records::step).collect();
    let mut results: Vec<&Step> = Vec::new();
    let mut planner = None;
    for step in steps.iter().rev() {
        if step.kind == "CHECKPOINT" {
            continue;
        }
        if !is_no_result(&step.kind) {
            results.insert(0, step);
            continue;
        }
        if step.kind == "PLANNER_RESPONSE" {
            planner = Some(step);
        }
        break;
    }
    // A call planned before the agent's process started died with it.
    // `swarm_wait` waits on peers and holds nothing.
    let calls = planner.and_then(|step| step.tool_calls.as_deref());
    let calls = calls.unwrap_or_default();
    let current = planner
        .and_then(|step| records.step_time(step))
        .is_some_and(|at| at >= since);
    let open_tool_call = current
        && calls.iter().enumerate().any(|(index, (name, _))| {
            name != "swarm_wait" && results.get(index).is_none_or(|step| is_running(step))
        });
    let runs_command = calls.iter().enumerate().any(|(index, (name, _))| {
        name == "run_command" && results.get(index).is_some_and(|step| is_running(step))
    });
    Some(Progress {
        bytes: size,
        last_step: steps.last().map(|step| step.index),
        open_tool_call,
        running_command: (current && runs_command) || has_live_task(records, &steps, since),
        untimed_command: runs_command && planner.is_some_and(|step| step.created_at.is_none()),
    })
}

/// Swarm work that the watch over a silent prompt cannot see over ACP: a worker
/// the roster marks working counts by what its transcript did, and any live one
/// while a command it started runs. Blocks.
#[must_use]
pub fn background_activity(profile: &Path, root: &str, since: i64) -> Option<BackgroundActivity> {
    if !is_native_id(root) {
        return None;
    }
    let records = Records::open(profile)?;
    let members = records.roster(root);
    let mut ids: Vec<&String> = members
        .iter()
        .filter(|(_, member)| !member.killed && !member.stopped)
        .map(|(id, _)| id)
        .collect();
    ids.sort();
    if ids.is_empty() || ids.len() > MAX_DETACHED_CHILDREN {
        return None;
    }
    let transcripts: Vec<(&String, Progress)> = ids
        .into_iter()
        .filter(|id| {
            let state = records.child(root, id).and_then(|child| child.state);
            state.as_deref() != Some("SUBAGENT_STATE_KILLED")
        })
        .filter_map(|id| Some((id, progress(&records, id, since)?)))
        .collect();
    // A worker woken during the reads counts.
    let latest = records.roster(root);
    let mut activity = BackgroundActivity {
        holds_deadline: false,
        progress: Vec::new(),
    };
    let mut at_work = false;
    for (id, seen) in transcripts {
        let working = members.get(id).is_some_and(|it| it.working)
            || latest.get(id).is_some_and(|it| it.working);
        let tracked = working || seen.untimed_command;
        if !tracked && !seen.running_command {
            continue;
        }
        at_work = true;
        activity.holds_deadline |= seen.running_command || (working && seen.open_tool_call);
        if tracked {
            let step = seen.last_step.unwrap_or(-1.0);
            activity
                .progress
                .push(format!("{id}:{}:{step}", seen.bytes));
        }
    }
    at_work.then_some(activity)
}

/// The model of the last reply to the latest message, by the session's
/// transcript. Blocks.
#[must_use]
pub fn executed_model(profile: &Path, session: &str) -> Option<String> {
    if !is_native_id(session) {
        return None;
    }
    let records = Records::open(profile)?;
    let mut file = records::open(&records.transcript(session)?).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    let start = info.len().saturating_sub(TRANSCRIPT_BYTES);
    let bytes = records::read_from(&mut file, start, info.len()).ok()?;
    for step in String::from_utf8_lossy(&bytes)
        .split('\n')
        .rev()
        .filter_map(records::step)
    {
        if step.kind == "USER_INPUT" {
            return None;
        }
        let model = step.model.as_deref().map(trim);
        let model = model.filter(|it| step.kind == "PLANNER_RESPONSE" && !it.is_empty());
        if let Some(model) = model {
            return Some(model.to_owned());
        }
    }
    None
}
