//! Giving a live session the thread's new model or title
//! (`ProviderTurnControlService.ts:243-279`). A session that is gone, or cannot
//! take it now, gets it with its next turn.

use talia_contracts::OrchestrationV2ProviderTurnStatus as TurnStatus;
use talia_kernel::{Cause, RecordFilter, cause};
use talia_model::*;

use crate::Services;

impl Services {
    pub async fn apply_model_selection(
        &self,
        thread_id: &ThreadId,
        session_id: &ProviderSessionId,
        provider_thread_id: &ProviderThreadId,
        selection: &ModelSelection,
    ) -> Result<(), Cause> {
        let Some(provider_thread) = self.running_provider_thread(thread_id).await? else {
            return Ok(());
        };
        if provider_thread.id != *provider_thread_id
            || provider_thread.provider_session_id.as_ref() != Some(session_id)
        {
            return Ok(());
        }
        let Some(session) = self.sessions.get().get(session_id).await else {
            return Ok(());
        };
        if !session.features().apply_model_selection {
            return Ok(());
        }
        let applied = session.apply_model_selection(&provider_thread, selection.clone());
        applied.await.map_err(cause)
    }

    /// The provider thread of the turn that runs (`getRunningTurnContext`).
    async fn running_provider_thread(
        &self,
        thread_id: &ThreadId,
    ) -> Result<Option<ProviderThread>, Cause> {
        let reads = self.reads.get();
        let running = RecordFilter {
            run_statuses: Some(vec![RunStatus::Running]),
            ..RecordFilter::default()
        };
        let records = reads.thread_records(thread_id, &[RecordField::Runs], running);
        let runs = records.await.map_err(cause)?.runs;
        let Some(run) = runs.into_iter().min_by_key(|run| run.ordinal) else {
            return Ok(None);
        };
        let (Some(provider_thread), Some(attempt)) =
            (run.provider_thread_id, run.active_attempt_id)
        else {
            return Ok(None);
        };
        let of_run = RecordFilter {
            provider_thread_ids: Some(vec![provider_thread.clone()]),
            provider_turn_thread_ids: Some(vec![provider_thread.clone()]),
            provider_turn_attempt_ids: Some(vec![attempt]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::ProviderThreads, RecordField::ProviderTurns];
        let records = reads.thread_records(thread_id, &fields, of_run);
        let records = records.await.map_err(cause)?;
        let runs = records.provider_turns.iter().any(|turn| {
            turn.status == TurnStatus::Running && Some(&turn.node_id) == run.root_node_id.as_ref()
        });
        let mut threads = records.provider_threads.into_iter();
        Ok(threads.find(|thread| runs && thread.id == provider_thread))
    }

    pub async fn apply_thread_title(&self, thread_id: &ThreadId, title: &str) -> Result<(), Cause> {
        let reads = self.reads.get();
        let fields = [RecordField::ProviderThreads];
        let records = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let records = records.await.map_err(cause)?;
        let active = records.thread.active_provider_thread_id;
        let mut threads = records.provider_threads.into_iter();
        let Some(provider_thread) = threads.find(|thread| Some(&thread.id) == active.as_ref())
        else {
            return Ok(());
        };
        let Some(session_id) = &provider_thread.provider_session_id else {
            return Ok(());
        };
        let Some(session) = self.sessions.get().get(session_id).await else {
            return Ok(());
        };
        if !session.features().apply_thread_title {
            return Ok(());
        }
        let applied = session.apply_thread_title(&provider_thread, title.to_owned());
        applied.await.map_err(cause)
    }
}
