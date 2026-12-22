//! `thread.workspace.move` (`dispatchThreadMutation`, the same case): the
//! thread works in another folder from now on. Only the thread changes; no file
//! and no branch is touched, so work that is not committed stays where it is.
//! The agent's process ends with the move, and the next run starts it in the new
//! folder.

use std::sync::Arc;

use talia_contracts::{
    NonBlankString, OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ThreadHandoff as Handoff,
};
use talia_kernel::{Decide, DispatchError, ProjectFolders, cause};
use talia_model::{Command, EventBody, EventDraft, InternalCommand, RecordField, Thread};

use crate::helpers::{load_thread, refuse, value};
use crate::mutation::{detach_session, refuse_background_work};
use crate::{Services, model};

pub(crate) async fn decide(
    services: &Services,
    projects: Option<&Arc<dyn ProjectFolders>>,
    cx: &mut Decide<'_>,
    command: &Command,
    internal: &InternalCommand,
) -> Result<(), DispatchError> {
    let InternalCommand::ThreadWorkspaceMove {
        thread_id,
        project_id,
        worktree_path,
        expected_project_id,
        expected_worktree_path,
        ..
    } = internal
    else {
        return Err(refuse(cx, command, "not a workspace move"));
    };
    let thread = load_thread(cx, thread_id).await?;
    let no = |cx: &Decide<'_>, why: String| Err(refuse(cx, command, why));
    if thread.deleted_at.is_some() {
        return no(cx, format!("Thread {thread_id} is deleted."));
    }
    let moved = |label: &str, departed| DispatchError::ThreadMoved {
        command_id: command.command_id().clone(),
        thread_id: thread_id.clone(),
        label: label.to_owned(),
        departed,
    };
    match value(&thread.handoff) {
        Some(Handoff::Variant1(departing)) => return Err(moved(&departing.label, false)),
        Some(Handoff::Variant2(departed)) => return Err(moved(&departed.label, true)),
        _ => {}
    }
    let path = worktree_path.as_ref().map(|path| path.as_str());
    let current = thread.worktree_path.as_ref().map(|path| path.as_str());
    if thread.project_id != *expected_project_id
        || current != expected_worktree_path.as_ref().map(|path| path.as_str())
    {
        return no(cx, "The thread's workspace changed. Try again.".to_owned());
    }
    if side_chat(&thread) && *project_id != thread.project_id {
        return no(cx, "Side chats cannot change projects.".to_owned());
    }
    if thread.archived_at.is_some()
        || thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
    {
        let why = "Only active threads outside a subagent session can change workspace.";
        return no(cx, why.to_owned());
    }
    if matches!(value(&thread.handoff), Some(Handoff::Variant0(_))) {
        let why = "Cancel the current machine move before changing workspace.";
        return no(cx, why.to_owned());
    }
    let records = cx
        .records(
            thread_id,
            &[RecordField::Runs, RecordField::RuntimeRequests],
            Default::default(),
        )
        .await?;
    if talia_rules::thread_has_unfinished_work(&records.runs, &records.runtime_requests) {
        let why = "Finish or stop the thread's current work before moving it.";
        return no(cx, why.to_owned());
    }
    let capture = cx.reads.has_unsettled_capture(thread_id).await;
    if capture.map_err(|error| cx.fail(command, cause(error)))? {
        let why = "This thread is still saving a checkpoint. Try again after it finishes.";
        return no(cx, why.to_owned());
    }
    let unavailable = "The destination project is unavailable.";
    let Some(projects) = projects else {
        return no(cx, unavailable.to_owned());
    };
    let root = projects.workspace_root(project_id).await;
    let root = root.map_err(|error| cx.fail(command, error))?;
    let archived = projects.is_archived(project_id).await;
    let archived = archived.map_err(|error| cx.fail(command, error))?;
    let Some(root) = root.filter(|_| !archived) else {
        return no(cx, unavailable.to_owned());
    };
    let folder = path.unwrap_or(&root);
    if !tokio::fs::metadata(folder)
        .await
        .is_ok_and(|found| found.is_dir())
    {
        let why = format!("The destination directory is unavailable: {folder}");
        return no(cx, why);
    }
    let changed = *project_id != thread.project_id || path != current;

    // Every session ends, also when only the project's folder was repaired:
    // a live one still runs in the old folder.
    let mut records = cx
        .records(
            thread_id,
            &[RecordField::ProviderSessions, RecordField::ProviderThreads],
            Default::default(),
        )
        .await?;
    let sessions = &mut records.provider_sessions;
    sessions.sort_by(|a, b| (a.updated_at, a.id.as_str()).cmp(&(b.updated_at, b.id.as_str())));
    let live: Vec<_> = sessions
        .iter()
        .filter(|session| model::is_live(session))
        .cloned()
        .collect();
    if !live.is_empty() {
        refuse_background_work(services, cx, command, &live, &records.provider_threads).await?;
    }

    let now = cx.now();
    let mut updated = thread;
    updated.project_id = project_id.clone();
    updated.worktree_path = worktree_path
        .as_ref()
        .and_then(|path| NonBlankString::new(path.as_str()).ok());
    if changed {
        updated.branch = None;
        updated.branch_pull_request = Some(None);
        updated.updated_at = now;
    }
    let instance = updated.provider_instance_id.clone();
    let body = EventBody::ThreadMetadataUpdated(Box::new(updated));
    cx.emit(EventDraft::new(thread_id.clone(), now, body).instance(instance));
    for session in &live {
        detach_session(cx, command, session, "Workspace changed.", false, now);
    }
    Ok(())
}

fn side_chat(thread: &Thread) -> bool {
    thread.lineage.side_chat.flatten() == Some(true)
}
