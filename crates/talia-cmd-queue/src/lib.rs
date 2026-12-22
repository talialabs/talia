//! The queue of a thread: the next message starts when a run ends
//! (`Orchestrator.ts:2670-3942`, `20033-20146`).
//!
//! [`Queue`] is the kernel's `QueueControl`. The engine asks it to start the
//! next run around commands that move the queue, and its reactor asks when a
//! run ends. What is left out is in `docs/design/as-built/talia-cmd-queue.md`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use talia_app::{Feature, Need, Registry, Want};
use talia_kernel::{
    Decide, DelegationHooks, DispatchError, Dispatcher, Env, EventSink, OrchestrationRegistry,
    Outbox, PolicyResolver, QueueControl, Reads, Sessions, SettingsReader, StartNext, ThreadGuard,
};
use talia_model::*;
use talia_provider::AdapterCatalog;
use tokio_util::sync::CancellationToken;

mod commit;
mod common;
mod ended;
mod fail;
mod start;
mod switch;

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
    /// Ends what still waits. The next server starts the queues again.
    stopping: CancellationToken,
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
            stopping: CancellationToken::new(),
        }))
    }

    /// Nothing starts by itself any more.
    pub fn stop(&self) {
        self.0.stopping.cancel();
    }

    /// Work that waits for an effect to end, until the server stops.
    fn wait(&self, work: impl Future<Output = ()> + Send + 'static) {
        let stopping = self.0.stopping.clone();
        tokio::spawn(async move {
            tokio::select! {
                biased;
                () = stopping.cancelled() => {}
                () = work => {}
            }
        });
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
}

#[async_trait]
impl QueueControl for Queue {
    /// Nothing steers a running turn yet, so no message is left unread.
    async fn requeue_unread_steers(
        &self,
        _cx: &mut Decide<'_>,
        _command: &Command,
        _run_id: &RunId,
    ) -> Result<(), DispatchError> {
        Ok(())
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
        });
        app.reactor(Arc::new(queue.clone()));
        app.on_stop({
            let queue = queue.clone();
            move || {
                queue.stop();
                async { Ok(()) }
            }
        });
        app.provides::<dyn QueueControl>(Arc::new(queue));
    }
}
