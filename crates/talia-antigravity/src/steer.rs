//! When `agy` has read a message sent into a running turn
//! (`createAntigravityPromptSteerBoundary`).
//!
//! It ends each reply with a `usage_update`. A message that arrives during a
//! reply is answered in the next one, within the same turn.

use talia_acp::flavor::{Boundary, BoundaryState, Queued, SteerBoundary};
use talia_acp::js::{Object, object, text};

use crate::normalize::is_child_call;

#[derive(Debug, Default)]
pub struct ReplyBoundary {
    reply_open: bool,
    /// The next reply that ends in text answers the message.
    answering: bool,
    ends_in_text: bool,
    /// That answer is final and no longer a reply before a new message.
    answered: bool,
}

impl ReplyBoundary {
    fn opened(&mut self, state: BoundaryState) -> Boundary {
        self.reply_open = true;
        self.answered = false;
        if !state.reply_complete || !state.pending_steers {
            return Boundary::Ignore;
        }
        self.answering = true;
        Boundary::Release
    }
}

impl SteerBoundary for ReplyBoundary {
    fn queued(&mut self, prompt_settled: bool, pending_steers: bool, answered: bool) -> Queued {
        if !self.reply_open && !pending_steers && (answered || self.answered) {
            self.answering = true;
            return Queued::FinishReply;
        }
        if self.reply_open || pending_steers || !prompt_settled {
            return Queued::Defer;
        }
        self.answering = true;
        Queued::Nothing
    }

    fn update(&mut self, params: &Object, state: BoundaryState) -> Boundary {
        let update = object(params.get("update"));
        let kind = update
            .and_then(|update| text(update, "sessionUpdate"))
            .unwrap_or("");
        if kind == "usage_update" {
            self.reply_open = false;
            let ended_in_text = std::mem::take(&mut self.ends_in_text);
            if state.pending_steers {
                return Boundary::ReplyComplete;
            }
            if !self.answering || !ended_in_text {
                return Boundary::Ignore;
            }
            self.answering = false;
            self.answered = true;
            return Boundary::FinishReply;
        }
        let tool = matches!(kind, "tool_call" | "tool_call_update");
        if !state.is_output || (tool && state.known_call) {
            return Boundary::Ignore;
        }
        if kind == "agent_message_chunk" {
            self.ends_in_text = true;
        } else if tool {
            self.ends_in_text = false;
        }
        self.opened(state)
    }

    fn permission(&mut self, request: Option<&Object>, state: BoundaryState) -> Boundary {
        // A request for a call that is already shown, or a subagent's, is no
        // new reply. A question of the agent always is one.
        if let Some(request) = request {
            let call = object(request.get("toolCall")).and_then(|call| text(call, "toolCallId"));
            let session = text(request, "sessionId").unwrap_or("");
            if state.known_call || call.is_some_and(|call| is_child_call(call, session)) {
                return Boundary::Ignore;
            }
        }
        self.opened(state)
    }

    fn resumed(&mut self) {
        self.reply_open = true;
        self.answered = false;
    }
}
