//! One app-server that answers for several folders, kept for a while after the
//! last question (`makeCodexAppServerHelper`, `CodexProvider.ts:946-996`).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use talia_codex_client::{Client, Command, Error};
use talia_prims::clock::Clock;

/// Long enough for a burst of switches between folders; short because it holds
/// the user's binary open.
const IDLE: Duration = Duration::from_secs(30);

struct Warm(Client);

impl Drop for Warm {
    fn drop(&mut self) {
        let client = self.0.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn(async move { client.close().await })),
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
    warm: Option<Arc<Warm>>,
}

impl Drop for Use<'_> {
    fn drop(&mut self) {
        self.warm = None;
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

    /// Asks the app-server that `launch` names, which `open` starts if it does
    /// not run. One that does not answer well is replaced once.
    pub async fn ask<F>(
        &self,
        launch: &Command,
        open: impl Fn() -> F,
        method: &str,
        params: &Value,
    ) -> Result<Value, Error>
    where
        F: Future<Output = Result<Client, Error>>,
    {
        let first = self.once(launch, &open, method, params).await;
        match first {
            Ok(answer) => Ok(answer),
            Err(_) => self.once(launch, &open, method, params).await,
        }
    }

    async fn once<F>(
        &self,
        launch: &Command,
        open: &impl Fn() -> F,
        method: &str,
        params: &Value,
    ) -> Result<Value, Error>
    where
        F: Future<Output = Result<Client, Error>>,
    {
        let warm = self.warm(launch, open).await?;
        let using = Use {
            helper: self,
            warm: Some(Arc::clone(&warm)),
        };
        let answer = warm.0.request(method, Some(params.clone())).await;
        if answer.is_err() {
            let mut slot = lock(&self.slot);
            let failed = slot.warm.take_if(|(_, now)| Arc::ptr_eq(now, &warm));
            drop(slot);
            drop(failed);
        }
        drop(warm);
        drop(using);
        answer
    }

    async fn warm<F>(&self, launch: &Command, open: &impl Fn() -> F) -> Result<Arc<Warm>, Error>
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
        let warm = Arc::new(Warm(open().await?));
        lock(&self.slot).warm = Some((launch.clone(), Arc::clone(&warm)));
        Ok(warm)
    }
}
