//! `provider-session.detach`: a thread leaves its agent's session
//! (`Orchestrator.ts:7058-7108`).

use talia_contracts::OrchestrationV2CommandProviderSessionDetach as Detach;
use talia_kernel::{Decide, DispatchError, EffectRequest, RecordFilter};
use talia_model::*;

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
