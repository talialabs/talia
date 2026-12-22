//! Follows the committed events for the reactors (`OrchestratorReactors`).
//!
//! Every reactor has its own subscription. What it wants is queued per thread:
//! one thread's events are handled one after another, threads beside each other.
//! The queues have no limit, as upstream's have none.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use talia_app::Need;
use talia_kernel::{Env, EventSink, Reactor, ReactorList, SinkError, Subscription};
use talia_model::{StoredEvent, ThreadId};
use tokio_util::sync::CancellationToken;

use crate::contained;
use crate::tasks::Tasks;
use crate::text::chain;

/// Before a subscription that broke is opened again.
const REOPEN: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct Reactors {
    pub env: Need<Env>,
    pub sink: Need<dyn EventSink>,
    pub list: Need<ReactorList>,
    pub tasks: Arc<Tasks>,
    /// Where the log stood before recovery, whose events the reactors see too.
    pub from: Arc<OnceLock<i64>>,
}

impl Reactors {
    pub async fn remember_start(&self) -> Result<(), SinkError> {
        let last = self.sink.get().latest_sequence(None).await?;
        self.from.get_or_init(|| last);
        Ok(())
    }

    pub async fn start(&self, stop: &CancellationToken) -> Result<(), SinkError> {
        self.remember_start().await?;
        let from = self.from.get().copied().unwrap_or_default();
        for reactor in &self.list.get().0 {
            let runner = Runner {
                reactor: Arc::clone(reactor),
                services: self.clone(),
                stop: stop.clone(),
                queues: Arc::default(),
            };
            self.tasks.spawn(async move {
                let mut after = from;
                runner.follow(&mut after).await;
            });
        }
        Ok(())
    }
}

/// The events that wait, for the threads that have a task which handles them.
type Queues = Mutex<HashMap<ThreadId, VecDeque<Arc<StoredEvent>>>>;

fn locked(queues: &Queues) -> MutexGuard<'_, HashMap<ThreadId, VecDeque<Arc<StoredEvent>>>> {
    queues.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
struct Runner {
    reactor: Arc<dyn Reactor>,
    services: Reactors,
    stop: CancellationToken,
    queues: Arc<Queues>,
}

impl Runner {
    async fn follow(&self, after: &mut i64) {
        let name = self.reactor.name();
        loop {
            // A panic of the log's stream ends the stream, not the reactor.
            let read = contained(self.read(after));
            let Some(ended) = self.stop.run_until_cancelled(read).await else {
                return;
            };
            let why = match ended {
                Ok(Some(error)) => chain(&error),
                Ok(None) => "it ended".to_owned(),
                Err(panic) => panic,
            };
            tracing::warn!(reactor = name, why, "events stopped, subscribing again");
            let pause = self.services.env.get().clock.sleep(REOPEN);
            if self.stop.run_until_cancelled(pause).await.is_none() {
                return;
            }
        }
    }

    /// Until the stream breaks. `after` is the last event that was seen.
    async fn read(&self, after: &mut i64) -> Option<SinkError> {
        let mut events = self.services.sink.get().subscribe(Subscription {
            thread_id: None,
            after_sequence: *after,
            through_sequence: None,
            kind: None,
            filter: self.reactor.filter(),
            bounded: false,
        });
        while let Some(event) = events.next().await {
            let event = match event {
                Ok(event) => event,
                Err(error) => return Some(error),
            };
            *after = event.sequence;
            match contained(async { self.reactor.wants(&event) }).await {
                Ok(true) => self.queue(event),
                Ok(false) => {}
                Err(panic) => self.report(&event, &panic),
            }
        }
        None
    }

    fn queue(&self, event: Arc<StoredEvent>) {
        let thread_id = event.event.thread_id.clone();
        match locked(&self.queues).entry(thread_id.clone()) {
            Entry::Occupied(mut queue) => queue.get_mut().push_back(event),
            Entry::Vacant(queue) => {
                queue.insert(VecDeque::from([event]));
                let runner = self.clone();
                self.services.tasks.spawn(async move {
                    let stop = runner.stop.clone();
                    stop.run_until_cancelled(runner.drain(thread_id)).await;
                });
            }
        }
    }

    async fn drain(&self, thread_id: ThreadId) {
        while let Some(event) = self.next(&thread_id) {
            match contained(async { self.reactor.handle(&event).await }).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => self.report(&event, &chain(error.as_ref())),
                Err(panic) => self.report(&event, &panic),
            }
        }
    }

    /// The next event, or the end of the queue together with the task.
    fn next(&self, thread_id: &ThreadId) -> Option<Arc<StoredEvent>> {
        let mut queues = locked(&self.queues);
        let event = queues.get_mut(thread_id).and_then(VecDeque::pop_front);
        if event.is_none() {
            queues.remove(thread_id);
        }
        event
    }

    fn report(&self, event: &StoredEvent, error: &str) {
        let (reactor, sequence) = (self.reactor.name(), event.sequence);
        let kind = event.event.body.kind();
        tracing::warn!(reactor, sequence, kind, error, "a reactor failed");
    }
}
