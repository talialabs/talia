//! A delegated task waits for a launch slot before anything of it starts
//! (`ProviderTurnStartService.ts:3672-3752`).

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2Actor as Actor,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
};
use talia_kernel::{
    Admission, DelegatedLaunch, EffectError, LaunchError, LaunchSlot, ReadError, RecordFilter,
    TurnStarter, cause,
};
use talia_model::*;

use crate::starter::{Halt, Start, Starter, failed};

impl Starter {
    /// [`TurnStarter::start`] for a worker that lets its place go while the
    /// start waits.
    pub(crate) async fn start_in_slot(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        will_retry: bool,
        slot: LaunchSlot,
    ) -> Result<(), EffectError> {
        let admission = match self.admit(thread_id, run_id, slot).await {
            Ok(admission) => admission,
            Err(Halt::Failed(error)) => return Err(failed(run_id, error, true)),
            Err(_) => return Ok(()),
        };
        let starter = Self {
            services: self.services.clone(),
            admission,
        };
        starter.start(thread_id, run_id, will_retry).await
    }

    async fn admit(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        slot: LaunchSlot,
    ) -> Result<Option<Arc<dyn Admission>>, Halt> {
        let Some(launches) = self.services.launches.get() else {
            return Ok(None);
        };
        let Some(launch) = self.delegated(thread_id, run_id, slot).await? else {
            return Ok(None);
        };
        let admission = launches.acquire(launch).await.map_err(refused)?;
        Ok(Some(Arc::from(admission)))
    }

    /// `None` when a person started the run, or it does not start any more.
    async fn delegated(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        slot: LaunchSlot,
    ) -> Result<Option<DelegatedLaunch>, ReadError> {
        let reads = self.services.reads.get();
        let Some(thread) = reads.find_thread(thread_id).await? else {
            return Ok(None);
        };
        let delegated_from = thread.delegated_from.flatten();
        if delegated_from.is_none()
            && thread.lineage.relationship_to_parent != Some(Relationship::Subagent)
        {
            return Ok(None);
        }
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            message_run_ids: Some(vec![run_id.clone()]),
            message_roles: Some(vec!["user"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Runs, RecordField::Messages];
        let records = reads.thread_records(thread_id, &fields, filter).await?;
        let mut runs = records.runs.into_iter();
        let Some(run) = runs.find(|run| run.id == *run_id && run.status == RunStatus::Starting)
        else {
            return Ok(None);
        };
        let by_agent = records
            .messages
            .iter()
            .any(|message| message.id == run.user_message_id && message.created_by == Actor::Agent);
        let Some(attempt) = run.active_attempt_id.filter(|_| by_agent) else {
            return Ok(None);
        };
        let parent = delegated_from
            .map(|from| from.thread_id)
            .or(thread.lineage.parent_thread_id)
            .unwrap_or(thread.id);
        Ok(Some(DelegatedLaunch {
            instance: run.provider_instance_id,
            model: Some(run.model_selection.model.to_string()),
            parent,
            attempt,
            checkout: thread
                .worktree_path
                .map(|path| normal(path.as_str()).to_string_lossy().into_owned()),
            slot,
        }))
    }

    /// Back into the queue after [`Halt::NotAdmitted`].
    pub(crate) async fn wait_again(&self) -> Result<(), Halt> {
        match &self.admission {
            Some(admission) => admission.retry().await.map_err(refused),
            None => Err(Halt::Settled),
        }
    }
}

impl Start {
    /// While the start prepared itself the account may have reached its limit.
    pub(crate) async fn still_admitted(&self) -> Result<(), Halt> {
        match &self.admission {
            Some(admission) if !admission.valid().await => Err(Halt::NotAdmitted),
            _ => Ok(()),
        }
    }
}

fn refused(error: LaunchError) -> Halt {
    match error {
        // Whoever has the effect now goes on with it.
        LaunchError::NotOurs => Halt::Settled,
        error @ LaunchError::Failed { .. } => Halt::Failed(cause(error)),
    }
}

/// Two spellings of a folder are one. Links are not followed.
fn normal(path: &str) -> PathBuf {
    let mut normal = PathBuf::new();
    for part in Path::new(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            part => normal.push(part),
        }
    }
    normal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_has_one_spelling() {
        for path in ["/w/a", "/w/a/", "/w//a", "/w/./a", "/w/b/../a", "/../w/a"] {
            assert_eq!(normal(path), Path::new("/w/a"), "{path}");
        }
    }
}
