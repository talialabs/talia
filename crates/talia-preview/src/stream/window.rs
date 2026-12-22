//! How many pictures may be on their way to a viewer
//! (`preview/PreviewFrameWindow.ts`).
//!
//! A link that carries a picture in less time than pictures arrive may have
//! several unanswered; any other gets one at a time. An empty message sent ahead
//! of a picture on an idle link returns in the link's latency, and what the
//! picture takes beyond that is its transfer time.

use std::collections::VecDeque;
use std::time::Duration;

const MOST_IN_FLIGHT: usize = 6;
/// What was measured before a silence this long says nothing.
const STALE_AFTER: Duration = Duration::from_millis(2000);
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// One picture does not decide what a link is.
const TO_SWITCH: u8 = 2;

/// Which message a viewer's answer is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acked {
    Probe,
    Frame,
}

struct Sent {
    at: Duration,
    probe: bool,
}

/// Times are on one monotonic clock.
#[derive(Default)]
pub struct Window {
    last_ack: Option<Duration>,
    latency: Option<Duration>,
    fast: bool,
    contrary: u8,
    in_flight: VecDeque<Sent>,
}

impl Window {
    fn forget_stale(&mut self, now: Duration) {
        if self
            .last_ack
            .is_some_and(|last| now.saturating_sub(last) <= STALE_AFTER)
        {
            return;
        }
        self.latency = None;
        self.fast = false;
        self.contrary = 0;
    }

    /// An idle link can be measured.
    #[must_use]
    pub fn idle(&self) -> bool {
        self.in_flight.is_empty()
    }

    #[must_use]
    pub fn fast(&self) -> bool {
        self.fast
    }

    pub fn can_send(&mut self, now: Duration) -> bool {
        self.forget_stale(now);
        self.in_flight.is_empty()
            || (self.fast
                && self.in_flight.iter().filter(|sent| !sent.probe).count() < MOST_IN_FLIGHT)
    }

    pub fn sent(&mut self, now: Duration, probe: bool) {
        self.in_flight.push_back(Sent { at: now, probe });
    }

    /// The viewer answered the oldest message.
    pub fn acked(&mut self, now: Duration) -> Option<Acked> {
        let acked = self.in_flight.pop_front()?;
        self.forget_stale(now);
        self.last_ack = Some(now);
        let round_trip = now.saturating_sub(acked.at);
        if acked.probe {
            self.latency = Some(round_trip);
            return Some(Acked::Probe);
        }
        let Some(latency) = self.latency else {
            return Some(Acked::Frame);
        };
        // A late answer is not a slow link, and an empty message whose answer
        // was held up until its picture arrived makes a slow link look fast.
        if (round_trip <= latency + FRAME_INTERVAL) == self.fast {
            self.contrary = 0;
        } else {
            self.contrary += 1;
            if self.contrary >= TO_SWITCH {
                self.fast = !self.fast;
                self.contrary = 0;
            }
        }
        Some(Acked::Frame)
    }
}
