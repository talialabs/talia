//! When the sweeps run (`start` in `storageCleanup.ts`): at the start and every
//! hour, when a rule changes, when a thread was deleted, when a session ends
//! that a deleted thread's worktree may have waited for, and when asked.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use serde_json::Value;
use talia_app::{Need, RpcError, RpcRequest, RpcSink, ServerOptions, Streaming, Want};
use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_contracts_rpc::StorageCleanupReportTrigger as Trigger;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    Cause, Dispatcher, Env, ImportedWork, Reactor, Sessions, SettingsReader, TerminalActivity,
    ThreadShells, WorkspaceHolds, WorktreeCleanup,
};
use talia_model::{EventBody, StoredEvent};
use talia_store::Store;
use tokio::sync::{Mutex, Notify, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::rules;
use crate::snapshots::Snapshots;
use crate::sweep::{Ports, sweep};

const INTERVAL: Duration = Duration::from_secs(60 * 60);

/// A thread is deleted before its agent has ended and what goes with it is
/// cleaned up, and no event tells when both are over. So if its worktree still
/// waits, the next looks come soon.
const SOON: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(10),
    Duration::from_secs(60),
];

pub(crate) struct Services {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub options: Need<ServerOptions>,
    pub settings: Need<dyn SettingsReader>,
    pub worktrees: Want<dyn WorktreeCleanup>,
    pub shells: Want<dyn ThreadShells>,
    pub sessions: Want<dyn Sessions>,
    pub terminals: Want<dyn TerminalActivity>,
    pub holds: Want<dyn WorkspaceHolds>,
    pub dispatcher: Want<dyn Dispatcher>,
    pub imported: Want<dyn ImportedWork>,
    pub dry_run: bool,
}

impl Services {
    /// None without the locks that keep a thread as it is.
    fn snapshots(&self) -> Option<Snapshots> {
        let mut settings = GitSettings::new(std::env::vars_os().collect());
        settings.ceiling = Some(self.options.get().base_dir.clone());
        Some(Snapshots {
            store: self.store.get().as_ref().clone(),
            git: GitDriver::new(settings, Arc::clone(&self.env.get().uuids)),
            dispatcher: Arc::clone(self.dispatcher.get()?),
            imported: self.imported.get().cloned(),
        })
    }
}

struct Inner {
    services: Services,
    ports: OnceLock<Arc<Ports>>,
    started: AtomicBool,
    wanted: Notify,
    /// One sweep at a time.
    sweeping: Mutex<()>,
    /// A deleted thread's worktree is still there, or may be.
    waits: AtomicBool,
    latest: watch::Sender<Value>,
    stopping: CancellationToken,
    tasks: TaskTracker,
}

#[derive(Clone)]
pub(crate) struct StorageCleanup(Arc<Inner>);

impl StorageCleanup {
    pub fn new(services: Services) -> Self {
        Self(Arc::new(Inner {
            services,
            ports: OnceLock::new(),
            started: AtomicBool::new(false),
            wanted: Notify::new(),
            sweeping: Mutex::new(()),
            waits: AtomicBool::new(true),
            latest: watch::Sender::new(Value::Null),
            stopping: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }))
    }

    fn ports(&self) -> &Arc<Ports> {
        self.0.ports.get_or_init(|| {
            let services = &self.0.services;
            let options = services.options.get();
            Arc::new(Ports {
                store: services.store.get().as_ref().clone(),
                env: services.env.get().as_ref().clone(),
                settings: Arc::clone(services.settings.get()),
                home: options.base_dir.clone(),
                state: options.state_dir.clone(),
                worktrees: services.worktrees.get().cloned(),
                shells: services.shells.get().cloned(),
                sessions: services.sessions.get().cloned(),
                terminals: services.terminals.get().cloned(),
                holds: services.holds.get().cloned(),
                snapshots: services.snapshots(),
                dispatcher: services.dispatcher.get().cloned(),
                dry_run: services.dry_run,
                sweeps: AtomicU64::new(0),
            })
        })
    }

    /// Stops between two worktrees, never inside one.
    async fn sweep(&self, trigger: Trigger) -> Result<Value, Cause> {
        let _one = self.0.sweeping.lock().await;
        // A thread deleted from here on asks for the next sweep.
        self.0.waits.store(false, Ordering::Release);
        let (report, waits) = sweep(self.ports(), trigger, &self.0.stopping).await;
        if waits {
            self.0.waits.store(true, Ordering::Release);
        }
        let report = serde_json::to_value(report).map_err(talia_kernel::cause)?;
        self.0.latest.send_replace(report.clone());
        Ok(report)
    }

    pub fn start(&self) {
        self.0.started.store(true, Ordering::Release);
        let settings = Arc::clone(self.0.services.settings.get());
        let mut changes = settings.changes();
        let mut key = rules::key(&settings.current());

        let service = self.clone();
        self.0.tasks.spawn(async move {
            let clock = Arc::clone(&service.0.services.env.get().clock);
            let stopping = service.0.stopping.clone();
            let mut soon = [].iter();
            while !stopping.is_cancelled() {
                if let Err(error) = service.sweep(Trigger::Automatic).await {
                    tracing::warn!(%error, "storage cleanup failed");
                }
                let next = soon.next().filter(|_| service.waits_for_deleted());
                tokio::select! {
                    () = stopping.cancelled() => return,
                    () = clock.sleep(*next.unwrap_or(&INTERVAL)) => {}
                    () = service.0.wanted.notified() => soon = SOON.iter(),
                }
            }
        });
        let service = self.clone();
        self.0.tasks.spawn(async move {
            let stopping = service.0.stopping.clone();
            while let Some(Some(())) = stopping.run_until_cancelled(changes.next()).await {
                let changed = rules::key(&settings.current());
                if changed != key {
                    key = changed;
                    service.0.wanted.notify_one();
                }
            }
        });
    }

    /// Whether the end of something could let a deleted thread's worktree go.
    fn waits_for_deleted(&self) -> bool {
        let settings = self.0.services.settings.get().current();
        self.0.waits.load(Ordering::Acquire)
            && rules::any(&settings, |rules| rules.worktree_on_delete)
    }

    pub async fn stop(&self) {
        self.0.stopping.cancel();
        self.0.tasks.close();
        self.0.tasks.wait().await;
    }

    /// `server.runStorageCleanup`. Goes on when the client leaves.
    pub async fn run_now(&self) -> Result<Value, RpcError> {
        let service = self.clone();
        let task = self
            .0
            .tasks
            .spawn(async move { service.sweep(Trigger::Manual).await });
        let died = |error: &dyn std::fmt::Display| RpcError::Die(error.to_string());
        let report = task.await.map_err(|error| died(&error))?;
        report.map_err(|error| died(&error))
    }
}

/// The last report, `null` before the first, then each new one.
#[async_trait]
impl Streaming for StorageCleanup {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let mut reports = self.0.latest.subscribe();
        loop {
            let report = reports.borrow_and_update().clone();
            sink.send(vec![report]).await?;
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                changed = reports.changed() => if changed.is_err() {
                    return Ok(());
                },
            }
        }
    }
}

#[async_trait]
impl Reactor for StorageCleanup {
    fn name(&self) -> &'static str {
        "storage-cleanup"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            EventBody::ThreadDeleted(_) => true,
            EventBody::ProviderSessionUpdated(session) => matches!(
                session.status,
                SessionStatus::Stopped | SessionStatus::Error
            ),
            _ => false,
        }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        if !self.0.started.load(Ordering::Acquire) {
            return Ok(());
        }
        if matches!(event.event.body, EventBody::ThreadDeleted(_)) {
            self.0.waits.store(true, Ordering::Release);
        }
        if self.waits_for_deleted() {
            self.0.wanted.notify_one();
        }
        Ok(())
    }
}
