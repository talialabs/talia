//! The tasks a client keeps: list, save, pause and delete
//! (`ScheduledTaskService.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value, json};
use talia_app::{Need, Want};
use talia_contracts_rpc::{
    OrchestrationV2Actor, OrchestrationV2CreationSource,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
    OrchestrationV2ThreadLaunchWorkspaceStrategyRoot as Root, RuntimeMode, ScheduledTask,
    ScheduledTaskRunStatus, ScheduledTaskSchedule, ScheduledTaskSendMode, ScheduledTaskThreadMode,
    ScheduledTaskUpsertInput, ScheduledTaskUpsertSchedule, ScheduledTaskWebhookDelivery,
    ScheduledTaskWebhookDeliverySummary,
};
use talia_kernel::{
    CommandIntake, Dispatcher, Env, EventSink, ManagedCeiling, Outbox, ProjectFolders, Reads,
    RelayHooks, ScratchFolders, SecretRefs, ServerLaunches, SettingsReader, WorktreeLaunches,
};
use talia_model::{ProjectId, ThreadId};
use talia_prims::{DateTimeUtc, Random, Zone};
use talia_store::rusqlite::params;
use talia_store::{Query as _, Store};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::error::{Failure, TaskError};
use crate::rows::{self, Kept, Webhook, Written};
use crate::schedule::is_same_schedule;
use crate::timing::{next_run_at, require_future_once};
use crate::webhook::limits::Limits;
use crate::webhook::{log, verify};

const NEEDS_SECRET: &str = "A webhook signature check needs a signing secret.";

/// What the tasks need of the rest of the server.
#[derive(Clone)]
pub struct Ports {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub intake: Want<dyn CommandIntake>,
    pub launches: Want<dyn ServerLaunches>,
    pub settings: Want<dyn SettingsReader>,
    pub projects: Want<dyn ProjectFolders>,
    pub outbox: Want<dyn Outbox>,
    pub worktrees: Want<dyn WorktreeLaunches>,
    pub scratch: Want<dyn ScratchFolders>,
    pub ceiling: Want<dyn ManagedCeiling>,
    /// Where a webhook's signing secret comes from when an agent saves one.
    pub secrets: Want<dyn SecretRefs>,
    /// The lasting address of the webhooks, while the machine is linked.
    pub relay: Want<dyn RelayHooks>,
    /// Webhook tokens and the frames of request values are drawn from it.
    pub random: Arc<dyn Random>,
}

/// The scheduled tasks of one server. Clones share them.
#[derive(Clone)]
pub struct Schedules(Arc<Inner>);

struct Inner {
    ports: Ports,
    /// The zone of the server, whose wall clock fixed times are read on.
    zone: Zone,
    changes: watch::Sender<()>,
    /// Tasks with a run under way.
    busy: Mutex<HashSet<String>>,
    /// What follows each task's last run to its end.
    watches: Mutex<HashMap<String, AbortHandle>>,
    /// What is counted of the webhooks.
    limits: Mutex<Limits>,
    background: TaskTracker,
    stop: CancellationToken,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The list as a client reads it.
#[derive(Debug, Clone)]
pub struct TaskList {
    pub tasks: Vec<ScheduledTask>,
    pub time_zone: String,
}

impl Schedules {
    #[must_use]
    pub fn new(ports: Ports, zone: Zone) -> Self {
        Self(Arc::new(Inner {
            ports,
            zone,
            changes: watch::Sender::new(()),
            busy: Mutex::default(),
            watches: Mutex::default(),
            limits: Mutex::default(),
            background: TaskTracker::new(),
            stop: CancellationToken::new(),
        }))
    }

    pub(crate) fn ports(&self) -> &Ports {
        &self.0.ports
    }

    pub(crate) fn zone(&self) -> &Zone {
        &self.0.zone
    }

    pub(crate) fn limits(&self) -> MutexGuard<'_, Limits> {
        locked(&self.0.limits)
    }

    /// Marks the task as running; `None` when it already is.
    pub(crate) fn reserve(&self, task_id: &str) -> Option<Reservation> {
        locked(&self.0.busy)
            .insert(task_id.to_owned())
            .then(|| Reservation {
                schedules: self.clone(),
                task_id: task_id.to_owned(),
            })
    }

    /// Runs `work` beside the caller until it ends or the server stops.
    pub(crate) fn spawn<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> tokio::task::JoinHandle<Option<T>> {
        let stop = self.0.stop.clone();
        self.0.background.spawn(async move {
            tokio::select! {
                biased;
                () = stop.cancelled() => None,
                done = work => Some(done),
            }
        })
    }

    /// Replaces what follows the task's run.
    pub(crate) fn follow(&self, task_id: &str, work: impl Future<Output = ()> + Send + 'static) {
        let mut watches = locked(&self.0.watches);
        let watch = self.spawn(work).abort_handle();
        if let Some(previous) = watches.insert(task_id.to_owned(), watch) {
            previous.abort();
        }
    }

    /// Drops what is under way. A run left as running is recovered at the next
    /// start.
    pub async fn shutdown(&self) {
        self.0.stop.cancel();
        self.0.background.close();
        self.0.background.wait().await;
    }

    pub(crate) fn now(&self) -> DateTimeUtc {
        DateTimeUtc::now(self.0.ports.env.get().clock.as_ref())
    }

    /// Changes from now on; one mark for however many came since the last look.
    #[must_use]
    pub fn changes(&self) -> watch::Receiver<()> {
        self.0.changes.subscribe()
    }

    pub(crate) fn notify(&self) {
        self.0.changes.send_replace(());
    }

    /// Every task, newest first.
    pub async fn list(&self) -> Result<TaskList, TaskError> {
        let mut tasks = self
            .0
            .ports
            .store
            .get()
            .read(|conn| {
                let rows = rows::all(conn)?;
                let tasks = rows.iter().map(rows::TaskRow::task);
                Ok::<_, Failure>(tasks.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .map_err(|_| TaskError::new("Could not list schedule tasks."))?;
        self.put_urls(&mut tasks).await;
        Ok(TaskList {
            tasks,
            time_zone: self.0.zone.id().to_owned(),
        })
    }

    /// Puts the lasting address of each webhook in, which is read when it is
    /// shown and never kept: it goes with the link.
    async fn put_urls(&self, tasks: &mut [ScheduledTask]) {
        if !tasks
            .iter()
            .any(|task| matches!(task.webhook, Some(Some(_))))
        {
            return;
        }
        let Some(relay) = self.0.ports.relay.get() else {
            return;
        };
        let Some(base) = relay.address().await else {
            return;
        };
        for webhook in tasks
            .iter_mut()
            .filter_map(|task| task.webhook.as_mut()?.as_mut())
        {
            let hook = webhook.path.as_str().strip_prefix(rows::HOOKS);
            webhook.url = hook.and_then(|hook| format!("{base}{hook}").try_into().ok());
        }
    }

    async fn with_url(&self, mut task: ScheduledTask) -> ScheduledTask {
        self.put_urls(std::slice::from_mut(&mut task)).await;
        task
    }

    pub(crate) async fn find(&self, task_id: &str) -> Result<Option<ScheduledTask>, TaskError> {
        let id = task_id.to_owned();
        self.0
            .ports
            .store
            .get()
            .read(move |conn| rows::find(conn, &id))
            .await
            .map_err(|error| error.told(Some(task_id), "Could not load schedule task."))
    }

    /// The task once no run of it is in progress, so that `nextRunAt` counts
    /// from the run's end (`findSettled`). A run's turn can finish before the
    /// run is written down.
    async fn find_settled(&self, task_id: &str) -> Result<Option<ScheduledTask>, TaskError> {
        let mut changes = self.changes();
        loop {
            let task = self.find(task_id).await?;
            let running = task
                .as_ref()
                .is_some_and(|task| task.last_run_status == ScheduledTaskRunStatus::Running);
            if !running || changes.changed().await.is_err() {
                return Ok(task);
            }
        }
    }

    /// `nextScheduledRunMs`: when the task fires again in the session of this
    /// thread.
    pub(crate) async fn next_run_of(
        &self,
        task_id: &str,
        thread_id: &ThreadId,
    ) -> Result<Option<i64>, TaskError> {
        let Some(task) = self.find_settled(task_id).await? else {
            return Ok(None);
        };
        let continues = task.enabled
            && task
                .thread_id
                .as_ref()
                .is_some_and(|id| id.as_str() == thread_id.as_str())
            && rows::thread_mode(&task) == ScheduledTaskThreadMode::Continue;
        let next = task.next_run_at.filter(|_| continues);
        Ok(next
            .and_then(|text| DateTimeUtc::parse_in(&text, &self.0.zone))
            .map(DateTimeUtc::millis))
    }

    /// Creates the task, or updates the one with its id (`upsert`).
    pub async fn upsert(
        &self,
        mut input: ScheduledTaskUpsertInput,
    ) -> Result<ScheduledTask, TaskError> {
        let given_id = input.id.clone().flatten().map(|id| id.to_string());
        let command_id = input.command_id.clone().flatten();
        let id = match (given_id, &command_id) {
            (Some(id), _) => id,
            (None, Some(command_id)) => format!("scheduled-task:{command_id}"),
            (None, None) => format!("scheduled-task:{}", self.0.ports.env.get().uuids.v4()),
        };
        // By the resolved id, so that a repeated create keeps its run history.
        let initial = self.find(&id).await?;
        // An unchanged destination is not checked, it may be archived. The
        // binding is read again at commit time, so that a concurrent unbind
        // cannot bring the old thread back.
        let asked = input.thread_id.clone().flatten();
        let bound = initial.as_ref().and_then(|task| task.thread_id.clone());
        let thread_id = if initial.is_some() && asked == bound {
            None
        } else {
            asked
        };
        if let Some(thread_id) = &thread_id
            && input.thread_mode.flatten() != Some(ScheduledTaskThreadMode::NewThread)
        {
            self.require_destination(thread_id, input.project_id.as_str(), &id)
                .await?;
        }
        input.thread_id = Some(thread_id);
        input.workspace_strategy = self
            .resolve_strategy(&input.project_id, input.workspace_strategy.clone())
            .await;

        let now = self.now();
        let zone = self.0.zone.clone();
        let denial = self.mode_denial(input.runtime_mode);
        let webhook = self.webhook_of(&input, &id, denial.as_deref()).await?;
        let task_id = id.clone();
        let saved = self
            .0
            .ports
            .store
            .get()
            .write(move |tx| {
                let initial = initial.as_ref();
                save_in(tx, &task_id, &input, initial, denial, webhook, now, &zone)
            })
            .await
            .map_err(|error| error.told(Some(&id), "Could not save schedule task."))?;
        self.notify();
        Ok(self.with_url(saved).await)
    }

    async fn require_destination(
        &self,
        thread_id: &ThreadId,
        project_id: &str,
        task_id: &str,
    ) -> Result<(), TaskError> {
        let thread = self
            .0
            .ports
            .reads
            .get()
            .find_thread(thread_id)
            .await
            .map_err(|error| {
                tracing::warn!(%thread_id, %error, "could not read the destination thread");
                TaskError::of(task_id, "Could not read the destination thread.")
            })?;
        let refuse = |message: &str| Err(TaskError::of(task_id, message));
        match thread {
            Some(thread) if thread.deleted_at.is_none() => {
                if thread.archived_at.is_some() {
                    refuse("That thread is archived. Unarchive it or pick another destination.")
                } else if thread.project_id.as_str() != project_id {
                    refuse("That thread belongs to a different project.")
                } else {
                    Ok(())
                }
            }
            _ => refuse("That thread no longer exists."),
        }
    }

    /// A project that is not a git repository has no worktrees
    /// (`resolveWorkspaceStrategy`).
    pub(crate) async fn resolve_strategy(
        &self,
        project_id: &ProjectId,
        strategy: WorkspaceStrategy,
    ) -> WorkspaceStrategy {
        let WorkspaceStrategy::Worktree(worktree) = &strategy else {
            return strategy;
        };
        let root = || {
            WorkspaceStrategy::Root(Root {
                r#type: Default::default(),
                branch: None,
            })
        };
        // The No project folder cannot hold a worktree.
        if let Some(scratch) = self.0.ports.scratch.get()
            && scratch.is_scratch_project(project_id).await
        {
            return root();
        }
        if worktree.repositories.iter().flatten().flatten().count() > 0 {
            return strategy;
        }
        match self.0.ports.worktrees.get() {
            // A plain folder that holds repositories gets a task folder.
            Some(worktrees)
                if worktrees.is_plain_folder(project_id).await
                    && !worktrees.has_task_folder(project_id).await =>
            {
                root()
            }
            _ => strategy,
        }
    }

    /// Why the organisation's policy refuses the mode (`managedRuntimeModeDenial`).
    fn mode_denial(&self, mode: RuntimeMode) -> Option<String> {
        let ceiling = self.0.ports.ceiling.get()?.runtime_mode()?;
        // The modes are declared, and so ordered, from the narrowest up.
        if mode <= ceiling.max {
            return None;
        }
        let label = match ceiling.max {
            RuntimeMode::ApprovalRequired => "Supervised",
            RuntimeMode::AutoAcceptEdits => "Auto-accept edits",
            RuntimeMode::Auto => "Auto",
            RuntimeMode::FullAccess => "Full access",
        };
        Some(format!(
            "{} limits threads to {label}.",
            ceiling.organization
        ))
    }

    /// Pauses or resumes a task (`setEnabled`).
    pub async fn set_enabled(
        &self,
        task_id: &str,
        enabled: bool,
    ) -> Result<ScheduledTask, TaskError> {
        if let Some(existing) = self.find(task_id).await?
            && existing.enabled == enabled
        {
            return Ok(self.with_url(existing).await);
        }
        let now = self.now();
        let zone = self.0.zone.clone();
        let this = self.clone();
        let id = task_id.to_owned();
        let (task, changed) = self
            .0
            .ports
            .store
            .get()
            .write(move |tx| {
                let Some(mut task) = rows::find(tx, &id)? else {
                    return Err(TaskError::not_found(&id).into());
                };
                if task.enabled == enabled {
                    return Ok::<_, Failure>((task, false));
                }
                if enabled
                    && task.thread_id.is_none()
                    && let Some(denial) = this.mode_denial(task.runtime_mode)
                {
                    return Err(TaskError::of(&id, denial).into());
                }
                require_future_once(enabled, &task.schedule, now, &id, &zone)?;
                let next = next_run_at(enabled, &task.schedule, now, None, &zone);
                let stamp = now.format_iso();
                let updated: Option<Written> = tx.first(
                    "UPDATE scheduled_tasks SET enabled = ?, next_run_at = ?, updated_at = ?
                     WHERE task_id = ? RETURNING task_id",
                    params![i64::from(enabled), next, stamp, id],
                )?;
                if updated.is_none() {
                    return Err(TaskError::not_found(&id).into());
                }
                task.enabled = enabled;
                task.next_run_at = next;
                task.updated_at = stamp;
                Ok((task, true))
            })
            .await
            .map_err(|error| error.told(Some(task_id), "Could not update schedule task."))?;
        if changed {
            self.notify();
        }
        Ok(self.with_url(task).await)
    }

    /// Removes a task; removing one that is not there is not an error.
    pub async fn delete(&self, task_id: &str) -> Result<(), TaskError> {
        let id = task_id.to_owned();
        self.0
            .ports
            .store
            .get()
            .write(move |tx| Ok::<_, Failure>(rows::delete(tx, &id)?))
            .await
            .map_err(|error| error.told(Some(task_id), "Could not delete schedule task."))?;
        self.limits().forget(task_id);
        self.notify();
        Ok(())
    }

    /// The token and secret a save writes. A `secretRef` is used up here.
    async fn webhook_of(
        &self,
        input: &ScheduledTaskUpsertInput,
        id: &str,
        denial: Option<&str>,
    ) -> Result<Webhook, TaskError> {
        let ScheduledTaskUpsertSchedule::Webhook(schedule) = &input.schedule else {
            return Ok(Webhook {
                secret_changed: true,
                ..Webhook::default()
            });
        };
        let owned = id.to_owned();
        let row = self
            .0
            .ports
            .store
            .get()
            .read(move |conn| Ok::<_, Failure>(rows::get(conn, &owned)?))
            .await
            .map_err(|error| error.told(Some(id), "Could not load schedule task."))?;
        // Refused before a `secretRef` is used up.
        if input.require_existing.flatten() == Some(true) && row.is_none() {
            return Err(TaskError::not_found(id));
        }
        let existing = row.as_ref().map(rows::TaskRow::webhook_credentials);
        let new_token = || verify::new_token(self.0.ports.random.as_ref());
        let (token, fresh_token) = match existing.and_then(|(token, _)| token) {
            Some(token) => (token.to_owned(), Some(new_token())),
            None => (new_token(), None),
        };
        let stored = existing.and_then(|(_, secret)| secret.map(str::to_owned));
        let signature = schedule.signature.as_ref().and_then(Option::as_ref);
        let reference = signature.and_then(|signature| signature.secret_ref.as_ref()?.as_ref());
        // A reference, when given, is the only source: a secret sent beside it
        // must not replace what a repeated save stored.
        let provided = match reference {
            Some(reference) => {
                // Refused before the reference is used up.
                if let Some(denial) = denial
                    && input.enabled
                    && input.thread_id.clone().flatten().is_none()
                {
                    return Err(TaskError::of(id, denial));
                }
                let taken = match self.0.ports.secrets.get() {
                    Some(secrets) => {
                        let reference = serde_json::to_value(reference)
                            .ok()
                            .and_then(|value| value.as_str().map(str::to_owned))
                            .unwrap_or_default();
                        secrets.consume_secret(&reference, &input.project_id).await
                    }
                    None => Err("This server takes no secretRef.".to_owned()),
                };
                // A repeat of a save that used it keeps what that one stored.
                let repeated = input.command_id.clone().flatten().is_some() && stored.is_some();
                match taken {
                    Ok(secret) => Some(secret.reveal().to_owned()),
                    Err(_) if repeated => None,
                    Err(message) => return Err(TaskError::of(id, message)),
                }
            }
            None => signature
                .and_then(|signature| signature.secret.as_ref()?.as_ref())
                .map(|secret| secret.as_str().to_owned()),
        };
        let secret_changed = signature.is_none() || provided.is_some() || row.is_none();
        let kept_secret = signature.is_some() && provided.is_none() && stored.is_some();
        let secret = signature.and_then(|_| provided.or(stored));
        if signature.is_some() && secret.is_none() {
            return Err(TaskError::of(id, NEEDS_SECRET));
        }
        Ok(Webhook {
            token: Some(token),
            secret,
            secret_changed,
            fresh_token,
            kept_secret,
        })
    }

    /// Gives a webhook task a new URL; the old one stops working.
    pub async fn rotate_webhook_token(&self, task_id: &str) -> Result<ScheduledTask, TaskError> {
        let Some(task) = self.find(task_id).await? else {
            return Err(TaskError::not_found(task_id));
        };
        if !matches!(task.schedule, ScheduledTaskSchedule::Webhook(_)) {
            return Err(TaskError::of(
                task_id,
                "Only webhook tasks have a URL token.",
            ));
        }
        let token = verify::new_token(self.0.ports.random.as_ref());
        let stamp = self.now().format_iso();
        let (id, created_at) = (task_id.to_owned(), task.created_at.clone());
        let updated = self
            .0
            .ports
            .store
            .get()
            .write(move |tx| {
                // Matching the creation time keeps a rotation off a task made
                // again under the same id since it was read.
                let updated: Option<Written> = tx.first(
                    "UPDATE scheduled_tasks SET webhook_token = ?1, updated_at = ?2
                     WHERE task_id = ?3 AND created_at = ?4 RETURNING task_id",
                    params![token, stamp, id, created_at],
                )?;
                Ok::<_, Failure>(updated.is_some())
            })
            .await
            .map_err(|error| error.told(Some(task_id), "Could not rotate webhook token."))?;
        if !updated {
            return Err(TaskError::of(
                task_id,
                "Schedule task was deleted or replaced.",
            ));
        }
        self.notify();
        match self.find(task_id).await? {
            Some(task) => Ok(self.with_url(task).await),
            None => Err(TaskError::not_found(task_id)),
        }
    }

    /// The requests a task's URL received, newest first.
    pub async fn webhook_deliveries(
        &self,
        task_id: &str,
        any_outcome: bool,
    ) -> Result<Vec<ScheduledTaskWebhookDeliverySummary>, TaskError> {
        let id = task_id.to_owned();
        self.0
            .ports
            .store
            .get()
            .read(move |conn| log::list(conn, &id, any_outcome))
            .await
            .map_err(|error| error.told(Some(task_id), "Could not list webhook deliveries."))
    }

    /// One request with its headers, body and rendered prompt.
    pub async fn webhook_delivery(
        &self,
        task_id: &str,
        delivery_id: &str,
        any_outcome: bool,
    ) -> Result<ScheduledTaskWebhookDelivery, TaskError> {
        let (id, delivery) = (task_id.to_owned(), delivery_id.to_owned());
        self.0
            .ports
            .store
            .get()
            .read(move |conn| log::get(conn, &id, &delivery, any_outcome))
            .await
            .map_err(|error| error.told(Some(task_id), "Could not load webhook delivery."))
    }

    /// Moves the tasks of these threads to the project they now belong to
    /// (`moveThreadTasks`).
    pub async fn move_thread_tasks(
        &self,
        thread_ids: &[ThreadId],
        project_id: &ProjectId,
    ) -> Result<(), TaskError> {
        if thread_ids.is_empty() {
            return Ok(());
        }
        let threads: Vec<String> = thread_ids.iter().map(ToString::to_string).collect();
        let project = project_id.to_string();
        let moved = self
            .0
            .ports
            .store
            .get()
            .write(move |tx| {
                let threads: Vec<&str> = threads.iter().map(String::as_str).collect();
                Ok::<_, Failure>(rows::move_to_project(tx, &threads, &project)?)
            })
            .await
            .map_err(|error| error.told(None, "Could not move the thread's schedule tasks."))?;
        if moved > 0 {
            self.notify();
        }
        Ok(())
    }

    /// Removes the tasks bound to a deleted thread (`deleteForThread`). The
    /// binding is read now: a task may have been unbound or moved since the
    /// thread was deleted.
    pub async fn delete_for_thread(&self, thread_id: &ThreadId) -> Result<(), TaskError> {
        let id = thread_id.to_string();
        let removed = self
            .0
            .ports
            .store
            .get()
            .write(move |tx| Ok::<_, Failure>(rows::delete_for_thread(tx, &id)?))
            .await
            .map_err(|error| error.told(None, "Could not delete thread's schedule tasks."))?;
        for task_id in &removed {
            self.limits().forget(task_id);
        }
        if !removed.is_empty() {
            self.notify();
        }
        Ok(())
    }
}

/// The write of a save (`saveTaskInTx`). `input.thread_id` is the destination
/// still to apply.
#[allow(clippy::too_many_arguments)]
fn save_in(
    conn: &talia_store::rusqlite::Connection,
    id: &str,
    input: &ScheduledTaskUpsertInput,
    initial: Option<&ScheduledTask>,
    denial: Option<String>,
    mut webhook: Webhook,
    now: DateTimeUtc,
    zone: &Zone,
) -> Result<ScheduledTask, Failure> {
    let existing = rows::find(conn, id)?;
    let require_existing = input.require_existing.flatten() == Some(true);
    if require_existing && existing.is_none() {
        return Err(TaskError::not_found(id).into());
    }
    // Deleted since its token and secret were read: they went with it.
    if existing.is_none()
        && let Some(fresh) = webhook.fresh_token.take()
    {
        if webhook.kept_secret {
            return Err(TaskError::of(id, NEEDS_SECRET).into());
        }
        webhook.token = Some(fresh);
    }
    // A concurrent pause, or the disabling of a task whose thread left, is
    // kept by an edit that does not mean to change it.
    let enabled = match &existing {
        Some(existing) if initial.map(|task| task.enabled) == Some(input.enabled) => {
            existing.enabled
        }
        _ => input.enabled,
    };
    let previous = existing.as_ref().or(initial);
    let asked = input.thread_id.clone().flatten();
    let stored_mode = previous.map_or(ScheduledTaskThreadMode::NewThread, rows::thread_mode);
    // Clients that predate thread modes send none. Binding a thread to a
    // new-thread task continues it.
    let thread_mode = input.thread_mode.flatten().unwrap_or({
        if stored_mode == ScheduledTaskThreadMode::NewThread && asked.is_some() {
            ScheduledTaskThreadMode::Continue
        } else {
            stored_mode
        }
    });
    let unbind = input.unbind_thread.flatten() == Some(true);
    let kept_thread = asked.or_else(|| {
        if unbind {
            None
        } else {
            existing.as_ref().and_then(|task| task.thread_id.clone())
        }
    });
    // A bound thread belongs to its project, so moving the task leaves it.
    let moved_off = existing
        .as_ref()
        .is_some_and(|task| task.project_id != input.project_id && kept_thread == task.thread_id);
    let thread_id = if thread_mode == ScheduledTaskThreadMode::NewThread || moved_off {
        None
    } else {
        kept_thread
    };
    // Refused on save and not when it runs. A disabled task can be saved, so
    // that one above the ceiling can be turned off. A task bound to a thread
    // runs in that thread's mode, which the orchestrator checks.
    if enabled
        && thread_id.is_none()
        && let Some(denial) = denial
    {
        return Err(TaskError::of(id, denial).into());
    }
    let schedule = stored_schedule(&input.schedule, existing.as_ref(), zone, id)?;
    let unchanged = existing.as_ref().filter(|task| {
        task.enabled == enabled && is_same_schedule(&task.schedule, &schedule, zone)
    });
    if unchanged.is_none() {
        require_future_once(enabled, &schedule, now, id, zone)?;
    }
    let gate_script = match &input.gate_script {
        None => existing
            .as_ref()
            .and_then(|task| task.gate_script.clone())
            .flatten(),
        Some(script) => script.clone(),
    };
    let stamp = now.format_iso();
    let task = ScheduledTask {
        id: id.try_into().map_err(|_| TaskError::not_found(id))?,
        title: input.title.clone(),
        prompt: input.prompt.clone(),
        enabled,
        project_id: input.project_id.clone(),
        thread_id: thread_id.clone(),
        thread_mode: Some(Some(thread_mode)),
        // Omitted keeps the stored mode, for clients that predate it.
        send_mode: input
            .send_mode
            .flatten()
            .or_else(|| existing.as_ref().map(|task| task.send_mode))
            .unwrap_or(ScheduledTaskSendMode::Queue),
        workspace_strategy: input.workspace_strategy.clone(),
        model_selection: input.model_selection.clone(),
        runtime_mode: input.runtime_mode,
        interaction_mode: input.interaction_mode,
        created_by: previous
            .map(|task| task.created_by)
            .or(input.created_by.flatten())
            .unwrap_or(OrchestrationV2Actor::User),
        creation_source: input
            .creation_source
            .flatten()
            .unwrap_or(OrchestrationV2CreationSource::Web),
        created_at: existing
            .as_ref()
            .map_or_else(|| stamp.clone(), |task| task.created_at.clone()),
        updated_at: stamp.clone(),
        next_run_at: match unchanged {
            Some(task) => task.next_run_at.clone(),
            None => next_run_at(enabled, &schedule, now, None, zone),
        },
        last_run_at: existing.as_ref().and_then(|task| task.last_run_at.clone()),
        last_run_status: existing
            .as_ref()
            .map_or(ScheduledTaskRunStatus::Never, |task| task.last_run_status),
        last_run_error: existing
            .as_ref()
            .and_then(|task| task.last_run_error.clone()),
        last_run_queued: None,
        last_run_in_progress: None,
        run_count: existing.as_ref().map_or(0, |task| task.run_count),
        gate_script: gate_script.map(Some),
        webhook: None,
        blocked_by_policy: None,
        schedule,
    };
    let kept = Kept {
        send_mode: input
            .send_mode
            .flatten()
            .map(|mode| rows::word(&mode))
            .transpose()?,
        schedule_json: unchanged
            .map(|task| rows::json(&task.schedule))
            .transpose()?,
        unbound_thread: (thread_id.is_none() && unbind)
            .then(|| existing.as_ref().and_then(|task| task.thread_id.as_ref()))
            .flatten()
            .map(|id| id.as_str()),
        webhook,
    };
    if !rows::save(conn, &task, require_existing, &kept)? {
        return Err(TaskError::not_found(id).into());
    }
    Ok(rows::find(conn, id)?.unwrap_or(task))
}

/// The schedule as it is stored: a one-time task's time in UTC, and a
/// webhook's without its secret. A save that leaves out the dedupe or the
/// filters keeps them, for clients that predate them.
fn stored_schedule(
    asked: &ScheduledTaskUpsertSchedule,
    existing: Option<&ScheduledTask>,
    zone: &Zone,
    id: &str,
) -> Result<ScheduledTaskSchedule, TaskError> {
    let invalid = || TaskError::of(id, "Could not save schedule task.");
    let mut value = serde_json::to_value(asked).map_err(|_| invalid())?;
    if let ScheduledTaskUpsertSchedule::ScheduledTaskScheduleOnce(once) = asked {
        let at = DateTimeUtc::parse_in(&once.run_at, zone).ok_or_else(invalid)?;
        value["runAt"] = at.format_iso().into();
    }
    if let ScheduledTaskUpsertSchedule::Webhook(_) = asked {
        let kept = match existing.map(|task| &task.schedule) {
            Some(schedule @ ScheduledTaskSchedule::Webhook(_)) => {
                serde_json::to_value(schedule).map_err(|_| invalid())?
            }
            _ => Value::Null,
        };
        let mut stored = Map::new();
        stored.insert("type".into(), "webhook".into());
        let signature = match &value["signature"] {
            Value::Object(signature) => {
                let header = signature.get("header").and_then(Value::as_str);
                json!({
                    "header": header.unwrap_or_default().to_lowercase(),
                    "encoding": signature.get("encoding"),
                    "prefix": signature.get("prefix"),
                })
            }
            _ => Value::Null,
        };
        stored.insert("signature".into(), signature);
        let age = value.get("maxDeliveryAgeMinutes").cloned();
        stored.insert("maxDeliveryAgeMinutes".into(), age.unwrap_or(Value::Null));
        if let Some(dedupe) = value.get("dedupe").or_else(|| kept.get("dedupe")) {
            stored.insert("dedupe".into(), dedupe.clone());
        }
        if let Some(filters) = value.get("filters").or_else(|| kept.get("filters"))
            && filters.as_array().is_some_and(|list| !list.is_empty())
        {
            stored.insert("filters".into(), filters.clone());
        }
        value = stored.into();
    }
    serde_json::from_value(value).map_err(|_| invalid())
}

/// A run under way; dropping it frees the task.
pub(crate) struct Reservation {
    schedules: Schedules,
    task_id: String,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        locked(&self.schedules.0.busy).remove(&self.task_id);
    }
}
