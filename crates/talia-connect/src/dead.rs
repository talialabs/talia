//! `cloudflared` can go on reporting connections that Cloudflare has already
//! dropped, and then its own watch never starts it again. Upstream:
//! `restartDeadConnector` in `cloud/ConnectReachability.ts`.

use std::time::Duration;

/// Cloudflare can lose sight of a tunnel for a moment. One is only started
/// again when that lasts, and after each time that did not help, later.
const LASTS: Duration = Duration::from_mins(2);
const LASTS_MOST: Duration = Duration::from_hours(1);

/// Since when Cloudflare does not know a program.
#[derive(Clone, Copy)]
struct Streak {
    pid: u32,
    since: Duration,
    /// The number of the check that began it.
    check: u64,
}

/// What the checks so far say. They are numbered as they begin.
pub(crate) struct Dead {
    streak: Option<Streak>,
    lasts: Duration,
    /// The last check that started a program again, and the last good one.
    restarted: u64,
    healthy: u64,
}

impl Default for Dead {
    fn default() -> Self {
        Self {
            streak: None,
            lasts: LASTS,
            restarted: 0,
            healthy: 0,
        }
    }
}

impl Dead {
    /// `check` reached this server; also when a newer one was faster.
    pub(crate) fn reached(&mut self, check: u64) {
        self.healthy = self.healthy.max(check);
    }

    /// Whether `check` is still the one that began the time without a
    /// connection.
    pub(crate) fn began_with(&self, check: u64) -> bool {
        self.streak.is_some_and(|streak| streak.check == check)
    }

    /// Of the newest check: the program that says it is connected while
    /// Cloudflare does not know it, if it is so. Says when to look again when
    /// that has just begun. `restart` says whether it could.
    pub(crate) fn found(
        &mut self,
        dead: Option<u32>,
        check: u64,
        now: Duration,
        restart: impl FnOnce(u32) -> bool,
    ) -> Option<Duration> {
        // What began before a good check no longer counts.
        self.streak = self.streak.filter(|streak| streak.check > self.healthy);
        if self.restarted <= self.healthy {
            self.lasts = LASTS;
        }
        let Some(pid) = dead else {
            self.streak = None;
            return None;
        };
        let Some(streak) = self.streak.filter(|streak| streak.pid == pid) else {
            let since = now;
            self.streak = Some(Streak { pid, since, check });
            return Some(now + self.lasts);
        };
        if now.saturating_sub(streak.since) >= self.lasts && restart(pid) {
            self.streak = None;
            self.lasts = (self.lasts * 2).min(LASTS_MOST);
            self.restarted = check;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_mins(1);

    /// The rest is held against upstream in `reach.rs`.
    #[test]
    fn a_good_check_counts_also_when_a_newer_one_was_faster() {
        let mut dead = Dead::default();
        let no = |_| unreachable!("it is too early");
        assert_eq!(dead.found(Some(7), 1, MINUTE, no), Some(3 * MINUTE));
        // The second is slow, and the third is done before it.
        assert_eq!(dead.found(Some(7), 3, 2 * MINUTE, no), None);
        dead.reached(2);
        assert_eq!(dead.found(Some(7), 4, 3 * MINUTE, no), Some(5 * MINUTE));
        assert!(dead.began_with(4) && !dead.began_with(1));
    }

    #[test]
    fn one_that_could_not_be_started_again_is_tried_at_the_next_check() {
        let mut dead = Dead::default();
        dead.found(Some(7), 1, Duration::ZERO, |_| unreachable!());
        assert_eq!(dead.found(Some(7), 2, 2 * MINUTE, |_| false), None);
        let mut asked = None;
        let restart = |pid| {
            asked = Some(pid);
            true
        };
        assert_eq!(dead.found(Some(7), 3, 3 * MINUTE, restart), None);
        assert_eq!(asked, Some(7));
        // The next one is given twice as long.
        let again = dead.found(Some(8), 4, 4 * MINUTE, |_| unreachable!());
        assert_eq!(again, Some(8 * MINUTE));
    }
}
