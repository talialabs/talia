//! `thread.group.set`: what it refuses, and the snooze a thread takes over when
//! it joins a group whose members all sleep (`Orchestrator.ts:5407-5436` and
//! `5980-6030`).

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2CommandThreadGroupSet as GroupSet, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2ShellThreadStatus as ShellStatus, ProjectIconOverride, ThreadGroup, stored,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, cause};
use talia_model::{Command, RecordField, Thread, ThreadShell, Timestamp};
use talia_rules::background_work_needs_user_action;

use crate::helpers::{parse_time, refuse, value};
use crate::{Services, checks};

/// The group the thread is in.
fn current(thread: &Thread) -> Option<&ThreadGroup> {
    value(&thread.group)
}

/// Older clients drop the icon, so membership is the id and the name.
fn membership(group: Option<&ThreadGroup>) -> Option<(&str, &str)> {
    group.map(|group| (group.id.as_str(), group.name.as_str()))
}

fn icon(group: Option<&ThreadGroup>) -> Option<&ProjectIconOverride> {
    group.and_then(|group| value(&group.icon))
}

/// Whether the command changes anything, or why it is refused.
pub(crate) fn changes(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    set: &GroupSet,
    thread: &Thread,
) -> Result<bool, DispatchError> {
    let enabled = services.settings.get();
    if !enabled.is_some_and(|settings| settings.current().thread_groups_enabled) {
        return Err(refuse(
            cx,
            command,
            "Thread groups is off on this machine. Turn it on in its Settings → Labs.",
        ));
    }
    let current = current(thread);
    if let Some(expected) = &set.expected_group
        && membership(expected.as_ref()) != membership(current)
    {
        return Err(refuse(
            cx,
            command,
            "The thread group changed. Review its membership and try again.",
        ));
    }
    let asked = set.group.as_ref();
    if let Some(ProjectIconOverride::Monogram(monogram)) = icon(asked)
        && talia_projects::count_monogram_graphemes(monogram.text.as_str()) > 2
    {
        return Err(refuse(
            cx,
            command,
            "Group monograms must contain at most two characters.",
        ));
    }
    Ok(membership(asked) != membership(current) || icon(asked) != icon(current))
}

/// The wake time a thread takes over by joining the command's group: the latest
/// of its members, when every one of them sleeps and nothing about the thread
/// asks for the user.
pub(crate) async fn joined_snooze(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    set: &GroupSet,
    thread: &Thread,
    now: Timestamp,
) -> Result<Option<Timestamp>, DispatchError> {
    let Some(group) = &set.group else {
        return Ok(None);
    };
    let settled = thread.settled_override
        == Some(talia_contracts::OrchestrationV2AppThreadSettledOverride::Settled)
        || thread.settled_at.is_some();
    if current(thread).is_some_and(|current| current.id == group.id)
        || thread.archived_at.is_some()
        || value(&thread.pinned_at).is_some()
        || settled
        || value(&thread.snoozed_until).is_some_and(|until| *until > now)
    {
        return Ok(None);
    }
    let Some(shells) = services.shells.get() else {
        return Ok(None);
    };
    let id = command.thread_id();
    let projection = |error| DispatchError::Projection {
        thread_id: id.clone(),
        cause: Some(error),
    };
    let ids = cx.reads.group_members(group.id.as_str()).await;
    let ids = ids.map_err(|error| projection(cause(error)))?;
    if ids.is_empty() {
        return Ok(None);
    }
    let members = shells.thread_shells(&ids).await.map_err(projection)?;
    // Older subagents still carry their parent's group, and nothing snoozes
    // them, a side chat or a workflow step.
    let listed: Vec<&ThreadShell> = members.iter().filter(|shell| is_listed(shell)).collect();
    if listed.is_empty() || !listed.iter().all(|shell| is_asleep(shell, now)) {
        return Ok(None);
    }
    let own = shells.thread_shells(std::slice::from_ref(id)).await;
    let own = own.map_err(projection)?;
    // Unlike a snooze the user picks, a join never hides a card, a guest message
    // or a failure.
    let needs_user = own.first().is_none_or(|shell| {
        shell.pending_runtime_request.is_some()
            || waiting_guest_messages(shell)
            || background_work_needs_user_action(&shell.pending_background_tasks)
            || matches!(
                shell.status,
                ShellStatus::OrchestrationV2RunStatus(RunStatus::Failed)
            )
    });
    let records = cx
        .records(
            id,
            &[RecordField::Runs, RecordField::RuntimeRequests],
            RecordFilter::default(),
        )
        .await?;
    if needs_user
        || checks::snooze_blocker(cx, command, &records)
            .await?
            .is_some()
    {
        return Ok(None);
    }
    Ok(listed
        .iter()
        .filter_map(|shell| value(&shell.snoozed_until))
        .copied()
        .max())
}

/// `isListedThreadLineage`
fn is_listed(shell: &ThreadShell) -> bool {
    let lineage = stored::to_value(&shell.lineage).unwrap_or_default();
    lineage["relationshipToParent"] != "subagent"
        && lineage["sideChat"] != Value::Bool(true)
        && lineage["workflowStep"] != Value::Bool(true)
}

fn waiting_guest_messages(shell: &ThreadShell) -> bool {
    value(&shell.pending_guest_message_count).is_some_and(|count| *count > 0)
}

/// Whether the sidebar shows the thread as asleep (`isSnoozed`), and no wait
/// marked for the user after the snooze wakes it.
fn is_asleep(shell: &ThreadShell, now: Timestamp) -> bool {
    let millis = |at: &Timestamp| at.epoch_millis();
    let until = value(&shell.snoozed_until).map(millis);
    if until.is_none_or(|until| until <= now.epoch_millis()) || waiting_guest_messages(shell) {
        return false;
    }
    let snoozed_at = value(&shell.snoozed_at).map(millis);
    if let Some(request) = &shell.pending_runtime_request {
        let user_input = stored::to_value(&request.kind).is_ok_and(|kind| kind == "user_input");
        if !user_input || snoozed_at.is_none_or(|at| millis(&request.created_at) > at) {
            return false;
        }
    }
    let failed = matches!(
        shell.status,
        ShellStatus::OrchestrationV2RunStatus(RunStatus::Failed)
    );
    let completed = value(&shell.latest_run_completed_at).map(millis);
    if failed && snoozed_at.is_none_or(|at| completed.is_some_and(|completed| completed > at)) {
        return false;
    }
    !shell.pending_background_tasks.iter().any(|task| {
        let task = stored::to_value(task).unwrap_or_default();
        let marked = task["needsUserActionAt"]
            .as_str()
            .and_then(parse_time)
            .map(Timestamp::epoch_millis);
        task["needsUserAction"] == Value::Bool(true)
            && snoozed_at.is_none_or(|at| marked.is_none_or(|marked| at < marked))
    })
}
