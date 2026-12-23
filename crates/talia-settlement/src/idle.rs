//! `/compact` sent to an idle Claude thread shortly before its prompt cache
//! expires, or right away when its scheduled task fires again after that
//! (`IdleCompactionService.ts`). The timers live in memory, so a restart skips
//! the compactions still waiting. A copy that is being compacted in the
//! background is waited for, and answers this `/compact`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use talia_app::{Need, Want};
use talia_contracts::{
    IdleCompactionMode as Mode, OrchestrationV2CommandMessageDispatch as MessageCommand,
};
use talia_kernel::{
    Cause, Dispatcher, Env, Reactor, Reads, RecordFilter, SettingsReader, ThreadTasks, cause,
};
use talia_model::*;
use talia_provider::BackgroundCompactions;
use talia_rules as rules;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::service::lock;

/// What the worker is built from, resolved once every feature has registered.
#[derive(Clone)]
pub struct IdleServices {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub settings: Need<dyn SettingsReader>,
    /// Without it no scheduled task brings a compaction forward.
    pub tasks: Want<dyn ThreadTasks>,
    pub compactions: Want<BackgroundCompactions>,
}

/// The run whose end started a timer.
#[derive(Clone)]
struct Ended {
    run_id: RunId,
    user_message_id: MessageId,
}

struct Inner {
    services: IdleServices,
    started: AtomicBool,
    /// The timer of each thread, which a newer completed run replaces.
    timers: Mutex<HashMap<ThreadId, (u64, CancellationToken)>>,
    number: AtomicU64,
    stopping: CancellationToken,
    tasks: TaskTracker,
}

/// The idle compaction of one server.
#[derive(Clone)]
pub struct IdleCompaction(Arc<Inner>);

impl IdleCompaction {
    #[must_use]
    pub fn new(services: IdleServices) -> Self {
        Self(Arc::new(Inner {
            services,
            started: AtomicBool::new(false),
            timers: Mutex::default(),
            number: AtomicU64::new(0),
            stopping: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }))
    }

    /// Runs that complete from now on are followed.
    pub fn start(&self) {
        self.0.started.store(true, Ordering::Release);
    }

    pub async fn stop(&self) {
        self.0.stopping.cancel();
        self.0.tasks.close();
        self.0.tasks.wait().await;
    }

    fn follow(&self, thread_id: ThreadId, run: Ended) {
        let number = self.0.number.fetch_add(1, Ordering::Relaxed);
        let replaced = self.0.stopping.child_token();
        let entry = (number, replaced.clone());
        if let Some((_, older)) = lock(&self.0.timers).insert(thread_id.clone(), entry) {
            older.cancel();
        }
        let service = self.clone();
        self.0.tasks.spawn(async move {
            // Only the waits end when the timer is replaced: a command under
            // way is not dropped.
            if let Err(error) = service.compact_when_due(&thread_id, run, &replaced).await {
                tracing::warn!(thread = %thread_id, %error, "idle compaction skipped");
            }
            let mut timers = lock(&service.0.timers);
            if timers
                .get(&thread_id)
                .is_some_and(|(own, _)| *own == number)
            {
                timers.remove(&thread_id);
            }
        });
    }

    async fn compact_when_due(
        &self,
        thread_id: &ThreadId,
        mut run: Ended,
        replaced: &CancellationToken,
    ) -> Result<(), Cause> {
        let services = &self.0.services;
        let reads = services.reads.get();
        // Loops after the wait or a retarget: the thread may have moved on.
        while !replaced.is_cancelled() {
            let settings = services.settings.get().current();
            let Some(thread) = reads.find_thread(thread_id).await.map_err(cause)? else {
                return Ok(());
            };
            let instance = thread.provider_instance_id.as_str();
            let claude = { settings.provider_instances.get(instance) }.map_or_else(
                || instance == "claudeAgent",
                |found| found.driver.as_str() == "claudeAgent",
            );
            let mode = rules::resolve_idle_compaction(&settings, instance);
            let enabled = |thread: &Thread| {
                rules::resolve_project_provider_instance_enabled(
                    &settings,
                    Some(thread.project_id.as_str()),
                    thread.provider_instance_id.as_str(),
                )
            };
            if !claude || mode == Mode::Off || !enabled(&thread) {
                return Ok(());
            }
            // It waits for a run of the task that is under way, which a stop
            // of the server must not.
            let next_run = tokio::select! {
                () = replaced.cancelled() => return Ok(()),
                next = self.next_scheduled_run(thread_id, &run.user_message_id) => next?,
            };
            if mode != Mode::BeforeCacheExpires && next_run.is_none() {
                return Ok(());
            }
            let records = self.records(&thread, &run.run_id).await?;
            let instance = records.thread.provider_instance_id.as_str();
            let mode = rules::resolve_idle_compaction(&settings, instance);
            if mode == Mode::Off
                || (mode != Mode::BeforeCacheExpires && next_run.is_none())
                || !enabled(&records.thread)
            {
                return Ok(());
            }
            let latest = records
                .runs
                .iter()
                .filter(|run| run.status != RunStatus::Cancelled || run.started_at.is_some())
                .max_by_key(|run| run.ordinal);
            // A late update for an earlier run replaced the latest run's
            // timer, so this one takes it over.
            if let Some(latest) = latest
                && latest.status == RunStatus::Completed
                && latest.id != run.run_id
            {
                run = Ended {
                    run_id: latest.id.clone(),
                    user_message_id: latest.user_message_id.clone(),
                };
                continue;
            }
            let env = services.env.get();
            let now = env.clock.now_millis();
            let Some(window) = rules::idle_compaction_window(&records, now) else {
                return Ok(());
            };
            if *window.run_id != run.run_id {
                return Ok(());
            }
            // The next scheduled run would miss the cache, so compact while it
            // is warm.
            let at_once = next_run.is_some_and(|next| next > window.end_ms);
            if !at_once && mode != Mode::BeforeCacheExpires {
                return Ok(());
            }
            if !at_once && now < window.start_ms {
                let wait = Duration::from_millis(u64::try_from(window.start_ms - now).unwrap_or(0));
                tokio::select! {
                    () = replaced.cancelled() => return Ok(()),
                    () = env.clock.sleep(wait) => {}
                }
                continue;
            }
            // Dispatch treats the run as busy until its turn-end capture
            // commits, and that commit reports the run again.
            if latest.is_none_or(|run| run.checkpoint_id.is_none())
                && reads
                    .has_unsettled_capture(thread_id)
                    .await
                    .map_err(cause)?
            {
                return Ok(());
            }
            // A copy still being prepared answers this /compact once ready; a
            // second compaction now would discard it. If it is dropped
            // instead, the next pass sends a plain /compact. The window closes
            // when the cache expires, so a copy that never settles sends
            // nothing.
            if let Some(active) = &records.thread.active_provider_thread_id
                && let Some(compactions) = services.compactions.get()
            {
                let left = u64::try_from(window.end_ms - now).unwrap_or(0);
                let waited = tokio::select! {
                    biased;
                    () = replaced.cancelled() => return Ok(()),
                    waited = compactions.settled(active) => waited,
                    () = env.clock.sleep(Duration::from_millis(left)) => true,
                };
                if waited {
                    continue;
                }
            }
            if replaced.is_cancelled() {
                return Ok(());
            }
            return self.compact(thread_id, &run.run_id).await;
        }
        Ok(())
    }

    /// When the scheduled task that sent this run fires again in the same
    /// session.
    async fn next_scheduled_run(
        &self,
        thread_id: &ThreadId,
        user_message_id: &MessageId,
    ) -> Result<Option<i64>, Cause> {
        let filter = RecordFilter {
            message_ids: Some(vec![user_message_id.clone()]),
            ..Default::default()
        };
        let reads = self.0.services.reads.get();
        let records = reads.thread_records(thread_id, &[RecordField::Messages], filter);
        let records = records.await.map_err(cause)?;
        let task = { records.messages.iter() }
            .find(|message| message.id == *user_message_id)
            .and_then(|message| message.scheduled_task_id.as_ref()?.as_ref());
        match (task, self.0.services.tasks.get()) {
            (Some(task), Some(tasks)) => tasks.next_run_in(task.as_str(), thread_id).await,
            _ => Ok(None),
        }
    }

    /// What the window is computed from.
    async fn records(&self, thread: &Thread, run_id: &RunId) -> Result<ThreadRecords, Cause> {
        use RecordField as Field;
        const FIELDS: &[Field] = &[
            Field::Runs,
            Field::Messages,
            Field::ProviderThreads,
            Field::ProviderTurns,
            Field::RuntimeRequests,
            Field::TurnItems,
            Field::ContextTransfers,
        ];
        // Without an active provider thread there is no session to compact.
        let active: Vec<ProviderThreadId> = { thread.active_provider_thread_id.iter() }
            .cloned()
            .collect();
        // The latest run, the runs that hold background work, and rolled-back
        // runs, whose items are ignored.
        let filter = RecordFilter {
            message_run_ids: Some(vec![run_id.clone()]),
            turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
            run_statuses: Some(vec![
                RunStatus::Preparing,
                RunStatus::Starting,
                RunStatus::Running,
                RunStatus::RolledBack,
            ]),
            include_latest_run: true,
            provider_thread_ids: Some(active.clone()),
            provider_turn_thread_ids: Some(active),
            latest_provider_turn_usage_only: true,
            runtime_request_statuses: Some(vec!["pending"]),
            context_transfer_statuses: Some(vec!["pending"]),
            ..Default::default()
        };
        let reads = self.0.services.reads.get();
        let records = reads.thread_records(&thread.id, FIELDS, filter);
        records.await.map_err(cause)
    }

    async fn compact(&self, thread_id: &ThreadId, run_id: &RunId) -> Result<(), Cause> {
        // One compaction per completed run, even across duplicate events.
        let command = serde_json::from_value::<MessageCommand>(json!({
            "type": "message.dispatch",
            "commandId": format!("server:idle-compact:{thread_id}:{run_id}"),
            "messageId": format!("idle-compact:{thread_id}:{run_id}"),
            "threadId": thread_id,
            "text": rules::IDLE_COMPACTION_TEXT,
            "attachments": [],
            "createdBy": "agent",
            "creationSource": "server",
            "idleCompaction": "beforeCacheExpires",
            "dispatchMode": { "type": "start_immediately" },
        }))
        .map_err(cause)?;
        let command = ClientCommand::MessageDispatch(Box::new(command));
        let dispatcher = self.0.services.dispatcher.get();
        { dispatcher.dispatch(command.into(), Default::default()) }
            .await
            .map(drop)
            .map_err(cause)
    }
}

#[async_trait]
impl Reactor for IdleCompaction {
    fn name(&self) -> &'static str {
        "idle-compaction"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        matches!(&event.event.body, EventBody::RunUpdated(run) if run.status == RunStatus::Completed)
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        if let EventBody::RunUpdated(run) = &event.event.body
            && run.status == RunStatus::Completed
            && self.0.started.load(Ordering::Acquire)
        {
            let ended = Ended {
                run_id: run.id.clone(),
                user_message_id: run.user_message_id.clone(),
            };
            self.follow(event.event.thread_id.clone(), ended);
        }
        Ok(())
    }
}
