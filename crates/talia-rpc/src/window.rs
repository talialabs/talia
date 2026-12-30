//! Upstream's output window (`apps/server/src/terminal/OutputProtocol.ts`):
//! how far a stream may run ahead of the client's `Ack`s.
//!
//! Effect alone sends one chunk and waits for its `Ack`. While a window is not
//! full, upstream acknowledges a chunk itself as soon as it has sent it.
//!
//! A terminal's window grows with the line, which upstream does since
//! 88c8676e4, newer than the pin.

use std::collections::VecDeque;
use std::time::Duration;

use serde_json::Value;

const MAX_PENDING_CHUNKS: usize = 8;
/// What a terminal's window starts with, and never goes below.
const MIN_BYTES: f64 = 64.0 * 1024.0;
/// What it may grow to. One chunk more may be under way, as a window is full
/// only once it is reached.
const MAX_BYTES: f64 = 1024.0 * 1024.0;
const MAX_TERMINAL_CHUNKS: usize = 64;
/// The longest output may queue on the line, in milliseconds: everything else
/// on the socket waits behind it, the echo of a key too.
const MAX_LINE_QUEUE: f64 = 60.0;
/// Charged per event and per chunk, so that tiny events cannot bypass the byte
/// budget.
const EVENT_OVERHEAD: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Full at a number of unacknowledged chunks.
    Count,
    /// Full at a number of bytes that follows the line, or at many chunks. Each
    /// `Ack` releases one chunk.
    Bytes,
}

/// The window a method's stream has whatever the client negotiates.
pub(crate) fn kind_of(method: &str) -> Option<Kind> {
    match method {
        "subscribeServerConfig"
        | "orchestration.subscribeShell"
        | "orchestration.subscribeThread" => Some(Kind::Count),
        "terminal.attach" | "terminal.observe" => Some(Kind::Bytes),
        _ => None,
    }
}

/// A chunk without its `Ack`.
#[derive(Debug)]
struct Sent {
    size: usize,
    /// In milliseconds, as every time here.
    at: f64,
    /// The bytes under way once it was sent.
    in_flight: usize,
}

#[derive(Debug)]
pub(crate) struct Window {
    kind: Kind,
    /// Oldest first.
    sent: VecDeque<Sent>,
    in_flight: usize,
    limit: f64,
    /// The shortest time to an `Ack` so far.
    round_trip: f64,
    acked_at: f64,
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a server's uptime in nanoseconds is a JavaScript number upstream too"
)]
fn millis(time: Duration) -> f64 {
    time.as_nanos() as f64 / 1e6
}

#[expect(clippy::cast_precision_loss, reason = "far below 2^52")]
fn float(bytes: usize) -> f64 {
    bytes as f64
}

impl Window {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            sent: VecDeque::new(),
            in_flight: 0,
            limit: MIN_BYTES,
            round_trip: f64::INFINITY,
            acked_at: 0.0,
        }
    }

    /// What a chunk of these values counts against the byte budget.
    pub(crate) fn charge(&self, values: &[Value]) -> usize {
        match self.kind {
            Kind::Count => 0,
            Kind::Bytes => values
                .iter()
                .fold(EVENT_OVERHEAD, |total, value| total + event_size(value)),
        }
    }

    pub(crate) fn push(&mut self, size: usize, now: Duration) {
        let now = millis(now);
        // The line can change while a terminal is quiet, so it is measured anew.
        if self.sent.is_empty() && now - self.acked_at > MAX_LINE_QUEUE {
            self.limit = MIN_BYTES;
            self.round_trip = f64::INFINITY;
        }
        self.in_flight += size;
        self.sent.push_back(Sent {
            size,
            at: now,
            in_flight: self.in_flight,
        });
    }

    pub(crate) fn is_full(&self) -> bool {
        match self.kind {
            Kind::Count => self.sent.len() >= MAX_PENDING_CHUNKS,
            Kind::Bytes => {
                self.sent.len() >= MAX_TERMINAL_CHUNKS || float(self.in_flight) >= self.limit
            }
        }
    }

    /// Takes one client `Ack`, which stands for `ack_window` chunks unless
    /// bytes are counted.
    pub(crate) fn acknowledge(&mut self, ack_window: usize, now: Duration) {
        match self.kind {
            Kind::Count => {
                self.sent.drain(..ack_window.min(self.sent.len()));
            }
            Kind::Bytes => self.measure(millis(now)),
        }
    }

    /// The bytes under way over the time until their `Ack` is a rate the line
    /// can carry. The window holds that rate for one round trip, which keeps a
    /// distant client's line busy, and a queue of at most another one, so that
    /// a near client gets no more than it needs and a slow line does not fill.
    fn measure(&mut self, now: f64) {
        let Some(chunk) = self.sent.pop_front() else {
            return;
        };
        self.in_flight -= chunk.size;
        self.acked_at = now;
        let elapsed = (now - chunk.at).max(f64::EPSILON);
        self.round_trip = self.round_trip.min(elapsed);
        let queue = self.round_trip.min(MAX_LINE_QUEUE);
        let then = float(chunk.in_flight);
        let carried = then / elapsed * (self.round_trip + queue);
        let limit = if carried > then {
            self.limit.max(carried)
        } else {
            self.limit.min(carried)
        };
        self.limit = limit.clamp(MIN_BYTES, MAX_BYTES);
    }
}

/// Upstream's `queuedSize` of a terminal event.
fn event_size(event: &Value) -> usize {
    let length =
        |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map_or(0, str::len);
    let mut size = EVENT_OVERHEAD;
    if event.get("threadId").is_some() {
        size += length(event, "threadId") + length(event, "terminalId");
    }
    size += match event.get("type").and_then(Value::as_str) {
        Some("output") => length(event, "data"),
        Some("error") => length(event, "message"),
        Some("activity") => length(event, "label"),
        Some("cleared") => length(event, "pendingControlSequence"),
        _ => event.get("snapshot").map_or(0, |snapshot| {
            [
                "threadId",
                "terminalId",
                "history",
                "cwd",
                "worktreePath",
                "label",
                "sessionGeneration",
            ]
            .iter()
            .map(|key| length(snapshot, key))
            .sum()
        }),
    };
    size
}
