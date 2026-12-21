//! Time, injected: the wall clock, a monotonic reading and sleeping.
//!
//! [`ManualClock`] is Effect's `TestClock`: time moves only when a test moves
//! it, and the sleeps that come due complete one at a time in deadline order
//! (those of one deadline in the order they were started), each seeing its own
//! deadline as the time.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::oneshot;

/// A started sleep.
pub type Sleep = Pin<Box<dyn Future<Output = ()> + Send>>;

pub trait Clock: Send + Sync {
    /// Milliseconds since the Unix epoch (`Clock.currentTimeMillis`).
    fn now_millis(&self) -> i64;

    /// Time since a fixed point, never going back
    /// (`Clock.monotonicTimeNanos`).
    fn monotonic(&self) -> Duration;

    /// A sleep that starts now, whenever it is first awaited.
    fn sleep(&self, duration: Duration) -> Sleep;
}

/// `Effect.timeoutOption`: `None` when `clock` passes `duration` before
/// `future` completes, which is then dropped.
pub async fn timeout<F: Future>(
    clock: &dyn Clock,
    duration: Duration,
    future: F,
) -> Option<F::Output> {
    let sleep = clock.sleep(duration);
    tokio::select! {
        biased;
        output = future => Some(output),
        () = sleep => None,
    }
}

/// The machine's clocks and tokio's timer.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    started: Instant,
}

impl SystemClock {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_millis(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
            Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
        }
    }

    fn monotonic(&self) -> Duration {
        self.started.elapsed()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        Box::pin(tokio::time::sleep(duration))
    }
}

/// How often [`ManualClock`] yields to let woken tasks run until they wait
/// again.
const SETTLE_YIELDS: usize = 64;

#[derive(Debug, Default)]
struct Manual {
    /// Nanoseconds since the epoch.
    now: i128,
    /// How far time has been moved forward in all.
    elapsed: Duration,
    started: u64,
    /// By deadline, then by the order they started in.
    sleepers: BTreeMap<(i128, u64), oneshot::Sender<()>>,
}

/// A clock a test moves. Clones share the time.
///
/// Use it on a current-thread runtime (`#[tokio::test]`), where
/// [`advance`](Self::advance) lets every woken task run before the next sleep
/// completes.
#[derive(Debug, Clone, Default)]
pub struct ManualClock {
    state: Arc<Mutex<Manual>>,
}

/// Forgets a sleep that is dropped before its time.
struct Forget {
    state: Arc<Mutex<Manual>>,
    key: (i128, u64),
}

impl Drop for Forget {
    fn drop(&mut self) {
        lock(&self.state).sleepers.remove(&self.key);
    }
}

fn lock(state: &Mutex<Manual>) -> MutexGuard<'_, Manual> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn nanos(duration: Duration) -> i128 {
    i128::try_from(duration.as_nanos()).unwrap_or(i128::MAX)
}

async fn settle() {
    for _ in 0..SETTLE_YIELDS {
        tokio::task::yield_now().await;
    }
}

impl ManualClock {
    /// A clock that stands at `now_millis` since the epoch. Effect's starts at
    /// 0, as [`default`](Self::default) does.
    #[must_use]
    pub fn at(now_millis: i64) -> Self {
        let clock = Self::default();
        lock(&clock.state).now = i128::from(now_millis) * 1_000_000;
        clock
    }

    /// How many sleeps are waiting.
    #[must_use]
    pub fn sleepers(&self) -> usize {
        lock(&self.state).sleepers.len()
    }

    /// Moves time forward, completing what comes due on the way, including
    /// sleeps started by the tasks this wakes.
    pub async fn advance(&self, duration: Duration) {
        settle().await;
        let target = lock(&self.state).now.saturating_add(nanos(duration));
        self.run_until(target).await;
    }

    /// `TestClock.setTime`: to a time in milliseconds since the epoch.
    pub async fn set_millis(&self, now_millis: i64) {
        settle().await;
        self.run_until(i128::from(now_millis) * 1_000_000).await;
    }

    async fn run_until(&self, target: i128) {
        loop {
            let due = {
                let mut state = lock(&self.state);
                let due = state
                    .sleepers
                    .first_key_value()
                    .is_some_and(|(&(deadline, _), _)| deadline <= target);
                let due = if due {
                    state.sleepers.pop_first()
                } else {
                    None
                };
                let now = due.as_ref().map_or(target, |((deadline, _), _)| *deadline);
                let moved = u64::try_from(now - state.now).unwrap_or(0);
                state.elapsed += Duration::from_nanos(moved);
                state.now = now;
                due
            };
            let Some((_, wake)) = due else {
                break;
            };
            // A dropped sleep has forgotten itself, so someone is listening.
            let _ = wake.send(());
            settle().await;
        }
        settle().await;
    }
}

impl Clock for ManualClock {
    fn now_millis(&self) -> i64 {
        let millis = lock(&self.state).now.div_euclid(1_000_000);
        i64::try_from(millis).unwrap_or(i64::MAX)
    }

    fn monotonic(&self) -> Duration {
        lock(&self.state).elapsed
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration.is_zero() {
            return Box::pin(tokio::task::yield_now());
        }
        let (wake, woken) = oneshot::channel();
        let key = {
            let mut state = lock(&self.state);
            state.started += 1;
            let key = (state.now.saturating_add(nanos(duration)), state.started);
            state.sleepers.insert(key, wake);
            key
        };
        let forget = Forget {
            state: Arc::clone(&self.state),
            key,
        };
        Box::pin(async move {
            let _forget = forget;
            // The sender is only dropped unsent with the clock itself.
            if woken.await.is_err() {
                std::future::pending::<()>().await;
            }
        })
    }
}
