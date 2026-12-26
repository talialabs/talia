//! Goes on with a run that a restart cut off (`continueRestartedRun`,
//! `RestartContinuation.ts:189-358`, and `EffectWorker.ts:165-200`): the agent is
//! told in a message of the server's own, which starts the next run.

use async_trait::async_trait;
use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2Notification as Notification,
};
use talia_kernel::{
    Cause, DelegationHooks, DispatchError, Dispatcher, EffectError, EffectHandler, EffectRequest,
    Env, ImportedWork, MissedEnd, PendingEffect, Reads, RecordFilter, Sessions, SettingsReader,
    cause,
};
use talia_model::*;
use talia_rules as rules;
use tokio_util::sync::CancellationToken;

use crate::continuation::stop_requested;
use crate::names::*;

const CONTINUE_PROMPT: &str = "Continue where you left off. Your last turn was cut short, so a command or other action it started may have finished or may still be running. Before you repeat one that changes state, confirm it did not take effect and is not still running; if you cannot tell, say so instead of repeating it.";

/// A turn that keeps crashing the server would otherwise restart it forever.
const MAX_CHAIN: u64 = 3;
const LOOP_WINDOW_MS: i64 = 5 * 60 * 1000;

/// Runs `provider-runtime.continue`.
#[derive(Clone)]
pub struct CarryOn {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub settings: Need<dyn SettingsReader>,
    pub dispatcher: Need<dyn Dispatcher>,
    /// Without it no thread is a delegated task's.
    pub delegation: Want<dyn DelegationHooks>,
    pub imported: Want<dyn ImportedWork>,
    /// Without it no agent holds anything for a continuation.
    pub sessions: Want<dyn Sessions>,
}

/// The run to go on with, and what is known about its end.
struct Source<'a> {
    thread_id: &'a ThreadId,
    run_id: &'a RunId,
    process_losses: Option<u64>,
    /// Its agent's process ended while the server went on.
    exited: bool,
}

impl CarryOn {
    /// `Err` with why not, as upstream names it.
    async fn prompt(&self, source: &Source<'_>) -> Result<Result<MessageCommand, &str>, Cause> {
        let settings = self.settings.get().current();
        let message_id = format!("message:restart-continuation:{}", source.run_id);
        let message_id = MessageId::new(message_id).map_err(cause)?;
        let fields = [
            RecordField::Messages,
            RecordField::Runs,
            RecordField::ProviderThreads,
            RecordField::ProviderTurns,
            RecordField::Attempts,
            RecordField::RuntimeRequests,
            RecordField::TurnItems,
        ];
        let filter = RecordFilter {
            message_ids: Some(vec![message_id.clone()]),
            turn_item_types: Some(vec!["secret_request"]),
            ..RecordFilter::default()
        };
        let reads = self.reads.get();
        let records = reads.thread_records(source.thread_id, &fields, filter);
        let records = records.await.map_err(cause)?;
        if !crate::continues(&settings, &records.thread.project_id) {
            return Ok(Err("disabled"));
        }
        if !records.messages.is_empty() {
            return Ok(Err("already-dispatched"));
        }
        let now = self.env.get().now();
        if let Some(reason) = rules::restart_refusal(&records, source.run_id, now) {
            return Ok(Err(reason));
        }
        let run = records.runs.iter().find(|run| run.id == *source.run_id);
        let Some(run) = run else {
            return Ok(Err("source-not-found"));
        };
        if self.goes_on_elsewhere(&records, run) {
            return Ok(Err("imported"));
        }
        let too_often = match source.process_losses {
            None => chain_length(&records.runs, run) >= MAX_CHAIN,
            Some(losses) => losses > MAX_CHAIN,
        };
        if too_often {
            return Ok(Err("restart-limit"));
        }
        let stopped = stop_requested(reads.as_ref(), &records.thread, run).await;
        if stopped.map_err(cause)? {
            return Ok(Err("stop-requested"));
        }
        let filter = RecordFilter {
            message_ids: Some(vec![run.user_message_id.clone()]),
            ..RecordFilter::default()
        };
        let sent = reads.thread_records(source.thread_id, &[RecordField::Messages], filter);
        if (sent.await.map_err(cause)?.messages.iter()).any(|message| {
            rules::is_native_maintenance_command(&message.text, &message.attachments)
        }) {
            return Ok(Err("maintenance-command"));
        }
        let instance = run.provider_instance_id.as_str();
        let project = records.thread.project_id.as_str();
        if rules::instance_disabled_for_project(&settings, project, instance) {
            return Ok(Err("instance-disabled"));
        }
        let lost = rules::restart_lost_work(&records, run);
        let command = message(source, run, message_id, &lost).map_err(cause)?;
        Ok(Ok(command))
    }

    /// Another server that this data was imported from may still run the turn.
    fn goes_on_elsewhere(&self, records: &ThreadRecords, run: &Run) -> bool {
        let Some(imported) = self.imported.get() else {
            return false;
        };
        let native = { records.provider_threads.iter() }
            .find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())
            .and_then(|thread| thread.native_thread_ref.as_ref()?.native_id.as_ref());
        imported.has_thread(&records.thread.id)
            && native.is_none_or(|native| imported.has_native_session(native))
    }

    async fn go_on(&self, source: &Source<'_>, stop: &CancellationToken) -> Result<(), Cause> {
        let Source {
            thread_id, run_id, ..
        } = source;
        let command = match self.prompt(source).await? {
            Ok(command) => command,
            Err(reason) => {
                tracing::info!(%thread_id, %run_id, reason, "a cut-off run is not carried on");
                return Ok(());
            }
        };
        if stop.is_cancelled() {
            return Ok(());
        }
        let command = ClientCommand::MessageDispatch(Box::new(command));
        let sent = self
            .dispatcher
            .get()
            .dispatch(command.into(), Default::default());
        match sent.await {
            Ok(_) => {
                tracing::info!(%thread_id, %run_id, "went on with a cut-off run");
                Ok(())
            }
            // Trying again cannot help, and a delegated task must hear of it.
            Err(
                error @ (DispatchError::ProviderDisabled { .. }
                | DispatchError::AboveCeiling { .. }),
            ) => {
                tracing::info!(%thread_id, %run_id, %error, "a cut-off run is not carried on");
                Ok(())
            }
            Err(error) => Err(cause(error)),
        }
    }

    /// A source that is itself a continuation left what its load kept at work
    /// to this try. With none made, nothing takes that over (`endRestartLoad`,
    /// `Orchestrator.ts:4003-4031`, 20494-20505).
    async fn end_load(&self, source: &Source<'_>) -> Result<(), Cause> {
        let Some(sessions) = self.sessions.get() else {
            return Ok(());
        };
        let fields = [RecordField::Runs, RecordField::ProviderThreads];
        let reads = self.reads.get();
        let records = reads.thread_records(source.thread_id, &fields, RecordFilter::default());
        let records = records.await.map_err(cause)?;
        let mut runs = records.runs.iter();
        if runs.any(|run| rules::continued_run(run) == Some(source.run_id)) {
            return Ok(());
        }
        let run = records.runs.iter().find(|run| run.id == *source.run_id);
        let ended = run
            .filter(|run| matches!(run.status, RunStatus::Failed | RunStatus::Interrupted))
            .and_then(|run| Some((run, rules::continued_run(run)?)));
        let Some((run, before)) = ended else {
            return Ok(());
        };
        let mut threads = records.provider_threads.iter();
        let thread = threads.find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref());
        let Some((thread, session)) =
            thread.and_then(|thread| Some((thread, thread.provider_session_id.as_ref()?)))
        else {
            return Ok(());
        };
        if let Some(session) = sessions.get(session).await {
            // A try that ended before its start left the load with the run it
            // was to go on with.
            session.retry_restart_load(thread, before, &run.id);
            session.end_restart_load(thread, &run.id).await;
        }
        Ok(())
    }

    /// A delegated task that is not carried on still owes its parent a result.
    async fn tell_parent(&self, source: &Source<'_>) -> Result<(), Cause> {
        let Some(delegation) = self.delegation.get() else {
            return Ok(());
        };
        let missed = MissedEnd::Continuation(source.run_id);
        delegation
            .recover(source.thread_id, missed)
            .await
            .map_err(cause)
    }
}

#[async_trait]
impl EffectHandler for CarryOn {
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let EffectRequest::RuntimeContinue {
            source_run_id,
            process_loss_count,
            cause: why,
        } = &effect.request
        else {
            return Ok(());
        };
        let source = Source {
            thread_id: &effect.thread_id,
            run_id: source_run_id,
            process_losses: *process_loss_count,
            exited: why.as_deref() == Some("provider_exit"),
        };
        let mut done = self.go_on(&source, &cancelled).await;
        if done.is_ok() || !will_retry {
            if let Err(error) = self.end_load(&source).await {
                tracing::warn!(thread_id = %source.thread_id, %error, "failed to end a restart load");
            }
            if let Err(error) = self.tell_parent(&source).await {
                done = done.and(Err(error));
            }
        }
        done.map_err(|error| EffectError {
            message: error.to_string(),
            retry: true,
            cause: Some(error),
        })
    }
}

/// How many continuations in a row led to this run, none of them long ago.
fn chain_length(runs: &[Run], source: &Run) -> u64 {
    let ended = source.completed_at.unwrap_or(source.requested_at);
    let window = ended.epoch_millis() - LOOP_WINDOW_MS;
    let (mut length, mut current) = (0, Some(source));
    while let Some(run) = current.filter(|_| length < MAX_CHAIN) {
        let Some(previous) = rules::continued_run(run) else {
            break;
        };
        if run.requested_at.epoch_millis() < window {
            break;
        }
        length += 1;
        current = runs.iter().find(|run| run.id == *previous);
    }
    length
}

fn message(
    source: &Source<'_>,
    run: &Run,
    message_id: MessageId,
    lost: &rules::LostWork,
) -> Result<MessageCommand, serde_json::Error> {
    let note = (!lost.work.is_empty())
        .then(|| rules::restart_cancelled_work_note(&lost.work, source.exited));
    let text = match note {
        None => CONTINUE_PROMPT.to_owned(),
        Some(note) if lost.settled => note,
        Some(note) => format!("{note}\n\n{CONTINUE_PROMPT}"),
    };
    let summary = match (source.exited, lost.settled) {
        (true, _) => "The agent runtime exited and stopped background work",
        (false, true) => "T3 Code restarted and stopped background work",
        (false, false) => "T3 Code restarted and resumed this turn",
    };
    let notification: Notification = serde_json::from_value(serde_json::json!({
        "source": { "kind": "system" },
        "outcome": "updated",
        "summary": summary,
        "detail": text,
    }))?;
    let command_id = format!("command:restart-continuation:{}", source.run_id);
    Ok(MessageCommand {
        r#type: Default::default(),
        notification: Some(Some(notification)),
        guest_message_id: None,
        created_by: Actor::Agent,
        creation_source: CreationSource::Server,
        scheduled_task_id: None,
        sender_thread_id: None,
        linked_sender: None,
        idle_compaction: None,
        retry_of_run_id: None,
        done_task_ids: None,
        fresh_context: None,
        output_schema: None,
        command_id: crate::reconcile::command_id(&command_id),
        thread_id: source.thread_id.clone(),
        message_id,
        text,
        context: None,
        attachments: Vec::new(),
        title_seed: None,
        model_selection: Some(Some(run.model_selection.clone())),
        source_plan_ref: None,
        restart_continuation_of_run_id: Some(Some(source.run_id.clone())),
        usage_limit_continuation_of_run_id: None,
        manual_continuation_of_run_id: None,
        steer_follow_up_of_run_id: None,
        steer_follow_up_after_run_ordinal: None,
        usage_limit_recovery_request_id: None,
        delivery_intent: None,
        explicit_queue: None,
        delegated_completion: None,
        dispatch_mode: DispatchMode::StartImmediately(
            talia_contracts::OrchestrationV2CommandMessageDispatchDispatchModeStartImmediately {
                r#type: Default::default(),
            },
        ),
    })
}
