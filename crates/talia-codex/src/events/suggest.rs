//! What a prediction of the next message needs to know of the turn before it.

use std::sync::Arc;

use talia_provider::{StartTurn, TurnMessage};

use super::Action;
use super::turn::Turn;

/// A run that ended well, for `samplePromptSuggestion`.
#[derive(Debug)]
pub(crate) struct Suggestion {
    pub native_thread: String,
    pub turn: String,
    pub input: Arc<StartTurn>,
    /// The last steer Codex recorded.
    pub steer: Option<Arc<TurnMessage>>,
    /// The speed that was set while the turn ran.
    pub tier: Option<String>,
}

impl Action {
    pub(super) fn suggest(turn: &Turn) -> Self {
        Self::Suggest(Box::new(Suggestion {
            native_thread: turn.native_thread.clone(),
            turn: turn.native.clone(),
            input: Arc::clone(&turn.input),
            steer: turn.last_steer.clone(),
            tier: turn.service_tier.clone(),
        }))
    }
}
