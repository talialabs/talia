//! The limits right after a reset. Upstream's reading after a reset is the next
//! periodic check, and one that failed is not made up for: an account can stay
//! at what it had before the reset for as long as the network was away. Here a
//! window whose reset has passed is read again until a reading is newer than the
//! reset, soon at first and then less often, while a client looks.

use std::net::UdpSocket;
use std::sync::{Arc, Weak};
use std::time::Duration;

use talia_contracts::DateTimeUtc;
use tokio::sync::watch;

use super::{Providers, Slot, limits_of, lock};

/// Between the reset and the first reading, so that the provider has it too.
const AFTER: i64 = 5_000;
/// Between one reading that brought nothing newer and the next.
const WAITS: [i64; 7] = [5_000, 15_000, 30_000, 60_000, 60_000, 120_000, 300_000];
/// How soon it is seen that the network has come back.
const LOOK: i64 = 5_000;
/// How long a sleep is at the most while somebody looks: a computer that was
/// asleep did not count.
const AWAKE: i64 = 60_000;
/// And while nobody does, unless a client says that somebody does again.
const QUIET: i64 = 300_000;
/// Resets nearer to each other than this are one: a provider that names another
/// moment each time is not asked as if there were ever new ones.
const SAME: i64 = 600_000;
/// Between a reading and the one because of another network.
const AGAIN: i64 = 15_000;

/// Where the machine is on the network: its own address there, none while no way
/// leads out.
pub type Network = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// By the way the system would take to an address outside. Nothing is sent: the
/// addresses are those of examples (RFC 5737 and 3849).
pub fn network() -> Option<String> {
    let own = |from: &str, to: &str| {
        let socket = UdpSocket::bind(from).ok()?;
        socket.connect(to).ok()?;
        Some(socket.local_addr().ok()?.ip().to_string())
    };
    own("0.0.0.0:0", "192.0.2.1:9").or_else(|| own("[::]:0", "[2001:db8::1]:9"))
}

/// The readings since a reset that did not bring anything newer.
#[derive(Default)]
pub(super) struct Tries {
    reset: i64,
    count: usize,
    last: i64,
    network: Option<String>,
    /// The driver reads no limits alone.
    none: bool,
}

impl Tries {
    /// Whether these go on for `reset`. A new one has passed since the last
    /// reading, and well after the one before: whatever times a provider names,
    /// the readings begin anew at most once in [`SAME`].
    fn is_of(&self, reset: i64) -> bool {
        self.count > 0 && (reset <= self.last || reset - self.reset < SAME)
    }

    /// When the next reading is due, or none.
    fn due(&self, reset: i64, now: i64, network: &str) -> Option<i64> {
        if !self.is_of(reset) {
            return Some(reset + AFTER);
        }
        if self.none {
            return None;
        }
        // The clock was set back.
        if self.last > now {
            return Some(now);
        }
        if self.network.as_deref() != Some(network) {
            return Some(self.last + AGAIN);
        }
        let wait = WAITS[self.count.min(WAITS.len()) - 1];
        Some(self.last + wait)
    }

    fn ended(&mut self, reset: i64, now: i64, network: Option<String>, none: bool) {
        let goes_on = self.is_of(reset);
        let count = match goes_on {
            false => 1,
            true if self.network == network => self.count + 1,
            // Soon again on the new one, but not as after a reset.
            true => 2,
        };
        *self = Self {
            reset: if goes_on {
                reset.max(self.reset)
            } else {
                reset
            },
            count,
            last: now,
            network,
            none,
        };
    }
}

/// The latest reset that has passed and is still named, and the next to come.
#[derive(Default)]
struct Resets {
    passed: Option<i64>,
    next: Option<i64>,
}

fn millis(at: &str) -> Option<i64> {
    DateTimeUtc::parse(at).ok().map(DateTimeUtc::epoch_millis)
}

fn pause(millis: i64) -> Duration {
    Duration::from_millis(millis.unsigned_abs())
}

impl Slot {
    /// A window that names a reset in the past was not read since, or the
    /// provider has not reset it yet: either way its number is an old one.
    fn resets(&self, now: i64) -> Resets {
        let Some(limits) = limits_of(&lock(&self.snapshot)) else {
            return Resets::default();
        };
        let mut found = Resets::default();
        for window in &limits.windows {
            let Some(at) = window.resets_at.as_deref().and_then(millis) else {
                continue;
            };
            if at > now {
                found.next = Some(found.next.map_or(at, |next| next.min(at)));
            } else {
                found.passed = found.passed.max(Some(at));
            }
        }
        found
    }
}

impl Providers {
    /// Has the machine's place on the network known, so that what is due is read
    /// at once when it is back.
    pub fn watch_network(&self, network: Network) {
        let _ = self.network.set(network);
    }

    /// None while there is no network.
    fn on_network(&self) -> Option<String> {
        self.network.get().map_or(Some(String::new()), |ask| ask())
    }

    /// The reset that a reading which begins now is for, if there is one.
    pub(super) fn overdue(&self, slot: &Slot) -> Option<i64> {
        slot.resets(self.now()).passed
    }

    /// A reading of the slot's limits has ended, however it was asked for.
    /// `cause`: what was [`overdue`](Self::overdue) when it began, which counts
    /// too where the provider now names a moment that is still to come.
    /// `none`: the driver has no such reading.
    pub(super) fn tried(&self, slot: &Slot, cause: Option<i64>, none: bool) {
        let now = self.now();
        if let Some(reset) = cause.max(slot.resets(now).passed) {
            lock(&slot.tries).ended(reset, now, self.on_network(), none);
        }
    }

    /// How long until the limits are to be read, nothing when they are due.
    fn until_reading(&self, slot: &Slot) -> i64 {
        let now = self.now();
        let resets = slot.resets(now);
        let Some(reset) = resets.passed.filter(|_| slot.is_readable()) else {
            let next = resets.next.map(|at| at + AFTER - now);
            return next.unwrap_or(AWAKE).min(AWAKE);
        };
        let Some(network) = self.on_network() else {
            return LOOK;
        };
        let due = lock(&slot.tries).due(reset, now, &network);
        due.map_or(AWAKE, |at| (at - now).clamp(0, LOOK))
    }

    /// Reads the limits of one instance after its resets, until the settings have
    /// dropped or altered it.
    pub(super) async fn follow_resets(
        self: Arc<Self>,
        slot: Weak<Slot>,
        mut every: watch::Receiver<Duration>,
    ) {
        let mut stirred = self.stirred.subscribe();
        let mut looks = self.policy.get().and_then(|policy| policy.looks());
        loop {
            stirred.borrow_and_update();
            if let Some(looks) = &mut looks {
                looks.borrow_and_update();
            }
            let on = !every.borrow_and_update().is_zero();
            let wait = {
                let Some(slot) = slot.upgrade() else {
                    return;
                };
                if !self.slots().iter().any(|kept| Arc::ptr_eq(kept, &slot)) {
                    return;
                }
                if on && self.wanted(&slot) {
                    let wait = self.until_reading(&slot);
                    if wait <= 0 {
                        self.read_limits(&slot, true).await;
                        continue;
                    }
                    wait
                } else {
                    QUIET
                }
            };
            let looked = async {
                let heard = match &mut looks {
                    Some(looks) => looks.changed().await.is_ok(),
                    None => false,
                };
                if !heard {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                () = self.clock().sleep(pause(wait)) => {}
                _ = stirred.changed() => {}
                () = looked => {}
                changed = every.changed() => if changed.is_err() {
                    return;
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_that_brings_nothing_is_repeated_less_and_less_often() {
        let mut tries = Tries::default();
        let reset = 1_000_000;
        let mut now = tries.due(reset, reset, "home").unwrap();
        let mut asked = Vec::new();
        while now < reset + 3_600_000 {
            asked.push((now - reset) / 1000);
            tries.ended(reset, now, Some("home".to_owned()), false);
            now = tries.due(reset, now, "home").unwrap();
        }
        assert_eq!(asked[..8], [5, 10, 25, 55, 115, 175, 295, 595]);
        assert_eq!(asked.len(), 18);
        // Another network is no failure of this one's, but no reason to hurry each time.
        let last = tries.last;
        assert_eq!(tries.due(reset, now, "train"), Some(last + AGAIN));
        // A provider that always names a moment ago is asked no more often for that.
        let again = tries.due(reset + 300_000, now, "home").unwrap();
        assert!(again >= now);
        // The next window's reset is another.
        let next = reset + 5 * 3_600_000;
        assert_eq!(tries.due(next, next, "home"), Some(next + AFTER));
    }

    /// The readings of an hour that all name the reset `names` says.
    fn hour(names: impl Fn(i64) -> i64) -> usize {
        let start = 100 * 3_600_000;
        let mut tries = Tries::default();
        let (mut now, mut reset, mut count) = (start, start, 0);
        while now < start + 3_600_000 {
            if reset > now {
                now = reset;
                continue;
            }
            let due = tries.due(reset, now, "home").unwrap();
            if due > now {
                now = due;
                continue;
            }
            count += 1;
            assert!(count < 1_000, "it goes round");
            let cause = reset;
            reset = names(now);
            let passed = Some(reset).filter(|at| *at <= now);
            let reset = passed.unwrap_or(cause).max(cause);
            tries.ended(reset, now, Some("home".to_owned()), false);
        }
        count
    }

    #[test]
    fn no_time_a_provider_names_makes_it_go_round() {
        assert_eq!(hour(|_| 100 * 3_600_000), 18, "ever the old one");
        assert!(hour(|now| now + 3_000) <= 19, "a moment ahead");
        assert!(hour(|now| now - 3_000) <= 19, "a moment ago");
        // Now one, now the other.
        let swings = |now: i64| {
            now - if now / 1_000 % 2 == 0 {
                60_000
            } else {
                1_500_000
            }
        };
        assert!(hour(swings) <= 19, "to and fro");
    }
}
