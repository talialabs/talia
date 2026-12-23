//! From the prompt to the end of the run (`startRootRun`,
//! `RunExecutionService.ts:1214-1345`, `2600-2778`).
//!
//! Whoever starts a run ends it. Everything that belongs to a run happens in
//! one task that no caller can cancel; each step of it catches panics, and
//! every way out of it other than "the server stops" passes a write that ends
//! the run or finds that somebody else has.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use std::panic::AssertUnwindSafe;
use talia_contracts::{OrchestrationV2ProviderFailureClass as FailureClass, ResponseStreamingMode};
use talia_kernel::{BaselineInput, Cause, RootRun, RunError, RunExecutor, cause};
use talia_model::*;
use talia_prims::js;
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::{AdapterError, AdapterEvents, Disposition, StartTurn};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::finish::{Finish, RunRecords};
use crate::items::{End, given};
use crate::job::{Job, Services, caught, panicked};
use crate::turn::{Followed, Turn};

pub(crate) struct Executor(pub Arc<Services>);

#[derive(Debug, thiserror::Error)]
#[error("the server is stopping")]
struct Stopping;

#[async_trait]
impl RunExecutor for Executor {
    async fn start_root_run(&self, run: RootRun) -> Result<(), RunError> {
        let stopped = || RunError::Failed {
            cause: cause(Stopping),
        };
        if self.0.stopping.is_cancelled() {
            return Err(stopped());
        }
        let (accepted, answer) = oneshot::channel();
        let services = Arc::clone(&self.0);
        self.0.tasks.spawn(conduct(services, run, accepted));
        answer.await.map_err(|_| stopped())
    }

    fn fork_baseline(&self, input: BaselineInput) -> BoxFuture<'static, ()> {
        let services = Arc::clone(&self.0);
        let capture = self.0.tasks.spawn(capture_baseline(services, input));
        async move {
            // It catches its own panics; an error means the server is stopping.
            let _ = capture.await;
        }
        .boxed()
    }
}

/// A run without a baseline is better than no run.
async fn capture_baseline(services: Arc<Services>, input: BaselineInput) {
    let Some(checkpoints) = services.checkpoints.get() else {
        return;
    };
    let scope = input.scope.id.clone();
    let capture = caught(checkpoints.capture_baseline(input));
    tokio::select! {
        () = services.stopping.cancelled() => {}
        captured = capture => if let Err(error) = captured {
            tracing::warn!(%scope, source = ?error, "no baseline: the snapshot failed");
        }
    }
}

/// Tells the caller that the agent has the prompt, or that the run is settled.
/// Dropped without a word, it says that the server is stopping.
struct Accepted(Option<oneshot::Sender<()>>);

impl Accepted {
    fn tell(&mut self) {
        if let Some(caller) = self.0.take() {
            // The caller may have gone; the run goes on.
            let _ = caller.send(());
        }
    }

    /// Until the caller no longer waits for an answer.
    async fn abandoned(&mut self) {
        match &mut self.0 {
            Some(caller) => caller.closed().await,
            None => std::future::pending().await,
        }
    }
}

async fn conduct(services: Arc<Services>, run: RootRun, accepted: oneshot::Sender<()>) {
    let mut accepted = Accepted(Some(accepted));
    let records = RunRecords {
        checkpoint_scope: run.checkpoint_scope.id.clone(),
        folder: run.checkpoint_scope.cwd.as_str().to_owned(),
        captures_checkpoints: services.checkpoints.get().is_some(),
        run: run.run.clone(),
        root_node: run.root_node.clone(),
        attempt: run.attempt.clone(),
    };
    let job = Arc::new(Job::new(
        services,
        records,
        run.provider_thread.clone(),
        (run.provider_session_id.clone(), Arc::clone(&run.session)),
        Arc::clone(&run.controls),
        run.provider_turn_ordinal,
    ));
    let driven = AssertUnwindSafe(drive(&job, run, &mut accepted));
    let settled = match driven.catch_unwind().await {
        Ok(settled) => settled,
        // Of the work the turn started, nothing is known here.
        Err(payload) => {
            let run = &job.origin.run;
            let error = panicked(&*payload);
            tracing::error!(%run, source = ?error, "executing a run panicked");
            job.launch_over(false).await;
            end_unprepared(&job, provider_failure(FailureInput::default())).await;
            true
        }
    };
    if settled {
        accepted.tell();
    }
}

/// Ends a run of which nothing has been stored.
async fn end_unprepared(job: &Job, failure: ProviderFailure) {
    let place = job.failure_place(job.failed_turn.clone(), job.first_item_ordinal + 1);
    let finish = Finish {
        thread: &job.thread(),
        end: End::Failed,
        disposition: Disposition::Reusable,
        reason: None,
        failure: Some((place, failure)),
        children: None,
        abandoned_turn: None,
        lost_tool_calls: &[],
        handoffs: &[],
        at: job.now(),
    };
    job.fail(&finish).await;
}

fn streaming_mode(job: &Job, project: &ProjectId) -> ResponseStreamingMode {
    let settings = job.services.settings.get().current();
    let overrides = settings.project_settings_overrides.get(project.as_str());
    overrides
        .and_then(|project| project.response_streaming_mode)
        .unwrap_or(settings.response_streaming_mode)
}

/// How the start of the turn went.
enum Started {
    Accepted,
    /// The run was stopped or replaced before the prompt was sent.
    NotOurs,
    /// Without `ours`, it could not be read whether to start at all.
    Failed {
        error: Cause,
        ours: bool,
    },
}

/// Until nobody waits for the start any more because the run was stopped or
/// replaced meanwhile. A run that is still to go on outlives its caller.
async fn withdrawn(job: &Job, accepted: &mut Accepted) {
    accepted.abandoned().await;
    if !matches!(caught(job.controls.should_start_turn()).await, Ok(false)) {
        std::future::pending().await
    }
}

/// False when the server is stopping, which leaves the run to the recovery.
async fn drive(job: &Arc<Job>, mut run: RootRun, accepted: &mut Accepted) -> bool {
    let baseline = run.baseline.take();
    let related = Related {
        threads: std::mem::take(&mut run.related_thread_ids),
        provider_threads: std::mem::take(&mut run.related_provider_thread_ids),
    };
    let project = run.app_thread.project_id.clone();
    let input = match baseline {
        Some(_) => None,
        // A side chat shares the folder of its parent: a snapshot would
        // capture the parent's edits.
        None if given(&run.app_thread.lineage.side_chat) == Some(&true) => None,
        None => Some(BaselineInput {
            scope: run.checkpoint_scope.clone(),
            ordinal_within_scope: run.run.ordinal.saturating_sub(1),
            source_ordinal_within_scope: None,
            project_id: project.clone(),
            worktree_path: run.app_thread.worktree_path.clone().map(Into::into),
        }),
    };
    let prompt = prompt_of(job, run);
    let prepare = async {
        let mode = streaming_mode(job, &project);
        if let Some(baseline) = baseline {
            baseline.await;
        }
        if let Some(input) = input {
            capture_baseline(Arc::clone(&job.services), input).await;
        }
        let ours = job.controls.should_start_turn().await?;
        Ok(ours.then_some(mode))
    };
    let mode = match job.unless_stopping(caught(prepare)).await {
        None => return false,
        Some(Ok(None)) => return true,
        Some(Ok(Some(mode))) => mode,
        Some(Err(error)) => {
            let id = &job.origin.run;
            tracing::error!(run = %id, source = ?error, "preparing a run failed");
            let failure = provider_failure(FailureInput {
                message: Some("Run preparation failed."),
                ..FailureInput::default()
            });
            end_unprepared(job, failure).await;
            return true;
        }
    };
    let (mut turn, mut events) = match job
        .unless_stopping(caught(listen(job, &related, mode)))
        .await
    {
        None => return false,
        Some(Ok(listening)) => listening,
        Some(Err(error)) => {
            let id = &job.origin.run;
            tracing::error!(run = %id, source = ?error, "the events of a turn cannot be followed");
            end_unprepared(job, provider_failure(not_started(&error))).await;
            return true;
        }
    };
    let cancel = CancellationToken::new();
    let handed_over = AtomicBool::new(false);
    let mut start = Box::pin(start(job, &prompt, &handed_over));
    let mut started = None;
    let mut stopped = false;
    let followed = {
        let mut follow = pin!(caught(turn.follow(&mut events, &cancel)));
        loop {
            // The events are asked for first, so that following has begun when
            // the prompt is sent.
            tokio::select! {
                biased;
                followed = &mut follow => break followed,
                result = &mut start, if started.is_none() => {
                    match result {
                        Started::Accepted => accepted.tell(),
                        Started::NotOurs | Started::Failed { .. } => cancel.cancel(),
                    }
                    started = Some(result);
                }
                () = withdrawn(job, accepted), if started.is_none() => {
                    stopped = true;
                    started = Some(Started::NotOurs);
                    cancel.cancel();
                }
            }
        }
    };
    if stopped {
        // Before it had the prompt the agent must not get it any more. After
        // that its turn goes on until the stop reaches it. The agent can have
        // begun it although no event of it was read yet: then nobody else
        // knows of the turn, and it would refuse every later one.
        drop(start);
        if !matches!(followed, Ok(Followed::Cancelled)) {
            return !matches!(followed, Ok(Followed::Stopping));
        }
        let begun = match turn.has_begun() {
            true => Ok(true),
            false if handed_over.load(Ordering::Relaxed) => turn.begins_late(&mut events).await,
            false => Ok(false),
        };
        let ended = match begun {
            Ok(true) => turn.follow(&mut events, &CancellationToken::new()).await,
            Ok(false) => return !job.services.stopping.is_cancelled(),
            Err(error) => Err(error),
        };
        return match ended {
            Ok(followed) => !matches!(followed, Followed::Stopping),
            Err(error) => {
                turn.end_after(error).await;
                true
            }
        };
    }
    match (started, followed) {
        (_, Ok(Followed::Stopping)) => return false,
        (Some(Started::Failed { error, ours }), _) => {
            let id = &job.origin.run;
            tracing::error!(run = %id, source = ?error, "the agent did not start the turn");
            job.launch_over(false).await;
            let failure = provider_failure(if ours {
                not_started(&error)
            } else {
                unknown(&error)
            });
            turn.end_unstarted(failure).await;
        }
        (Some(Started::NotOurs | Started::Accepted), Ok(_)) | (Some(Started::NotOurs), Err(_)) => {}
        (Some(Started::Accepted), Err(error)) => turn.end_after(error).await,
        // The run ended before the agent answered that it has the prompt.
        (None, Ok(_)) => tokio::select! {
            _ = start => {}
            () = withdrawn(job, accepted) => {}
        },
        (None, Err(error)) => {
            let answered = async {
                start.await;
                accepted.tell();
            };
            tokio::join!(turn.end_after(error), answered);
        }
    }
    true
}

fn unknown(error: &Cause) -> FailureInput<'_> {
    FailureInput {
        cause: Some(&**error),
        ..FailureInput::default()
    }
}

fn not_started(error: &Cause) -> FailureInput<'_> {
    FailureInput {
        class: Some(FailureClass::ProviderError),
        ..unknown(error)
    }
}

struct Related {
    threads: Vec<ThreadId>,
    provider_threads: Vec<ProviderThreadId>,
}

/// Subscribes to the turn's events, before the prompt is sent.
async fn listen(
    job: &Arc<Job>,
    related: &Related,
    mode: ResponseStreamingMode,
) -> Result<(Turn, AdapterEvents), Cause> {
    let sessions = job.services.sessions.get();
    let own = &job.origin.provider_thread;
    let mut threads = vec![own.clone()];
    let others = related.provider_threads.iter().filter(|id| *id != own);
    threads.extend(others.cloned());
    let events = sessions.turn_events(&job.session_id, &threads).await;
    let events = events.map_err(cause)?;
    let ordinal = job.origin.run_ordinal;
    let hold = sessions.hold_for_turn(&job.session_id, own, ordinal).await;
    let inherited = job.controls.inherited_background_items().await?;
    let related = (&*related.threads, &*related.provider_threads);
    let inherited: HashMap<_, _> = inherited.into_iter().collect();
    let turn = Turn::new(Arc::clone(job), mode, related, inherited, hold);
    Ok((turn, events))
}

/// `handed_over` is set when the agent is asked: from then on it can begin the
/// turn, also when nobody waits for the answer any more.
async fn start(job: &Job, input: &StartTurn, handed_over: &AtomicBool) -> Started {
    let mut ours = false;
    let prompt = async {
        // Read before the check: a stop after it must not wait on this.
        let mut input = input.clone();
        if let Some(notes) = job.services.app_notes.get() {
            input.app_context = notes.for_provider(&job.origin.thread).await;
        }
        // The run can have been settled while the session was being prepared.
        if !job.controls.should_start_turn().await? {
            return Ok(false);
        }
        ours = true;
        handed_over.store(true, Ordering::Relaxed);
        prompt(job, &input).await?;
        Ok(true)
    };
    // Without an answer the server is stopping, and nobody asks for this.
    let started = job.unless_stopping(caught(prompt)).await;
    match started.unwrap_or(Ok(false)) {
        Ok(true) => {
            job.launch_accepted().await;
            Started::Accepted
        }
        Ok(false) => Started::NotOurs,
        Err(error) => Started::Failed { error, ours },
    }
}

fn prompt_of(job: &Job, run: RootRun) -> StartTurn {
    let origin = &job.origin;
    let ordinal = |ordinal: u64| i64::try_from(ordinal).unwrap_or(i64::MAX);
    StartTurn {
        app_thread: run.app_thread,
        thread_id: origin.thread.clone(),
        run_id: origin.run.clone(),
        run_ordinal: ordinal(origin.run_ordinal),
        native_thread_has_turns: run.native_thread_has_turns,
        provider_turn_ordinal: ordinal(run.provider_turn_ordinal),
        restart_continuation_of: given(&run.run.restart_continuation_of_run_id).cloned(),
        resume: run.resume,
        attempt_id: origin.attempt.clone(),
        root_node_id: origin.node.clone(),
        provider_thread: run.provider_thread,
        message: run.message,
        inline_context_length: run.inline_context_length,
        model_selection: run.model_selection,
        runtime_policy: run.runtime_policy,
        app_context: Vec::new(),
        agent_feedback: None,
    }
}

async fn prompt(job: &Job, input: &StartTurn) -> Result<(), Cause> {
    let origin = &job.origin;
    let session = &job.session;
    let features = session.features();
    let (driver, thread) = (session.driver().clone(), origin.provider_thread.clone());
    let refuse = |reason| AdapterError::TurnStart {
        driver: session.driver().clone(),
        thread: origin.thread.clone(),
        provider_thread: origin.provider_thread.clone(),
        run: origin.run.clone(),
        refused_before_prompt: false,
        cause: Some(cause(reason)),
    };
    if input.resume {
        if !features.resume_turn {
            return Err(cause(refuse(AdapterError::ResumeUnsupported {
                driver,
                thread,
            })));
        }
        return session.start_turn(input.clone()).await.map_err(cause);
    }
    let text = js::trim(&input.message.text).to_lowercase();
    if input.message.attachments.is_empty() && text == "/compact" {
        if !features.compact {
            return Err(cause(refuse(AdapterError::CompactionUnsupported {
                driver,
                thread,
            })));
        }
        return session.compact_thread(input.clone()).await.map_err(cause);
    }
    let Err(error) = session.start_turn(input.clone()).await else {
        return Ok(());
    };
    let recovered = job.controls.recover_lost_session(input, &error).await;
    match recovered.map_err(cause)? {
        Some(recovered) => {
            job.set_thread(recovered);
            Ok(())
        }
        None => Err(cause(error)),
    }
}
