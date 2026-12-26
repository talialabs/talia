//! `welcome` and `ready`: a subscriber gets the latest of each, then the later
//! ones.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{HookError, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::ServerLifecycleStreamEvent;
use talia_kernel::LifecycleNotices;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::config::with_installation;

#[derive(Default)]
struct State {
    sequence: u64,
    /// The latest event of each type, by sequence.
    latest: Vec<Value>,
}

pub(crate) struct Lifecycle {
    state: Mutex<State>,
    live: broadcast::Sender<Value>,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            live: broadcast::Sender::new(16),
        }
    }
}

impl Lifecycle {
    pub(crate) fn publish(&self, kind: &str, payload: Value) -> Result<(), HookError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let event = json!({
            "version": 1,
            "sequence": state.sequence + 1,
            "type": kind,
            "payload": payload,
        });
        let capabilities = "/payload/environment/capabilities";
        let event = with_installation(event, capabilities, |event| {
            serde_json::to_value(serde_json::from_value::<ServerLifecycleStreamEvent>(event)?)
        })?;
        state.sequence += 1;
        state.latest.retain(|other| other["type"] != kind);
        state.latest.push(event.clone());
        // Nobody listening is fine.
        let _ = self.live.send(event);
        Ok(())
    }

    fn subscribe(&self) -> (Vec<Value>, broadcast::Receiver<Value>) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (state.latest.clone(), self.live.subscribe())
    }
}

impl LifecycleNotices for Lifecycle {
    fn publish_notice(&self, kind: &str, payload: Value) {
        if let Err(error) = self.publish(kind, payload) {
            tracing::warn!(%error, kind, "could not tell the clients");
        }
    }
}

pub(crate) struct LifecycleStream(pub Arc<Lifecycle>);

#[async_trait]
impl Streaming for LifecycleStream {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let (latest, mut live) = self.0.subscribe();
        if !latest.is_empty() {
            sink.send(latest).await?;
        }
        loop {
            let event = tokio::select! {
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
                event = live.recv() => event,
            };
            match event {
                Ok(event) => sink.send(vec![event]).await?,
                // Only the latest of a type matters, and more follow.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return Err(RpcError::Interrupted),
            }
        }
    }
}
