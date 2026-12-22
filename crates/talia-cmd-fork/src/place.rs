//! A thread leaves its agent's session (`provider-session.detach`) or joins the
//! project whose folder it already works in (`thread.project.adopt-folder`).
//! `Orchestrator.ts:7058-7160`.

use talia_contracts::OrchestrationV2CommandProviderSessionDetach as Detach;
use talia_kernel::{Decide, DispatchError, EffectRequest, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use crate::Services;
use crate::helpers::{projection, refuse, value};

pub(crate) async fn detach(
    cx: &mut Decide<'_>,
    command: &Command,
    detach: &Detach,
) -> Result<(), DispatchError> {
    let (thread_id, session_id) = (&detach.thread_id, &detach.provider_session_id);
    let fields = [RecordField::ProviderSessions];
    let records = { cx.reads }
        .thread_records(thread_id, &fields, RecordFilter::default())
        .await;
    let records = records.map_err(|error| projection(thread_id, error))?;
    let mut sessions = records.provider_sessions.iter();
    let Some(session) = sessions.find(|session| session.id == *session_id) else {
        let why = format!("Provider session {session_id} does not belong to thread {thread_id}.");
        return Err(refuse(cx, command, why));
    };
    let now = cx.now();
    let reason = value(&detach.reason).cloned();
    let detached = ProviderSessionDetached {
        provider_session_id: session_id.clone(),
        detached_at: now,
        reason: reason.clone().map(Some),
    };
    let body = EventBody::ProviderSessionDetached(Box::new(detached));
    let mut draft = EventDraft::new(thread_id.clone(), now, body)
        .instance(session.provider_instance_id.clone());
    draft.driver = Some(session.driver.clone());
    cx.emit(draft);
    cx.effect(
        command,
        &format!("provider-session.detach:{session_id}"),
        EffectRequest::SessionDetach {
            provider_session_id: session_id.clone(),
            detail: reason,
            revoke_mcp_credential: None,
            handoff_provider_thread: None,
            handoff_run_id: None,
        },
    );
    Ok(())
}

pub(crate) async fn adopt_folder(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    project_id: &ProjectId,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id();
    let fields = [RecordField::Runs, RecordField::RuntimeRequests];
    let records = { cx.reads }
        .thread_records(thread_id, &fields, RecordFilter::default())
        .await;
    let records = records.map_err(|error| projection(thread_id, error))?;
    let thread = &records.thread;
    let reject =
        |cx: &Decide<'_>, why: &str| refuse(cx, command, format!("Thread {thread_id} {why}"));
    if thread.deleted_at.is_some() {
        return Err(reject(cx, "is deleted."));
    }
    if value(&thread.lineage.side_chat) == Some(&true) {
        return Err(reject(cx, "is a side chat and cannot change projects."));
    }
    if rules::thread_has_unfinished_work(&records.runs, &records.runtime_requests) {
        let why = "still has work in progress. Finish or stop it first.";
        return Err(reject(cx, why));
    }
    let (mut current, mut target) = (None, None);
    if let Some(folders) = services.folders.get() {
        let root = folders.workspace_root(&thread.project_id).await;
        current = root.map_err(|error| cx.fail(command, error))?;
        let root = folders.workspace_root(project_id).await;
        target = root.map_err(|error| cx.fail(command, error))?;
    }
    let Some(root) = target else {
        let why = format!("cannot move to missing project {project_id}.");
        return Err(reject(cx, &why));
    };
    // The thread ends up in the project's root, so that must be where it is.
    let folder = thread.worktree_path.as_ref().map(|path| path.as_str());
    if folder.or(current.as_deref()) != Some(root.as_str()) {
        return Err(reject(cx, &format!("does not work in {root}.")));
    }
    let now = cx.now();
    let mut moved = thread.clone();
    moved.project_id = project_id.clone();
    moved.worktree_path = None;
    moved.updated_at = now;
    let instance = moved.provider_instance_id.clone();
    let body = EventBody::ThreadMetadataUpdated(Box::new(moved));
    cx.emit(EventDraft::new(thread_id.clone(), now, body).instance(instance));
    Ok(())
}
