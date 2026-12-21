//! Which dynamic tool rows keep their output in the timeline
//! (`inline_work_output`; `ProjectionStore.ts:2880-2907` and
//! `packages/shared/src/toolOutput.ts`).

use serde_json::Value;
use talia_json::utf16;

/// `isInlineWorkOutput`: what the row's JSON says.
pub(crate) fn in_payload(payload_json: &str) -> bool {
    // JavaScript's `i` without `u` folds no character outside ASCII onto one
    // inside it.
    let text = payload_json.to_ascii_lowercase();
    if [
        "htmlrender",
        "t3mcpapp",
        "\"viewedimagepath\"",
        "sentmessage",
    ]
    .iter()
    .any(|needle| text.contains(needle))
    {
        return true;
    }
    let prefix = "\"toolname\":\"";
    let Some(at) = text.find(prefix) else {
        return false;
    };
    let rest = &text[at + prefix.len()..];
    [
        &["delegate", "task\""][..],
        &["send", "to", "user\""],
        &["t3", "widget", "set\""],
    ]
    .iter()
    .any(|parts| spaced(rest, parts))
}

/// Whether the parts occur with exactly one UTF-16 unit between them.
fn spaced(text: &str, parts: &[&str]) -> bool {
    let Some((first, others)) = parts.split_first() else {
        return false;
    };
    text.match_indices(first).any(|(at, found)| {
        let mut rest = &text[at + found.len()..];
        others.iter().all(|part| {
            let mut chars = rest.chars();
            let one_unit = chars.next().is_some_and(|ch| ch.len_utf16() == 1);
            match chars.as_str().strip_prefix(part) {
                Some(after) if one_unit => {
                    rest = after;
                    true
                }
                _ => false,
            }
        })
    })
}

const WIDGET_TOOL: &str = "t3_widget_set";
/// OpenCode 2 Code Mode reports a script's nested T3 calls as one item.
const CODE_MODE_TOOL: &str = "execute";

const MAX_PARSED_BYTES: usize = 16_384;
const MAX_ID_LENGTH: usize = 256;
const MAX_CONTENT_BLOCKS: usize = 32;
const MAX_ENVELOPE_DEPTH: usize = 4;
const MAX_ENVELOPE_NODES: usize = 128;
const TERMINAL_OUTPUT_MARKER: &str = "\nCommand output:\n";

/// `homeWidgetIdFromToolItem(item) !== undefined`.
pub(crate) fn saved_widget(tool_name: Option<&str>, output: Option<&Value>) -> bool {
    let named = tool_name
        .is_some_and(|name| name == CODE_MODE_TOOL || (!name.is_empty() && is_widget_set(name)));
    let Some(output) = output.filter(|_| named) else {
        return false;
    };
    let mut budget = Budget {
        bytes: MAX_PARSED_BYTES,
        nodes: MAX_ENVELOPE_NODES,
        exceeded: false,
    };
    let result = read(output, &mut budget, 0);
    !result.failed && !budget.exceeded && result.widget == Some(true)
}

struct Budget {
    bytes: usize,
    nodes: usize,
    exceeded: bool,
}

#[derive(Default)]
struct Envelope {
    /// Set when the envelope held an object: whether that names a widget.
    widget: Option<bool>,
    failed: bool,
}

/// `readResult`.
fn read(value: &Value, budget: &mut Budget, depth: usize) -> Envelope {
    let too_much = |budget: &mut Budget| {
        budget.exceeded = true;
        Envelope::default()
    };
    if depth > MAX_ENVELOPE_DEPTH || budget.nodes == 0 {
        return too_much(budget);
    }
    budget.nodes -= 1;
    match value {
        Value::String(text) => {
            let bytes: usize = text
                .chars()
                .map(|ch| utf16::lone_surrogate(ch).map_or(ch.len_utf8(), |_| 3))
                .sum();
            if bytes > budget.bytes {
                return too_much(budget);
            }
            budget.bytes -= bytes;
            let start = text.trim_start_matches(['\t', '\n', '\r', ' ']);
            if !start.starts_with(['{', '[', '"']) {
                return Envelope::default();
            }
            match talia_json::parse(text) {
                Ok(parsed) => read(&parsed, budget, depth + 1),
                Err(_) => Envelope::default(),
            }
        }
        Value::Array(blocks) => {
            if blocks.len() > MAX_CONTENT_BLOCKS {
                return too_much(budget);
            }
            let mut all = Envelope::default();
            for block in blocks {
                let text = block.as_object().and_then(|block| block.get("text"));
                let text = match text {
                    Some(Value::Object(inner)) => match inner.get("text") {
                        None | Some(Value::Null) => text,
                        inner => inner,
                    },
                    other => other,
                };
                // A block without text still costs a node.
                let result = read(text.unwrap_or(&Value::Null), budget, depth + 1);
                all.widget = all.widget.or(result.widget);
                all.failed |= result.failed;
                if budget.exceeded {
                    break;
                }
            }
            all
        }
        Value::Object(object) => {
            let get = |key: &str| object.get(key).filter(|value| !value.is_null());
            let failed = get("isError") == Some(&Value::Bool(true))
                || get("is_error") == Some(&Value::Bool(true))
                || get("_tag").and_then(Value::as_str) == Some("OrchestratorMcpFailure")
                || get("error").is_some();
            let terminal = get("output")
                .and_then(Value::as_str)
                .and_then(|output| output.split_once(TERMINAL_OUTPUT_MARKER))
                .map(|(_, after)| Value::String(after.to_owned()));
            let content = get("structuredContent")
                .or_else(|| get("content"))
                .or(terminal.as_ref());
            match content {
                Some(content) => {
                    let mut nested = read(content, budget, depth + 1);
                    nested.failed |= failed;
                    nested
                }
                None => Envelope {
                    widget: Some(names_widget(object)),
                    failed,
                },
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => Envelope::default(),
    }
}

fn names_widget(data: &serde_json::Map<String, Value>) -> bool {
    let id = match data.get("widget") {
        Some(Value::Object(widget)) => widget.get("id"),
        _ => data.get("homeWidgetId"),
    };
    id.and_then(Value::as_str).is_some_and(|id| {
        utf16::utf16_units(id).count() <= MAX_ID_LENGTH && !id.trim_matches(js_space).is_empty()
    })
}

/// What JavaScript's `\s` and `trim` take as space.
fn js_space(ch: char) -> bool {
    ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}')
}

fn strip_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// What `.+` matches up to the end.
fn rest_of_line(text: &str) -> bool {
    !text.is_empty() && !text.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// `resolveT3McpToolId(name) === "t3_widget_set"`
/// (`packages/shared/src/t3McpToolPresentation.ts:500-560`).
fn is_widget_set(name: &str) -> bool {
    let mut label = name.trim_end_matches(js_space);
    for word in ["completed", "complete"] {
        let Some(cut) = label.len().checked_sub(word.len()) else {
            continue;
        };
        let ends = label
            .get(cut..)
            .is_some_and(|end| end.eq_ignore_ascii_case(word));
        if ends && label[..cut].ends_with(js_space) {
            label = &label[..cut];
            break;
        }
    }
    let label = label.trim_matches(js_space);

    // `mcp__server__tool`
    if let Some(rest) = strip_ignore_case(label, "mcp__")
        && rest_of_line(rest)
        && let Some((at, _)) = rest.match_indices("__").find(|(at, _)| *at > 0)
        && rest.len() > at + 2
    {
        let server = &rest[..at];
        let ours = [
            "t3-code",
            "t3_code",
            "t3code",
            "t3-code-direct",
            "t3_code_direct",
        ];
        return ours.iter().any(|alias| server.eq_ignore_ascii_case(alias))
            && &rest[at + 2..] == WIDGET_TOOL;
    }

    // `server.tool`, `server:tool`, `server/tool`, `server · tool`
    let namespaced = [
        "t3-code-direct",
        "t3-code_direct",
        "t3_code-direct",
        "t3_code_direct",
        "t3-code",
        "t3_code",
        "t3code",
    ]
    .iter()
    .find_map(|server| {
        let rest = strip_ignore_case(label, server)?;
        let tool = rest.strip_prefix(['.', ':', '/']).or_else(|| {
            rest.trim_start_matches(js_space)
                .strip_prefix('·')
                .map(|tool| tool.trim_start_matches(js_space))
        })?;
        rest_of_line(tool).then_some(tool)
    });
    if let Some(tool) = namespaced {
        return tool == WIDGET_TOOL;
    }

    let candidate = prefixed(label).unwrap_or(label);
    candidate == WIDGET_TOOL
        || (strip_ignore_case(label, "t3-code-").is_some() && label.ends_with("_t3_widget_set"))
}

/// `^(?:mcp[-_]{1,2})?t3[-_ ]?code(?:__|[-_.:/ ])(.+)$`
fn prefixed(label: &str) -> Option<&str> {
    let after_mcp = strip_ignore_case(label, "mcp").and_then(|rest| {
        let rest = rest.strip_prefix(['-', '_'])?;
        Some(rest.strip_prefix(['-', '_']).unwrap_or(rest))
    });
    let rest = strip_ignore_case(after_mcp.unwrap_or(label), "t3")?;
    let rest = rest.strip_prefix(['-', '_', ' ']).unwrap_or(rest);
    let rest = strip_ignore_case(rest, "code")?;
    let single = || {
        rest.strip_prefix(['-', '_', '.', ':', '/', ' '])
            .filter(|tool| rest_of_line(tool))
    };
    rest.strip_prefix("__")
        .filter(|tool| rest_of_line(tool))
        .or_else(single)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_widget_tool_goes_by_many_names() {
        for name in [
            "t3_widget_set",
            "mcp__t3-code__t3_widget_set",
            "MCP__T3_Code_Direct__t3_widget_set completed",
            "t3-code.t3_widget_set",
            "t3code · t3_widget_set",
            "mcp_t3_code__t3_widget_set",
            "t3 code t3_widget_set",
            "t3-code-my_app_t3_widget_set",
        ] {
            assert!(is_widget_set(name), "{name}");
        }
        for name in [
            "mcp__other__t3_widget_set",
            "t3-code.my_t3_widget_set",
            "t3_widget_setcompleted",
            "widget_set",
        ] {
            assert!(!is_widget_set(name), "{name}");
        }
    }
}
