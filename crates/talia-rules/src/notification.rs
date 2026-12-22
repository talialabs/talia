//! The card of a message that nobody wrote: a notice instead of its text
//! (`packages/provider-core/src/server/notification.ts`).

use talia_contracts::TrimmedNonEmptyString;
use talia_contracts::{
    OrchestrationV2ConversationMessageDelegatedCompletion as Completion,
    OrchestrationV2Notification as Notification, OrchestrationV2NotificationSource as Source,
    OrchestrationV2NotificationSourceDelegatedTask as DelegatedTask,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    OrchestrationV2SubagentOrigin as Origin, OrchestrationV2SubagentStatus as TaskStatus,
    OrchestrationV2TurnItemNotification as NotificationItem,
    OrchestrationV2TurnItemUserMessage as UserMessage,
};
use talia_model::*;
use talia_prims::js;

const LABEL_MAX_LENGTH: usize = 80;

/// The first line of a label, cut to what fits in a notice (`reportLabel`).
#[must_use]
pub fn report_label(label: &str) -> Option<String> {
    let line = js::trim(js::trim(label).split('\n').next()?);
    if line.is_empty() {
        return None;
    }
    if js::utf16_len(line) <= LABEL_MAX_LENGTH {
        return Some(line.to_owned());
    }
    // Half of a surrogate pair is left out.
    let mut length = 0;
    let kept = line.chars().take_while(|ch| {
        length += ch.len_utf16();
        length < LABEL_MAX_LENGTH
    });
    Some(kept.chain(['…']).collect())
}

struct Report {
    label: Option<String>,
    outcome: Outcome,
}

fn report(task: Option<&Subagent>) -> Report {
    let outcome = match task.map(|task| task.status) {
        Some(TaskStatus::Failed) => Outcome::Failed,
        Some(TaskStatus::Cancelled | TaskStatus::Interrupted) => Outcome::Cancelled,
        Some(TaskStatus::Completed) => Outcome::Completed,
        _ => Outcome::Unknown,
    };
    let label = task.and_then(|task| {
        let title = task.title.as_deref().map(js::trim);
        report_label(
            title
                .filter(|title| !title.is_empty())
                .unwrap_or(&task.prompt),
        )
    });
    Report { label, outcome }
}

fn combined(reports: &[Report]) -> Outcome {
    let has = |outcome| reports.iter().any(|report| report.outcome == outcome);
    if has(Outcome::Failed) {
        Outcome::Failed
    } else if has(Outcome::Cancelled) {
        Outcome::Cancelled
    } else if !reports.is_empty() && !has(Outcome::Unknown) {
        Outcome::Completed
    } else {
        Outcome::Unknown
    }
}

fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What the wake for finished delegated tasks says of them. `tasks` are all of
/// the run that delegated (`delegatedCompletionNotification`).
#[must_use]
pub fn delegated_completion_notification(
    completion: &Completion,
    tasks: &[Subagent],
) -> Notification {
    let ids = &completion.task_ids;
    let find = |id: &NodeId| tasks.iter().find(|task| task.id == *id);
    let reports: Vec<Report> = ids.iter().map(|id| report(find(id))).collect();
    let outcome = combined(&reports);
    let verb = match outcome {
        Outcome::Failed => "failed",
        Outcome::Cancelled => "stopped",
        _ => "finished",
    };
    let mut child = None;
    let summary = if let [only] = reports.as_slice() {
        child = find(&ids[0]).and_then(|task| task.child_thread_id.clone());
        let label = only.label.as_ref();
        let label = label.map_or(String::new(), |label| format!(" \"{label}\""));
        format!("Delegated task{label} {verb}")
    } else {
        let of_run = tasks.iter().filter(|task| {
            task.origin == Origin::AppOwned
                && task.run_id.as_ref() == Some(&completion.parent_run_id)
        });
        many_summary(&reports, of_run.count(), verb)
    };
    Notification {
        source: Source::DelegatedTask(DelegatedTask {
            kind: Default::default(),
            task_ids: ids.clone(),
            child_thread_id: child.map(Some),
        }),
        source_run_id: None,
        outcome,
        summary: TrimmedNonEmptyString::new(summary).expect("a summary starts with a word"),
        detail: None,
    }
}

fn many_summary(reports: &[Report], delegated: usize, verb: &str) -> String {
    let groups = [
        (&[Outcome::Failed][..], "failed", "failed"),
        (&[Outcome::Cancelled], "was stopped", "were stopped"),
        (&[Outcome::Updated], "updated", "updated"),
        (
            &[Outcome::Completed, Outcome::Unknown],
            "finished",
            "finished",
        ),
    ];
    let groups: Vec<_> = { groups.into_iter() }
        .filter_map(|(outcomes, one, many)| {
            let members = reports
                .iter()
                .filter(|report| outcomes.contains(&report.outcome));
            let members: Vec<&Report> = members.collect();
            let labels = members.iter().filter_map(|report| report.label.as_deref());
            let labels = labels.collect::<Vec<_>>().join(", ");
            let verb = if members.len() == 1 { one } else { many };
            (!members.is_empty()).then_some((members.len(), verb, labels))
        })
        .collect();
    let all = reports.len();
    let partial = delegated > all;
    let count = match partial {
        true => format!("{all} of {delegated}"),
        false => all.to_string(),
    };
    if groups.len() < 2 {
        let labels = { groups.first() }.map_or("", |(_, _, labels)| labels);
        let labels = match labels.is_empty() {
            true => String::new(),
            false => format!(": {labels}"),
        };
        return format!("{count} delegated tasks {verb}{labels}");
    }
    let names: Vec<String> = { groups.iter().enumerate() }
        .map(|(index, (count, verb, labels))| {
            let subject = match (index == 0 && !partial, count) {
                (false, _) => "",
                (true, 1) => " delegated task",
                (true, _) => " delegated tasks",
            };
            let labels = match labels.is_empty() {
                true => String::new(),
                false => format!(" ({labels})"),
            };
            format!("{count}{subject} {verb}{labels}")
        })
        .collect();
    let names = join_names(&names);
    match partial {
        true => format!("{count} delegated tasks: {names}"),
        false => names,
    }
}

/// A message as the timeline shows it. `tasks` are read only for the wake of
/// delegated tasks (`notificationTurnItem`).
#[must_use]
pub fn notification_turn_item(
    item: UserMessage,
    message: &Message,
    tasks: &[Subagent],
) -> TurnItem {
    let completion = message
        .delegated_completion
        .as_ref()
        .and_then(Option::as_ref);
    let notice = match completion {
        Some(completion) => Some(delegated_completion_notification(completion, tasks)),
        None => message.notification.clone().flatten(),
    };
    let Some(notice) = notice else {
        return TurnItem::UserMessage(Box::new(item));
    };
    TurnItem::Notification(Box::new(NotificationItem {
        deferred_work: item.deferred_work,
        tool_non_execution_kind: item.tool_non_execution_kind,
        tool_surface: item.tool_surface,
        tool_icon: item.tool_icon,
        tool_source: item.tool_source,
        id: item.id,
        thread_id: item.thread_id,
        run_id: item.run_id,
        node_id: item.node_id,
        provider_thread_id: item.provider_thread_id,
        provider_turn_id: item.provider_turn_id,
        native_item_ref: item.native_item_ref,
        parent_item_id: item.parent_item_id,
        ordinal: item.ordinal,
        status: item.status,
        title: item.title,
        started_at: item.started_at,
        completed_at: item.completed_at,
        updated_at: item.updated_at,
        r#type: Default::default(),
        source: notice.source,
        source_run_id: notice.source_run_id,
        outcome: notice.outcome,
        summary: notice.summary,
        detail: notice.detail,
        detail_truncated: None,
    }))
}
