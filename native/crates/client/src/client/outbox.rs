//! What is written to the socket, by a task of its own: a large message on a slow link stops
//! neither the reading nor what a person presses meanwhile, which goes out after it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::SinkExt as _;
use futures_util::stream::SplitSink;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::frame::Frame as Fragment;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};
use tokio_tungstenite::tungstenite::{Bytes, Message as Frame};

use super::Socket;
use super::silence::SILENT_AFTER;

/// A longer message goes in pieces of this length, so that it is seen to move.
const PIECE: usize = 16 * 1024;
/// What the system can still hold of a written message, and the slowest link it is drained by:
/// until then a ping sent after it cannot be answered.
const HELD: usize = 4 * 1024 * 1024;
const SLOWEST_PER_SECOND: usize = 32 * 1024;
/// How long the last of a closing connection's writes is waited for.
const CLOSING: Duration = Duration::from_secs(2);

/// What the writer has to say.
pub(super) enum Wrote {
    /// A long message has left.
    Long,
    Broke(String),
}

struct Sent {
    /// Long messages that have not left yet.
    long: usize,
    /// When a piece of one last did.
    moved: Instant,
    /// Until when the system may still be sending one.
    drained: Instant,
}

enum Queued {
    Text(String),
    /// The socket's own ping, whose answer says which one it is for.
    Ping(Bytes),
    /// Dropped once all that was queued before it has been written.
    Mark(std::sync::mpsc::Sender<()>),
}

pub(super) struct Outbox {
    queue: mpsc::UnboundedSender<Queued>,
    sent: Arc<Mutex<Sent>>,
    pub(super) wrote: mpsc::UnboundedReceiver<Wrote>,
    writer: Option<JoinHandle<()>>,
}

fn lock(sent: &Mutex<Sent>) -> MutexGuard<'_, Sent> {
    sent.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Outbox {
    pub(super) fn new(sink: SplitSink<Socket, Frame>) -> Self {
        let now = Instant::now();
        let sent = Arc::new(Mutex::new(Sent {
            long: 0,
            moved: now,
            drained: now,
        }));
        let (queue, queued) = mpsc::unbounded_channel();
        let (said, wrote) = mpsc::unbounded_channel();
        let writer = tokio::spawn(write(sink, queued, Arc::clone(&sent), said));
        Self {
            queue,
            sent,
            wrote,
            writer: Some(writer),
        }
    }

    /// False when the writer is gone; it has said why.
    pub(super) fn send(&self, text: String) -> bool {
        if text.len() > PIECE {
            let mut sent = lock(&self.sent);
            if sent.long == 0 {
                sent.moved = Instant::now();
            }
            sent.long += 1;
        }
        self.queue.send(Queued::Text(text)).is_ok()
    }

    /// A ping that is answered with the same bytes.
    pub(super) fn ping(&self, mark: Bytes) {
        // Without a writer the socket ends.
        let _ = self.queue.send(Queued::Ping(mark));
    }

    /// `done` is let go of when all that was sent so far has left.
    pub(super) fn mark(&self, done: std::sync::mpsc::Sender<()>) {
        // With no writer it is let go of at once.
        let _ = self.queue.send(Queued::Mark(done));
    }

    /// A long message is under way: what was pressed since waits behind it.
    pub(super) fn busy(&self) -> bool {
        lock(&self.sent).long > 0
    }

    /// Until when silence says nothing: a ping may be waiting behind a long message that still
    /// moves.
    pub(super) fn holds(&self) -> Instant {
        let sent = lock(&self.sent);
        if sent.long > 0 {
            sent.drained.max(sent.moved + SILENT_AFTER)
        } else {
            sent.drained
        }
    }

    /// What the system held before the machine slept says nothing about silence now.
    pub(super) fn slept(&self) {
        lock(&self.sent).drained = Instant::now();
    }

    /// Writes what is queued, and says goodbye.
    pub(super) async fn close(mut self) {
        let Some(mut writer) = self.writer.take() else {
            return;
        };
        // Its end is the writer's sign.
        self.queue = mpsc::unbounded_channel().0;
        if tokio::time::timeout(CLOSING, &mut writer).await.is_err() {
            writer.abort();
        }
    }
}

impl Drop for Outbox {
    fn drop(&mut self) {
        if let Some(writer) = &self.writer {
            writer.abort();
        }
    }
}

async fn write(
    mut sink: SplitSink<Socket, Frame>,
    mut queued: mpsc::UnboundedReceiver<Queued>,
    sent: Arc<Mutex<Sent>>,
    said: mpsc::UnboundedSender<Wrote>,
) {
    while let Some(next) = queued.recv().await {
        let text = match next {
            Queued::Text(text) => text,
            Queued::Mark(done) => {
                drop(done);
                continue;
            }
            Queued::Ping(mark) => {
                if let Err(error) = sink.send(Frame::Ping(mark)).await {
                    let _ = said.send(Wrote::Broke(error.to_string()));
                    return;
                }
                continue;
            }
        };
        let length = text.len();
        let written = if length <= PIECE {
            sink.send(Frame::text(text)).await
        } else {
            pieces(&mut sink, text.into(), &sent).await
        };
        if let Err(error) = written {
            // Nobody listens when the connection is given up.
            let _ = said.send(Wrote::Broke(error.to_string()));
            return;
        }
        if length > PIECE {
            let mut sent = lock(&sent);
            sent.long -= 1;
            let seconds = length.min(HELD) / SLOWEST_PER_SECOND;
            let drained = Instant::now() + Duration::from_secs(seconds as u64);
            sent.drained = sent.drained.max(drained);
            drop(sent);
            let _ = said.send(Wrote::Long);
        }
    }
    let _ = sink.close().await;
}

/// One message in several WebSocket frames.
async fn pieces(
    sink: &mut SplitSink<Socket, Frame>,
    bytes: Bytes,
    sent: &Mutex<Sent>,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let mut from = 0;
    while from < bytes.len() {
        let to = bytes.len().min(from + PIECE);
        let kind = if from == 0 {
            Data::Text
        } else {
            Data::Continue
        };
        let piece = Fragment::message(bytes.slice(from..to), OpCode::Data(kind), to == bytes.len());
        sink.send(Frame::Frame(piece)).await?;
        lock(sent).moved = Instant::now();
        from = to;
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
