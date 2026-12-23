//! What some agents do with requests and updates of their own, beside the
//! protocol's (`steering`, `cancelAfterPromptStarts` of `AcpAdapterFlavor`).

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
