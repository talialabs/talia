//! The first prompt of an agent's process, for an agent that still sets
//! something up then (`makeRuntime` of the Antigravity adapter). The prompt
//! waits for that, prompts made meanwhile wait behind it until the agent works
//! on it, and a Stop drops those that were not written.

use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_prims::Clock;
use tokio::sync::{oneshot, watch};

use crate::error::AcpError;
use crate::js::Object;
use crate::wire::Unsent;

/// What the first prompt goes through, before and after it is written.
#[async_trait]
pub trait Startup: Send + Sync {
    /// Waits for what the agent still sets up. A Stop gives the wait up.
    async fn ready(&self, clock: &dyn Clock);
    /// Whether a `session/update` shows that the agent works on the prompt.
    fn took_up(&self, params: &Object) -> bool;
}

pub(crate) struct Opening {
    startup: Arc<dyn Startup>,
    /// Ends when the prompt made last lets the next one go.
    last: Mutex<Option<oneshot::Receiver<Infallible>>>,
    ready: AtomicBool,
    /// The first prompt has been taken up: prompts go out as they are made.
    done: AtomicBool,
    taken: watch::Sender<bool>,
    stops: watch::Sender<u64>,
}

impl Opening {
    pub fn new(startup: Arc<dyn Startup>) -> Arc<Self> {
        Arc::new(Self {
            startup,
            last: Mutex::new(None),
            ready: AtomicBool::new(false),
            done: AtomicBool::new(false),
            taken: watch::Sender::new(false),
            stops: watch::Sender::new(0),
        })
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    pub fn heard(&self, params: &Object) {
        if !self.is_done() && self.startup.took_up(params) {
            self.taken.send_replace(true);
        }
    }

    pub fn stop(&self) {
        self.stops.send_modify(|count| *count += 1);
    }

    /// Writes the prompt when its turn has come, and gives the answer. The
    /// order is that of the calls, not that in which the answers are awaited.
    pub fn send(
        self: &Arc<Self>,
        clock: Arc<dyn Clock>,
        unsent: Unsent,
    ) -> impl Future<Output = Result<Value, AcpError>> + Send + use<> {
        let before = *self.stops.borrow();
        let (release, after) = oneshot::channel::<Infallible>();
        let previous = self
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(after);
        let opening = Arc::clone(self);
        async move {
            let release = release;
            if let Some(previous) = previous {
                // Nothing is sent over it: it ends when the other side drops.
                let _ = previous.await;
            }
            let stopped = || Ok(json!({"stopReason": "cancelled"}));
            let mut stops = opening.stops.subscribe();
            if *stops.borrow_and_update() != before {
                return stopped();
            }
            if opening.is_done() {
                drop(release);
                return unsent.send().await;
            }
            if !opening.ready.load(Ordering::Acquire) {
                tokio::select! {
                    biased;
                    _ = stops.changed() => return stopped(),
                    () = opening.startup.ready(&*clock) => {}
                }
                opening.ready.store(true, Ordering::Release);
            }
            let mut taken = opening.taken.subscribe();
            opening.taken.send_replace(false);
            let mut answer = std::pin::pin!(unsent.send());
            tokio::select! {
                biased;
                _ = taken.wait_for(|taken| *taken) => {}
                ended = &mut answer => {
                    opening.done.store(true, Ordering::Release);
                    return ended;
                }
            }
            opening.done.store(true, Ordering::Release);
            drop(release);
            answer.await
        }
    }
}
