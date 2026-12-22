//! A due task, from the claim of its row to the record of its dispatch
//! (`ScheduledTaskService.runTask` and `runDueTasks`).

use std::collections::HashSet;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::FutureExt as _;
use serde_json::{Value, json};
use talia_contracts_rpc::{
    ScheduledTask, ScheduledTaskRunStatus, ScheduledTaskSchedule, ScheduledTaskSendMode,
    ScheduledTaskThreadMode,
};
use talia_kernel::{ReadError, RecordFilter, ServerLaunch};
use talia_model::{Message, MessageId, RecordField, RunId, RunStatus, ThreadId};
use talia_prims::DateTimeUtc;
use tokio::task::JoinHandle;

use crate::error::{Failure, TaskError};
use crate::gate::Gate;
use crate::rows::{self, thread_mode};
use crate::schedule::{current_fixed_time_slot, is_missed_fixed_time_run, is_same_schedule};
use crate::send::{Prompt, Refused};
use crate::service::Schedules;
use crate::sql::{self, Completion, HELD, Seen};
use crate::timing::{next_run_after_run, next_run_at};

/// How often the scheduler looks for due tasks.
const POLL: Duration = Duration::from_secs(5);

const MISSED: &str = "Missed a scheduled run because the server was not running at that time.";

/// Who asked for a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Scheduled,
    Manual,
    Webhook,
}

impl Trigger {
    fn word(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Manual => "manual",
            Self::Webhook => "webhook",
        }
    }
}

/// The webhook delivery a run is for.
#[derive(Debug)]
pub(crate) struct Delivery {
    pub id: String,
    pub prompt: String,
    /// Set once the prompt has reached a thread, whatever is recorded of it.
    pub dispatched: AtomicBool,
}

impl Delivery {
    pub(crate) fn new(id: String, prompt: String) -> Self {
        Self {
            id,
            prompt,
            dispatched: AtomicBool::new(false),
        }
    }
}

/// What a run left.
#[derive(Debug, Clone)]
pub struct Ran {
    pub task: ScheduledTask,
    /// The thread that took the prompt.
    pub thread_id: Option<ThreadId>,
    pub dispatch_failed: bool,
    /// Why a webhook delivery was not run.
    pub(crate) skipped: Option<String>,
}

impl Ran {
    /// A run that did not start.
    fn not(task: ScheduledTask) -> Self {
        Self {
            task,
            thread_id: None,
            dispatch_failed: false,
            skipped: None,
        }
    }

    fn skipped(task: ScheduledTask, why: &str) -> Self {
        Self {
            skipped: Some(why.to_owned()),
            ..Self::not(task)
        }
    }
}

/// The mode a bound task sends with; only a continued thread is ever steered
/// (`scheduledTaskEffectiveSendMode`).
fn effective_send_mode(task: &ScheduledTask) -> ScheduledTaskSendMode {
    if thread_mode(task) == ScheduledTaskThreadMode::Continue {
        task.send_mode
    } else {
        ScheduledTaskSendMode::Queue
    }
}

/// An earlier prompt of the task that its thread has not finished with.
enum Occurrence {
    /// The queue is held, after a stop or a failure.
    Held,
    Queued {
        run_id: RunId,
        message: Box<Message>,
    },
    /// Its turn ended and its background work has not.
    Awaiting,
}

impl Schedules {
    /// Looks for due tasks now and then, until the server stops.
    pub(crate) async fn keep_time(self) {
        let clock = Arc::clone(&self.ports().env.get().clock);
        loop {
            clock.sleep(POLL).await;
            if let Err(error) = self.tick().await {
                tracing::warn!(%error, "could not run the due scheduled tasks");
            }
            if let Err(error) = self.send_held().await {
                tracing::warn!(%error, "could not send the held webhook deliveries");
            }
        }
    }

    /// Starts every due run (`runDueTasks`). The runs go on beside the caller,
    /// so that a dispatch that never returns holds up no other task.
    pub async fn tick(&self) -> Result<Vec<JoinHandle<Option<()>>>, TaskError> {
        let now = self.now();
        let zone = self.zone().clone();
        let stamp = now.format_iso();
        let due = self
            .ports()
            .store
            .get()
            .read(move |conn| sql::due(conn, &stamp))
            .await
            .map_err(|_| TaskError::new("Could not list schedule tasks."))?;
        let mut runs = Vec::new();
        for row in due {
            // One row that does not decode must not hold up the rest.
            let Ok(task) = row.task() else { continue };
            let Some(due_at) = task
                .next_run_at
                .as_deref()
                .and_then(|text| DateTimeUtc::parse_in(text, &zone))
            else {
                continue;
            };
            // A missed slot does not skip a later one the server is back in
            // time for.
            let slot = if is_missed_fixed_time_run(&task.schedule, due_at, now) {
                current_fixed_time_slot(&task.schedule, now, &zone)
            } else {
                Some(due_at)
            };
            let this = self.clone();
            runs.push(self.spawn(async move {
                let id = task.id.clone();
                let done = match slot {
                    Some(slot) => this
                        .run_task(task, Trigger::Scheduled, Some(slot), None)
                        .await
                        .map(drop),
                    None => {
                        this.reschedule(&task, this.now(), "missed", Some(MISSED))
                            .await
                    }
                };
                if let Err(error) = done {
                    tracing::warn!(task_id = %id.as_str(), %error, "a scheduled task run failed");
                }
            }));
        }
        Ok(runs)
    }

    /// Runs a task at once (`runNow`). The run goes on when the caller leaves.
    pub async fn run_now(&self, task_id: &str) -> Result<Ran, TaskError> {
        let Some(task) = self.find(task_id).await? else {
            return Err(TaskError::not_found(task_id));
        };
        if matches!(task.schedule, ScheduledTaskSchedule::Webhook(_)) {
            return Err(TaskError::of(
                task_id,
                "Webhook tasks run when their URL receives a request.",
            ));
        }
        let this = self.clone();
        let run = self.spawn(async move { this.run_task(task, Trigger::Manual, None, None).await });
        match run.await {
            Ok(Some(ran)) => ran,
            _ => Err(TaskError::of(task_id, "Could not run schedule task.")),
        }
    }

    pub(crate) async fn run_task(
        &self,
        task: ScheduledTask,
        trigger: Trigger,
        slot: Option<DateTimeUtc>,
        delivery: Option<&Delivery>,
    ) -> Result<Ran, TaskError> {
        let started = self.now();
        let id = task.id.to_string();
        let Some(_reservation) = self.reserve(&id) else {
            return match trigger {
                Trigger::Scheduled => Ok(Ran::not(task)),
                _ => Err(TaskError::of(&id, "Schedule task is already running.")),
            };
        };
        let run = AssertUnwindSafe(self.run_reserved(&task, trigger, slot, started, delivery))
            .catch_unwind()
            .await;
        let failure = match run {
            Ok(Ok(ran)) => return Ok(ran),
            Ok(Err(error)) => error,
            Err(_) => TaskError::of(&id, "Could not run schedule task."),
        };
        self.release(&task, started, &failure.message, trigger, delivery)
            .await;
        Err(failure)
    }

    async fn run_reserved(
        &self,
        task: &ScheduledTask,
        trigger: Trigger,
        slot: Option<DateTimeUtc>,
        started: DateTimeUtc,
        delivery: Option<&Delivery>,
    ) -> Result<Ran, TaskError> {
        let id = task.id.to_string();
        let scheduled = trigger == Trigger::Scheduled;
        // Read again: a task deleted, paused or postponed since the poll must
        // not run.
        let Some((mut active, pending)) = self.find_with_pending(&id).await? else {
            if delivery.is_some() {
                let why = "The task was deleted before this delivery ran.";
                return Ok(Ran::skipped(task.clone(), why));
            }
            return if scheduled {
                Ok(Ran::not(task.clone()))
            } else {
                Err(TaskError::not_found(&id))
            };
        };
        if let Some(delivery) = delivery {
            let held = delivery.id.clone();
            let completed = self
                .ports()
                .store
                .get()
                .read(move |conn| Ok::<_, Failure>(sql::delivery_completed(conn, &held)?))
                .await
                .map_err(|error| error.told(Some(&id), "Could not load schedule task."))?;
            if completed {
                active.last_run_status = ScheduledTaskRunStatus::Succeeded;
                return Ok(Ran::not(active));
            }
        }
        if scheduled {
            let due = active
                .next_run_at
                .as_deref()
                .and_then(|text| DateTimeUtc::parse_in(text, self.zone()));
            // The clock can step back after the poll picked a later slot for a
            // missed one.
            if !active.enabled
                || due.is_none_or(|due| due > started)
                || slot.is_some_and(|slot| slot > started)
            {
                return Ok(Ran::not(active));
            }
        }
        // A thread that stays busy would otherwise collect one copy of the
        // prompt per interval.
        let bound = active
            .thread_id
            .as_ref()
            .filter(|_| scheduled && !matches!(active.schedule, ScheduledTaskSchedule::Once(_)));
        if let Some(thread_id) = bound
            && self
                .held_back(&active, thread_id, pending.as_deref(), started)
                .await?
        {
            return Ok(Ran::not(active));
        }
        // Run now is an explicit request, so only timed runs check first.
        let gate = active
            .gate_script
            .as_ref()
            .and_then(Option::as_ref)
            .filter(|_| scheduled);
        if let Some(script) = gate {
            let error = match self.check_gate(&active, script.as_str()).await {
                Gate::Passed => None,
                Gate::Skipped => Some(None),
                Gate::Failed(message) => Some(Some(message)),
            };
            if let Some(error) = error {
                // A clock step back during the gate must not offer the skipped
                // slot again.
                let now = started.max(self.now());
                self.reschedule(&active, now, "gate script did not pass", error.as_deref())
                    .await?;
                return Ok(Ran::not(active));
            }
        }
        // A pause or edit while the checks above waited wins; the next poll
        // reads the saved task.
        if (bound.is_some() || gate.is_some()) && self.edited(&active).await? {
            return Ok(Ran::not(active));
        }
        // A pause, a change of trigger or a task made again under the id
        // rejects what was queued.
        if delivery.is_some() {
            let why = if active.created_at != task.created_at {
                Some("The task was replaced before this delivery ran.")
            } else if !matches!(active.schedule, ScheduledTaskSchedule::Webhook(_)) {
                Some("The task's trigger changed before this delivery ran.")
            } else if !active.enabled {
                Some("The task was paused before this delivery ran.")
            } else {
                None
            };
            if let Some(why) = why {
                return Ok(Ran::skipped(active, why));
            }
        }
        self.dispatch_run(task, &active, trigger, started, delivery)
            .await
    }

    async fn find_with_pending(
        &self,
        task_id: &str,
    ) -> Result<Option<(ScheduledTask, Option<String>)>, TaskError> {
        let id = task_id.to_owned();
        self.ports()
            .store
            .get()
            .read(move |conn| {
                let Some(row) = rows::get(conn, &id)? else {
                    return Ok::<_, Failure>(None);
                };
                Ok(Some((row.task()?, row.pending_outcome_message_id)))
            })
            .await
            .map_err(|error| error.told(Some(task_id), "Could not load schedule task."))
    }

    /// Whether the task was saved, paused or deleted since it was read.
    async fn edited(&self, read: &ScheduledTask) -> Result<bool, TaskError> {
        let stored = self.find(read.id.as_str()).await?;
        Ok(stored.is_none_or(|stored| stored.updated_at != read.updated_at))
    }

    /// Whether an earlier prompt is still on its way, in which case this run
    /// moves to the next time instead of adding a second one.
    async fn held_back(
        &self,
        active: &ScheduledTask,
        thread_id: &ThreadId,
        pending: Option<&str>,
        started: DateTimeUtc,
    ) -> Result<bool, TaskError> {
        let id = active.id.as_str();
        // A promoted message has left the queue. Delivery is checked first, so
        // that a declined steer that returns to the queue is seen below.
        if effective_send_mode(active) == ScheduledTaskSendMode::Auto
            && let Some(message_id) = pending.and_then(|pending| MessageId::new(pending).ok())
        {
            let unread = self
                .has_unread_steer(thread_id, &message_id)
                .await
                .map_err(|_| TaskError::of(id, "Could not check scheduled steer delivery."))?;
            if unread {
                self.reschedule(active, started, "previous steer still unread", None)
                    .await?;
                return Ok(true);
            }
        }
        let fresh = thread_mode(active) == ScheduledTaskThreadMode::FreshSession;
        // A failed read falls through to the normal send.
        let Ok(Some(occurrence)) = self.unfinished(id, thread_id, fresh).await else {
            return Ok(false);
        };
        let promoted = match &occurrence {
            Occurrence::Queued { run_id, message } => (thread_mode(active)
                == ScheduledTaskThreadMode::Continue
                && active.send_mode == ScheduledTaskSendMode::Auto
                && !talia_rules::is_slash_command(&message.text, &message.attachments))
            .then_some(run_id),
            Occurrence::Held | Occurrence::Awaiting => None,
        };
        // A steering task sends the waiting copy now instead of adding one.
        let mut steered = false;
        if let Some(run_id) = promoted {
            // A pause or edit during the lookup wins over promoting.
            if self.edited(active).await? {
                return Ok(true);
            }
            let command_id = format!(
                "scheduled-task-steer-queued:{}:{}",
                run_id.as_str(),
                started.format_iso()
            );
            steered = self
                .steer_queued(thread_id, run_id, &command_id)
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(task_id = %id, reason = %error.message, "could not steer");
                    false
                });
        }
        let reason = match occurrence {
            _ if steered => "previous occurrence steered into the running turn",
            Occurrence::Awaiting => "previous occurrence still awaiting background work",
            Occurrence::Held | Occurrence::Queued { .. } => "previous occurrence still queued",
        };
        let error = matches!(occurrence, Occurrence::Held).then_some(HELD);
        self.reschedule(active, started, reason, error).await?;
        Ok(true)
    }

    /// The queued or waiting run of an earlier prompt of this task
    /// (`unfinishedOccurrence`).
    async fn unfinished(
        &self,
        task_id: &str,
        thread_id: &ThreadId,
        fresh: bool,
    ) -> Result<Option<Occurrence>, ReadError> {
        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Queued]),
            ..RecordFilter::default()
        };
        let fields: &[RecordField] = if fresh {
            &[RecordField::Runs, RecordField::ProviderThreads]
        } else {
            &[RecordField::Runs]
        };
        let records = self.records(thread_id, fields, filter).await?;
        let mut queued: Vec<_> = records
            .runs
            .into_iter()
            .filter(|run| run.status == RunStatus::Queued)
            .collect();
        // A fresh session leaves the previous one alive, so a prompt still
        // waiting on its background work would resume beside the next one.
        let mut waiting = HashSet::new();
        for thread in records.provider_threads.iter().filter(|_| fresh) {
            for work in thread.pending_background_tasks.iter() {
                if !talia_rules::background_work_holds_completion(std::slice::from_ref(work)) {
                    continue;
                }
                let run_id = serde_json::to_value(work)
                    .ok()
                    .and_then(|work| RunId::new(work.get("runId")?.as_str()?).ok());
                waiting.extend(run_id);
            }
        }
        let mut awaiting = Vec::new();
        if !waiting.is_empty() {
            let filter = RecordFilter {
                run_ids: Some(waiting.iter().cloned().collect()),
                ..RecordFilter::default()
            };
            let records = self
                .records(thread_id, &[RecordField::Runs], filter)
                .await?;
            awaiting.extend(
                records
                    .runs
                    .into_iter()
                    .filter(|run| waiting.contains(&run.id)),
            );
        }
        if queued.is_empty() && awaiting.is_empty() {
            return Ok(None);
        }
        let ids: Vec<MessageId> = queued
            .iter()
            .chain(&awaiting)
            .map(|run| run.user_message_id.clone())
            .collect();
        let filter = RecordFilter {
            message_ids: Some(ids),
            ..RecordFilter::default()
        };
        let messages = self
            .records(thread_id, &[RecordField::Messages], filter)
            .await?
            .messages;
        let of_task = |id: &MessageId| {
            messages.iter().find(|message| {
                &message.id == id
                    && message
                        .scheduled_task_id
                        .as_ref()
                        .and_then(Option::as_ref)
                        .is_some_and(|task| task.as_str() == task_id)
            })
        };
        queued.retain(|run| of_task(&run.user_message_id).is_some());
        queued.sort_by_key(|run| run.ordinal);
        if queued.iter().any(|run| run.queue_held == Some(Some(true))) {
            return Ok(Some(Occurrence::Held));
        }
        if let Some(first) = queued.first()
            && let Some(message) = of_task(&first.user_message_id)
        {
            return Ok(Some(Occurrence::Queued {
                run_id: first.id.clone(),
                message: Box::new(message.clone()),
            }));
        }
        Ok(awaiting
            .iter()
            .any(|run| of_task(&run.user_message_id).is_some())
            .then_some(Occurrence::Awaiting))
    }

    /// Claims the row, sends the prompt and records how that went.
    async fn dispatch_run(
        &self,
        task: &ScheduledTask,
        active: &ScheduledTask,
        trigger: Trigger,
        started: DateTimeUtc,
        delivery: Option<&Delivery>,
    ) -> Result<Ran, TaskError> {
        let id = active.id.to_string();
        let started_at = started.format_iso();
        let (marked, stamp) = (id.clone(), started_at.clone());
        let held = delivery.map(|delivery| delivery.id.clone());
        self.ports()
            .store
            .get()
            .write(move |tx| {
                sql::mark_running(tx, &marked, &stamp, held.as_deref())?;
                // Recovery must tell this delivery from the windows that wait.
                if let Some(held) = &held {
                    sql::hold_running(tx, held)?;
                }
                Ok::<_, Failure>(())
            })
            .await
            .map_err(|error| error.told(Some(&id), "Could not mark schedule task as running."))?;
        self.notify();

        let fire_key = match delivery {
            Some(delivery) => format!("{id}:{}:{}", trigger.word(), delivery.id),
            None => format!("{id}:{}:{}", started.millis(), trigger.word()),
        };
        let prompt_text = delivery.map_or_else(|| active.prompt.as_str(), |d| d.prompt.as_str());
        let command_id = format!("scheduled-task:{fire_key}");
        let message_id = format!("scheduled-task-message:{fire_key}");
        let sent = match &active.thread_id {
            None => self
                .start_thread(active, prompt_text, &command_id, &message_id)
                .await
                .map(|thread_id| (thread_id, false)),
            // The stored model only seeds new threads: a bound run follows the
            // thread's own.
            Some(thread_id) => {
                let prompt = Prompt {
                    command_id: &command_id,
                    message_id: &message_id,
                    task_id: &id,
                    text: prompt_text,
                    steers: effective_send_mode(active) == ScheduledTaskSendMode::Auto,
                    fresh_context: thread_mode(active) == ScheduledTaskThreadMode::FreshSession,
                    created_by: json!(active.created_by),
                    creation_source: json!(active.creation_source),
                };
                self.send(thread_id, &active.project_id, &prompt)
                    .await
                    .map(|queued| (thread_id.clone(), queued))
            }
        };

        // A lost reply can hide a command that was accepted; a delivery asks, so
        // that its sender's retry does not run it again. Asked of the writer, and
        // taken as accepted when it cannot be told: a second run is worse.
        let sent = match (sent, delivery) {
            (Err(refused), Some(delivery)) => {
                let command = command_id.clone();
                let accepted = self
                    .ports()
                    .store
                    .get()
                    .write(move |tx| Ok::<_, Failure>(sql::accepted_thread(tx, &command)?))
                    .await
                    .map_err(|error| {
                        delivery.dispatched.store(true, Ordering::Relaxed);
                        error.told(Some(&id), "Could not record schedule task run.")
                    })?;
                match accepted {
                    Some(thread) => ThreadId::new(thread)
                        .map(|thread| (thread, false))
                        .map_err(|_| refused),
                    None => Err(refused),
                }
            }
            (sent, _) => sent,
        };
        if let Some(delivery) = delivery
            && sent.is_ok()
        {
            delivery.dispatched.store(true, Ordering::Relaxed);
        }

        self.record(task, active, trigger, started, &message_id, sent, delivery)
            .await
    }

    /// The first turn of a thread of its own, in the task's kind of folder.
    async fn start_thread(
        &self,
        task: &ScheduledTask,
        prompt: &str,
        command_id: &str,
        message_id: &str,
    ) -> Result<ThreadId, Refused> {
        let strategy = self
            .resolve_strategy(&task.project_id, task.workspace_strategy.clone())
            .await;
        let input: Value = json!({
            "commandId": command_id,
            "projectId": task.project_id,
            "title": task.title,
            "modelSelection": task.model_selection,
            "runtimeMode": task.runtime_mode,
            "interactionMode": task.interaction_mode,
            "workspaceStrategy": strategy,
            "initialMessage": {
                "messageId": message_id,
                "text": prompt,
                "attachments": [],
            },
            "creationSource": task.creation_source,
        });
        let launch = ServerLaunch {
            input: serde_json::from_value(input)
                .map_err(|error| Refused::new(error.to_string()))?,
            created_by: task.created_by,
            scheduled_task_id: task.id.to_string(),
        };
        let launches = self
            .ports()
            .launches
            .get()
            .ok_or_else(|| Refused::new("This server cannot start threads."))?;
        let thread_id = launches
            .launch_for_server(launch)
            .await
            .map_err(Refused::new)?;
        if thread_mode(task) != ScheduledTaskThreadMode::NewThread {
            self.bind(task, &thread_id).await;
        }
        Ok(thread_id)
    }

    /// The run already started the thread, so a failed write only costs the
    /// binding (`bindThread`).
    async fn bind(&self, task: &ScheduledTask, thread_id: &ThreadId) {
        let (id, created_at) = (task.id.to_string(), task.created_at.clone());
        let (project_id, thread) = (task.project_id.to_string(), thread_id.to_string());
        let bound = self
            .ports()
            .store
            .get()
            .write(move |tx| sql::bind_thread(tx, &id, &created_at, &project_id, &thread))
            .await;
        if let Err(error) = bound {
            tracing::warn!(%error, "could not bind a scheduled task to its first thread");
            return;
        }
        // A thread deleted before the binding landed has had its cleanup, so
        // apply that here. A lookup that fails keeps the binding.
        let gone = match self.ports().reads.get().find_thread(thread_id).await {
            Ok(found) => found.is_none_or(|thread| thread.deleted_at.is_some()),
            Err(_) => false,
        };
        if gone && let Err(error) = self.delete_for_thread(thread_id).await {
            tracing::warn!(%error, "could not bind a scheduled task to its first thread");
        }
    }

    /// Records a dispatch in one write, so that no edit lands between reading
    /// the schedule and writing the next run computed from it.
    #[allow(clippy::too_many_arguments)]
    async fn record(
        &self,
        task: &ScheduledTask,
        active: &ScheduledTask,
        trigger: Trigger,
        started: DateTimeUtc,
        message_id: &str,
        sent: Result<(ThreadId, bool), Refused>,
        delivery: Option<&Delivery>,
    ) -> Result<Ran, TaskError> {
        let completed_at = self.now();
        let zone = self.zone().clone();
        let id = active.id.to_string();
        let (task, active) = (task.clone(), active.clone());
        let message = message_id.to_owned();
        let (sent, departed, error) = match sent {
            Ok(sent) => (Some(sent), false, None),
            Err(refused) => (None, refused.departed, Some(refused.message)),
        };
        let thread_id = sent.as_ref().map(|(thread, _)| thread.clone());
        let succeeded = sent.is_some();
        let queued = sent.is_some_and(|(_, queued)| queued);
        let (row_id, thread) = (id.clone(), thread_id.clone());
        let held = delivery.map(|delivery| delivery.id.clone());
        // A lost reply left the task without the thread its first run made.
        let unbound = held.clone().filter(|_| {
            succeeded
                && active.thread_id.is_none()
                && thread_mode(&active) != ScheduledTaskThreadMode::NewThread
        });
        let (recorded, written) = self
            .ports()
            .store
            .get()
            .write(move |tx| {
                let started_at = started.format_iso();
                if let Some(delivery) = &unbound {
                    sql::bind_recovered(tx, &row_id, delivery)?;
                }
                let current = rows::find(tx, &row_id)?;
                let source = current.clone().unwrap_or(task);
                // A run nobody scheduled starts a fresh interval, unless an
                // edit saved a new slot meanwhile.
                let keep_slot = trigger == Trigger::Scheduled
                    || !is_same_schedule(&active.schedule, &source.schedule, &zone);
                // A save that pointed the task elsewhere is not undone by the
                // old thread having left.
                let moved_off = departed && source.thread_id == active.thread_id;
                let mut completed = source.clone();
                completed.enabled = source.enabled && !moved_off;
                completed.updated_at = completed_at.format_iso();
                completed.last_run_at = Some(started_at.clone());
                completed.next_run_at = if moved_off {
                    None
                } else {
                    next_run_after_run(
                        source.enabled,
                        &source.schedule,
                        Some(&started_at),
                        completed_at,
                        source.next_run_at.as_deref().filter(|_| keep_slot),
                        &zone,
                    )
                };
                completed.last_run_status = if succeeded {
                    ScheduledTaskRunStatus::Succeeded
                } else {
                    ScheduledTaskRunStatus::Failed
                };
                completed.last_run_error = error.clone();
                completed.last_run_queued = Some(Some(queued));
                completed.last_run_in_progress = Some(Some(thread.is_some()));
                completed.run_count += 1;
                let Some(current) = current else {
                    return Ok::<_, Failure>((completed, false));
                };
                if let Some(held) = &held
                    && sql::hold_ended(tx, held, succeeded)? == Some(false)
                {
                    return Ok((current, false));
                }
                let written = sql::mark_completed(
                    tx,
                    &Completion {
                        id: &row_id,
                        completed_at: &completed.updated_at,
                        next_run_at: completed.next_run_at.as_deref(),
                        succeeded,
                        error: error.as_deref(),
                        queued,
                        started: &started_at,
                        disable: moved_off,
                        pending: thread
                            .as_ref()
                            .map(|thread| (thread.as_str(), message.as_str())),
                    },
                )?;
                // A row made again during the run is not this run's.
                Ok((if written { completed } else { current }, written))
            })
            .await
            .map_err(|error| error.told(Some(&id), "Could not record schedule task run."))?;
        if written {
            self.notify();
            if let Some(thread_id) = &thread_id {
                self.watch_outcome(&id, &started.format_iso(), thread_id, message_id);
            }
        }
        Ok(Ran {
            task: recorded,
            thread_id,
            dispatch_failed: !succeeded,
            skipped: None,
        })
    }

    /// Ends a run that failed to record itself (`releaseStuckRun`).
    async fn release(
        &self,
        task: &ScheduledTask,
        started: DateTimeUtc,
        message: &str,
        trigger: Trigger,
        delivery: Option<&Delivery>,
    ) {
        let now = self.now();
        let zone = self.zone().clone();
        let (task, message) = (task.clone(), message.to_owned());
        let held = delivery.map(|delivery| delivery.id.clone());
        let released = self
            .ports()
            .store
            .get()
            .write(move |tx| {
                let id = task.id.as_str();
                let Some(row) = rows::get(tx, id)? else {
                    return Ok::<_, Failure>(false);
                };
                let source = row.task().unwrap_or_else(|_| task.clone());
                let next = next_run_after_run(
                    source.enabled,
                    &source.schedule,
                    Some(&started.format_iso()),
                    now,
                    source
                        .next_run_at
                        .as_deref()
                        .filter(|_| trigger == Trigger::Scheduled),
                    &zone,
                );
                sql::release(
                    tx,
                    id,
                    &message,
                    &sql::direct_command_ids(id, started.millis()),
                    held.as_deref(),
                    next.as_deref(),
                    &now.format_iso(),
                )?;
                Ok(true)
            })
            .await;
        match released {
            Ok(true) => self.notify(),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "could not release a scheduled task run"),
        }
    }

    /// Moves a due run that does not start to its next time
    /// (`rescheduleMissedRun`). `task` may be stale: a run or edit since it was
    /// read has moved the row already, and wins.
    async fn reschedule(
        &self,
        task: &ScheduledTask,
        now: DateTimeUtc,
        reason: &str,
        run_error: Option<&str>,
    ) -> Result<(), TaskError> {
        let next = next_run_at(
            task.enabled,
            &task.schedule,
            now,
            task.next_run_at.as_deref(),
            self.zone(),
        );
        tracing::info!(
            task_id = %task.id.as_str(),
            reason,
            missed = task.next_run_at.as_deref(),
            to = next.as_deref(),
            "skipping a scheduled task run",
        );
        let id = task.id.to_string();
        let task = task.clone();
        let run_error = run_error.map(str::to_owned);
        let moved = self
            .ports()
            .store
            .get()
            .write(move |tx| {
                let status = rows::word(&task.last_run_status)?;
                let seen = Seen {
                    id: task.id.as_str(),
                    next_run_at: task.next_run_at.as_deref(),
                    last_run_at: task.last_run_at.as_deref(),
                    updated_at: &task.updated_at,
                    last_run_status: &status,
                    last_run_error: task.last_run_error.as_deref(),
                };
                let stamp = now.format_iso();
                Ok::<_, Failure>(sql::reschedule(
                    tx,
                    &seen,
                    next.as_deref(),
                    &stamp,
                    run_error.as_deref(),
                )?)
            })
            .await
            .map_err(|error| {
                error.told(Some(&id), "Could not reschedule missed schedule task run.")
            })?;
        if moved {
            self.notify();
        }
        Ok(())
    }
}
