//! What is sent to have a transcript cleaned (`cleanupContext` and
//! `postProcessEnvironmentTranscript`): the words, the draft near where they go, the dictionary.

use serde_json::{Value, json};

/// The most of the draft that goes along before, within and after the selection, as JavaScript
/// counts.
const NEAR: usize = 1_024;

/// What "Custom" instructions start from: the server's own built-in ones.
pub const DEFAULT_INSTRUCTIONS: &str =
    include_str!("../../../../../crates/talia-speech/src/cleanup_prompt.txt");

/// The longest correction cue and the longest instructions, as JavaScript counts them.
pub const CUE: usize = 50;
pub const INSTRUCTIONS: usize = 10_000;

/// `text` as far as `most` UTF-16 units reach.
#[must_use]
pub fn within(text: &str, most: usize) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|one| {
            units += one.len_utf16();
            units <= most
        })
        .collect()
}

/// The text around the selection `start..end` (bytes of `text`), and the selection within it in
/// UTF-16 units. A character that a limit would cut in half is left out.
#[must_use]
pub fn cleanup_context(text: &str, start: usize, end: usize) -> (String, usize, usize) {
    let floor = |mut at: usize| {
        at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let start = floor(start);
    let end = floor(end).max(start);
    let last = |part: &str| {
        let (mut units, mut from) = (0, part.len());
        for (at, one) in part.char_indices().rev() {
            units += one.len_utf16();
            if units > NEAR {
                break;
            }
            from = at;
        }
        part[from..].to_owned()
    };
    let first = |part: &str| {
        let mut units = 0;
        part.chars()
            .take_while(|one| {
                units += one.len_utf16();
                units <= NEAR
            })
            .collect::<String>()
    };
    let before = last(&text[..start]);
    let selected = first(&text[start..end]);
    let after = first(&text[end..]);
    let from = before.encode_utf16().count();
    let to = from + selected.encode_utf16().count();
    (before + &selected + &after, from, to)
}

/// The body of `POST /api/voice/post-process`. `custom`: the person's own instructions, where they
/// chose them.
#[must_use]
pub fn cleanup_body(
    transcript: &str,
    text: &str,
    selection: (usize, usize),
    words: &[Value],
    custom: (bool, &str),
    cue: &str,
) -> Value {
    let (text, start, end) = cleanup_context(text, selection.0, selection.1);
    let mode = if custom.0 { "custom" } else { "default" };
    let mut body = json!({
        "transcript": transcript,
        "draft": { "text": text, "selection": { "start": start, "end": end } },
        "options": {
            "speechCustomWords": words,
            "speechPostProcessingPrompt": { "mode": mode, "customInstructions": custom.1 },
        },
    });
    if !cue.trim().is_empty() {
        body["options"]["speechCorrectionWord"] = cue.into();
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_draft_near_the_words_goes_as_the_web_app_takes_it() {
        let cases = include_str!("../../tests/upstream/expected/cleanup.json");
        let cases: Vec<Value> = serde_json::from_str(cases).expect("cases");
        for case in cases {
            let at = |name: &str| usize::try_from(case[name].as_u64().expect(name)).expect(name);
            let text = case["text"].as_str().expect("text");
            let (sent, start, end) = cleanup_context(text, at("start"), at("end"));
            let ours = json!({ "text": sent, "selection": { "start": start, "end": end } });
            assert_eq!(ours, case["sent"]);
        }
    }
}
