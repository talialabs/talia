//! The one server of an instance that checks and titles share
//! (`OpenCodeServerOwner.ts`): started when first borrowed, kept for a while
//! after the last one gave it back.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::task::AbortHandle;

use crate::server::{Launch, Owned};

/// `OPENCODE_SERVER_IDLE_TTL`
const IDLE: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    server: Option<Arc<Owned>>,
    borrowers: usize,
    idle: Option<AbortHandle>,
    closed: bool,
}

impl State {
    fn keep(&mut self) {
        if let Some(idle) = self.idle.take() {
            idle.abort();
        }
    }
}

#[derive(Clone)]
pub(crate) struct Owner {
    pub launch: Launch,
    state: Arc<Mutex<State>>,
}

/// A borrowed server, given back when dropped.
pub(crate) struct Lease {
    pub server: Arc<Owned>,
    owner: Owner,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let owner = self.owner.clone();
        let server = Arc::clone(&self.server);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { owner.release(&server).await });
        }
    }
}

impl Owner {
    pub fn new(launch: Launch) -> Self {
        Self {
            launch,
            state: Arc::default(),
        }
    }

    /// The running server, or a new one for `folder`.
    pub async fn borrow(&self, folder: &str) -> Result<Lease, String> {
        let mut state = self.state.lock().await;
        if state.closed {
            return Err("The OpenCode server owner has already shut down.".to_owned());
        }
        state.keep();
        if let Some(server) = &state.server
            && server.serving.exited().is_some()
        {
            let server = state.server.take();
            state.borrowers = 0;
            if let Some(server) = server {
                server.close(&self.launch).await;
            }
        }
        let server = match &state.server {
            Some(server) => Arc::clone(server),
            None => {
                let server = Arc::new(self.launch.start(folder).await?);
                state.server = Some(Arc::clone(&server));
                server
            }
        };
        state.borrowers += 1;
        Ok(Lease {
            server,
            owner: self.clone(),
        })
    }

    /// Whether a server is up. One that is being started or ended counts.
    pub fn is_running(&self) -> bool {
        let Ok(state) = self.state.try_lock() else {
            return true;
        };
        let server = state.server.as_ref();
        server.is_some_and(|server| server.serving.exited().is_none())
    }

    async fn release(&self, server: &Arc<Owned>) {
        let mut state = self.state.lock().await;
        let current = state.server.as_ref();
        if !current.is_some_and(|current| Arc::ptr_eq(current, server)) {
            return;
        }
        state.borrowers = state.borrowers.saturating_sub(1);
        if state.borrowers > 0 {
            return;
        }
        state.keep();
        let wait = self.launch.clock.sleep(IDLE);
        let owner = self.clone();
        let idle = tokio::spawn(async move {
            wait.await;
            let mut state = owner.state.lock().await;
            if state.borrowers == 0
                && let Some(server) = state.server.take()
            {
                // Nothing may abort this once the server is taken out.
                state.idle = None;
                server.close(&owner.launch).await;
            }
        });
        state.idle = Some(idle.abort_handle());
    }

    /// Ends the server for good.
    pub async fn shut_down(&self) {
        let mut state = self.state.lock().await;
        state.closed = true;
        state.keep();
        state.borrowers = 0;
        if let Some(server) = state.server.take() {
            server.close(&self.launch).await;
        }
    }
}
