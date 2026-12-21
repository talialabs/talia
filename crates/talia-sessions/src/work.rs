//! Names for background work that a dead process took with it, and the run that
//! is told about it (`RestartBackgroundNote.ts:28-140`, `384-410`, `859-890`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
pub(crate) use talia_contracts::OrchestrationV2RestartCancelledBackgroundWork as Work;
use talia_contracts::lit;
use talia_contracts::{
    OrchestrationV2RestartCancelledBackgroundWorkKind as Kind,
    OrchestrationV2TurnItemSubagentOrigin, TrimmedNonEmptyString,
};
use talia_model::*;
use talia_prims::js::{is_js_whitespace, slice, utf16_len};

const MAX_LABEL_LENGTH: usize = 160;

fn compact(value: &str, max: usize) -> Option<String> {
    let words: Vec<&str> = value
        .split(is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect();
    let text = words.join(" ");
    if text.is_empty() || utf16_len(&text) <= max {
        return (!text.is_empty()).then_some(text);
    }
    // Upstream steps back over half an emoji; whole characters do the same.
    let mut end = max as i64 - 1;
    if slice(&text, end - 1, Some(end + 1)).chars().count() == 1 {
        end -= 1;
    }
    Some(format!("{}…", slice(&text, 0, Some(end))))
}

/// Keeps the suffix whole whenever it fits.
fn with_suffix(name: Option<&str>, fallback: &str, suffix: &str) -> String {
    let budget = MAX_LABEL_LENGTH.saturating_sub(utf16_len(suffix));
    if budget < 2 {
        let whole = compact(&format!("{fallback}{suffix}"), MAX_LABEL_LENGTH);
        return whole.unwrap_or_else(|| fallback.to_owned());
    }
    let name = name
        .and_then(|name| compact(name, budget))
        .or_else(|| compact(fallback, budget))
        .unwrap_or_default();
    format!("{name}{suffix}")
}

fn work(kind: Kind, label: String, id: &str, awaited: bool) -> Option<Work> {
    Some(Work {
        kind,
        label: TrimmedNonEmptyString::new(label).ok()?,
        id: Some(Some(TrimmedNonEmptyString::new(id).ok()?)),
        awaited: awaited.then_some(Some(lit::True)),
    })
}

/// `cancelledTurnItemWork`, without the native resume id only Codex passes.
pub(crate) fn of_item(item: &TurnItem) -> Option<Work> {
    match item {
        TurnItem::Subagent(item) => {
            let native = (item.origin == OrchestrationV2TurnItemSubagentOrigin::ProviderNative)
                .then_some(item.native_item_ref.as_ref())
                .flatten()
                .and_then(|native| Some((native.driver.as_str(), native.native_id.as_ref()?)));
            let suffix = match native {
                None => String::new(),
                Some(("claudeAgent", id)) => {
                    format!(" (id {id}; resume it with SendMessage to '{id}')")
                }
                Some((_, id)) => format!(" (id {id})"),
            };
            let title = item.title.as_deref();
            let titled = title.is_some_and(|title| compact(title, MAX_LABEL_LENGTH).is_some());
            let name = if titled {
                title
            } else {
                Some(item.prompt.as_str())
            };
            let label = with_suffix(name, "subagent", &suffix);
            work(Kind::Subagent, label, item.id.as_str(), false)
        }
        TurnItem::CommandExecution(item) => {
            let monitor = item.monitor.flatten() == Some(true);
            let label = compact(&item.input, MAX_LABEL_LENGTH)
                .or_else(|| compact(item.title.as_deref()?, MAX_LABEL_LENGTH))
                .unwrap_or_else(|| "background command".to_owned());
            let kind = if monitor { Kind::Monitor } else { Kind::Shell };
            let awaited = item.completion_wake.flatten().is_some();
            work(kind, label, item.id.as_str(), awaited)
        }
        TurnItem::DynamicTool(item) => {
            let monitor = item.input.get("persistent") == Some(&Value::Bool(true));
            let label = item
                .title
                .as_deref()
                .and_then(|title| compact(title, MAX_LABEL_LENGTH))
                .or_else(|| compact(item.tool_name.as_ref()?.as_str(), MAX_LABEL_LENGTH))
                .unwrap_or_else(|| "background tool".to_owned());
            let kind = if monitor { Kind::Monitor } else { Kind::Task };
            work(kind, label, item.id.as_str(), false)
        }
        _ => None,
    }
}

/// The fields used here of a task on a provider thread's roster. The contract
/// has one type for it in the record and another for it alone.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RosterTask {
    pub task_id: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    parent_task_id: Option<String>,
    #[serde(default)]
    awaited: Option<bool>,
}

impl RosterTask {
    pub fn read(task: &impl Serialize) -> Option<Self> {
        serde_json::from_value(talia_contracts::stored::to_value(task).ok()?).ok()
    }

    pub fn all<T: Serialize>(tasks: Option<&Vec<T>>) -> Vec<Self> {
        tasks.into_iter().flatten().filter_map(Self::read).collect()
    }

    /// `cancelledRosterTaskWork`
    pub fn work(&self) -> Option<Work> {
        let description = self.description.as_deref();
        if let Some(parent) = &self.parent_task_id {
            let suffix = format!(" (subagent {parent})");
            let label = with_suffix(description, "background task", &suffix);
            return work(Kind::Subagent, label, parent, false);
        }
        let kind = match self.kind.as_deref() {
            Some("command") => Kind::Shell,
            Some("subagent") => Kind::Subagent,
            Some("monitor") => Kind::Monitor,
            _ => Kind::Task,
        };
        let named = description
            .and_then(|text| compact(text, MAX_LABEL_LENGTH))
            .map_or_else(
                || self.task_id.clone(),
                |text| format!("{text} (id {})", self.task_id),
            );
        let label =
            compact(&named, MAX_LABEL_LENGTH).unwrap_or_else(|| "background task".to_owned());
        work(kind, label, &self.task_id, self.awaited == Some(true))
    }
}

/// The provider thread that waits for an item. A native subagent can run on a
/// child thread while the turn that started it waits.
pub(crate) fn awaiting_provider_thread(item: &TurnItem, runs: &[Run]) -> Option<ProviderThreadId> {
    let head = crate::items::head(item);
    let own = head.provider_thread_id.cloned();
    let of_run = runs
        .iter()
        .find(|run| Some(&run.id) == head.run_id)
        .and_then(|run| run.provider_thread_id.clone());
    let native = matches!(item, TurnItem::Subagent(item)
        if item.origin == OrchestrationV2TurnItemSubagentOrigin::ProviderNative);
    if native {
        of_run.or(own)
    } else {
        own.or(of_run)
    }
}

/// Held queues can run out of ordinal order; an unfinished run counts as last.
fn ran_after(run: &Run, other: &Run) -> bool {
    let end = |run: &Run| run.completed_at.map_or(i64::MAX, Timestamp::epoch_millis);
    (end(run), run.ordinal) > (end(other), other.ordinal)
}

/// The run whose continuation carries what a provider thread lost.
pub(crate) fn latest_started_run<'a>(
    runs: &'a [Run],
    provider_thread_id: &ProviderThreadId,
) -> Option<&'a Run> {
    let started = runs.iter().filter(|run| {
        let never_started =
            run.started_at.is_none() && run.restart_continuation_of_run_id.is_none();
        run.provider_thread_id.as_ref() == Some(provider_thread_id)
            && !matches!(run.status, RunStatus::Queued | RunStatus::RolledBack)
            && !never_started
    });
    started.reduce(|latest, run| if ran_after(run, latest) { run } else { latest })
}

/// `mergeRestartCancelledBackgroundWork`: the first entry of each piece of work.
pub(crate) fn merge(groups: impl IntoIterator<Item = Vec<Work>>) -> Vec<Work> {
    let mut seen = HashSet::new();
    let mut merged = groups.into_iter().flatten().collect::<Vec<_>>();
    merged.retain(|work| seen.insert(identity(work)));
    merged
}

fn identity(work: &Work) -> String {
    let Some(Some(id)) = &work.id else {
        return format!("label:{}:{}", work.kind.as_str(), work.label.as_str());
    };
    let id = id.as_str();
    if work.kind != Kind::Subagent {
        return format!("work:{id}");
    }
    // Older Codex records stored the turn item for "<call id>:<child thread id>".
    let child = id
        .strip_prefix("turn-item:provider:codex:native-item:")
        .and_then(|rest| rest.rsplit_once("%3A"))
        .filter(|(call, child)| {
            let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
            !call.is_empty() && !call.contains(':') && !child.is_empty() && child.chars().all(word)
        });
    match child {
        Some((_, child)) => format!("subagent:resume:codex:{child}"),
        None => format!("subagent:{id}"),
    }
}
