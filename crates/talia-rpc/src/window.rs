//! Upstream's output window (`apps/server/src/terminal/OutputProtocol.ts`):
//! how far a stream may run ahead of the client's `Ack`s.
//!
//! Effect alone sends one chunk and waits for its `Ack`. While a window is not
//! full, upstream acknowledges a chunk itself as soon as it has sent it.

use std::collections::VecDeque;

use serde_json::Value;

const MAX_PENDING_CHUNKS: usize = 8;
const MAX_PENDING_BYTES: usize = 64 * 1024;
/// Charged per event and per chunk, so that tiny events cannot bypass the byte
/// budget.
const EVENT_OVERHEAD: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Full at a number of unacknowledged chunks.
    Count,
    /// Also full at a number of bytes, and each `Ack` releases one chunk.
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

#[derive(Debug)]
pub(crate) struct Window {
    kind: Kind,
    pending: VecDeque<usize>,
    bytes: usize,
}

impl Window {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            pending: VecDeque::new(),
            bytes: 0,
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

    pub(crate) fn push(&mut self, charge: usize) {
        self.pending.push_back(charge);
        self.bytes += charge;
    }

    pub(crate) fn is_full(&self) -> bool {
        self.pending.len() >= MAX_PENDING_CHUNKS || self.bytes >= MAX_PENDING_BYTES
    }

    /// Takes one client `Ack`, which stands for `ack_window` chunks.
    pub(crate) fn acknowledge(&mut self, ack_window: usize) {
        let count = match self.kind {
            Kind::Count => ack_window,
            Kind::Bytes => 1,
        };
        for _ in 0..count {
            let Some(charge) = self.pending.pop_front() else {
                break;
            };
            self.bytes -= charge;
        }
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
