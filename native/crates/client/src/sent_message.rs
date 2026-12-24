//! The text an agent sent with `send_to_user`, which the conversation shows as its own words
//! (`sentMessageFromToolItem`).

use serde_json::Value;

use crate::tool_sentences::{result, tool_named};

/// In UTF-16 units, as the server counts them (`SEND_TO_USER_MAX_LENGTH`).
const LONGEST: usize = 4_000;

/// What a finished tool call sent, if it sent something. A call that runs or failed stays a step.
#[must_use]
pub fn of(name: &str, output: &Value, status: &str) -> Option<String> {
    // OpenCode's code mode answers for the tool its script called.
    let sends = name == "execute" || tool_named(name) == Some("send_to_user");
    if status != "completed" || !sends {
        return None;
    }
    let (Some(said), false) = result(output, 0) else {
        return None;
    };
    let text = said.get("sentMessage")?.as_str()?;
    let shown = !text.trim().is_empty() && text.encode_utf16().count() <= LONGEST;
    shown.then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sent_message_is_known_as_the_web_app_knows_it() {
        let said: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/sent_message.json"))
                .unwrap();
        for one in said.as_array().unwrap() {
            let name = one["toolName"].as_str().unwrap();
            let sent = of(name, &one["output"], "completed");
            assert_eq!(sent.as_deref(), one["sent"].as_str(), "{one}");
            for status in ["running", "failed", "cancelled"] {
                assert_eq!(of(name, &one["output"], status), None, "{status}: {one}");
            }
        }
    }
}
