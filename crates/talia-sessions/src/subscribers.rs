//! The event streams a session hands to the runs that use it
//! (`ProviderSessionManager.ts:995-1080`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_prims::Clock;
use talia_provider::{AdapterError, AdapterEvent, AdapterEvents};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// How long the reader of a stream that ended may take to store the last event.
/// Upstream sees the reader close the stream; a channel does not tell.
const LAST_EVENT_GRACE: Duration = Duration::from_secs(1);

/// Held by every stream that still has events to deliver. When the last one is
/// gone, [`Drained::wait`] returns.
#[derive(Clone)]
pub(crate) struct DrainGuard(#[allow(dead_code)] mpsc::Sender<()>);

pub(crate) struct Drained(mpsc::Receiver<()>);

impl Drained {
    pub async fn wait(mut self) {
        while self.0.recv().await.is_some() {}
    }
}

enum Signal {
    Event(AdapterEvent),
    Fail(Box<AdapterError>, DrainGuard),
    End(DrainGuard),
}

/// How the streams of a released session end.
pub(crate) enum Ending {
    /// After the queued events, with this error.
    Fail(AdapterError),
    /// After the queued events, without an error: the agent said it stopped.
    Graceful,
    /// Not at all. The queued events are dropped and nothing follows, so a run
    /// neither fails nor completes and is left to the next start's recovery.
    Silence,
}

/// Every stream has a queue without a limit and a task that moves it into the
/// reader's channel, so that a slow reader never holds up the session.
pub(crate) struct Subscribers {
    /// `None` once the session was released.
    queues: Mutex<Option<Vec<mpsc::UnboundedSender<Signal>>>>,
    silence: CancellationToken,
    clock: Arc<dyn Clock>,
}

impl Subscribers {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            queues: Mutex::new(Some(Vec::new())),
            silence: CancellationToken::new(),
            clock,
        }
    }

    pub fn subscribe(&self) -> Option<AdapterEvents> {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let queues = queues.as_mut()?;
        let (queue, queued) = mpsc::unbounded_channel();
        // One place: what the reader has not taken is still in the queue, where
        // a shutdown can drop it.
        let (send, receive) = mpsc::channel(1);
        let (silence, clock) = (self.silence.clone(), Arc::clone(&self.clock));
        tokio::spawn(forward(queued, send, silence, clock));
        queues.push(queue);
        Some(receive)
    }

    pub fn publish(&self, event: AdapterEvent) {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(queues) = queues.as_mut() else {
            return;
        };
        queues.retain(|queue| !queue.is_closed());
        let Some((last, others)) = queues.split_last() else {
            return;
        };
        for queue in others {
            let _ = queue.send(Signal::Event(event.clone()));
        }
        let _ = last.send(Signal::Event(event));
    }

    /// Ends all streams and refuses new ones. Returns what tells when they are
    /// read to the end, or `None` if there were none.
    pub fn end(&self, ending: Ending) -> Option<Drained> {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let queues: Vec<_> = queues.take()?;
        let (guard, drained) = mpsc::channel(1);
        let guard = DrainGuard(guard);
        match ending {
            Ending::Silence => self.silence.cancel(),
            Ending::Fail(error) => {
                for queue in &queues {
                    let error = Box::new(error.clone());
                    let _ = queue.send(Signal::Fail(error, guard.clone()));
                }
            }
            Ending::Graceful => {
                for queue in &queues {
                    let _ = queue.send(Signal::End(guard.clone()));
                }
            }
        }
        (!queues.is_empty()).then_some(Drained(drained))
    }
}

async fn forward(
    mut queue: mpsc::UnboundedReceiver<Signal>,
    reader: mpsc::Sender<Result<AdapterEvent, AdapterError>>,
    silence: CancellationToken,
    clock: Arc<dyn Clock>,
) {
    let deliver = async {
        loop {
            let signal = tokio::select! {
                () = reader.closed() => return None,
                signal = queue.recv() => signal?,
            };
            match signal {
                Signal::Event(event) => reader.send(Ok(event)).await.ok()?,
                Signal::Fail(error, guard) => {
                    reader.send(Err(*error)).await.ok()?;
                    reader.closed().await;
                    drop(guard);
                    return None;
                }
                // There is room when the reader took the last event.
                Signal::End(guard) => {
                    let _ = reader.reserve().await;
                    return Some(guard);
                }
            }
        }
    };
    let ended = tokio::select! {
        biased;
        () = silence.cancelled() => {
            // The stream must not end: a run would take that for a failure.
            reader.closed().await;
            None
        }
        ended = deliver => ended,
    };
    drop(reader);
    if let Some(guard) = ended {
        clock.sleep(LAST_EVENT_GRACE).await;
        drop(guard);
    }
}
