//! The retry and repeat schedules upstream builds from Effect's `Schedule`:
//! `spaced` and `exponential`, the delay capped or raised (`modifyDelay`),
//! `jittered`, and bounded by `upTo` or a retry's `times`.
//!
//! `while` and `until` are the caller's condition; a delay that depends on the
//! error (a `Retry-After`) is the caller's to apply to [`Run::next`]'s result.

use std::future::Future;
use std::time::Duration;

use crate::{Clock, Random};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Delay {
    Spaced(Duration),
    Exponential { base: Duration, factor: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    AtMost(Duration),
    AtLeast(Duration),
    Jitter,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    delay: Delay,
    /// Applied in the order given.
    changes: Vec<Change>,
    times: Option<u32>,
    within: Option<Duration>,
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn from_millis(millis: f64) -> Duration {
    crate::Duration::from_millis(millis).to_std()
}

impl Schedule {
    fn new(delay: Delay) -> Self {
        Self {
            delay,
            changes: Vec::new(),
            times: None,
            within: None,
        }
    }

    /// `Schedule.spaced`: the same delay each time.
    #[must_use]
    pub fn spaced(delay: Duration) -> Self {
        Self::new(Delay::Spaced(delay))
    }

    /// `Schedule.exponential` with its factor of 2: `base`, `2 base`, ...
    #[must_use]
    pub fn exponential(base: Duration) -> Self {
        Self::new(Delay::Exponential { base, factor: 2.0 })
    }

    /// `modifyDelay` with `Duration.min`.
    #[must_use]
    pub fn at_most(mut self, delay: Duration) -> Self {
        self.changes.push(Change::AtMost(delay));
        self
    }

    /// `modifyDelay` with `Duration.max`.
    #[must_use]
    pub fn at_least(mut self, delay: Duration) -> Self {
        self.changes.push(Change::AtLeast(delay));
        self
    }

    /// `Schedule.jittered`: between 80% and 120% of the delay.
    #[must_use]
    pub fn jittered(mut self) -> Self {
        self.changes.push(Change::Jitter);
        self
    }

    /// At most `times` further attempts.
    #[must_use]
    pub fn times(mut self, times: u32) -> Self {
        self.times = Some(times);
        self
    }

    /// `upTo({ duration })`: no further attempt once more than `limit` has
    /// passed since the first delay was asked for.
    #[must_use]
    pub fn within(mut self, limit: Duration) -> Self {
        self.within = Some(limit);
        self
    }

    /// One use of the schedule.
    #[must_use]
    pub fn run(&self) -> Run<'_> {
        Run {
            schedule: self,
            attempt: 0,
            started: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Run<'a> {
    schedule: &'a Schedule,
    attempt: u32,
    started: Option<Duration>,
}

impl Run<'_> {
    /// How many delays have been asked for.
    #[must_use]
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// The delay before the next attempt, or `None` when the schedule is done.
    /// `now` is [`Clock::monotonic`].
    pub fn next(&mut self, now: Duration, random: &dyn Random) -> Option<Duration> {
        let started = *self.started.get_or_insert(now);
        self.attempt = self.attempt.saturating_add(1);
        let mut delay = match self.schedule.delay {
            Delay::Spaced(delay) => delay,
            Delay::Exponential { base, factor } => {
                let power = i32::try_from(self.attempt - 1).unwrap_or(i32::MAX);
                from_millis(millis(base) * factor.powi(power))
            }
        };
        for change in &self.schedule.changes {
            delay = match *change {
                Change::AtMost(limit) => delay.min(limit),
                Change::AtLeast(limit) => delay.max(limit),
                Change::Jitter => {
                    let drawn = random.next_f64();
                    let base = millis(delay);
                    from_millis(base * 0.8 * (1.0 - drawn) + base * 1.2 * drawn)
                }
            };
        }
        let spent = self
            .schedule
            .times
            .is_some_and(|times| self.attempt > times);
        let late = self
            .schedule
            .within
            .is_some_and(|limit| now.saturating_sub(started) > limit);
        (!spent && !late).then_some(delay)
    }
}

/// `Effect.retry`: runs `attempt` until it succeeds, the schedule is done or
/// `again` says an error is not worth another try.
///
/// # Errors
///
/// The last attempt's.
pub async fn retry<T, E, F: Future<Output = Result<T, E>>>(
    schedule: &Schedule,
    clock: &dyn Clock,
    random: &dyn Random,
    again: impl Fn(&E) -> bool,
    mut attempt: impl FnMut() -> F,
) -> Result<T, E> {
    let mut run = schedule.run();
    loop {
        let error = match attempt().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        if !again(&error) {
            return Err(error);
        }
        let Some(delay) = run.next(clock.monotonic(), random) else {
            return Err(error);
        };
        clock.sleep(delay).await;
    }
}
