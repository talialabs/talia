//! `/feedback` in a Codex thread (`client-runtime/src/state/threadFeedback.ts`): the words that ask
//! for it, the request and what the server answers. The server sends Codex's logs to OpenAI.

use serde_json::{Value, json};

pub const UPLOAD: &str = "provider.uploadFeedback";

const COMMAND: &str = "/feedback";

/// The message as `/feedback`, with the reason if one follows; `None` for any other message.
#[must_use]
pub fn command(text: &str) -> Option<Option<String>> {
    let text = text.trim_matches(space);
    let head = text.get(..COMMAND.len())?;
    if !head.eq_ignore_ascii_case(COMMAND) {
        return None;
    }
    let rest = &text[COMMAND.len()..];
    if !rest.is_empty() && !rest.starts_with(space) {
        return None;
    }
    let reason = rest.trim_matches(space);
    Some((!reason.is_empty()).then(|| reason.to_owned()))
}

/// What JavaScript counts as a blank.
fn space(letter: char) -> bool {
    letter.is_whitespace() && letter != '\u{85}' || letter == '\u{feff}'
}

#[must_use]
pub fn request(thread: &str, reason: Option<&str>) -> Value {
    let mut request = json!({"threadId": thread});
    if let Some(reason) = reason {
        request["reason"] = reason.into();
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_read_as_the_web_app_reads_it() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/feedback.json"))
                .expect("the recording");
        for case in expected.as_array().expect("a list") {
            let text = case["text"].as_str().expect("a text");
            let found = command(text).map(|reason| match reason {
                Some(reason) => json!({"reason": reason}),
                None => json!({}),
            });
            assert_eq!(found.unwrap_or(Value::Null), case["read"], "{text:?}");
        }
    }

    #[test]
    fn a_request_names_the_reason_only_where_there_is_one() {
        assert_eq!(request("t1", None), json!({"threadId": "t1"}));
        assert_eq!(
            request("t1", Some("too slow")),
            json!({"threadId": "t1", "reason": "too slow"})
        );
    }
}
