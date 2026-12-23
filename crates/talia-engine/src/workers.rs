//! The effect workers (`EffectWorker.ts:843-1283`).
//!
//! Every lane has one loop that claims, and runs each claimed effect in a task
//! of its own. An attempt holds two permits. Its slot limits how many effects of
//! the lane run beside each other, but only for a while: an attempt that hangs
//! gives it back and the lane goes on. The room it keeps, so the number of
//! hanging attempts is limited too.

use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::poll;
use talia_app::{Need, Want};
use talia_kernel::{
    ClaimedEffect, DelegateFilter, DelegateLaunches, EffectError, EffectRequest, EffectTable, Env,
    Lane, LaunchSlot, Outbox, SinkError,
};
use talia_prims::{meter, timeout};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::contained;
use crate::places::{self, HeldSlot};
use crate::tasks::Tasks;
use crate::text::chain;

const MAX_ATTEMPTS: u32 = 5;
/// An idle lane looks again after this even if nothing woke it.
const LIVENESS_POLL: Duration = Duration::from_secs(30);
/// When an effect is due but may not run yet, because of another of its thread.
const BLOCKED_POLL: Duration = Duration::from_millis(25);
const COOL_OFF: Duration = Duration::from_secs(1);
const DELEGATED_TASKS_STOP_LIMIT: Duration = Duration::from_secs(30);
/// What `EffectHandler::execute` promises a cancelled handler.
const CANCEL_GRACE: Duration = Duration::from_secs(5);
const SETTLE_RETRY: Duration = Duration::from_millis(100);
const SETTLE_RETRY_MAX: Duration = Duration::from_secs(5);

struct Limits {
    slots: usize,
    room: usize,
    slot_time: Duration,
}

/// `DEFAULT_EFFECT_LANE_OPTIONS`
fn limits(lane: Lane) -> Limits {
    let (slots, room, seconds) = match lane {
        Lane::Control => (8, 16, 30),
        // A request to a provider can hang without end.
        Lane::Turns => (20, 64, 10),
        // Never more than three generations, hanging ones included.
        Lane::Titles => (3, 3, 30),
        Lane::Housekeeping => (4, 8, 30),
    };
    Limits {
        slots,
        room,
        slot_time: Duration::from_secs(seconds),
    }
}

#[derive(Clone)]
pub struct Services {
    pub env: Need<Env>,
    pub outbox: Need<dyn Outbox>,
    pub effects: Need<EffectTable>,
    pub launches: Want<dyn DelegateLaunches>,
    pub tasks: Arc<Tasks>,
}

pub fn start(services: &Services, stop: &CancellationToken) {
    let id = format!("orchestration-v2:{}", std::process::id());
    let worker = Arc::new(Worker {
        services: services.clone(),
        id,
        stop: stop.clone(),
    });
    for lane in Lane::ALL {
        let limits = limits(lane);
        let lane = LaneLoop {
            worker: Arc::clone(&worker),
            lane,
            slot_count: limits.slots,
            slots: Arc::new(Semaphore::new(limits.slots)),
            room: Arc::new(Semaphore::new(limits.room)),
            slot_time: limits.slot_time,
            ended: Arc::default(),
        };
        services.tasks.spawn(lane.supervise());
    }
}

struct Worker {
    services: Services,
    id: String,
    stop: CancellationToken,
}

struct LaneLoop {
    worker: Arc<Worker>,
    lane: Lane,
    slot_count: usize,
    slots: Arc<Semaphore>,
    room: Arc<Semaphore>,
    slot_time: Duration,
    /// An attempt of this lane ended, so its thread may have a next effect.
    ended: Arc<Notify>,
}

impl LaneLoop {
    async fn supervise(self) {
        // `run` ends on its own only at the stop.
        while let Err(panic) = contained(self.run()).await {
            tracing::error!(lane = ?self.lane, panic, "an effect lane broke and starts again");
            if self.worker.pause(COOL_OFF).await.is_none() {
                return;
            }
        }
    }

    async fn run(&self) {
        let stop = &self.worker.stop;
        while let Some(permits) = stop.run_until_cancelled(self.permits()).await {
            let Some(claimed) = self.next().await else {
                return;
            };
            let worker = Arc::clone(&self.worker);
            let (slot, room) = permits;
            let slot = HeldSlot::new(slot);
            let outbox = &worker.services.outbox;
            let launch = places::launch_slot(&claimed, &slot, self.slot_count, outbox, &worker.id);
            let (slot_time, ended) = (self.slot_time, Arc::clone(&self.ended));
            self.worker.services.tasks.spawn(async move {
                let clock = &worker.services.env.get().clock;
                let mut attempt = pin!(worker.attempt(claimed, launch));
                let in_time = timeout(clock.as_ref(), slot_time, attempt.as_mut()).await;
                slot.release();
                if in_time.is_none() {
                    attempt.await;
                }
                drop(room);
                ended.notify_one();
            });
        }
    }

    async fn permits(&self) -> (OwnedSemaphorePermit, OwnedSemaphorePermit) {
        let slot = Arc::clone(&self.slots).acquire_owned().await;
        let room = Arc::clone(&self.room).acquire_owned().await;
        match (slot, room) {
            (Ok(slot), Ok(room)) => (slot, room),
            // Nothing closes the semaphores.
            _ => std::future::pending().await,
        }
    }

    /// Waits for an effect to run. `None` at the stop.
    async fn next(&self) -> Option<ClaimedEffect> {
        let worker = &self.worker;
        let outbox = worker.services.outbox.get();
        while !worker.stop.is_cancelled() {
            // Listening begins before the look, so nothing falls in between.
            let mut added = pin!(outbox.wait_available(self.lane));
            let look_again = poll!(added.as_mut()).is_ready();
            // Not raced with the stop: a claim that is dropped could still happen.
            let filter = self.filter().await;
            let claimed = outbox.claim_filtered(self.lane, &worker.id, &filter);
            let claimed = claimed.await;
            let result = match &claimed {
                Ok(Some(_)) => "claimed",
                Ok(None) => "empty",
                Err(_) => "error",
            };
            meter::count(&meter::EFFECT_CLAIMS, &[("result", result)]);
            match claimed {
                Ok(Some(claimed)) => return Some(claimed),
                Ok(None) if look_again => {}
                Ok(None) => {
                    let idle = self.idle_time().await;
                    tokio::select! {
                        () = added => {}
                        () = self.ended.notified() => {}
                        _ = worker.pause(idle) => {}
                    }
                }
                Err(error) => {
                    let error = chain(&error);
                    tracing::warn!(lane = ?self.lane, error, "could not claim an effect");
                    worker.pause(COOL_OFF).await?;
                }
            }
        }
        None
    }

    /// Asked anew at every look. The caller holds one place of the room.
    async fn filter(&self) -> DelegateFilter {
        let free = self.room.available_permits() + 1;
        places::filter(self.lane, free, &self.worker.services.launches).await
    }

    async fn idle_time(&self) -> Duration {
        let services = &self.worker.services;
        let filter = self.filter().await;
        let outbox = services.outbox.get();
        match outbox.next_due_filtered(self.lane, &filter).await {
            Ok(None) => LIVENESS_POLL,
            Ok(Some(due)) => {
                let left = due.epoch_millis() - services.env.get().clock.now_millis();
                match u64::try_from(left) {
                    Ok(left @ 1..) => Duration::from_millis(left).min(LIVENESS_POLL),
                    _ => BLOCKED_POLL,
                }
            }
            Err(error) => {
                let error = chain(&error);
                tracing::warn!(lane = ?self.lane, error, "could not read when an effect is due");
                LIVENESS_POLL
            }
        }
    }
}

/// How an attempt ends in the outbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    Succeed,
    Fail(String),
    Retry(String, u64),
}

/// `EffectWorker.ts:1032-1074`
pub fn ending(request: &EffectRequest, attempt: u32, result: Result<(), EffectError>) -> Ending {
    let Err(error) = result else {
        return Ending::Succeed;
    };
    let text = chain(&error);
    if matches!(request, EffectRequest::TurnInterrupt { .. }) && is_already_over(&text) {
        return Ending::Succeed;
    }
    if !error.retry || (attempt >= MAX_ATTEMPTS && !owns_starting_run(request)) {
        return Ending::Fail(text);
    }
    Ending::Retry(text, retry_delay_ms(attempt))
}

fn retry_delay_ms(attempt: u32) -> u64 {
    let doubled = 2u64.saturating_pow(attempt.saturating_sub(1));
    doubled.saturating_mul(100).min(30_000)
}

/// `isNonRetryableProviderTurnControlFailure`: the turn to stop has ended.
fn is_already_over(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "is not active",
        "hard teardown is already in progress",
        "treating as already interrupted",
        "treating as already stopped",
    ]
    .iter()
    .any(|sign| error.contains(sign))
}

/// Given up, these would leave a run that starts forever.
fn owns_starting_run(request: &EffectRequest) -> bool {
    match request {
        EffectRequest::TurnStart { .. } | EffectRequest::TurnRestart { .. } => true,
        EffectRequest::SessionDetach { handoff_run_id, .. } => handoff_run_id.is_some(),
        _ => false,
    }
}

fn failure(message: String) -> EffectError {
    EffectError {
        message,
        retry: true,
        cause: None,
    }
}

impl Worker {
    /// `None` when the stop came first.
    async fn pause(&self, duration: Duration) -> Option<()> {
        let sleep = self.services.env.get().clock.sleep(duration);
        self.stop.run_until_cancelled(sleep).await
    }

    /// Runs one claimed effect and settles it. At the stop its row stays as it
    /// is: the next start decides about it (`reconcile_after_process_loss`).
    async fn attempt(&self, claimed: ClaimedEffect, slot: Option<LaunchSlot>) {
        let request = &claimed.effect.request;
        let kind = request.kind();
        let ending = if self.services.effects.get().get(kind).is_some() {
            let Some(result) = self.execute(&claimed, slot).await else {
                self.clear_cancellation(&claimed);
                return;
            };
            if let Err(error) = &result {
                let (id, attempt) = (&claimed.effect.id, claimed.attempt);
                let error = chain(error);
                tracing::warn!(id, kind, attempt, error, "an effect failed");
            }
            ending(request, claimed.attempt, result)
        } else {
            tracing::warn!(kind, "no feature runs this effect");
            Ending::Fail(format!("{kind} is not available on this server yet"))
        };
        self.settle(&claimed, &ending).await;
    }

    /// The outbox forgets the token of an effect that is settled; this is for
    /// the others.
    fn clear_cancellation(&self, claimed: &ClaimedEffect) {
        let outbox = self.services.outbox.get();
        outbox.clear_cancellation(&claimed.effect.id);
    }

    /// `None` when it was cancelled or the server stops.
    async fn execute(
        &self,
        claimed: &ClaimedEffect,
        slot: Option<LaunchSlot>,
    ) -> Option<Result<(), EffectError>> {
        let (effect, cancelled) = (&claimed.effect, &claimed.cancelled);
        let handler = self.services.effects.get().get(effect.request.kind())?;
        let clock = &self.services.env.get().clock;
        if cancelled.is_cancelled() || self.stop.is_cancelled() {
            return None;
        }
        let will_retry = claimed.attempt < MAX_ATTEMPTS;
        let work = async {
            // The call itself is inside, so that its panic is caught too.
            let work = async {
                let cancelled = cancelled.clone();
                match slot {
                    None => handler.execute(effect, will_retry, cancelled).await,
                    Some(slot) => {
                        handler
                            .execute_in_slot(effect, will_retry, cancelled, slot)
                            .await
                    }
                }
            };
            match contained(work).await {
                Ok(result) => result,
                Err(panic) => Err(failure(format!("The effect broke: {panic}"))),
            }
        };
        let limited = async {
            if !matches!(effect.request, EffectRequest::DelegatedTasksStop { .. }) {
                return work.await;
            }
            // It would block its thread for good.
            let done = timeout(clock.as_ref(), DELEGATED_TASKS_STOP_LIMIT, work).await;
            done.unwrap_or_else(|| Err(failure("Timed out after 30s.".into())))
        };
        let mut limited = pin!(limited);
        tokio::select! {
            biased;
            result = limited.as_mut() => return Some(result),
            () = self.stop.cancelled() => return None,
            () = cancelled.cancelled() => {}
        }
        // The outbox has ended the effect; only the handler's own end is left.
        let cleanup = timeout(clock.as_ref(), CANCEL_GRACE, limited);
        if let Some(None) = self.stop.run_until_cancelled(cleanup).await {
            let (id, kind) = (&effect.id, effect.request.kind());
            tracing::warn!(id, kind, "a cancelled effect did not end and was dropped");
        }
        None
    }

    /// An effect that is not settled blocks its thread until the server starts
    /// again, so this does not give up.
    async fn settle(&self, claimed: &ClaimedEffect, ending: &Ending) {
        let (id, kind) = (&claimed.effect.id, claimed.effect.request.kind());
        let mut wait = SETTLE_RETRY;
        loop {
            let error = match contained(self.write(id, ending)).await {
                Ok(Ok(true)) => return,
                Ok(Ok(false)) => {
                    if !claimed.cancelled.is_cancelled() {
                        tracing::warn!(id, kind, "the worker no longer owns the effect");
                    }
                    self.clear_cancellation(claimed);
                    return;
                }
                Ok(Err(error)) => chain(&error),
                Err(panic) => panic,
            };
            tracing::error!(id, kind, error, "could not settle an effect, trying again");
            if self.pause(wait).await.is_none() {
                return;
            }
            wait = (wait * 2).min(SETTLE_RETRY_MAX);
        }
    }

    async fn write(&self, id: &str, ending: &Ending) -> Result<bool, SinkError> {
        let outbox = self.services.outbox.get();
        match ending {
            Ending::Succeed => outbox.succeed(id, &self.id).await,
            Ending::Fail(error) => outbox.fail(id, &self.id, error).await,
            Ending::Retry(error, delay) => outbox.retry(id, &self.id, error, *delay).await,
        }
    }
}
