//! What only the account service can put right, once it has been wrong for too
//! long: a name that public DNS does not have any more (upstream's
//! `recoverMissingDns` in `cloud/ConnectReachability.ts`), and a tunnel that
//! does not get through, which upstream only names.

use std::time::Duration;

/// The wait until the service is asked again doubles. Who cannot put it right,
/// the service or Cloudflare being down, is asked less and less. Upstream asks
/// every half hour.
const AGAIN_FIRST: Duration = Duration::from_mins(30);
const AGAIN_MOST: Duration = Duration::from_hours(6);

/// Since when something is so, about one thing.
pub(crate) struct Since<T>(Option<(T, Duration)>);

impl<T> Default for Since<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: PartialEq> Since<T> {
    /// How long it has been so about `about`; None ends it. Another thing
    /// begins anew.
    pub(crate) fn lasted(&mut self, about: Option<T>, now: Duration) -> Option<Duration> {
        let Some(about) = about else {
            self.0 = None;
            return None;
        };
        let since = match &self.0 {
            Some((known, since)) if *known == about => *since,
            _ => {
                self.0 = Some((about, now));
                now
            }
        };
        Some(now.saturating_sub(since))
    }
}

/// How often the service may be asked.
#[derive(Default)]
pub(crate) struct Asks {
    asked: Option<Duration>,
    /// How long after that the next ask may come.
    pause: Duration,
}

impl Asks {
    /// Whether it may be asked now.
    pub(crate) fn is_due(&self, now: Duration) -> bool {
        self.asked
            .is_none_or(|asked| now.saturating_sub(asked) >= self.pause)
    }

    /// It was asked: only that counts.
    pub(crate) fn sent(&mut self, now: Duration) {
        self.pause = (self.pause * 2).clamp(AGAIN_FIRST, AGAIN_MOST);
        self.asked = Some(now);
    }

    /// This server was reached: the next time starts with the short wait.
    pub(crate) fn reached(&mut self) {
        self.pause = self.pause.min(AGAIN_FIRST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The minutes at which it may ask, when it wants to every five.
    fn asks(asks: &mut Asks, from: u64, to: u64) -> Vec<u64> {
        let wanted = (from..to).step_by(5);
        let sent = wanted.filter(|at| {
            let now = Duration::from_mins(*at);
            let due = asks.is_due(now);
            if due {
                asks.sent(now);
            }
            due
        });
        sent.collect()
    }

    #[test]
    fn the_waits_grow_up_to_six_hours() {
        let mut all = Asks::default();
        let day = asks(&mut all, 0, 24 * 60);
        assert_eq!(day, [0, 30, 90, 210, 450, 810, 1170]);
    }

    #[test]
    fn after_a_good_look_the_wait_is_half_an_hour_again() {
        let mut all = Asks::default();
        assert_eq!(asks(&mut all, 0, 100), [0, 30, 90]);
        all.reached();
        // Not at once all the same.
        assert_eq!(asks(&mut all, 100, 200), [120, 180]);
    }

    #[test]
    fn what_is_not_sent_uses_no_wait_up() {
        let all = Asks::default();
        let minute = Duration::from_mins;
        assert!(all.is_due(minute(0)) && all.is_due(minute(1)));
    }

    #[test]
    fn another_thing_is_timed_anew() {
        let minute = Duration::from_mins;
        let mut since = Since::default();
        assert_eq!(since.lasted(Some(7), minute(1)), Some(Duration::ZERO));
        assert_eq!(since.lasted(Some(7), minute(4)), Some(minute(3)));
        assert_eq!(since.lasted(Some(8), minute(5)), Some(Duration::ZERO));
        assert_eq!(since.lasted(None, minute(6)), None);
        assert_eq!(since.lasted(Some(8), minute(7)), Some(Duration::ZERO));
    }
}
