//! What some agents do with requests and updates of their own, beside the
//! protocol's (`steering`, `compactSession`, `forkFromTurn`,
//! `cancelAfterPromptStarts` of `AcpAdapterFlavor`).

use std::time::Duration;

use serde_json::Value;

use crate::error::AcpError;

/// Queues a message into the running turn.
pub trait Steering: Send + Sync {
    /// The request that queues `text`, by method and params.
    fn request(&self, session: &str, text: &str) -> (&'static str, Value);
    /// The agent's id for the message, which [`Self::injected`] reads again.
    /// `None` where the running turn reads the message once the request is
    /// answered.
    fn queued(&self, answer: &Value) -> Result<Option<String>, AcpError>;
    /// The id of a queued message the update says the agent has read.
    fn injected(&self, update: &Value) -> Option<String>;
}

/// An agent that can drop a cancel, or a steer, sent just after a prompt.
pub trait PromptStart: Send + Sync {
    /// Whether the update shows that the agent runs the prompt.
    fn shows(&self, update: &Value) -> bool;
    /// The longest a Stop or a steer waits for that.
    fn bound(&self) -> Duration;
}

/// Shortens the history with the agent's own request, for an agent that
/// answers a `/compact` prompt as chat.
pub trait Compaction: Send + Sync {
    /// Whether the agent that greeted so has the request.
    fn supported(&self, initialized: &Value) -> bool;
    fn request(&self, session: &str) -> (&'static str, Value);
    /// Whether the answer says it was done.
    fn compacted(&self, answer: &Value) -> Result<(), AcpError>;
}

/// Forks from an earlier turn, which the agent names.
pub trait TurnFork: Send + Sync {
    /// Whether the agent that greeted so can.
    fn supported(&self, initialized: &Value) -> bool;
    /// The agent's id for the running turn's prompt, from an update.
    fn native_turn(&self, update: &Value) -> Option<String>;
    /// The `_meta` of the `session/fork` that keeps the session up to the
    /// turn of that id.
    fn meta(&self, native: &str) -> Value;
}
