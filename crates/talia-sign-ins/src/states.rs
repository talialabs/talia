//! The states one watcher of a sign-in has yet to read, in order.
//!
//! A login command may print without end while its watcher is slow or asleep,
//! and each state holds the whole screen. So of the states that are only a
//! newer look of the one before, the newest alone waits.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tokio::sync::mpsc::{self, error::TryRecvError};

/// One state that waits. It is empty once it was read.
type Waiting = Arc<Mutex<Option<Value>>>;

fn lock(waiting: &Waiting) -> MutexGuard<'_, Option<Value>> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where a flow puts what one watcher is told.
pub(crate) struct Teller {
    queue: mpsc::UnboundedSender<Waiting>,
    last: Option<Waiting>,
}

/// What the watcher reads.
pub struct States(mpsc::UnboundedReceiver<Waiting>);

pub(crate) fn states() -> (Teller, States) {
    let (queue, waiting) = mpsc::unbounded_channel();
    (Teller { queue, last: None }, States(waiting))
}

impl Teller {
    /// The next state; `false` once nobody reads. One that is `newer` takes the
    /// place of the last one, if that still waits and is of the same phase.
    pub(crate) fn tell(&mut self, state: Value, newer: bool) -> bool {
        if newer && let Some(last) = &self.last {
            let mut waiting = lock(last);
            let same = |before: &Value| before["phase"] == state["phase"];
            if waiting.as_ref().is_some_and(same) {
                *waiting = Some(state);
                return !self.queue.is_closed();
            }
        }
        let waiting = Arc::new(Mutex::new(Some(state)));
        self.last = Some(Arc::clone(&waiting));
        self.queue.send(waiting).is_ok()
    }
}

impl States {
    /// Waits for the next one; `None` once there will be no more.
    pub async fn recv(&mut self) -> Option<Value> {
        loop {
            let waiting = self.0.recv().await?;
            if let Some(state) = lock(&waiting).take() {
                return Some(state);
            }
        }
    }

    /// The next one that is there already.
    pub fn try_recv(&mut self) -> Result<Value, TryRecvError> {
        loop {
            let waiting = self.0.try_recv()?;
            if let Some(state) = lock(&waiting).take() {
                return Ok(state);
            }
        }
    }
}
