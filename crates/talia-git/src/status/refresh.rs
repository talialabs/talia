//! What decides when status is read again, as `VcsStatusBroadcaster.ts`
//! decides it. The broadcaster itself, its subscribers and its watches, is the
//! caller's.
//!
//! * A turn's end, a client's refresh, a checkout, a switch of branch and a
//!   pull read the local status at once.
//! * While someone watches, [`head_event`] says which changes in the git
//!   directory read it again, and [`RemotePoll`] when the upstream is fetched.

use std::time::Duration;

/// The poll interval when the setting leaves it unset or turns fetching off.
pub const DEFAULT_FETCH_INTERVAL: Duration = Duration::from_secs(30);
const FAILURE_BASE: Duration = Duration::from_secs(30);
const FAILURE_MAX: Duration = Duration::from_secs(15 * 60);
/// Polls that publish nothing back off up to this.
const IDLE_POLL_MAX: Duration = Duration::from_secs(5 * 60);

fn doubled(base: Duration, times: u32, max: Duration) -> Duration {
    base.saturating_mul(1 << times.min(20)).min(max)
}

/// The wait after a failed remote poll.
#[must_use]
pub fn failure_delay(consecutive_failures: u32, interval: Duration) -> Duration {
    let exponent = consecutive_failures.saturating_sub(1);
    doubled(FAILURE_BASE, exponent, FAILURE_MAX).max(interval)
}

/// The wait before reading the checked-out ref again after a failed read, such
/// as under a held `index.lock`. `attempt` counts from zero.
#[must_use]
pub fn checkout_retry_delay(attempt: u32) -> Duration {
    doubled(Duration::from_secs(1), attempt, Duration::from_secs(30))
}

/// The wait for upstream's fetch of one remote after its failures.
#[must_use]
pub(crate) fn fetch_cooldown(consecutive_failures: u32) -> Duration {
    let exponent = consecutive_failures.saturating_sub(1);
    doubled(FAILURE_BASE, exponent, FAILURE_MAX)
}

/// Whether an event in a checkout's git directory can have moved `HEAD` or the
/// index. Git replaces `HEAD` by renaming `HEAD.lock`; a soft reset unlinks
/// it after moving the branch.
#[must_use]
pub fn head_event(file_name: &str, removed: bool) -> bool {
    file_name == "HEAD" || file_name == "index" || (file_name == "HEAD.lock" && removed)
}

/// The same for a `reftable/` folder.
#[must_use]
pub fn reftable_event(file_name: &str, removed: bool) -> bool {
    file_name == "tables.list" && !removed
}

/// The remote poll's state for one checkout. Every `interval` it is asked
/// [`RemotePoll::tick`], and told how the poll went.
#[derive(Debug, Default)]
pub struct RemotePoll {
    failures: u32,
    streak: u32,
    ticks: u32,
    activity: u64,
}

impl RemotePoll {
    /// Whether this tick polls. `activity` counts what has been published for
    /// the checkout: polls that publish nothing are spaced out.
    pub fn tick(&mut self, interval: Duration, activity: u64) -> bool {
        self.ticks = self.ticks.saturating_add(1);
        let most = (IDLE_POLL_MAX.as_millis() / interval.as_millis().max(1)).max(1);
        let spacing = (1u128 << self.streak.min(30)).min(most);
        activity != self.activity || u128::from(self.ticks) >= spacing
    }

    pub fn succeeded(&mut self, activity: u64) {
        self.failures = 0;
        self.streak = if activity == self.activity {
            (self.streak + 1).min(30)
        } else {
            0
        };
        self.ticks = 0;
        self.activity = activity;
    }

    /// The wait before the next tick.
    pub fn failed(&mut self, interval: Duration, activity: u64) -> Duration {
        self.streak = 0;
        self.ticks = 0;
        self.activity = activity;
        self.failures = self.failures.saturating_add(1);
        failure_delay(self.failures, interval)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_polls_are_spaced_out_up_to_five_minutes() {
        let interval = DEFAULT_FETCH_INTERVAL;
        let mut poll = RemotePoll::default();
        let mut gaps = Vec::new();
        let mut gap = 0;
        while gaps.len() < 7 {
            gap += 1;
            if poll.tick(interval, 0) {
                poll.succeeded(0);
                gaps.push(gap);
                gap = 0;
            }
        }
        assert_eq!(gaps, [1, 2, 4, 8, 10, 10, 10]);
    }

    #[test]
    fn a_change_polls_at_once_and_resets_the_spacing() {
        let interval = DEFAULT_FETCH_INTERVAL;
        let mut poll = RemotePoll::default();
        for _ in 0..3 {
            poll.succeeded(0);
        }
        assert!(!poll.tick(interval, 0));
        assert!(poll.tick(interval, 1));
        poll.succeeded(1);
        assert!(poll.tick(interval, 1));
    }

    #[test]
    fn failures_back_off_to_fifteen_minutes() {
        let seconds: Vec<u64> = (1..8)
            .map(|n| failure_delay(n, DEFAULT_FETCH_INTERVAL).as_secs())
            .collect();
        assert_eq!(seconds, [30, 60, 120, 240, 480, 900, 900]);
    }
}
