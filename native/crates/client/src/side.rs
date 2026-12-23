//! `/side` and `/btw` as a whole message (`composerTrigger.ts`), which start a side chat with the
//! rest of it.

/// What the web app sends for a message that is only attachments
/// (`ATTACHMENT_ONLY_BOOTSTRAP_PROMPT`).
pub const ATTACHMENTS_ONLY: &str = "[User attached one or more files without additional text. \
                                    Respond using the conversation context and the attached files.]";

/// White space as JavaScript's `\s` and `trim` have it.
fn space(c: char) -> bool {
    c == '\u{feff}' || c != '\u{85}' && c.is_whitespace()
}

/// `name` at the start, in any case, followed by space or nothing: what stands after it.
fn command<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let head = text.get(..name.len())?;
    let rest = &text[name.len()..];
    (head.eq_ignore_ascii_case(name) && rest.chars().next().is_none_or(space)).then_some(rest)
}

/// White space, but no new line.
fn blanks(text: &str) -> &str {
    text.trim_start_matches(|c| c != '\n' && space(c))
}

/// `parseSideChatCommand`: what follows the command, as `trimMessageText` leaves it.
#[must_use]
pub fn parse(text: &str) -> Option<String> {
    let text = text.trim_matches(space);
    let mut rest = command(text, "/side").or_else(|| command(text, "/btw"));
    // `/btw /btw` is one command.
    if command(text, "/btw").is_some() {
        while let Some(again) = rest.and_then(|rest| {
            let after = blanks(rest);
            (after.len() < rest.len())
                .then(|| command(after, "/btw"))
                .flatten()
        }) {
            rest = Some(again);
        }
    }
    rest.map(|rest| trimmed(blanks(rest)))
}

/// `trimMessageText`: the indent of a first line stays in a message of several lines, unless it
/// is a command.
fn trimmed(text: &str) -> String {
    // The blank lines in front.
    let lead = text.len() - text.trim_start_matches(space).len();
    let from = text[..lead].rfind('\n').map_or(0, |at| at + 1);
    let kept = text[from..].trim_end_matches(space);
    let body = kept.trim_start_matches(space);
    let slash = body.strip_prefix('/').is_some_and(|rest| {
        let name = rest.find(|c| c == '/' || space(c)).unwrap_or(rest.len());
        name > 0 && !rest[name..].starts_with('/')
    });
    if kept.contains('\n') && !slash {
        kept.to_owned()
    } else {
        body.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_command_is_read_as_the_web_app_reads_it() {
        let text = include_str!("../tests/upstream/expected/side.json");
        let expected: Value = serde_json::from_str(text).expect("the recorded answers");
        let cases = expected.as_array().expect("cases");
        let wrong: Vec<String> = (cases.iter())
            .filter_map(|case| {
                let text = case["text"].as_str().expect("a text");
                let found = parse(text).map_or(Value::Null, Value::from);
                (found != case["prompt"])
                    .then(|| format!("{text:?}: {found} != {}", case["prompt"]))
            })
            .collect();
        assert!(cases.len() > 40 && wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
