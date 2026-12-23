//! Waiting for a slot, and the task that hands them out.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use talia_kernel::{
    Admission, DelegateLaunches, DelegatedLaunch, LaunchError, LaunchSlot, LimitReport, QuotaBlock,
    StoredLimit,
};
use talia_model::RunAttemptId;
use talia_prims::Clock;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::signal::Signal;
use crate::state::{Ask, JobId, State};
use crate::usage::Instance;

/// The longest sleep before the dispatcher looks again.
const LONGEST_MS: f64 = 86_400_000.0;

/// The configured instances with their logins and limits.
pub trait Instances: Send + Sync {
    fn current(&self) -> Vec<Instance>;
    /// Tells each time something about them may have changed.
    fn changes(&self) -> BoxStream<'static, ()>;
}

/// The clock and the instances, which are there once the server has started.
pub trait Around: Send + Sync {
    fn clock(&self) -> Arc<dyn Clock>;
    fn instances(&self) -> Arc<dyn Instances>;
}

struct Shared {
    around: Box<dyn Around>,
    state: Mutex<State>,
    wake: Notify,
}

impl Shared {
    /// Never held across an `await`, nor while the instances are read.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> f64 {
        self.around.clock().now_millis() as f64
    }

    fn instances(&self) -> Vec<Instance> {
        self.around.instances().current()
    }

    fn wake_if(&self, changed: bool) {
        if changed {
            self.wake.notify_one();
        }
    }
}

/// [`DelegateLaunches`]
pub struct Launches(Arc<Shared>);

impl Launches {
    pub fn new(around: impl Around + 'static) -> Self {
        Self(Arc::new(Shared {
            around: Box::new(around),
            state: Mutex::default(),
            wake: Notify::new(),
        }))
    }

    /// Hands out slots until the server stops.
    pub fn run(&self, stop: CancellationToken) -> impl Future<Output = ()> + Send + use<> {
        let shared = Arc::clone(&self.0);
        async move {
            let mut changes = shared.around.instances().changes().fuse();
            let work = async {
                loop {
                    let now = shared.now();
                    let deadline = shared.state().dispatch(now);
                    let millis = (deadline - now).clamp(1.0, LONGEST_MS);
                    let clock = shared.around.clock();
                    let sleep = async {
                        if deadline.is_infinite() {
                            std::future::pending::<()>().await;
                        }
                        clock.sleep(Duration::from_millis(millis as u64)).await;
                    };
                    tokio::select! {
                        () = shared.wake.notified() => {}
                        Some(()) = changes.next() => {
                            // Every burst of changes ends in one reading.
                            let instances = shared.instances();
                            let now = shared.now();
                            shared.state().instances_changed(&instances, now);
                        }
                        () = sleep => {}
                    }
                }
            };
            stop.run_until_cancelled(work).await;
        }
    }
}

/// A place in the queue, then a slot. Dropping it gives either back.
struct Place {
    shared: Arc<Shared>,
    id: JobId,
    slot: LaunchSlot,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.shared.state().leave(self.id);
        self.shared.wake.notify_one();
    }
}

impl Place {
    async fn wait(&self, ready: Arc<Notify>) -> Result<(), LaunchError> {
        self.set_waiting(true).await?;
        (self.slot.release)();
        self.shared.wake.notify_one();
        ready.notified().await;
        self.set_waiting(false).await
    }

    async fn set_waiting(&self, waiting: bool) -> Result<(), LaunchError> {
        let Some(resend) = &self.slot.resend else {
            return Ok(());
        };
        match resend.set_waiting(waiting).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(LaunchError::NotOurs),
            Err(cause) => Err(LaunchError::Failed { cause }),
        }
    }
}

#[async_trait]
impl Admission for Place {
    async fn valid(&self) -> bool {
        let instances = self.shared.instances();
        let now = self.shared.now();
        let (valid, changed) = self.shared.state().begin(self.id, &instances, now);
        self.shared.wake_if(changed);
        valid
    }

    async fn retry(&self) -> Result<(), LaunchError> {
        let instances = self.shared.instances();
        let ready = self.shared.state().enqueue_again(self.id, &instances);
        match ready {
            Some(ready) => self.wait(ready).await,
            None => Ok(()),
        }
    }
}

#[async_trait]
impl DelegateLaunches for Launches {
    async fn acquire(&self, launch: DelegatedLaunch) -> Result<Box<dyn Admission>, LaunchError> {
        let shared = Arc::clone(&self.0);
        let instances = shared.instances();
        let ask = Ask {
            instance: launch.instance,
            model: launch.model,
            parent: launch.parent,
            attempt: launch.attempt,
            checkout: launch.checkout,
            capacity: launch.slot.capacity,
        };
        let (id, ready) = shared.state().enqueue(ask, &instances);
        let place = Place {
            shared,
            id,
            slot: launch.slot,
        };
        place.wait(ready).await?;
        Ok(Box::new(place))
    }

    async fn accepted(&self, attempt: &RunAttemptId) {
        let now = self.0.now();
        let changed = self.0.state().accepted(attempt, now);
        self.0.wake_if(changed);
    }

    async fn finish(&self, attempt: &RunAttemptId, succeeded: bool) {
        let now = self.0.now();
        let changed = self.0.state().finish(attempt, succeeded, now);
        self.0.wake_if(changed);
    }

    async fn observe(&self, report: LimitReport<'_>) {
        self.signal(&Signal::reported(&report));
    }

    async fn restore(&self, limit: StoredLimit) {
        self.signal(&Signal::restored(&limit));
    }

    async fn quota_blocks(&self) -> Vec<QuotaBlock> {
        let instances = self.0.instances();
        let now = self.0.now();
        self.0.state().quota_blocks(&instances, now)
    }
}

impl Launches {
    fn signal(&self, signal: &Signal<'_>) {
        if signal.timing.is_none() {
            return;
        }
        let instances = self.0.instances();
        let now = self.0.now();
        let changed = self.0.state().observe(signal, &instances, now);
        self.0.wake_if(changed);
    }
}
