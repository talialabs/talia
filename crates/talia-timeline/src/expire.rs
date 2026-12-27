//! What a tool call keeps when its output is deleted from the history
//! (`expireToolItemOutput`, `toolItemStorage.ts`, upstream 82b9c8121).

use std::borrow::Cow;

use serde_json::Value;
use talia_json::utf16::lone_surrogate;
use talia_model::TurnItem;
use talia_prims::js;

use crate::tool_output::{command_output_indicates_failure, compact_dynamic_output, output_image};

const MAX_INPUT: usize = 4 * 1024;
/// Room for the note on how much was removed.
const NOTE: usize = 64;
const MAX_DEPTH: usize = 32;
/// `HANDOFF_COMMAND_OUTPUT_CHARS`: verdicts are at the end of an output.
const COMMAND_OUTPUT: usize = 2_000;

fn units(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

/// Without the first half of a character that was cut in two.
fn whole_end(text: &str) -> &str {
    let half = |ch: char| lone_surrogate(ch).is_some_and(|unit| (0xD800..0xDC00).contains(&unit));
    text.strip_suffix(half).unwrap_or(text)
}

/// Without the second half of one.
fn whole_start(text: &str) -> &str {
    let half = |ch: char| lone_surrogate(ch).is_some_and(|unit| (0xDC00..0xE000).contains(&unit));
    text.strip_prefix(half).unwrap_or(text)
}

/// Both ends of a text that is over [`MAX_INPUT`]. The answer never is.
fn ends(text: &str) -> Cow<'_, str> {
    let length = js::utf16_len(text);
    if length <= MAX_INPUT {
        return Cow::Borrowed(text);
    }
    let side = units((MAX_INPUT - NOTE) / 2);
    let (head, tail) = (js::slice(text, 0, Some(side)), js::slice(text, -side, None));
    let (head, tail) = (whole_end(&head), whole_start(&tail));
    let removed = length - js::utf16_len(head) - js::utf16_len(tail);
    Cow::Owned(format!("{head}\n[{removed} characters removed]\n{tail}"))
}

/// Shortens each text inside `value`. Half an image is of no use, so images
/// stay whole.
fn shorten(value: &mut Value, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    match value {
        Value::String(text) => {
            if let Cow::Owned(short) = ends(text) {
                *text = short;
            }
        }
        Value::Array(entries) => entries
            .iter_mut()
            .for_each(|entry| shorten(entry, depth + 1)),
        Value::Object(_) if output_image(value).is_some() => {}
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|entry| shorten(entry, depth + 1)),
        _ => {}
    }
}

/// The call and how it ended, without its long input and output. `None` for an
/// item that is not a tool call.
#[must_use]
pub fn without_output(item: &TurnItem) -> Option<TurnItem> {
    match item {
        TurnItem::CommandExecution(command) => {
            let mut command = command.clone();
            let output = command.output.as_ref().and_then(Option::as_deref);
            // The end that stays may no longer say that it failed.
            let failed = !matches!(command.exit_code, Some(Some(_)))
                && (command.output_indicates_failure == Some(Some(true))
                    || output.is_some_and(command_output_indicates_failure));
            let short = output
                .filter(|output| js::utf16_len(output) > COMMAND_OUTPUT)
                .map(|output| {
                    let tail = js::slice(output, -units(COMMAND_OUTPUT), None);
                    format!("[truncated]\n{}", whole_start(&tail))
                });
            if let Some(short) = short {
                command.output = Some(Some(short));
            }
            command.input = ends(&command.input).into_owned();
            if failed {
                command.output_indicates_failure = Some(Some(true));
            }
            Some(TurnItem::CommandExecution(command))
        }
        TurnItem::DynamicTool(call) => {
            let mut call = call.clone();
            let name = call.tool_name.as_ref().map(|name| name.as_str());
            // The summaries and links of the timeline read this form.
            let output = call.output.as_ref().and_then(Option::as_ref);
            call.output = output
                .and_then(|output| compact_dynamic_output(output, name))
                .map(Some);
            shorten(&mut call.input, 0);
            call.output_expired = Some(Some(true));
            Some(TurnItem::DynamicTool(call))
        }
        _ => None,
    }
}

/// Whether the output of the item was deleted. Who asks for such an item gets
/// none, which clients show as no longer available (`isToolOutputExpired`).
#[must_use]
pub fn is_expired(item: &TurnItem) -> bool {
    matches!(item, TurnItem::DynamicTool(call) if call.output_expired == Some(Some(true)))
}
