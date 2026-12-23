//! When the sweeps run (`ThreadSettlementService.ts`, `start` and
//! `processEvent`): every minute, when a setting of settlement changes, after a
//! merge, and for one thread when something happens that can have ended what
//! held it open.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use regex::Regex;
use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2AppThreadSettledOverride as Settled, OrchestrationV2ProviderSessionStatus,
    OrchestrationV2SubagentOrigin,
};
use talia_kernel::{
    Cause, Dispatcher, Env, EventFilter, EventSink, FirstSweep, ImportedWork, ProjectFolders,
    Reactor, Reads, SettingsReader, SettleScripts, SettlementPullRequests, TerminalActivity,
    ThreadShells, Write, cause,
};
use talia_model::{
    Event, EventBody, EventDraft, RunStatus, StoredEvent, Subagent, ThreadId, TurnItem,
};
use talia_rules::{TurnItemFields, WorkStatus};
use talia_store::Store;
use tokio::sync::{Notify, Semaphore, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::foreground::Foreground;
use crate::rules;
use crate::scripts::Scripts;
use crate::sweep::{Ports, Sweeper};

const INTERVAL: Duration = Duration::from_secs(60);
const THREAD_SWEEPS: usize = 8;

/// The commands of the forges' tools that close or merge a pull request
/// (`changeRequestCloseCommand` of each source control definition).
static CLOSES_A_PULL_REQUEST: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?-u:\b)gh\s+(?:pr\s+(?:merge|close)|stack\s+merge)(?-u:\b)",
        r"|(?-u:\b)(?:tea\s+(?:pr|pulls?)|(?:fj|gt)\s+pr)\s+(?:merge|m|close)(?-u:\b)",
        r"|(?-u:\b)glab\s+mr\s+(?:merge|accept|close)(?-u:\b)",
        r"|(?-u:\b)src\s+pr\s+(?:merge|close)(?-u:\b)",
        r#"|(?-u:\b)az\s+repos\s+pr\s+update(?-u:\b)[^;&|]*--status[\s=]+["']?(?:completed|abandoned)(?-u:\b)"#,
        r"|(?-u:\b)origin\s+pr\s+(?:merge|close)(?-u:\b)",
        r"|(?-u:\b)cafe\s+(?:pr|stack)\s+(?:merge|close)(?-u:\b)",
    ))
    .ok()
});

/// `isChangeRequestCloseCommand`: whether a command closes or merges a pull
/// request.
#[must_use]
pub fn closes_a_pull_request(command: &str) -> bool {
    CLOSES_A_PULL_REQUEST
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(command))
}

/// The services settlement is built from, resolved once every feature has
/// registered.
#[derive(Clone)]
pub struct Services {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub settings: Need<dyn SettingsReader>,
    pub projects: Want<dyn ProjectFolders>,
    pub terminals: Want<dyn TerminalActivity>,
    pub shells: Want<dyn ThreadShells>,
    pub pull_requests: Want<dyn SettlementPullRequests>,
    /// Without it no settle script runs.
    pub scripts: Want<dyn SettleScripts>,
    pub imported: Want<dyn ImportedWork>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThreadSweep {
    Queued,
    Running,
    /// Something happened while it ran.
    Again,
}

struct Inner {
    services: Services,
    sweeper: OnceLock<Sweeper>,
    started: AtomicBool,
    full_wanted: Notify,
    full_pending: AtomicBool,
    full_busy: watch::Sender<usize>,
    /// Cancelled once the first sweep of every thread is over.
    first_sweep: CancellationToken,
    threads: Mutex<HashMap<ThreadId, ThreadSweep>>,
    other_busy: watch::Sender<usize>,
    slots: Semaphore,
    foreground: Mutex<Foreground>,
    scripts: Scripts,
    stopping: CancellationToken,
    tasks: TaskTracker,
}

/// Automatic settlement of one server.
#[derive(Clone)]
pub struct Settlement(Arc<Inner>);

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Settlement {
    #[must_use]
    pub fn new(services: Services) -> Self {
        Self(Arc::new(Inner {
            services,
            sweeper: OnceLock::new(),
            started: AtomicBool::new(false),
            full_wanted: Notify::new(),
            full_pending: AtomicBool::new(false),
            full_busy: watch::Sender::new(0),
            first_sweep: CancellationToken::new(),
            threads: Mutex::default(),
            other_busy: watch::Sender::new(0),
            slots: Semaphore::new(THREAD_SWEEPS),
            foreground: Mutex::default(),
            scripts: Scripts::default(),
            stopping: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }))
    }

    fn sweeper(&self) -> &Sweeper {
        self.0.sweeper.get_or_init(|| {
            let services = &self.0.services;
            Sweeper::new(Ports {
                store: services.store.get().as_ref().clone(),
                dispatcher: Arc::clone(services.dispatcher.get()),
                env: services.env.get().as_ref().clone(),
                settings: Arc::clone(services.settings.get()),
                projects: services.projects.get().cloned(),
                terminals: services.terminals.get().cloned(),
                shells: services.shells.get().cloned(),
                pull_requests: services.pull_requests.get().cloned(),
            })
        })
    }

    pub(crate) fn services(&self) -> &Services {
        &self.0.services
    }

    pub(crate) fn scripts(&self) -> &Scripts {
        &self.0.scripts
    }

    pub(crate) fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let stopping = self.0.stopping.clone();
        self.0.tasks.spawn(async move {
            stopping.run_until_cancelled_owned(work).await;
        });
    }

    /// Sweeps every thread once now and every minute after, and follows the
    /// settings and the pull requests.
    pub fn start(&self) {
        self.0.started.store(true, Ordering::Release);
        let settings = Arc::clone(self.0.services.settings.get());
        let mut changes = settings.changes();
        let mut key = rules::settings_key(&settings.current());

        let service = self.clone();
        self.spawn(async move { service.run_unstarted().await });
        let service = self.clone();
        self.spawn(async move {
            loop {
                service.0.full_wanted.notified().await;
                service.0.full_pending.store(false, Ordering::Release);
                service.sweeper().sweep(None, None).await;
                service.0.first_sweep.cancel();
                service.0.full_busy.send_modify(|busy| *busy -= 1);
            }
        });
        let service = self.clone();
        self.spawn(async move {
            let clock = Arc::clone(&service.0.services.env.get().clock);
            loop {
                service.request_full();
                idle(&service.0.full_busy).await;
                clock.sleep(INTERVAL).await;
            }
        });
        let service = self.clone();
        self.spawn(async move {
            while changes.next().await.is_some() {
                let changed = rules::settings_key(&settings.current());
                if changed != key {
                    key = changed;
                    service.request_full();
                }
            }
        });
        if let Some(pull_requests) = self.0.services.pull_requests.get() {
            let mut merges = pull_requests.merges();
            let service = self.clone();
            self.spawn(async move {
                while let Some(merge) = merges.next().await {
                    service.0.other_busy.send_modify(|busy| *busy += 1);
                    service.sweeper().sweep(Some(&merge), None).await;
                    service.0.other_busy.send_modify(|busy| *busy -= 1);
                }
            });
            let mut refreshes = pull_requests.refreshes();
            let service = self.clone();
            self.spawn(async move {
                while refreshes.next().await.is_some() {
                    service.sweeper().pause_quiet_reads();
                }
            });
        }
    }

    pub async fn stop(&self) {
        self.0.stopping.cancel();
        self.0.tasks.close();
        self.0.tasks.wait().await;
    }

    /// Waits until no sweep is asked for or running.
    pub async fn drain(&self) {
        idle(&self.0.full_busy).await;
        idle(&self.0.other_busy).await;
    }

    /// Asks for a sweep of every thread; asking again before it starts adds
    /// nothing.
    fn request_full(&self) {
        if !self.0.full_pending.swap(true, Ordering::AcqRel) {
            self.0.full_busy.send_modify(|busy| *busy += 1);
            self.0.full_wanted.notify_one();
        }
    }

    /// Asks for a sweep of one thread. One runs at a time per thread, so what
    /// happens during it adds one more pass.
    fn request_thread(&self, thread: &ThreadId) {
        {
            let mut threads = lock(&self.0.threads);
            match threads.get_mut(thread) {
                Some(state) => {
                    if *state == ThreadSweep::Running {
                        *state = ThreadSweep::Again;
                    }
                    return;
                }
                None => threads.insert(thread.clone(), ThreadSweep::Queued),
            };
        }
        self.0.other_busy.send_modify(|busy| *busy += 1);
        let service = self.clone();
        let thread = thread.clone();
        self.spawn(async move {
            loop {
                // Never closed, so this only waits.
                let Ok(_slot) = service.0.slots.acquire().await else {
                    break;
                };
                lock(&service.0.threads).insert(thread.clone(), ThreadSweep::Running);
                service.sweeper().sweep(None, Some(&thread)).await;
                let mut threads = lock(&service.0.threads);
                if threads.get(&thread) != Some(&ThreadSweep::Again) {
                    threads.remove(&thread);
                    break;
                }
            }
            service.0.other_busy.send_modify(|busy| *busy -= 1);
        });
    }

    /// What one committed event asks of settlement.
    fn follow(&self, event: &Event) {
        let foreground = lock(&self.0.foreground).follow(event);
        if !self.0.started.load(Ordering::Acquire) {
            return;
        }
        let thread = &event.thread_id;
        match &event.body {
            EventBody::ThreadSettled(_) => {
                let (service, thread) = (self.clone(), thread.clone());
                self.spawn(async move {
                    if let Err(error) = service.clean_up_settled(&thread).await {
                        tracing::warn!(%thread, %error, "cleaning up a settled thread failed");
                    }
                    service.retry_held_settle_scripts();
                    service.request_full();
                });
            }
            EventBody::ThreadArchived(_) | EventBody::ThreadDeleted(_) => {
                self.retry_held_settle_scripts();
                self.request_full();
            }
            EventBody::ThreadMetadataUpdated(_) => self.retry_held_settle_scripts(),
            EventBody::ThreadPullRequestLinkUpdated(_)
            | EventBody::ThreadPullRequestSynced(_)
            | EventBody::ThreadIssueSynced(_)
            | EventBody::ProviderSessionDetached(_)
            | EventBody::RunBackgroundWorkCancelled(_) => self.request_thread(thread),
            // Only when the work can have ended: progress settles nothing.
            EventBody::SubagentUpdated(subagent) => {
                if !subagent.status.is_work_active() {
                    self.request_thread(thread);
                }
            }
            EventBody::ProviderThreadUpdated(provider_thread) => {
                if !talia_rules::background_work_holds_completion(
                    &provider_thread.pending_background_tasks,
                ) {
                    self.request_thread(thread);
                }
            }
            EventBody::TurnItemUpdated(item) => {
                if let TurnItem::CommandExecution(command) = item.as_ref()
                    && !item.status().is_work_active()
                    && closes_a_pull_request(&command.input)
                {
                    self.sweeper().shell_closed(thread.clone());
                }
                if !foreground && talia_rules::turn_item_update_can_end_background_work(item) {
                    self.request_thread(thread);
                }
            }
            EventBody::ProviderSessionUpdated(session) => {
                if !matches!(
                    session.status,
                    OrchestrationV2ProviderSessionStatus::Starting
                        | OrchestrationV2ProviderSessionStatus::Running
                ) {
                    self.request_thread(thread);
                }
            }
            EventBody::RunUpdated(run) => {
                if run.status == RunStatus::Completed {
                    self.sweeper().run_completed(thread.clone(), run.id.clone());
                }
                if matches!(
                    run.status,
                    RunStatus::Completed
                        | RunStatus::Interrupted
                        | RunStatus::Failed
                        | RunStatus::Cancelled
                        | RunStatus::RolledBack
                ) {
                    self.request_thread(thread);
                }
            }
            _ => {}
        }
    }

    /// A provider's own subagent has no runs, so the unsettle at the start of
    /// a run never reaches its thread when the parent resumes the task
    /// (`ProviderEventIngestor.unsettleResumedSubagentThread`).
    async fn unsettle_resumed(&self, subagent: &Subagent) -> Result<(), Cause> {
        let (Some(child), Some(started_at)) = (&subagent.child_thread_id, subagent.started_at)
        else {
            return Ok(());
        };
        if subagent.origin != OrchestrationV2SubagentOrigin::ProviderNative
            || !subagent.status.is_work_active()
        {
            return Ok(());
        }
        let services = &self.0.services;
        let reads = services.reads.get();
        // Settled after the work started means the user settled it mid-task.
        let settled_before = async || -> Result<_, Cause> {
            let thread = reads.find_thread(child).await.map_err(cause)?;
            Ok(thread.filter(|thread| {
                thread.settled_override == Some(Settled::Settled)
                    && thread.settled_at.is_some_and(|at| at <= started_at)
            }))
        };
        if settled_before().await?.is_none() {
            return Ok(());
        }
        let _lock = services.dispatcher.get().lock_thread(child).await;
        let Some(mut thread) = settled_before().await? else {
            return Ok(());
        };
        let env = services.env.get();
        let now = env.now();
        thread.settled_override = None;
        thread.settled_at = None;
        thread.unsettled_at = Some(Some(now));
        thread.updated_at = now;
        let draft = EventDraft::new(
            child.clone(),
            now,
            EventBody::ThreadUnsettled(Box::new(thread)),
        );
        let write = Write {
            events: vec![draft.with_id(env.event_id())],
            ..Write::default()
        };
        services.sink.get().write(write).await.map_err(cause)?;
        Ok(())
    }
}

#[async_trait]
impl FirstSweep for Settlement {
    async fn swept(&self) {
        self.0.first_sweep.cancelled().await;
    }
}

async fn idle(busy: &watch::Sender<usize>) {
    // The sender is alive for as long as it is borrowed here.
    let _ = busy.subscribe().wait_for(|busy| *busy == 0).await;
}

#[async_trait]
impl Reactor for Settlement {
    fn name(&self) -> &'static str {
        "settlement"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::WithTurnItems
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        matches!(
            event.event.body,
            EventBody::RunCreated(_)
                | EventBody::RunUpdated(_)
                | EventBody::ThreadSettled(_)
                | EventBody::ThreadArchived(_)
                | EventBody::ThreadDeleted(_)
                | EventBody::ThreadMetadataUpdated(_)
                | EventBody::ThreadPullRequestLinkUpdated(_)
                | EventBody::ThreadPullRequestSynced(_)
                | EventBody::ThreadIssueSynced(_)
                | EventBody::ProviderSessionDetached(_)
                | EventBody::ProviderSessionUpdated(_)
                | EventBody::RunBackgroundWorkCancelled(_)
                | EventBody::SubagentUpdated(_)
                | EventBody::ProviderThreadUpdated(_)
                | EventBody::TurnItemUpdated(_)
        )
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        if let EventBody::SubagentUpdated(subagent) = &event.event.body {
            self.unsettle_resumed(subagent).await?;
        }
        self.follow(&event.event);
        Ok(())
    }
}
