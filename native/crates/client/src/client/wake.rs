//! What tries a connection sooner than its own timers would: the window is seen again, the network
//! is back, the machine woke. As upstream's `connection/wakeups.ts` and `supervisor.ts`: what waits
//! or was given up connects at once, and what is connected is asked whether it still is.

use std::time::{Duration, SystemTime};

use tokio::time::Instant;

use super::silence::SILENT_AFTER;
use super::*;
use crate::internet::Internet;
use crate::places::actions::address::is_private;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// The window shows again, or has the keyboard again.
    Seen,
    /// The network changed, or is back.
    Network,
    /// The machine slept and woke.
    Slept,
}

/// Upstream's focus never reaches its connection. Here it does, and so not more often than this.
const SEEN_EVERY: Duration = Duration::from_secs(5);
/// The clock on the wall ran this much further than the one that stands still while the machine
/// sleeps: it slept, whether or not the system said so.
const SLEPT: Duration = Duration::from_secs(20);
/// While there is no connection the two clocks are compared this often.
pub(super) const LOOK_EVERY: Duration = Duration::from_secs(10);

pub(super) struct Wakes {
    /// The clock on the wall. A test sets it forward.
    pub(super) wall: Box<dyn Fn() -> SystemTime + Send>,
    /// Both clocks when they were last compared.
    last: (SystemTime, Instant),
    seen: Option<Instant>,
}

impl Default for Wakes {
    fn default() -> Self {
        Self {
            wall: Box::new(SystemTime::now),
            last: (SystemTime::now(), Instant::now()),
            seen: None,
        }
    }
}

impl Wakes {
    /// Whether the machine has slept since the last call.
    pub(super) fn slept(&mut self) -> bool {
        let now = ((self.wall)(), Instant::now());
        let (wall, ticked) = std::mem::replace(&mut self.last, now);
        let ran = now.0.duration_since(wall).unwrap_or_default();
        let slept = ran > now.1.duration_since(ticked) + SLEPT;
        if slept {
            // What did not answer before the sleep says nothing of now.
            Internet::of_this_program().new_network();
        }
        slept
    }

    /// What to do about this one; nothing when the window was seen only a moment ago.
    pub(super) fn take(&mut self, wake: Wake) -> Option<Wake> {
        if self.slept() {
            return Some(Wake::Slept);
        }
        if wake == Wake::Seen {
            let now = Instant::now();
            if self
                .seen
                .is_some_and(|seen| now.duration_since(seen) < SEEN_EVERY)
            {
                return None;
            }
            self.seen = Some(now);
        }
        Some(wake)
    }
}

/// How long a connected server has to show that it still is (upstream's probe timeouts).
fn answer_within(wake: Wake, origin: &str) -> Duration {
    match wake {
        Wake::Seen => SILENT_AFTER,
        // Only this machine and this network answer this quickly.
        Wake::Network if near(origin) => Duration::from_secs(3),
        Wake::Network => SILENT_AFTER,
        // What is on the screen is old: a slow socket is replaced as a dead one is.
        Wake::Slept => Duration::from_millis(1500),
    }
}

fn near(origin: &str) -> bool {
    let url = url::Url::parse(origin).ok();
    url.as_ref()
        .and_then(url::Url::host_str)
        .is_some_and(|host| is_private(host) && !host.ends_with(".ts.net"))
}

impl Worker {
    /// Asks a connected server whether it still is one.
    pub(super) async fn probe(&mut self, link: &mut Link, wake: Wake) -> Result<(), Ended> {
        if wake != Wake::Seen {
            self.gate.clear_idle();
        }
        if wake == Wake::Slept {
            link.out.slept();
            // What was found out before says nothing any more. The app may hear of this sleep later than
            // the clocks here tell of it.
            self.signs.add();
        }
        let within = answer_within(wake, &self.gate.keys().origin());
        self.doubt_woken(link, wake, within).await
    }
}

#[cfg(test)]
pub(super) mod tests;
