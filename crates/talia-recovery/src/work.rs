//! What a restart cut off in the background, in the words the agent reads
//! later (`orchestration-v2/RestartBackgroundNote.ts`).

use talia_contracts::{TrimmedNonEmptyString, lit};
use talia_model::*;
use talia_prims::js;
use talia_rules::{never_started, run_ran_after};

use crate::items::head;
use crate::names::*;

const MAX_LABEL_LENGTH: usize = 160;

/// White space folded, cut to a length counted as JavaScript counts it.
fn compact_label(value: &str, max_length: usize) -> Option<String> {
    let words = value.split(js::is_js_whitespace).filter(|w| !w.is_empty());
    let text = words.collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    if js::utf16_len(&text) <= max_length {
        return Some(text);
    }
    let mut length = 0;
    let mut cut: String = text
        .chars()
        .take_while(|ch| {
            length += ch.len_utf16();
            length < max_length
        })
        .collect();
    cut.push('…');
    Some(cut)
}

fn compact(value: &str) -> Option<String> {
    compact_label(value, MAX_LABEL_LENGTH)
}

/// A bounded label that keeps its id suffix whole whenever it fits.
fn label_with_id(name: Option<&str>, fallback: &str, suffix: &str) -> String {
    let budget = MAX_LABEL_LENGTH.saturating_sub(js::utf16_len(suffix));
    if budget < 2 {
        return compact(&format!("{fallback}{suffix}")).unwrap_or_else(|| fallback.to_owned());
    }
    let name = name
        .and_then(|name| compact_label(name, budget))
        .or_else(|| compact_label(fallback, budget));
    format!("{}{suffix}", name.unwrap_or_default())
}

fn work(kind: WorkKind, label: &str, id: &str, awaited: bool) -> Option<Work> {
    Some(Work {
        kind,
        label: TrimmedNonEmptyString::new(label).ok()?,
        id: Some(Some(TrimmedNonEmptyString::new(id).ok()?)),
        awaited: awaited.then_some(Some(lit::True)),
    })
}

/// `resume_id` replaces the item's native id, such as Codex's id of the
/// child's own conversation.
pub(crate) fn cancelled_item_work(item: &TurnItem, resume_id: Option<&str>) -> Option<Work> {
    match item {
        TurnItem::Subagent(task) => {
            let native = task.native_item_ref.as_ref();
            let native_id = (task.origin == ItemOrigin::ProviderNative)
                .then(|| resume_id.or_else(|| native?.native_id.as_deref()))
                .flatten();
            let suffix = match native_id {
                None => String::new(),
                Some(id)
                    if native.is_some_and(|native| native.driver.as_str() == "claudeAgent") =>
                {
                    format!(" (id {id}; resume it with SendMessage to '{id}')")
                }
                Some(id) => format!(" (id {id})"),
            };
            let title = task.title.as_deref();
            let name = title.filter(|title| compact(title).is_some());
            let name = name.unwrap_or(&task.prompt);
            // Resuming a native child can give it a new turn item on each restart.
            let id = match resume_id {
                Some(id) if task.origin == ItemOrigin::ProviderNative => {
                    format!("resume:{}:{id}", task.driver)
                }
                _ => task.id.to_string(),
            };
            let label = label_with_id(Some(name), "subagent", &suffix);
            work(WorkKind::Subagent, &label, &id, false)
        }
        TurnItem::CommandExecution(command) => {
            let kind = if command.monitor == Some(Some(true)) {
                WorkKind::Monitor
            } else {
                WorkKind::Shell
            };
            let label = compact(&command.input)
                .or_else(|| compact(command.title.as_deref()?))
                .unwrap_or_else(|| "background command".into());
            let awaited = matches!(command.completion_wake, Some(Some(_)));
            work(kind, &label, command.id.as_str(), awaited)
        }
        TurnItem::DynamicTool(tool) => {
            let persistent = tool.input.get("persistent") == Some(&serde_json::Value::Bool(true));
            let kind = if persistent {
                WorkKind::Monitor
            } else {
                WorkKind::Task
            };
            let label = tool
                .title
                .as_deref()
                .and_then(compact)
                .or_else(|| compact(tool.tool_name.as_deref()?))
                .unwrap_or_else(|| "background tool".into());
            work(kind, &label, tool.id.as_str(), false)
        }
        _ => None,
    }
}

/// The entries of a provider thread's list of background tasks.
pub(crate) struct RosterTask<'a> {
    pub task_id: &'a str,
    pub parent_task_id: Option<&'a str>,
    pub native_item_id: Option<&'a str>,
    pub awaited: bool,
    description: Option<&'a str>,
    kind: WorkKind,
}

pub(crate) fn roster_task(task: &PendingBackgroundTask) -> RosterTask<'_> {
    macro_rules! of {
        ($task:expr, $kind:expr) => {
            RosterTask {
                task_id: $task.task_id.as_str(),
                parent_task_id: $task.parent_task_id.as_ref().and_then(|id| id.as_deref()),
                native_item_id: $task.native_item_id.as_ref().and_then(|id| id.as_deref()),
                awaited: matches!($task.awaited, Some(Some(_))),
                description: $task.description.as_ref().and_then(|text| text.as_deref()),
                kind: $kind,
            }
        };
    }
    match task {
        PendingBackgroundTask::Subagent(task) => of!(task, WorkKind::Subagent),
        PendingBackgroundTask::Command(task) => of!(task, WorkKind::Shell),
        PendingBackgroundTask::Monitor(task) => of!(task, WorkKind::Monitor),
        PendingBackgroundTask::BackgroundTask(task) => of!(task, WorkKind::Task),
    }
}

pub(crate) fn cancelled_roster_work(task: &RosterTask<'_>) -> Option<Work> {
    if let Some(parent) = task.parent_task_id {
        let suffix = format!(" (subagent {parent})");
        let label = label_with_id(task.description, "background task", &suffix);
        return work(WorkKind::Subagent, &label, parent, false);
    }
    let label = match task.description.and_then(compact) {
        None => compact(task.task_id),
        Some(description) => compact(&format!("{description} (id {})", task.task_id)),
    };
    let label = label.unwrap_or_else(|| "background task".into());
    work(task.kind, &label, task.task_id, task.awaited)
}

/// Whether the end of the work would have woken the agent. Most shells and
/// monitors are dev servers, so those only count when the agent said it waits.
pub(crate) fn is_awaited(work: &Work) -> bool {
    matches!(work.awaited, Some(Some(_)))
        || !matches!(work.kind, WorkKind::Shell | WorkKind::Monitor)
}

/// The provider thread that waits for an item. A native subagent can run on a
/// provider thread of its own while the turn that started it waits.
pub(crate) fn awaiting_provider_thread<'a>(
    item: &'a TurnItem,
    runs: &'a [Run],
) -> Option<&'a ProviderThreadId> {
    let of = head(item);
    let run = runs.iter().find(|run| Some(&run.id) == of.run_id);
    let of_run = run.and_then(|run| run.provider_thread_id.as_ref());
    let native =
        matches!(item, TurnItem::Subagent(task) if task.origin == ItemOrigin::ProviderNative);
    if native {
        of_run.or(of.provider_thread_id)
    } else {
        of.provider_thread_id.or(of_run)
    }
}

/// The run whose continuation carries a provider thread's lost work
/// (`latestStartedRun`).
pub(crate) fn latest_started_run_on<'a>(
    runs: &'a [Run],
    provider_thread_id: &ProviderThreadId,
) -> Option<&'a Run> {
    let mut latest: Option<&Run> = None;
    for run in runs {
        if run.provider_thread_id.as_ref() == Some(provider_thread_id)
            && !matches!(run.status, RunStatus::Queued | RunStatus::RolledBack)
            && !never_started(run)
            && latest.is_none_or(|latest| run_ran_after(run, latest))
        {
            latest = Some(run);
        }
    }
    latest
}

/// Older Codex records stored a subagent's work under its turn item, which is
/// `<call id>:<child thread id>`.
fn subagent_identity(id: &str) -> String {
    let codex = id.strip_prefix("turn-item:provider:codex:native-item:");
    let parts = codex.and_then(|rest| rest.rsplit_once("%3A"));
    match parts {
        Some((call, child))
            if !call.is_empty()
                && !call.contains(':')
                && !child.is_empty()
                && child
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')) =>
        {
            format!("resume:codex:{child}")
        }
        _ => id.to_owned(),
    }
}

/// The work a run already carries and the work lost now, each once
/// (`mergeRestartCancelledBackgroundWork`).
pub(crate) fn merged(earlier: &[Work], lost: Vec<Work>) -> Vec<Work> {
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::new();
    for work in earlier.iter().cloned().chain(lost) {
        let identity = match &work.id {
            Some(Some(id)) if work.kind == WorkKind::Subagent => {
                format!("subagent:{}", subagent_identity(id))
            }
            Some(Some(id)) => format!("work:{id}"),
            _ => format!("label:{:?}:{}", work.kind, work.label),
        };
        if seen.insert(identity) {
            merged.push(work);
        }
    }
    merged
}
