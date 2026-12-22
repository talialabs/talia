//! When an agent works through a hub, the hub may know when a limit resets that
//! the agent only calls reached.

use talia_app::Want;
use talia_contracts::OrchestrationV2ProviderFailureClass as Class;
use talia_kernel::{HubResets, ProviderSnapshots, RecordFilter};
use talia_model::{ProviderFailure, RecordField};

use crate::ingest::{Ingestor, Reporter};

pub(crate) struct Hub {
    pub snapshots: Want<dyn ProviderSnapshots>,
    pub resets: Want<dyn HubResets>,
}

impl Ingestor {
    /// The failure, with the hub's reset when the agent gave none.
    pub async fn with_hub_reset(
        &self,
        origin: &Reporter<'_>,
        failure: &ProviderFailure,
    ) -> ProviderFailure {
        let mut failure = failure.clone();
        if failure.class == Class::UsageLimit
            && !matches!(failure.reset_at, Some(Some(_)))
            && let Some(reset) = self.hub_reset(origin).await
        {
            failure.reset_at = Some(Some(reset));
        }
        failure
    }

    async fn hub_reset(&self, origin: &Reporter<'_>) -> Option<String> {
        let resets = self.hub.resets.get()?;
        let snapshots = self.hub.snapshots.get()?.current();
        let snapshot = { snapshots.into_iter() }.find(|it| it.instance_id == *origin.instance)?;
        let endpoint = snapshot.auth.endpoint.flatten()?;
        let model = self.failing_model(origin).await;
        resets
            .reset_at(origin.driver, endpoint.as_str(), model.as_deref())
            .await
    }

    /// Of the run, as the thread's can have been changed since it started.
    async fn failing_model(&self, origin: &Reporter<'_>) -> Option<String> {
        let reads = self.reads.get();
        if let Some(turn) = origin.turn {
            let filter = RecordFilter {
                run_ids: Some(vec![turn.run.clone()]),
                ..RecordFilter::default()
            };
            let records = { reads.thread_records(origin.thread, &[RecordField::Runs], filter) };
            if let Some(run) = records.await.ok()?.runs.first() {
                return Some(run.model_selection.model.to_string());
            }
        }
        let thread = reads.find_thread(origin.thread).await.ok()??;
        Some(thread.model_selection.model.to_string())
    }
}
