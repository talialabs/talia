//! A thread leaves its session (`EffectWorker.ts:197-247`).

use talia_contracts::OrchestrationV2RunStatus as RunStatus;
use talia_kernel::{Cause, EffectRequest, PendingEffect, RecordFilter, StartingRun, cause};
use talia_model::*;

use crate::Services;

const NOT_RELEASED: &str =
    "The previous provider did not release this conversation. Wait a moment and try again.";

impl Services {
    pub(crate) async fn detach(&self, effect: &PendingEffect) -> Result<(), Cause> {
        let EffectRequest::SessionDetach {
            provider_session_id: session,
            detail,
            revoke_mcp_credential,
            handoff_provider_thread,
            ..
        } = &effect.request
        else {
            return Ok(());
        };
        let (sessions, thread, detail) = (self.sessions.get(), &effect.thread_id, detail.clone());
        let detached = match handoff_provider_thread {
            None => sessions.detach(session, thread, detail).await,
            Some(native) => {
                let detached = sessions.detach_for_handoff(session, thread, detail, native);
                detached.await
            }
        };
        // Also when the session's end could not be stored.
        if *revoke_mcp_credential == Some(true)
            && let Some(credentials) = self.credentials.get()
        {
            credentials.revoke_thread(thread).await;
        }
        detached.map_err(cause)
    }

    /// The run waits for the native thread that this session still holds. A run
    /// that was stopped meanwhile leaves it where it is.
    pub(crate) async fn detach_for_run(
        &self,
        effect: &PendingEffect,
        run_id: &RunId,
    ) -> Result<(), Cause> {
        let thread_id = &effect.thread_id;
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.reads.get();
        let records = reads.thread_records(thread_id, &[RecordField::Runs], filter);
        let mut runs = records.await.map_err(cause)?.runs.into_iter();
        let run = runs.find(|run| run.id == *run_id && run.status == RunStatus::Starting);
        let Some((attempt_id, root_node_id)) =
            run.and_then(|run| run.active_attempt_id.zip(run.root_node_id))
        else {
            return Ok(());
        };
        let Err(error) = self.detach(effect).await else {
            return Ok(());
        };
        tracing::warn!(run = %run_id, %error, "a thread could not leave its session for another one");
        let failed = self.turns.get().fail_starting_run(StartingRun {
            thread_id: thread_id.clone(),
            run_id: run_id.clone(),
            attempt_id,
            root_node_id,
            message: Some(NOT_RELEASED.into()),
        });
        failed.await.map_err(cause)
    }
}
