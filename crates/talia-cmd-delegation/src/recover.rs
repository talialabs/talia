//! Results that nobody carried on because the server stopped, or because the end
//! of a run was missed (`recoverDelegatedTasks`, `Orchestrator.ts:20313`, and
//! `recoverDelegatedTask`, `20474`).

use std::collections::HashSet;

use talia_kernel::{DispatchError, MissedEnd, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use crate::Delegation;
use crate::complete::{News, parent_of};
use crate::plan::outstanding;
use crate::support::{projection, value};

impl Delegation {
    /// After a restart, once runs are repaired and unread steers have their place.
    /// The server starts whatever fails here. The offers wait until the workers
    /// start.
    pub async fn recover(&self) {
        let reads = self.services().reads.get();
        let children = reads.threads_with_unsent_results().await;
        for child_id in or_none(
            children,
            "failed to inspect delegated tasks during recovery",
        ) {
            if let Err(error) = self.recover_result(&child_id, None).await {
                tracing::warn!(
                    thread_id = %child_id,
                    error = &error as &dyn std::error::Error,
                    "failed to recover the result of a delegated task"
                );
            }
        }
        let parents = reads.threads_with_open_wakes().await;
        for parent_id in or_none(
            parents,
            "failed to inspect delegated results during recovery",
        ) {
            if let Err(error) = self.recover_wakes(&parent_id).await {
                tracing::warn!(
                    thread_id = %parent_id,
                    error = &error as &dyn std::error::Error,
                    "failed to recover the wake for delegated tasks"
                );
            }
        }
    }

    /// The child has ended: its parent gets what it said. The caller holds no lock.
    async fn recover_result(
        &self,
        child_id: &ThreadId,
        missed: Option<MissedEnd<'_>>,
    ) -> Result<(), DispatchError> {
        let Some(child) = self.child(child_id).await? else {
            return Ok(());
        };
        let Some((parent_id, _)) = parent_of(&child) else {
            return Ok(());
        };
        let continued = match missed {
            Some(MissedEnd::Continuation(run_id)) => Some(run_id),
            Some(MissedEnd::Run(_)) => {
                let owes = self.services().reads.get().owes_delegated_result(child_id);
                if !owes.await.map_err(|error| projection(child_id, error))? {
                    return Ok(());
                }
                None
            }
            None => None,
        };
        let after = {
            let _lock = { self.services().dispatcher.get() }
                .lock_thread(parent_id)
                .await;
            if missed.is_some() {
                // What failed may have stored the result before it offered the wake.
                self.offer_for_child(parent_id, child_id).await?;
            }
            let news = News {
                run: None,
                continued,
            };
            self.finalize(child_id, news).await?
        };
        self.dismiss(child_id, after).await;
        Ok(())
    }

    /// A wake whose run ended settles its tasks. Then what is still out is offered.
    async fn recover_wakes(&self, thread_id: &ThreadId) -> Result<(), DispatchError> {
        let _lock = { self.services().dispatcher.get() }
            .lock_thread(thread_id)
            .await;
        let records = self.records();
        let found = records.of(thread_id, &[RecordField::Runs], RecordFilter::default());
        let runs = found.await?.runs;
        let out: HashSet<&MessageId> = { runs.iter() }
            .filter_map(outstanding)
            .map(|delivery| &delivery.message_id)
            .collect();
        for run in &runs {
            let ended = rules::delegated_task_terminal_status(run.status).is_some();
            if ended && out.contains(&run.user_message_id) {
                self.finalize_delivery(thread_id, &run.id).await?;
            }
        }
        self.offer_all(thread_id).await
    }

    /// One thread, by the event that may have been missed. The caller holds no
    /// lock, and tries again when this fails.
    pub(crate) async fn recover_thread(
        &self,
        thread_id: &ThreadId,
        missed: MissedEnd<'_>,
    ) -> Result<(), DispatchError> {
        if let MissedEnd::Run(run_id) = missed {
            let lock = { self.services().dispatcher.get() }
                .lock_thread(thread_id)
                .await;
            self.recover_wake(lock.thread_id(), run_id).await?;
        }
        self.recover_result(thread_id, Some(missed)).await
    }

    async fn recover_wake(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<(), DispatchError> {
        let records = self.records();
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..Default::default()
        };
        let runs = { records.of(thread_id, &[RecordField::Runs], filter) }.await?;
        let Some(run) = runs.runs.first() else {
            return Ok(());
        };
        let filter = RecordFilter {
            message_ids: Some(vec![run.user_message_id.clone()]),
            ..Default::default()
        };
        let sent = { records.of(thread_id, &[RecordField::Messages], filter) }.await?;
        let message = sent.messages.first();
        let Some(wake) = message.and_then(|message| value(&message.delegated_completion)) else {
            return Ok(());
        };
        // An earlier try may have made the next wake before it was offered.
        self.offer(thread_id, &wake.parent_run_id, None).await?;
        self.finalize_delivery(thread_id, run_id).await
    }
}

fn or_none(
    found: Result<Vec<ThreadId>, talia_kernel::ReadError>,
    failed: &'static str,
) -> Vec<ThreadId> {
    found.unwrap_or_else(|error| {
        tracing::warn!(error = &error as &dyn std::error::Error, "{failed}");
        Vec::new()
    })
}
