//! A connection driven in memory, with time a test moves.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_prims::ManualClock;
use talia_rpc::{Connection, ConnectionContext, Frame, Options, Router, close_code};
use tokio::sync::mpsc;

use crate::toy;

pub struct Session {
    pub connection: Connection,
    pub clock: ManualClock,
    frames: mpsc::UnboundedReceiver<Frame>,
}

impl Session {
    pub fn new(router: Router, context: ConnectionContext, options: Options) -> Self {
        let clock = ManualClock::default();
        let (connection, mut outbound) =
            Connection::new(Arc::new(router), context, options, Arc::new(clock.clone()));
        let (sent, frames) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(frame) = outbound.next().await {
                if sent.send(frame).is_err() {
                    break;
                }
            }
        });
        Self {
            connection,
            clock,
            frames,
        }
    }

    /// One with the toy methods and `headers` on its upgrade request.
    pub fn toy(query: &str, headers: Vec<(String, String)>) -> Self {
        let revoke = toy::Revoke::default();
        let mut context = ConnectionContext::new().with(revoke.clone());
        context.set_headers(headers);
        let session = Self::new(toy::router(), context, Options::from_query(query));
        let handle = session.connection.handle();
        tokio::spawn(async move {
            revoke.0.notified().await;
            handle.close(close_code::NORMAL);
        });
        session
    }

    pub fn send(&mut self, message: &Value) {
        self.connection.receive(&talia_json::stringify(message));
    }

    /// Lets everything that can happen at this time happen, and returns what
    /// was sent.
    pub async fn settle(&mut self) -> Vec<Frame> {
        self.after(Duration::ZERO).await
    }

    pub async fn after(&mut self, duration: Duration) -> Vec<Frame> {
        self.clock.advance(duration).await;
        std::iter::from_fn(|| self.frames.try_recv().ok()).collect()
    }

    /// [`Self::settle`], as parsed messages.
    pub async fn messages(&mut self) -> Vec<Value> {
        self.settle().await.iter().map(parsed).collect()
    }
}

pub fn parsed(frame: &Frame) -> Value {
    let Frame::Text(text) = frame else {
        panic!("expected a message, got {frame:?}");
    };
    talia_json::parse(text).expect("the server writes JSON")
}
