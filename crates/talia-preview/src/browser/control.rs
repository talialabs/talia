//! Who may act on a tab: upstream's `preview/SessionControl.ts`. An agent may
//! while no viewer holds control; a viewer takes it at once, and waits for what
//! is running before acting itself. Actions run one at a time, in order.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tokio::sync::Mutex as Queue;

/// Why an action was not done.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Interrupted {
    pub message: &'static str,
    /// `PreviewAutomationControlReason`.
    pub reason: &'static str,
}

const CHANGED: Interrupted = Interrupted {
    message: "Browser control changed. Refresh the snapshot before trying again.",
    reason: "interrupted",
};

const CLOSED: Interrupted = Interrupted {
    message: "This browser tab is closed.",
    reason: "closed",
};

#[derive(Default)]
struct Owner {
    /// The viewer that holds the tab.
    viewer: Option<String>,
    /// Counts changes of hands.
    generation: u64,
    closed: bool,
}

/// A viewer's input that waits for its turn and may still take in the next.
struct Waiting {
    viewer: String,
    key: String,
    /// Empty once it runs.
    input: Arc<Mutex<Option<Value>>>,
}

#[derive(Default)]
pub struct Control {
    /// The agent session the tab was opened for; `None` for a person's tab,
    /// which any agent may drive.
    agent: Option<String>,
    owner: Mutex<Owner>,
    queue: Queue<()>,
    /// The input that was queued last, if it was one that merges.
    latest: Mutex<Option<Waiting>>,
    /// Held by a navigation that was answered before it was under way.
    navigating: Arc<Queue<()>>,
}

impl Control {
    #[must_use]
    pub fn new(agent: Option<String>) -> Self {
        Self {
            agent,
            ..Self::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, Owner> {
        self.owner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn agent_id(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    #[must_use]
    pub fn viewer(&self) -> Option<String> {
        self.lock().viewer.clone()
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    #[must_use]
    pub fn agent_may_act(&self, agent: &str) -> bool {
        self.agent.as_deref().is_none_or(|owner| owner == agent)
    }

    /// Whether an agent's action could run now: the tab is its own or nobody's,
    /// and no person holds it.
    #[must_use]
    pub fn agent_can_act(&self, agent: &str) -> bool {
        self.agent_may_act(agent) && self.lock().viewer.is_none()
    }

    fn check_agent(&self, agent: &str) -> Result<u64, Interrupted> {
        if !self.agent_may_act(agent) {
            return Err(Interrupted {
                message: "This tab belongs to another agent.",
                reason: "agentMismatch",
            });
        }
        let owner = self.lock();
        if owner.closed {
            return Err(CLOSED);
        }
        if owner.viewer.is_some() {
            return Err(Interrupted {
                message: "A human controls this tab.",
                reason: "humanControl",
            });
        }
        Ok(owner.generation)
    }

    /// Runs an agent's action, unless a person holds the tab or takes it before
    /// the action's turn.
    pub async fn agent<T>(
        &self,
        agent: &str,
        run: impl Future<Output = T>,
    ) -> Result<T, Interrupted> {
        let generation = self.check_agent(agent)?;
        self.queued();
        let _turn = self.turn().await;
        if self.check_agent(agent).map_err(|_| CHANGED)? != generation {
            return Err(CHANGED);
        }
        Ok(run.await)
    }

    fn holds(&self, viewer: &str) -> Result<u64, Interrupted> {
        let owner = self.lock();
        if owner.closed {
            return Err(CLOSED);
        }
        if owner.viewer.as_deref() != Some(viewer) {
            return Err(Interrupted {
                message: "You do not control this browser tab.",
                reason: "interrupted",
            });
        }
        Ok(owner.generation)
    }

    /// Runs a viewer's input if the viewer holds the tab.
    pub async fn human<T>(
        &self,
        viewer: &str,
        run: impl Future<Output = T>,
    ) -> Result<T, Interrupted> {
        let generation = self.holds(viewer)?;
        self.queued();
        let _turn = self.turn().await;
        if self.holds(viewer).map_err(|_| CHANGED)? != generation {
            return Err(CHANGED);
        }
        Ok(run.await)
    }

    /// Something was queued: what waits before it takes nothing more in.
    fn queued(&self) {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// `human`, for input that may pile up (`humanLatest`): while one of the
    /// same `key` waits with nothing queued after it, the next is merged into
    /// it. What was merged away answers `None`.
    pub async fn human_latest<T, F: Future<Output = T>>(
        &self,
        viewer: &str,
        key: &str,
        input: Value,
        merge: fn(&Value, Value) -> Value,
        run: impl FnOnce(Value) -> F,
    ) -> Result<Option<T>, Interrupted> {
        let generation = self.holds(viewer)?;
        let slot = {
            let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
            let waiting = latest
                .as_ref()
                .filter(|waiting| waiting.viewer == viewer && waiting.key == key);
            if let Some(waiting) = waiting {
                let mut held = waiting.input.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(old) = held.take() {
                    *held = Some(merge(&old, input));
                    return Ok(None);
                }
            }
            let slot = Arc::new(Mutex::new(Some(input)));
            *latest = Some(Waiting {
                viewer: viewer.to_owned(),
                key: key.to_owned(),
                input: Arc::clone(&slot),
            });
            slot
        };
        let _turn = self.turn().await;
        let input = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if self.holds(viewer).map_err(|_| CHANGED)? != generation {
            return Err(CHANGED);
        }
        match input {
            Some(input) => Ok(Some(run(input).await)),
            None => Ok(None),
        }
    }

    /// The turn to act, once nothing tracked is under way.
    async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        let turn = self.queue.lock().await;
        drop(self.navigating.lock().await);
        turn
    }

    /// Keeps the actions that come next waiting for `work`, which whoever
    /// holds the turn now does not wait for.
    pub fn track(&self, work: impl Future<Output = ()> + Send + 'static) {
        let navigating = Arc::clone(&self.navigating);
        // Taken now, so that what comes next finds it held.
        let held = Arc::clone(&navigating).try_lock_owned();
        tokio::spawn(async move {
            let _held = match held {
                Ok(held) => held,
                Err(_) => navigating.lock_owned().await,
            };
            work.await;
        });
    }

    /// Runs what the server itself does to the tab, in turn.
    pub async fn system<T>(&self, run: impl Future<Output = T>) -> Result<T, Interrupted> {
        self.queued();
        let _turn = self.turn().await;
        if self.lock().closed {
            return Err(CLOSED);
        }
        Ok(run.await)
    }

    /// Takes the tab for a viewer. The change is at once; this returns when
    /// what was running has ended.
    pub async fn take(&self, viewer: &str) -> Result<(), Interrupted> {
        {
            let mut owner = self.lock();
            if owner.closed {
                return Err(CLOSED);
            }
            match owner.viewer.as_deref() {
                Some(other) if other != viewer => {
                    return Err(Interrupted {
                        message: "Another viewer controls this browser tab.",
                        reason: "interrupted",
                    });
                }
                Some(_) => {}
                None => {
                    owner.viewer = Some(viewer.to_owned());
                    owner.generation += 1;
                }
            }
        }
        let _turn = self.queue.lock().await;
        Ok(())
    }

    /// Gives the tab up, if the viewer holds it. Returns once what was running
    /// has ended.
    pub async fn release(&self, viewer: &str) -> bool {
        {
            let mut owner = self.lock();
            if owner.viewer.as_deref() != Some(viewer) {
                return false;
            }
            owner.viewer = None;
            owner.generation += 1;
        }
        let _turn = self.queue.lock().await;
        true
    }

    /// Refuses everything from now on.
    pub fn close(&self) {
        let mut owner = self.lock();
        if !owner.closed {
            owner.closed = true;
            owner.viewer = None;
            owner.generation += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::sync::oneshot;

    use super::*;

    #[tokio::test]
    async fn waiting_moves_are_merged_up_to_the_next_other_input() {
        let control = Control::new(None);
        control.take("v").await.unwrap();
        let done = Mutex::new(Vec::new());
        let note = |value: Value| {
            let done = &done;
            async move { done.lock().unwrap().push(value) }
        };
        let (open, opened) = oneshot::channel::<()>();
        let busy = control.human("v", async {
            opened.await.unwrap();
        });
        let add = |waiting: &Value, next: Value| {
            json!(waiting.as_i64().unwrap() + next.as_i64().unwrap())
        };
        let first = control.human_latest("v", "wheel", json!(1), add, note);
        let second = control.human_latest("v", "wheel", json!(2), add, note);
        let click = control.human("v", note(json!("click")));
        let third = control.human_latest("v", "wheel", json!(4), add, note);
        let other = control.human_latest("v", "hover", json!(8), add, note);
        let release = async { open.send(()).unwrap() };
        // Polled in this order, as they are queued.
        let _ = tokio::join!(biased; busy, first, second, click, third, other, release);
        assert_eq!(
            *done.lock().unwrap(),
            [json!(3), json!("click"), json!(4), json!(8)]
        );
    }
}
