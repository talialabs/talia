//! The queue of a thread: the next message starts when a run ends
//! (`Orchestrator.ts:2670-3942`, `20033-20146`).
//!
//! [`Queue`] is the kernel's `QueueControl`. The engine asks it to start the
//! next run around commands that move the queue, and its reactor asks when a
//! run ends. What is left out is in `docs/design/as-built/talia-cmd-queue.md`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use talia_app::{Feature, Need, Phase, Registry, Want};
use talia_kernel::{
    ContextHandoffs, DelegationHooks, DispatchError, Dispatcher, Env, EventSink,
    OrchestrationRegistry, Outbox, PolicyResolver, QueueControl, Reads, Sessions, SettingsReader,
    StartNext, ThreadGuard,
};
use talia_model::*;
use talia_provider::AdapterCatalog;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

mod commit;
mod common;
mod ended;
mod fail;
mod parked;
mod start;
mod unread;

/// What the queue asks other crates for.
#[derive(Clone)]
pub struct Services {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub outbox: Need<dyn Outbox>,
    pub dispatcher: Need<dyn Dispatcher>,
    /// Without it no queued run can start: every run names its agent.
    pub adapters: Want<dyn AdapterCatalog>,
    /// Without it no queued run can start: the run's folder comes from here.
    pub policy: Want<dyn PolicyResolver>,
    /// Live agent processes. Without it no session has background work.
    pub sessions: Want<dyn Sessions>,
    /// Without it every agent is enabled.
    pub settings: Want<dyn SettingsReader>,
    /// Without it no parent waits for a run.
    pub delegation: Want<dyn DelegationHooks>,
    /// Without it no queued run changes the thread's model or agent.
    pub handoffs: Want<dyn ContextHandoffs>,
}

/// A queued run that starts once its thread's rewind is done.
struct RewindStart {
    run_id: RunId,
    /// Someone chose this run, so others wait behind it.
    selected: bool,
}

struct Shared {
    services: Services,
    rewinds: Mutex<HashMap<ThreadId, Arc<RewindStart>>>,
    /// Completed runs whose checkpoint capture is being waited for.
    captures: Mutex<HashSet<RunId>>,
    /// What waits for an effect, until the server stops.
    waits: TaskTracker,
    stop: CancellationToken,
}

/// The queue of every thread. Clones share it.
#[derive(Clone)]
pub struct Queue(Arc<Shared>);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Queue {
    pub fn new(services: Services) -> Self {
        Self(Arc::new(Shared {
            services,
            rewinds: Mutex::default(),
            captures: Mutex::default(),
            waits: TaskTracker::new(),
            stop: CancellationToken::new(),
        }))
    }

    fn services(&self) -> &Services {
        &self.0.services
    }

    fn rewinds(&self) -> MutexGuard<'_, HashMap<ThreadId, Arc<RewindStart>>> {
        locked(&self.0.rewinds)
    }

    fn captures(&self) -> MutexGuard<'_, HashSet<RunId>> {
        locked(&self.0.captures)
    }

    /// Work that goes on after the call, until [`Self::stop`].
    fn later(&self, work: impl Future<Output = ()> + Send + 'static) {
        let stop = self.0.stop.clone();
        self.0.waits.spawn(async move {
            stop.run_until_cancelled(work).await;
        });
    }

    /// Ends what waits for an effect, as the end of upstream's scope does. What
    /// is still queued is for the recovery at the next start.
    pub async fn stop(&self) {
        self.0.stop.cancel();
        self.0.waits.close();
        self.0.waits.wait().await;
    }
}

#[async_trait]
impl QueueControl for Queue {
    async fn requeue_all_unread_steers(&self, lock: &ThreadGuard) -> Result<(), DispatchError> {
        self.requeue_unread(lock, None).await
    }

    async fn start_next(&self, lock: &ThreadGuard) -> Result<bool, DispatchError> {
        self.start(lock, start::Options::default()).await
    }

    fn start_after_rewind(&self, thread_id: &ThreadId) -> Option<RunId> {
        let start = self.rewinds().get(thread_id).cloned();
        start.map(|start| start.run_id.clone())
    }

    async fn start_next_with(
        &self,
        lock: &ThreadGuard,
        options: StartNext,
    ) -> Result<bool, DispatchError> {
        let options = start::Options {
            asked: options,
            ..Default::default()
        };
        self.start(lock, options).await
    }
}

pub struct CmdQueue;

impl Feature for CmdQueue {
    fn name(&self) -> &'static str {
        "cmd-queue"
    }

    fn register(&self, app: &mut Registry) {
        let queue = Queue::new(Services {
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            sink: app.needs::<dyn EventSink>(),
            outbox: app.needs::<dyn Outbox>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            adapters: app.wants::<dyn AdapterCatalog>(),
            policy: app.wants::<dyn PolicyResolver>(),
            sessions: app.wants::<dyn Sessions>(),
            settings: app.wants::<dyn SettingsReader>(),
            delegation: app.wants::<dyn DelegationHooks>(),
            handoffs: app.wants::<dyn ContextHandoffs>(),
        });
        app.reactor(Arc::new(queue.clone()));
        app.reactor(Arc::new(parked::ParkedSteers(queue.clone())));
        let waits = queue.clone();
        app.on_stop(move || {
            let waits = waits.clone();
            async move {
                waits.stop().await;
                Ok(())
            }
        });
        // Before the effect workers start: the follow-ups must be queued when a
        // repaired thread's next run is chosen.
        let recovered = queue.clone();
        app.on_start(Phase::RecoverDelegatedTasks, move |_stop| {
            let recovered = recovered.clone();
            async move {
                recovered.recover_unread().await;
                Ok(())
            }
        });
        app.provides::<dyn QueueControl>(Arc::new(queue));
    }
}
