//! One app-server that answers for several folders, kept for a while after the
//! last question (`makeCodexAppServerHelper`, `CodexProvider.ts:946-996`).

use std::any::Any;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use talia_codex_client::{Client, Command, Error};
use talia_prims::clock::Clock;
use tokio::task::JoinHandle;

use crate::managed::Ready;

/// Long enough for a burst of switches between folders; short because it holds
/// the user's binary open.
const IDLE: Duration = Duration::from_secs(30);

struct Warm {
    client: Client,
    /// See [`Ready::held`].
    held: Arc<dyn Any + Send + Sync>,
    /// Ends the app-server when the person signs in or out.
    watch: Option<JoinHandle<()>>,
}

impl Warm {
    fn new(client: Client, ready: &Ready) -> Self {
        let watch = (!ready.pass.0.is_empty()).then(|| {
            let (client, pass) = (client.clone(), ready.pass.clone());
            tokio::spawn(async move {
                pass.withdrawn().await;
                client.close().await;
            })
        });
        Self {
            client,
            held: Arc::clone(&ready.held),
            watch,
        }
    }
}

impl Drop for Warm {
    fn drop(&mut self) {
        if let Some(watch) = &self.watch {
            watch.abort();
        }
        let (client, held) = (self.client.clone(), Arc::clone(&self.held));
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn(async move {
                client.close().await;
                drop(held);
            })),
            Err(_) => client.control().kill(),
        }
    }
}

#[derive(Default)]
struct Slot {
    warm: Option<(Command, Arc<Warm>)>,
    /// Goes up with each use, so that a wait knows whether it is the last.
    uses: u64,
}

/// Dropping it ends the app-server.
pub(crate) struct Helper {
    clock: Arc<dyn Clock>,
    slot: Arc<Mutex<Slot>>,
    /// Whoever comes while one starts waits for that one.
    opening: tokio::sync::Mutex<()>,
}

fn lock(slot: &Mutex<Slot>) -> MutexGuard<'_, Slot> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A question under way. The wait for the end starts when it is dropped, also
/// when nobody waits for the answer any more.
struct Use<'a> {
    helper: &'a Helper,
    warm: Arc<Warm>,
    /// One that failed, or that nobody waited for any longer, is not asked
    /// again.
    answered: bool,
}

impl Drop for Use<'_> {
    fn drop(&mut self) {
        if !self.answered {
            let mut slot = lock(&self.helper.slot);
            let failed = slot.warm.take_if(|(_, now)| Arc::ptr_eq(now, &self.warm));
            drop(slot);
            drop(failed);
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mine = {
            let mut slot = lock(&self.helper.slot);
            slot.uses += 1;
            slot.uses
        };
        let idle = self.helper.clock.sleep(IDLE);
        let slot = Arc::downgrade(&self.helper.slot);
        runtime.spawn(async move {
            idle.await;
            let Some(slot) = slot.upgrade() else { return };
            let ended = {
                let mut slot = lock(&slot);
                let is_last = slot.uses == mine;
                slot.warm
                    .take_if(|(_, warm)| is_last && Arc::strong_count(warm) == 1)
            };
            drop(ended);
        });
    }
}

impl Helper {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            slot: Arc::default(),
            opening: tokio::sync::Mutex::default(),
        }
    }

    /// `invalidateAll`: the next question starts an app-server anew. One that
    /// is being asked goes on, and ends when it has answered.
    pub async fn invalidate(&self) {
        // Also the one that starts just now.
        let _opening = self.opening.lock().await;
        let warm = lock(&self.slot).warm.take();
        drop(warm);
    }

    /// Asks the app-server that `launch` names, which `open` starts for `ready`
    /// if it does not run. One that does not answer well is replaced once.
    pub async fn ask<F>(
        &self,
        ready: &Ready,
        launch: &Command,
        open: impl Fn() -> F,
        method: &str,
        params: &Value,
    ) -> Result<Value, Error>
    where
        F: Future<Output = Result<Client, Error>>,
    {
        let first = self.once(ready, launch, &open, method, params).await;
        match first {
            Ok(answer) => Ok(answer),
            Err(_) => self.once(ready, launch, &open, method, params).await,
        }
    }

    async fn once<F>(
        &self,
        ready: &Ready,
        launch: &Command,
        open: &impl Fn() -> F,
        method: &str,
        params: &Value,
    ) -> Result<Value, Error>
    where
        F: Future<Output = Result<Client, Error>>,
    {
        let mut using = Use {
            helper: self,
            warm: self.warm(ready, launch, open).await?,
            answered: false,
        };
        let asked = using.warm.client.request(method, Some(params.clone()));
        let answer = asked.await;
        using.answered = answer.is_ok();
        answer
    }

    async fn warm<F>(
        &self,
        ready: &Ready,
        launch: &Command,
        open: &impl Fn() -> F,
    ) -> Result<Arc<Warm>, Error>
    where
        F: Future<Output = Result<Client, Error>>,
    {
        let _opening = self.opening.lock().await;
        let stale = {
            let mut slot = lock(&self.slot);
            slot.uses += 1;
            match &slot.warm {
                Some((command, warm)) if command == launch => return Ok(Arc::clone(warm)),
                _ => slot.warm.take(),
            }
        };
        // It served another binary, home or login.
        drop(stale);
        let warm = Arc::new(Warm::new(open().await?, ready));
        lock(&self.slot).warm = Some((launch.clone(), Arc::clone(&warm)));
        Ok(warm)
    }
}
