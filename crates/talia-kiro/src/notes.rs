//! What Kiro writes around a steer and a prompt
//! (`makeKiroSteeringNoteFilter`, `isKiroPromptActivity`).

use std::collections::HashMap;

use serde_json::{Value, json};
use talia_acp::js::Object;
use talia_prims::js::trim_end;

/// How the note starts that Kiro's model ends its reply with after a steer.
/// It is meant for Kiro's own screen.
const NOTE: &str = "[STEERING steer-";

#[derive(Default)]
struct Reply {
    /// The end of a piece that may be the start of the note.
    held: String,
    in_note: bool,
}

/// The sessions a steer was read in.
#[derive(Default)]
pub(crate) struct NoteFilter {
    sessions: HashMap<String, Reply>,
}

impl NoteFilter {
    /// Drops the note from the piece of a reply in `params`.
    pub(crate) fn strip(&mut self, session: &str, params: &mut Object) {
        let Some(update) = params.get_mut("update") else {
            return;
        };
        if update["sessionUpdate"] == "session_info_update" {
            match update["_meta"]["kiro"]["kind"].as_str() {
                Some("steering_injected") => {
                    self.sessions.insert(session.to_owned(), Reply::default());
                }
                Some("steering_cleared") => {
                    self.sessions.remove(session);
                }
                _ => {}
            }
            return;
        }
        let Some(reply) = self.sessions.get_mut(session) else {
            return;
        };
        if update["sessionUpdate"] != "agent_message_chunk" || update["content"]["type"] != "text" {
            return;
        }
        if let Some(text) = update["content"]["text"].as_str() {
            let shown = reply.shown(text);
            update["content"]["text"] = json!(shown);
        }
    }
}

impl Reply {
    fn shown(&mut self, piece: &str) -> String {
        let mut all = std::mem::take(&mut self.held);
        all.push_str(piece);
        let mut pending = all.as_str();
        let mut visible = String::new();
        while !pending.is_empty() {
            if self.in_note {
                let Some(end) = pending.find(']') else {
                    break;
                };
                pending = &pending[end + 1..];
                self.in_note = false;
                continue;
            }
            if let Some(start) = pending.find(NOTE) {
                visible.push_str(trim_end(&pending[..start]));
                pending = &pending[start + NOTE.len()..];
                self.in_note = true;
                continue;
            }
            let (text, held) = pending.split_at(pending.len() - started_note(pending));
            visible.push_str(text);
            self.held = held.to_owned();
            break;
        }
        visible
    }
}

/// The length of the longest end of `text` that could still grow into the
/// note.
fn started_note(text: &str) -> usize {
    let longest = text.len().min(NOTE.len() - 1);
    let grows = |length: &usize| {
        let end = text.get(text.len() - length..);
        end.is_some_and(|end| NOTE.starts_with(end))
    };
    (1..=longest).rev().find(grows).unwrap_or(0)
}

/// Whether Kiro started the current prompt, so that a cancel is honoured: a
/// `turn_start`, or output only a running prompt brings.
pub(crate) fn shows_prompt_running(update: &Value) -> bool {
    match update["sessionUpdate"].as_str() {
        Some(
            "agent_message_chunk"
            | "agent_message"
            | "agent_thought_chunk"
            | "agent_thought"
            | "tool_call"
            | "tool_call_update"
            | "tool_call_content_chunk"
            | "plan_update",
        ) => true,
        Some("session_info_update") => update["_meta"]["kiro"]["kind"] == "turn_start",
        _ => false,
    }
}
