//! `orchestration.forceStopThread` (`ThreadManagementService.ts:1810-2003`):
//! the way out when an agent does not answer Stop.
//!
//! An agent that has a systemd scope of its own (`talia-agent-scope`) is killed
//! first, with all it started, and the answer is `killed`. Without one the turn
//! ends in the records, then its process goes: upstream closes the agent, which
//! has seven seconds before it is killed; here the release kills the agent and
//! what it started at once.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_agent_scope::AgentScopes;
use talia_app::{Need, RpcError, RpcRequest, Want};
use talia_contracts::{
    OrchestrationV2CommandRunInterrupt as Interrupt, OrchestrationV2ForceStopThreadInput as Input,
    OrchestrationV2ForceStopThreadResult as Stopped,
    OrchestrationV2ForceStopThreadResultOutcome as Outcome,
    OrchestrationV2ProviderTurnStatus as ProviderTurnStatus,
};
use talia_kernel::{
    Cause, DispatchOptions, Dispatcher, Env, ForceStopRefusal, KeepIf, OwnTurns, Reads,
    RecordFilter, ReleaseReason, Sessions, ThreadForceStop, ThreadShells,
};
use talia_model::{
    Command, InternalCommand, ProviderSessionId, RecordField, Run, RunId, RunStatus, ThreadId,
};
use talia_rules::is_active_run;

const REASON: &str = "Force stopped by user";
/// Then the agent goes on closing by itself.
const RELEASE_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct ForceStop {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub dispatcher: Need<dyn Dispatcher>,
    /// Without it no agent runs.
    pub sessions: Want<dyn Sessions>,
    /// Without it every thread that shares the agent counts as working.
    pub shells: Want<dyn ThreadShells>,
    /// Without it an agent is only closed, with what it started and is known.
    pub scopes: Want<AgentScopes>,
}

#[derive(Debug, thiserror::Error)]
pub enum ForceStopError {
    /// The user saw another run ignore Stop.
    #[error("A new turn started, so nothing was force stopped.")]
    Superseded,
    #[error("Failed to force stop the agent.")]
    Failed(#[source] Cause),
}

#[async_trait]
impl ThreadForceStop for ForceStop {
    async fn force_stop(
        &self,
        thread_id: ThreadId,
        run_id: RunId,
    ) -> Result<Value, ForceStopRefusal> {
        let input = Input {
            thread_id,
            run_id: Some(run_id),
        };
        let force_stop = self.clone();
        // A caller that leaves must not leave the agent half stopped.
        let stopped = tokio::spawn(async move { force_stop.stop(input).await }).await;
        let stopped = stopped.map_err(|error| ForceStopRefusal::Failed(error.to_string()))?;
        let stopped = stopped.map_err(|error| match error {
            ForceStopError::Superseded => ForceStopRefusal::Superseded(error.to_string()),
            ForceStopError::Failed(_) => ForceStopRefusal::Failed(error.to_string()),
        })?;
        serde_json::to_value(stopped).map_err(|error| ForceStopRefusal::Failed(error.to_string()))
    }
}

fn failed(error: impl std::error::Error + Send + Sync + 'static) -> ForceStopError {
    ForceStopError::Failed(talia_kernel::cause(error))
}

/// The run Force stop acts on: the active one, else the latest that started.
fn target_of(runs: &[Run]) -> Option<Run> {
    let latest = |runs: Vec<&Run>| runs.into_iter().max_by_key(|run| run.ordinal).cloned();
    let active = runs.iter().filter(|run| is_active_run(run)).collect();
    let started = runs.iter().filter(|run| run.status != RunStatus::Queued);
    latest(active).or_else(|| latest(started.collect()))
}

impl ForceStop {
    pub async fn answer(self, request: RpcRequest) -> Result<Value, RpcError> {
        let die = |error: &dyn std::fmt::Display| RpcError::Die(error.to_string());
        let input: Input = serde_json::from_value(request.payload).map_err(|error| die(&error))?;
        let thread_id = input.thread_id.clone();
        // A client that leaves must not leave the agent half stopped.
        let stopped = tokio::spawn(async move { self.stop(input).await }).await;
        match stopped.map_err(|error| die(&error))? {
            Ok(stopped) => serde_json::to_value(stopped).map_err(|error| die(&error)),
            Err(error) => {
                let mut fields = json!({
                    "_tag": "OrchestrationV2ForceStopThreadError",
                    "threadId": thread_id,
                });
                match &error {
                    ForceStopError::Superseded => fields["reason"] = json!("superseded"),
                    ForceStopError::Failed(cause) => {
                        fields["cause"] = json!({"name": "Error", "message": cause.to_string()});
                    }
                }
                Err(RpcError::Fail(fields))
            }
        }
    }

    pub async fn stop(&self, input: Input) -> Result<Stopped, ForceStopError> {
        let thread_id = &input.thread_id;
        let reads = self.reads.get();
        // No run can start between the check and the choice of its turn. The
        // commands below take the lock themselves.
        let lock = self.dispatcher.get().lock_thread(thread_id).await;
        let filter = RecordFilter {
            stop_run_ids: Some(Vec::new()),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Runs, RecordField::ProviderThreads];
        let records = reads.thread_records(thread_id, &fields, filter).await;
        let records = records.map_err(failed)?;
        let target = target_of(&records.runs);
        let expected = input.run_id.as_ref();
        if expected.is_some_and(|run| target.as_ref().is_none_or(|target| target.id != *run)) {
            return Err(ForceStopError::Superseded);
        }
        let attempt = target
            .as_ref()
            .and_then(|run| run.active_attempt_id.clone());
        let turn = match (&target, attempt) {
            (Some(run), Some(attempt)) => {
                let filter = RecordFilter {
                    provider_turn_attempt_ids: Some(vec![attempt]),
                    ..RecordFilter::default()
                };
                let fields = [RecordField::ProviderTurns];
                let turns = reads.thread_records(thread_id, &fields, filter).await;
                let mut turns = turns.map_err(failed)?.provider_turns.into_iter();
                turns
                    .rfind(|turn| !is_active_run(run) || turn.status == ProviderTurnStatus::Running)
            }
            _ => None,
        };
        // Under the lock, so that it is the agent of this run. One that serves
        // other threads too has no scope that is this thread's.
        let killed = match self.scopes.get() {
            Some(scopes) => scopes.kill(thread_id.as_str()).await,
            None => false,
        };
        drop(lock);

        if let Some(run) = &target {
            let now = self.env.get().clock.now_millis();
            let command_id = format!("server:force-stop:{}:{now}", run.id);
            let command_id = command_id.parse().map_err(failed)?;
            let command: Option<Command> = match turn {
                // One that ended may have left work in the background. Settling
                // it does nothing otherwise.
                Some(turn) => Some(
                    InternalCommand::ThreadBackgroundWorkSettle {
                        command_id,
                        thread_id: thread_id.clone(),
                        provider_thread_id: turn.provider_thread_id,
                        provider_turn_id: turn.id,
                        reason: Some(REASON.to_owned()),
                        subagent: None,
                    }
                    .into(),
                ),
                None if is_active_run(run) => {
                    Some(Command::InterruptEvenIfSettled(Box::new(Interrupt {
                        r#type: Default::default(),
                        command_id,
                        thread_id: thread_id.clone(),
                        run_id: run.id.clone(),
                        reason: Some(Some(REASON.to_owned())),
                        hold_queue: None,
                    })))
                }
                None => None,
            };
            if let Some(command) = command {
                let options = DispatchOptions::default();
                let done = self.dispatcher.get().dispatch(command, options).await;
                done.map_err(failed)?;
            }
        }

        let own_threads = records.provider_threads.into_iter();
        let own_threads =
            own_threads.filter(|thread| thread.app_thread_id.as_ref() == Some(thread_id));
        let mut session_ids = Vec::new();
        let mut own = OwnTurns {
            provider_thread_ids: Vec::new(),
            through_run_ordinal: target
                .map_or(0, |run| i64::try_from(run.ordinal).unwrap_or(i64::MAX)),
        };
        for thread in own_threads {
            own.provider_thread_ids.push(thread.id);
            let session = thread.provider_session_id;
            session_ids.extend(session.filter(|id| !session_ids.contains(id)));
        }
        let (outcome, shared_with_thread_ids) = self.release(thread_id, session_ids, own).await;
        Ok(Stopped {
            outcome: if killed { Outcome::Killed } else { outcome },
            shared_with_thread_ids,
        })
    }

    async fn release(
        &self,
        thread_id: &ThreadId,
        session_ids: Vec<ProviderSessionId>,
        own: OwnTurns,
    ) -> (Outcome, Vec<ThreadId>) {
        let Some(sessions) = self.sessions.get() else {
            return (Outcome::Released, Vec::new());
        };
        let mut shared = false;
        let mut shared_with: Vec<ThreadId> = Vec::new();
        let mut releases = Vec::new();
        for id in session_ids {
            if !sessions.is_live(&id).await {
                continue;
            }
            let sharing = sessions.threads_sharing(&id, thread_id).await;
            let mut others = Vec::new();
            for other in sharing {
                if self.is_working(&other).await {
                    others.push(other);
                }
            }
            if !others.is_empty() {
                shared = true;
                others.retain(|id| !shared_with.contains(id));
                shared_with.extend(others);
                self.detach(&id, thread_id);
                continue;
            }
            // The session manager looks again, together with the turns that
            // start, and keeps a session another thread began to use.
            let later = self.later_run(thread_id, &id, own.through_run_ordinal);
            let (sessions, session, own) = (Arc::clone(sessions), id.clone(), own.clone());
            let keep_if = Some(Arc::clone(&later));
            let release = tokio::spawn(async move {
                let (why, detail) = (ReleaseReason::ManualShutdown, Some(REASON.to_owned()));
                sessions
                    .release_unless_busy(&session, why, detail, own, keep_if)
                    .await
            });
            releases.push((id, later, release));
        }
        let mut releasing = false;
        let clock = Arc::clone(&self.env.get().clock);
        for (id, later, release) in releases {
            match talia_prims::clock::timeout(&*clock, RELEASE_WAIT, release).await {
                None => releasing = true,
                Some(Ok(Ok(true))) => {}
                Some(Ok(Ok(false))) => {
                    if !later().await {
                        shared = true;
                        self.detach(&id, thread_id);
                    }
                }
                // The turn is over all the same, and the session is gone from
                // the live ones; its records are written again.
                Some(Ok(Err(error))) => {
                    tracing::warn!(session = %id, %error, "could not release a force stopped session");
                }
                Some(Err(error)) => {
                    tracing::warn!(session = %id, %error, "could not release a force stopped session");
                }
            }
        }
        let outcome = if shared {
            Outcome::Shared
        } else if releasing {
            Outcome::Releasing
        } else {
            Outcome::Released
        };
        (outcome, shared_with)
    }

    /// Whether a newer run uses this session: ending the target can start a
    /// queued message on it, which is not Force stop's to end. A thread that
    /// cannot be read counts as one.
    fn later_run(&self, thread_id: &ThreadId, session: &ProviderSessionId, after: i64) -> KeepIf {
        let (reads, thread_id, session) = (self.reads.clone(), thread_id.clone(), session.clone());
        Arc::new(move || {
            let (reads, thread_id, session) = (reads.clone(), thread_id.clone(), session.clone());
            Box::pin(async move {
                let active = [
                    RunStatus::Preparing,
                    RunStatus::Starting,
                    RunStatus::Running,
                    RunStatus::Waiting,
                ];
                let filter = RecordFilter {
                    run_statuses: Some(active.to_vec()),
                    ..RecordFilter::default()
                };
                let fields = [RecordField::Runs, RecordField::ProviderThreads];
                let records = reads.get().thread_records(&thread_id, &fields, filter);
                let Ok(records) = records.await else {
                    return true;
                };
                let threads = records.provider_threads.iter();
                let on_session: Vec<_> = threads
                    .filter(|thread| thread.provider_session_id.as_ref() == Some(&session))
                    .map(|thread| &thread.id)
                    .collect();
                records.runs.iter().any(|run| {
                    i64::try_from(run.ordinal).is_ok_and(|ordinal| ordinal > after)
                        && is_active_run(run)
                        && run
                            .provider_thread_id
                            .as_ref()
                            .is_some_and(|thread| on_session.contains(&thread))
                })
            })
        })
    }

    /// A thread that cannot be read may still be working.
    async fn is_working(&self, thread_id: &ThreadId) -> bool {
        let reads = self.reads.get();
        let fields = [RecordField::Runs];
        let records = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let Ok(records) = records.await else {
            return true;
        };
        if records.runs.iter().any(is_active_run) {
            return true;
        }
        let Some(shells) = self.shells.get() else {
            return true;
        };
        let shells = shells.thread_shells(std::slice::from_ref(thread_id)).await;
        shells.map_or(true, |shells| {
            let mut shells = shells.iter();
            shells.any(|shell| !shell.pending_background_tasks.is_empty())
        })
    }

    fn detach(&self, id: &ProviderSessionId, thread_id: &ThreadId) {
        let (sessions, id) = (self.sessions.clone(), id.clone());
        let thread_id = thread_id.clone();
        tokio::spawn(async move {
            let Some(sessions) = sessions.get() else {
                return;
            };
            let detail = Some(REASON.to_owned());
            if let Err(error) = sessions.detach(&id, &thread_id, detail).await {
                tracing::warn!(session = %id, %error, "could not take a force stopped thread off its session");
            }
        });
    }
}
