use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::{Cause, CommandGate, CommandPass, cause};
use tokio::sync::{Mutex, watch};

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Starting,
    Open,
    Closed,
}

/// `ServerRuntimeStartupError`.
#[derive(Debug, thiserror::Error)]
#[error("Server runtime startup failed before command readiness.")]
pub struct NotAccepting {
    source: Cause,
}

pub struct Gate {
    state: watch::Sender<State>,
    /// Held by the early command whose turn it is. Tokio's lock is fair.
    turn: Arc<Mutex<()>>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            state: watch::Sender::new(State::Starting),
            turn: Arc::default(),
        }
    }
}

impl Gate {
    pub fn open(&self) {
        self.state.send_if_modified(|state| {
            let starting = *state == State::Starting;
            if starting {
                *state = State::Open;
            }
            starting
        });
    }

    pub fn close(&self) {
        self.state.send_replace(State::Closed);
    }
}

fn check(state: State) -> Result<(), Cause> {
    if state == State::Closed {
        let source = cause("Server runtime is shutting down.");
        return Err(cause(NotAccepting { source }));
    }
    Ok(())
}

#[async_trait]
impl CommandGate for Gate {
    async fn enter(&self) -> Result<CommandPass, Cause> {
        let now = *self.state.borrow();
        if now != State::Starting {
            return check(now).map(|()| CommandPass(None));
        }
        let turn = Arc::clone(&self.turn).lock_owned().await;
        let mut state = self.state.subscribe();
        let settled = state.wait_for(|state| *state != State::Starting).await;
        // The sender is `self`, so waiting cannot fail.
        check(settled.map_or(State::Closed, |state| *state))?;
        Ok(CommandPass(Some(turn)))
    }
}
