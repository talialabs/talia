//! A task's prompt into a thread it is bound to
//! (`ThreadManagementService.sendToThread` and `steerQueuedRun`), and what the
//! thread says about its earlier prompts.

use serde_json::{Value, json};
use talia_app::ClientSession;
use talia_contracts::{
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_kernel::{DispatchError, DispatchOptions, ReadError, RecordFilter};
use talia_model::{
    ClientCommand, Command, MessageId, ProjectId, RecordField, Run, RunId, RunStatus, ThreadId,
    ThreadRecords, TurnItem, derive,
};
use talia_store::Query as _;
use talia_store::rusqlite::{self, Row, params};

use crate::service::Schedules;

/// Why a prompt or a command did not go through.
#[derive(Debug)]
pub(crate) struct Refused {
    /// What the run's history says.
    pub message: String,
    /// The thread has left for another environment for good.
    pub departed: bool,
}

impl Refused {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            departed: false,
        }
    }
}

impl From<ReadError> for Refused {
    fn from(error: ReadError) -> Self {
        Self::new(error.to_string())
    }
}

/// The most specific sentence of a failed command and its causes
/// (`dispatchErrorMessage`).
impl From<DispatchError> for Refused {
    fn from(error: DispatchError) -> Self {
        let departed = matches!(error, DispatchError::ThreadMoved { departed: true, .. });
        let mut messages = vec![error.to_string()];
        let mut cause = std::error::Error::source(&error);
        while let Some(error) = cause {
            messages.push(error.to_string());
            cause = error.source();
        }
        let told = talia_rules::dispatch_error_message(messages.iter().map(String::as_str));
        Self {
            message: told.unwrap_or(&messages[0]).to_owned(),
            departed,
        }
    }
}

/// One prompt for a bound thread.
pub(crate) struct Prompt<'a> {
    pub command_id: &'a str,
    pub message_id: &'a str,
    pub task_id: &'a str,
    pub text: &'a str,
    /// Steer a running turn when it takes it; otherwise always queue.
    pub steers: bool,
    pub fresh_context: bool,
    pub created_by: Value,
    pub creation_source: Value,
}

struct EffectId(String);

impl talia_store::FromRow for EffectId {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

impl Schedules {
    /// Sends the prompt to the thread, following it when it has moved to
    /// another project meanwhile. `true` when it waits in the queue.
    pub(crate) async fn send(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
        prompt: &Prompt<'_>,
    ) -> Result<bool, Refused> {
        let mut project_id = project_id.clone();
        // One move needs at most two retries. The same ids replay safely.
        for retries in [2, 1, 0] {
            let thread = self.ports().reads.get().find_thread(thread_id).await?;
            match thread {
                Some(thread) if thread.deleted_at.is_none() && thread.project_id == project_id => {
                    if thread.archived_at.is_some() {
                        return Err(Refused::new(format!(
                            "Thread {thread_id} is archived and cannot receive messages."
                        )));
                    }
                    return self.send_in_project(thread_id, prompt).await;
                }
                Some(thread) if retries > 0 && thread.project_id != project_id => {
                    project_id = thread.project_id;
                }
                _ => break,
            }
        }
        Err(Refused::new(format!(
            "Thread {thread_id} was not found in project {project_id}."
        )))
    }

    async fn send_in_project(
        &self,
        thread_id: &ThreadId,
        prompt: &Prompt<'_>,
    ) -> Result<bool, Refused> {
        let steerable = if prompt.steers {
            let filter = RecordFilter {
                run_statuses: Some(vec![RunStatus::Running]),
                ..RecordFilter::default()
            };
            let fields = [RecordField::Runs, RecordField::ProviderTurns];
            let records = self.records(thread_id, &fields, filter).await?;
            latest_steerable_run(&records).map(|run| run.id.clone())
        } else {
            None
        };
        // A fresh send never joins a running turn.
        let mode = match &steerable {
            Some(run_id) if !prompt.fresh_context => {
                json!({ "type": "steer_active", "targetRunId": run_id })
            }
            Some(_) => json!({ "type": "queue_after_active" }),
            None if prompt.steers => json!({ "type": "start_immediately" }),
            None => json!({ "type": "queue_after_active" }),
        };
        let mut command = json!({
            "type": "message.dispatch",
            "commandId": prompt.command_id,
            "threadId": thread_id,
            "messageId": prompt.message_id,
            "scheduledTaskId": prompt.task_id,
            "text": prompt.text,
            "attachments": [],
        });
        if prompt.fresh_context {
            command["freshContext"] = json!(true);
        }
        command["dispatchMode"] = mode;
        if prompt.steers {
            command["deliveryIntent"] = json!("auto");
        } else {
            command["explicitQueue"] = json!(true);
        }
        command["createdBy"] = prompt.created_by.clone();
        command["creationSource"] = prompt.creation_source.clone();
        self.dispatch(command).await?;
        self.delivery(thread_id, prompt.message_id).await
    }

    /// Whether the message just sent waits in a queued run.
    async fn delivery(&self, thread_id: &ThreadId, message_id: &str) -> Result<bool, Refused> {
        let missing = || {
            Refused::new(format!(
                "Message {message_id} was accepted on thread {thread_id} without a durable run \
                 projection."
            ))
        };
        let message_id = MessageId::new(message_id).map_err(|_| missing())?;
        let run_id = self.run_of_message(thread_id, &message_id).await?;
        let run = match run_id {
            Some(run_id) => self.run(thread_id, &run_id).await?,
            None => None,
        };
        let run = run.ok_or_else(missing)?;
        let item = self
            .ports()
            .reads
            .get()
            .turn_item(thread_id, &derive::user_turn_item(&message_id))
            .await?;
        match item {
            Some(TurnItem::UserMessage(item)) => Ok(item.input_intent == InputIntent::QueuedTurn),
            _ if run.status == RunStatus::Queued => Ok(true),
            _ => Err(missing()),
        }
    }

    /// Hands a command to the server as a client's would be.
    pub(crate) async fn dispatch(&self, command: Value) -> Result<(), Refused> {
        let command: ClientCommand =
            serde_json::from_value(command).map_err(|error| Refused::new(error.to_string()))?;
        match self.ports().intake.get() {
            Some(intake) => {
                intake.dispatch(command, &ClientSession::default()).await?;
            }
            None => {
                let command = Command::from(command);
                let dispatcher = self.ports().dispatcher.get();
                dispatcher
                    .dispatch(command, DispatchOptions::default())
                    .await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let reads = self.ports().reads.get();
        reads.thread_records(thread_id, fields, filter).await
    }

    /// The run a message is part of now.
    pub(crate) async fn run_of_message(
        &self,
        thread_id: &ThreadId,
        message_id: &MessageId,
    ) -> Result<Option<RunId>, ReadError> {
        let filter = RecordFilter {
            message_ids: Some(vec![message_id.clone()]),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread_id, &[RecordField::Messages], filter)
            .await?;
        let message = records.messages.into_iter().find(|m| &m.id == message_id);
        Ok(message.and_then(|message| message.run_id))
    }

    pub(crate) async fn run(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<Option<Run>, ReadError> {
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread_id, &[RecordField::Runs], filter)
            .await?;
        Ok(records.runs.into_iter().find(|run| &run.id == run_id))
    }

    /// The steers of a message that have not reached the provider yet
    /// (`listUnsettledSteerEffectIds`).
    pub(crate) async fn unsettled_steers(
        &self,
        thread_id: &ThreadId,
        message_id: &MessageId,
    ) -> Result<Vec<String>, talia_store::Error> {
        let (thread_id, message_id) = (thread_id.to_string(), message_id.to_string());
        self.ports()
            .store
            .get()
            .read(move |conn| {
                let ids: Vec<EffectId> = conn.all(
                    "SELECT effect_id FROM orchestration_v2_effect_outbox
                     WHERE thread_id = ? AND status IN ('pending', 'running')
                       AND effect_type = 'provider-turn.steer'
                       AND json_extract(payload_json, '$.messageId') = ?
                     ORDER BY created_at ASC, effect_id ASC",
                    params![thread_id, message_id],
                )?;
                Ok::<_, talia_store::Error>(ids.into_iter().map(|id| id.0).collect())
            })
            .await
    }

    /// Whether a prompt steered into a turn has not been read by the agent
    /// (`hasUnreadSteer`).
    pub(crate) async fn has_unread_steer(
        &self,
        thread_id: &ThreadId,
        message_id: &MessageId,
    ) -> Result<bool, Refused> {
        let unsettled = self
            .unsettled_steers(thread_id, message_id)
            .await
            .map_err(|error| Refused::new(error.to_string()))?;
        if !unsettled.is_empty() {
            return Ok(true);
        }
        let item = self
            .ports()
            .reads
            .get()
            .turn_item(thread_id, &derive::user_turn_item(message_id))
            .await?;
        Ok(item.is_some_and(|item| talia_rules::is_unread_steer(&item)))
    }

    /// Sends a waiting queued run into the running turn, when the turn takes
    /// it as it is (`steerQueuedRun`). The orchestrator decides again under
    /// the thread's lock.
    pub(crate) async fn steer_queued(
        &self,
        thread_id: &ThreadId,
        queued_run_id: &RunId,
        command_id: &str,
    ) -> Result<bool, Refused> {
        let fields = [
            RecordField::Runs,
            RecordField::ProviderTurns,
            RecordField::RuntimeRequests,
            RecordField::ProviderThreads,
            RecordField::ProviderSessions,
        ];
        let records = self
            .records(thread_id, &fields, RecordFilter::default())
            .await?;
        let Some(target) = latest_steerable_run(&records) else {
            return Ok(false);
        };
        let turns = talia_rules::provider_turn_capabilities(
            &records.provider_threads,
            &records.provider_sessions,
            target,
        );
        let takes_it = turns.is_some_and(|turns| {
            turns.supports_active_steering
                && turns.active_steering_interrupts_tools != Some(Some(true))
        });
        let waits = records
            .runtime_requests
            .iter()
            .any(|request| request.status == RequestStatus::Pending);
        let enabled = self.ports().settings.get().is_none_or(|settings| {
            talia_rules::resolve_project_provider_instance_enabled(
                &settings.current(),
                Some(records.thread.project_id.as_str()),
                target.provider_instance_id.as_str(),
            )
        });
        if !takes_it || waits || !enabled {
            return Ok(false);
        }
        self.dispatch(json!({
            "type": "queued-message.promote-to-steer",
            "commandId": command_id,
            "threadId": thread_id,
            "queuedRunId": queued_run_id,
            "targetRunId": target.id,
            "unattended": true,
        }))
        .await?;
        Ok(true)
    }
}

/// The running run whose turn is running (`latestSteerableRun`).
fn latest_steerable_run(records: &ThreadRecords) -> Option<&Run> {
    let steerable = records.runs.iter().filter(|run| {
        run.status == RunStatus::Running
            && run.active_attempt_id.as_ref().is_some_and(|attempt| {
                records.provider_turns.iter().any(|turn| {
                    turn.run_attempt_id.as_ref() == Some(attempt)
                        && turn.status == TurnStatus::Running
                })
            })
    });
    steerable.max_by_key(|run| run.ordinal)
}
