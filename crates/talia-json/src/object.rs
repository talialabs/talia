//! The JSON object inside a model's reply (`extractJsonObject` of
//! `schemaJson.ts`): models put prose and fences around it.

use serde_json::Value;

/// The first balanced `{…}` of a reply that reads as an object with members, or
/// else the reply itself.
pub fn first_object(text: &str) -> &str {
    let mut empty = None;
    for (start, _) in text.match_indices('{') {
        let Some(candidate) = balanced(&text[start..]) else {
            continue;
        };
        match serde_json::from_str::<Value>(candidate) {
            Ok(Value::Object(members)) if !members.is_empty() => return candidate,
            Ok(Value::Object(_)) => empty = empty.or(Some(candidate)),
            _ => {}
        }
    }
    empty.unwrap_or(text)
}

/// The text up to the brace that closes the one it starts with.
fn balanced(text: &str) -> Option<&str> {
    let (mut depth, mut quoted, mut escaped) = (0_u32, false, false);
    for (at, character) in text.char_indices() {
        match character {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '{' if !quoted => depth += 1,
            '}' if !quoted => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[..=at]);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::first_object;

    #[test]
    fn the_object_of_a_reply_is_found_among_prose() {
        let reply = "Use the \"{\" sign, then {} or:\n```json\n{\"title\": \"a } b\"}\n```";
        assert_eq!(first_object(reply), "{\"title\": \"a } b\"}");
        assert_eq!(first_object("no object"), "no object");
    }
}
