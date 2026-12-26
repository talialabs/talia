//! When to connect, and how long to wait after a failure. A state machine without a clock or a
//! socket: [`step`] says what to do, [`crate::client`] does it. The times are those of upstream's
//! `connection/supervisor.ts`.

use std::time::Duration;

use crate::failure::Failure;

/// A connection that held this long starts the waiting times from the beginning.
const STABLE_AFTER: Duration = Duration::from_secs(30);
const FIRST_LOSS: Duration = Duration::from_millis(250);
const BASE: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(300);

/// `APPROVAL_PENDING_RETRY_DELAY_MS` and `APPROVAL_PENDING_FAST_RETRIES`: somebody who is asked to
/// approve this device does it within minutes.
const APPROVAL: Duration = Duration::from_secs(4);
const APPROVALS: u32 = 150;

/// What helps where trying again does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WayOut {
    /// Nothing a person can do in this app.
    None,
    /// Pairing the server again.
    Pair,
    /// Signing in to Talia Connect again.
    SignIn,
    /// Linking the machine to the account again, on that machine.
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Connecting {
        failures: u32,
    },
    Connected {
        failures: u32,
    },
    /// A failed attempt; the next one starts by itself.
    Waiting {
        failures: u32,
        reason: Failure,
    },
    /// Trying again would fail again: the user has to do something.
    Blocked {
        reason: Failure,
        way_out: WayOut,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Opened,
    /// The attempt failed, or the open socket ended. `held` is how long it was open.
    Failed {
        reason: Failure,
        held: Option<Duration>,
    },
    Refused {
        reason: Failure,
        way_out: WayOut,
    },
    /// The server's owner has not approved this device yet, for the `waits`th time in a row.
    Unapproved {
        reason: Failure,
        waits: u32,
    },
    /// The waiting time is over.
    Due,
    /// The user asked, or a wake came while there was no connection.
    RetryNow,
    /// A failed attempt during which a wake came: it waits as the first one did, this once.
    FailedAfterWake {
        reason: Failure,
    },
    /// A wake found the open socket dead: nothing is wrong that waiting would mend.
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Connect,
    Wait(Duration),
}

impl State {
    pub const START: Self = Self::Connecting { failures: 0 };
}

/// How long to wait after this many failures.
fn ladder(failures: u32, random: f64) -> Duration {
    let ceiling = BASE * 2_u32.saturating_pow(failures + 1);
    ceiling.min(LONGEST).mul_f64(0.5 + random / 2.0)
}

/// `random` is between 0 and 1.
pub fn step(state: &mut State, event: Event, random: f64) -> Option<Effect> {
    let failures = match state {
        State::Connecting { failures }
        | State::Connected { failures }
        | State::Waiting { failures, .. } => *failures,
        State::Blocked { .. } => 0,
    };
    match event {
        Event::Opened => {
            *state = State::Connected { failures };
            None
        }
        Event::Refused { reason, way_out } => {
            *state = State::Blocked { reason, way_out };
            None
        }
        Event::FailedAfterWake { reason } => {
            *state = State::Waiting {
                failures: failures + 1,
                reason,
            };
            Some(Effect::Wait((BASE * 2).mul_f64(0.5 + random / 2.0)))
        }
        // Waiting for a person is no failure: what fails later is tried again soon.
        Event::Unapproved { reason, waits } => {
            let (failures, delay) = if waits <= APPROVALS {
                (failures, APPROVAL)
            } else {
                (failures + 1, ladder(failures, random).max(APPROVAL))
            };
            *state = State::Waiting { failures, reason };
            Some(Effect::Wait(delay))
        }
        Event::Stale => {
            *state = State::START;
            Some(Effect::Connect)
        }
        Event::Failed { reason, held } => {
            let failures = match held {
                Some(held) if held >= STABLE_AFTER => 0,
                _ => failures,
            };
            let delay = if held.is_some() && failures == 0 {
                FIRST_LOSS.mul_f64(0.5 + random / 2.0)
            } else {
                ladder(failures, random)
            };
            *state = State::Waiting {
                failures: failures + 1,
                reason,
            };
            Some(Effect::Wait(delay))
        }
        Event::Due | Event::RetryNow => {
            // A timer that comes late changes nothing.
            let waits = matches!(state, State::Waiting { .. });
            let asked = event == Event::RetryNow && matches!(state, State::Blocked { .. });
            if !waits && !asked {
                return None;
            }
            let failures = if event == Event::Due { failures } else { 0 };
            *state = State::Connecting { failures };
            Some(Effect::Connect)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(held: Option<u64>) -> Event {
        Event::Failed {
            reason: "gone".into(),
            held: held.map(Duration::from_secs),
        }
    }

    fn wait(state: &mut State, event: Event) -> Duration {
        match step(state, event, 1.0) {
            Some(Effect::Wait(delay)) => delay,
            other => panic!("no wait: {other:?}"),
        }
    }

    #[test]
    fn waits_grow_until_a_connection_holds() {
        let mut state = State::START;
        let mut waits = Vec::new();
        for _ in 0..10 {
            waits.push(wait(&mut state, failed(None)).as_secs());
            assert_eq!(step(&mut state, Event::Due, 1.0), Some(Effect::Connect));
        }
        assert_eq!(waits, [2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);

        // Open for a moment only: the server is not well, so the waits go on growing.
        step(&mut state, Event::Opened, 1.0);
        assert_eq!(wait(&mut state, failed(Some(1))).as_secs(), 300);
        step(&mut state, Event::Due, 1.0);
        step(&mut state, Event::Opened, 1.0);
        assert_eq!(wait(&mut state, failed(Some(30))).as_millis(), 250);
    }

    #[test]
    fn a_wake_shortens_one_wait_and_a_dead_socket_is_not_waited_for() {
        let mut state = State::START;
        for _ in 0..5 {
            wait(&mut state, failed(None));
            step(&mut state, Event::Due, 1.0);
        }
        let woken = Event::FailedAfterWake {
            reason: "gone".into(),
        };
        assert_eq!(wait(&mut state, woken).as_secs(), 2);
        step(&mut state, Event::Due, 1.0);
        // The ladder goes on where it was.
        assert_eq!(wait(&mut state, failed(None)).as_secs(), 128);
        step(&mut state, Event::Due, 1.0);
        step(&mut state, Event::Opened, 1.0);
        assert_eq!(step(&mut state, Event::Stale, 1.0), Some(Effect::Connect));
        assert_eq!(state, State::START);
    }

    #[test]
    fn a_device_that_waits_for_approval_asks_often_and_is_no_failure() {
        let mut state = State::START;
        let unapproved = |waits| Event::Unapproved {
            reason: "approve it".into(),
            waits,
        };
        for waits in [1, 2, 150] {
            assert_eq!(wait(&mut state, unapproved(waits)).as_secs(), 4);
            step(&mut state, Event::Due, 1.0);
        }
        // Then as seldom as for anything else, and never sooner than before.
        for expected in [4, 4, 8, 16] {
            assert_eq!(wait(&mut state, unapproved(151)).as_secs(), expected);
            step(&mut state, Event::Due, 1.0);
        }
        let mut state = State::START;
        wait(&mut state, unapproved(1));
        step(&mut state, Event::Due, 1.0);
        assert_eq!(wait(&mut state, failed(None)).as_secs(), 2);
    }

    #[test]
    fn a_refusal_waits_for_the_user() {
        let mut state = State::START;
        let refused = Event::Refused {
            reason: "sign in".into(),
            way_out: WayOut::Pair,
        };
        assert_eq!(step(&mut state, refused, 0.0), None);
        assert_eq!(step(&mut state, Event::Due, 0.0), None);
        assert_eq!(
            step(&mut state, Event::RetryNow, 0.0),
            Some(Effect::Connect)
        );
        assert_eq!(step(&mut state, Event::RetryNow, 0.0), None);
    }
}
