//! The second try of a turn that failed: sending it, and a Stop, a steer or an
//! unload that comes while Codex has not named it yet.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use talia_model::*;
use talia_prims::clock::timeout;
use talia_provider::{InterruptTurn, StartTurn};

use super::{Failed, Shared, TEN_SECONDS};
use crate::adapter::protocol;
use crate::events::Permit;
use crate::params::service_tier;

fn stopped() -> Failed {
    protocol("Codex retry stopped before turn/start.").into()
}

impl Shared {
    /// `startNativeTurn` of `retryTerminalFailure`.
    pub(super) async fn try_again(
        self: Arc<Self>,
        native: String,
        turn: Arc<StartTurn>,
        permit: Permit,
    ) {
        let sent = self
            .send(&native, &turn, Vec::new(), Some(&permit), false)
            .await;
        if let Err(error) = &sent {
            if !permit.stop.is_cancelled() {
                tracing::warn!(%error, "a turn that failed did not start again");
            }
            self.lock().events.turn_refused(&native, &turn);
        }
        // Does nothing when Codex named the new turn.
        self.update(|state, now| state.events.again_refused(&native, now));
    }

    /// `withRetryDeadline`: `work` ends with a Stop and with the time a retry
    /// may take.
    pub(super) async fn permitted<T>(
        &self,
        permit: Option<&Permit>,
        work: impl Future<Output = T>,
    ) -> Result<T, Failed> {
        let Some(permit) = permit else {
            return Ok(work.await);
        };
        let clock = &self.adapter.host.env.clock;
        let left = u64::try_from(permit.deadline - clock.now_millis()).unwrap_or(0);
        let done = async {
            match left {
                0 => None,
                left => timeout(&**clock, Duration::from_millis(left), work).await,
            }
        };
        let done = tokio::select! {
            biased;
            () = permit.stop.cancelled() => return Err(stopped()),
            done = done => done,
        };
        done.ok_or_else(|| protocol("Codex retry deadline elapsed before turn/start.").into())
    }

    /// Once it was sent, only the end of its thread gives the answer up.
    pub(super) async fn answered<T>(
        &self,
        permit: Option<&Permit>,
        answer: impl Future<Output = Result<T, Failed>>,
    ) -> Result<T, Failed> {
        let Some(permit) = permit else {
            return answer.await;
        };
        tokio::select! {
            biased;
            answer = answer => answer,
            () = permit.unloaded.cancelled() => Err(stopped()),
        }
    }

    /// A Stop of a run whose next turn Codex has not named. Only the caller
    /// stops waiting after ten seconds: the turn is stopped once it is named.
    pub(super) async fn interrupt_starting(
        self: &Arc<Self>,
        input: &InterruptTurn,
        run: Vec<String>,
    ) -> Result<bool, Failed> {
        let (shared, input) = (Arc::clone(self), input.clone());
        let stop = tokio::spawn(async move {
            // What runs already is not to wait for what has not begun.
            let children = shared.lock().events.stopping_late(&run, &HashSet::new());
            let children = async {
                match children.is_empty() {
                    true => Ok(true),
                    false => shared.stop_all(run.clone(), children).await,
                }
            };
            let (children, next) = tokio::join!(children, shared.interrupt_started(&input, &run));
            Ok(children? & next?)
        });
        let clock = &self.adapter.host.env.clock;
        match timeout(&**clock, TEN_SECONDS, stop).await {
            Some(Ok(stopped)) => stopped,
            Some(Err(error)) => Err(protocol(format!("The Stop failed: {error}")).into()),
            None => Ok(false),
        }
    }

    /// The rest of it: the turn Codex names, if it does.
    async fn interrupt_started(
        self: &Arc<Self>,
        input: &InterruptTurn,
        run: &[String],
    ) -> Result<bool, Failed> {
        let turn = &input.provider_turn_id;
        self.while_open(|state| !state.events.is_starting_again(turn))
            .await;
        let (roots, targets) = {
            let events = &mut self.lock().events;
            let thread = &input.provider_thread.id;
            let restart = input.request_runtime_restart;
            let (roots, mut targets) = events.stopping(turn, thread, restart, run);
            // Its end is the answer that counts, as of one that had to wait.
            targets.iter_mut().for_each(|it| it.queued = true);
            (roots, targets)
        };
        match targets.is_empty() {
            true => Ok(true),
            false => self.stop_all(roots, targets).await,
        }
    }

    /// `applyServiceTier`: `turn/steer` carries no settings, and the turns Codex
    /// starts on its own take the thread's.
    pub(super) async fn apply_tier(&self, native: &str, selection: Option<&ModelSelection>) {
        let Some(tier) = selection.and_then(service_tier) else {
            return;
        };
        let params = json!({ "threadId": native, "serviceTier": tier });
        let applied = { self.client.request("thread/settings/update", Some(params)) }.await;
        match applied {
            Ok(_) => self.lock().events.tier_applied(native, tier),
            Err(error) => tracing::warn!(%error, "Codex did not take a new speed"),
        }
    }
}
