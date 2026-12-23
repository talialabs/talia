//! What a start of a turn gets to know about its place in the worker, and which
//! delegated tasks are left in the outbox when places run short
//! (`EffectWorker.ts:988-1004,1165-1200`).

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use talia_app::{Need, Want};
use talia_kernel::{
    Cause, ClaimedEffect, DelegateFilter, DelegateLaunches, EffectRequest, Lane, LaunchSlot,
    Outbox, ResendWait, cause,
};
use tokio::sync::OwnedSemaphorePermit;

/// The slot of an attempt, which it or its time limit gives back.
#[derive(Clone)]
pub(crate) struct HeldSlot(Arc<Mutex<Option<OwnedSemaphorePermit>>>);

impl HeldSlot {
    pub fn new(permit: OwnedSemaphorePermit) -> Self {
        Self(Arc::new(Mutex::new(Some(permit))))
    }

    pub fn release(&self) {
        drop(self.0.lock().unwrap_or_else(PoisonError::into_inner).take());
    }
}

/// An attempt that waits keeps its room. The last one is for turns of a
/// person; the one before it for a model that nothing holds up.
pub(crate) async fn filter(
    lane: Lane,
    free: usize,
    launches: &Want<dyn DelegateLaunches>,
) -> DelegateFilter {
    match free {
        _ if lane != Lane::Turns => DelegateFilter::None,
        0 | 1 => DelegateFilter::All,
        2 => DelegateFilter::Blocked(match launches.get() {
            Some(launches) => launches.quota_blocks().await,
            None => Vec::new(),
        }),
        _ => DelegateFilter::None,
    }
}

/// For the effects that start a turn.
pub(crate) fn launch_slot(
    claimed: &ClaimedEffect,
    held: &HeldSlot,
    slots: usize,
    outbox: &Need<dyn Outbox>,
    worker: &str,
) -> Option<LaunchSlot> {
    let effect = &claimed.effect;
    let resent = match &effect.request {
        EffectRequest::TurnStart { run_id } => {
            claimed.attempt == 1
                && effect.command_id.as_str() == format!("command:restart-resend:{run_id}")
        }
        EffectRequest::TurnRestart { .. } => false,
        _ => return None,
    };
    let held = held.clone();
    Some(LaunchSlot {
        capacity: slots.saturating_sub(1).max(1),
        release: Arc::new(move || held.release()),
        resend: resent.then(|| {
            Arc::new(Resent {
                outbox: outbox.clone(),
                effect: effect.id.clone(),
                worker: worker.to_owned(),
            }) as Arc<dyn ResendWait>
        }),
    })
}

struct Resent {
    outbox: Need<dyn Outbox>,
    effect: String,
    worker: String,
}

#[async_trait]
impl ResendWait for Resent {
    async fn set_waiting(&self, waiting: bool) -> Result<bool, Cause> {
        let outbox = self.outbox.get();
        outbox
            .set_resend_waiting(&self.effect, &self.worker, waiting)
            .await
            .map_err(cause)
    }
}
