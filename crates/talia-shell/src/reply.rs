//! Which tool a tool call was, and whether its output spoke to the user
//! (`t3McpToolPresentation.ts` `resolveT3McpToolId`, `toolOutput.ts`). Only
//! the four tools the shell asks about are recognised.

use serde_json::{Map, Value};

const SERVERS: [&str; 5] = [
    "t3-code",
    "t3_code",
    "t3code",
    "t3-code-direct",
    "t3_code_direct",
];
/// The longer spellings first, so that `t3-code` does not eat `t3-code-direct`.
const NAMESPACES: [&str; 5] = [
    "t3-code-direct",
    "t3_code_direct",
    "t3-code",
    "t3_code",
    "t3code",
];

fn strip_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Whether `name`, as a provider spells it, is the server's tool `tool`.
pub(crate) fn is_tool(name: &str, tool: &str) -> bool {
    let mut label = name.trim();
    for suffix in ["complete", "completed"] {
        let end = label.len().saturating_sub(suffix.len());
        if label.is_char_boundary(end) && label[end..].eq_ignore_ascii_case(suffix) {
            let head = &label[..end];
            if head.ends_with(char::is_whitespace) {
                label = head.trim_end();
                break;
            }
        }
    }
    // `mcp__server__tool`: only this server's tools.
    if let Some(rest) = strip_ci(label, "mcp__")
        && let Some((server, called)) = rest.split_once("__")
    {
        return SERVERS.iter().any(|s| server.eq_ignore_ascii_case(s)) && called == tool;
    }
    // `t3-code.tool`, `t3_code:tool`, `t3code · tool`.
    for namespace in NAMESPACES {
        let Some(rest) = strip_ci(label, namespace) else {
            continue;
        };
        let called = rest
            .strip_prefix(['.', ':', '/'])
            .or_else(|| rest.trim_start().strip_prefix('·').map(str::trim_start));
        if let Some(called) = called {
            return called == tool;
        }
    }
    let candidate = prefixed(label).unwrap_or(label);
    if candidate == tool {
        return true;
    }
    strip_ci(label, "t3-code-").is_some()
        && label.ends_with(tool)
        && label[..label.len() - tool.len()].ends_with('_')
}

/// `mcp-t3code__tool`, `t3 code tool` and the like.
fn prefixed(label: &str) -> Option<&str> {
    let mut rest = label;
    if let Some(after) = strip_ci(label, "mcp") {
        let separators = after.len() - after.trim_start_matches(['-', '_']).len();
        if (1..=2).contains(&separators) {
            rest = &after[separators..];
        }
    }
    let rest = strip_ci(rest, "t3")?;
    let rest = rest.strip_prefix(['-', '_', ' ']).unwrap_or(rest);
    let rest = strip_ci(rest, "code")?;
    rest.strip_prefix("__")
        .or_else(|| rest.strip_prefix(['-', '_', '.', ':', '/', ' ']))
}

const MAX_PARSED_BYTES: usize = 16 * 1024;
const MAX_CONTENT_BLOCKS: usize = 32;
const MAX_DEPTH: usize = 4;
const MAX_NODES: usize = 128;
const TERMINAL_OUTPUT_MARKER: &str = "\nCommand output:\n";

struct Budget {
    bytes: usize,
    nodes: usize,
    exceeded: bool,
}

#[derive(Default)]
struct Envelope {
    data: Option<Map<String, Value>>,
    failed: bool,
}

impl Budget {
    fn exceed(&mut self) -> Envelope {
        self.exceeded = true;
        Envelope::default()
    }

    /// `readResult`: unwraps the envelopes MCP servers and providers put
    /// around a tool's result.
    fn read(&mut self, value: &Value, depth: usize) -> Envelope {
        if depth > MAX_DEPTH || self.nodes == 0 {
            return self.exceed();
        }
        self.nodes -= 1;
        match value {
            Value::String(text) => {
                if text.len() > self.bytes {
                    return self.exceed();
                }
                self.bytes -= text.len();
                let start = text.trim_start_matches(['\t', '\n', '\r', ' ']);
                if !start.starts_with(['{', '[', '"']) {
                    return Envelope::default();
                }
                match talia_json::from_str::<Value>(text) {
                    Ok(parsed) => self.read(&parsed, depth + 1),
                    Err(_) => Envelope::default(),
                }
            }
            Value::Array(blocks) => {
                if blocks.len() > MAX_CONTENT_BLOCKS {
                    return self.exceed();
                }
                let mut all = Envelope::default();
                for block in blocks {
                    let mut text = block.get("text");
                    if let Some(Value::Object(inner)) = text {
                        text = inner.get("text").filter(|v| !v.is_null()).or(text);
                    }
                    let result = self.read(text.unwrap_or(&Value::Null), depth + 1);
                    all.data = all.data.or(result.data);
                    all.failed |= result.failed;
                    if self.exceeded {
                        break;
                    }
                }
                all
            }
            Value::Object(object) => {
                let present = |key| object.get(key).filter(|v| !v.is_null());
                let failed = object.get("isError") == Some(&Value::Bool(true))
                    || object.get("is_error") == Some(&Value::Bool(true))
                    || object.get("_tag").and_then(Value::as_str) == Some("OrchestratorMcpFailure")
                    || present("error").is_some();
                let content = present("structuredContent")
                    .or_else(|| present("content"))
                    .cloned()
                    .or_else(|| {
                        let terminal = object.get("output")?.as_str()?;
                        let at = terminal.find(TERMINAL_OUTPUT_MARKER)?;
                        Some(terminal[at + TERMINAL_OUTPUT_MARKER.len()..].into())
                    });
                match content {
                    Some(content) => {
                        let nested = self.read(&content, depth + 1);
                        Envelope {
                            failed: failed || nested.failed,
                            ..nested
                        }
                    }
                    None => Envelope {
                        data: Some(object.clone()),
                        failed,
                    },
                }
            }
            _ => Envelope::default(),
        }
    }
}

fn html_render_reference(value: &Value) -> bool {
    value
        .get("attachmentId")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty() && id.encode_utf16().count() <= 256)
        && value.get("title").is_some_and(Value::is_string)
        && value.get("height").is_some_and(Value::is_number)
}

/// `isToolReply`: a sent message or a rendered page, which the user reads as
/// the agent's own words.
pub(crate) fn is_tool_reply(tool_name: Option<&str>, output: &Value) -> bool {
    let name = tool_name.unwrap_or_default();
    // OpenCode's code mode runs every tool through `execute`.
    let code_mode = name == "execute";
    let sends = code_mode || is_tool(name, "send_to_user");
    let renders = code_mode || is_tool(name, "html_render");
    if !sends && !renders {
        return false;
    }
    let mut budget = Budget {
        bytes: MAX_PARSED_BYTES,
        nodes: MAX_NODES,
        exceeded: false,
    };
    let result = budget.read(output, 0);
    let Some(data) = result.data.filter(|_| !result.failed && !budget.exceeded) else {
        return false;
    };
    let message = data.get("sentMessage").and_then(Value::as_str);
    let sent =
        message.is_some_and(|text| !text.trim().is_empty() && text.encode_utf16().count() <= 4000);
    let rendered = data.get("htmlRender").is_some_and(html_render_reference);
    (sends && sent) || (renders && rendered)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn spellings_of_a_tool() {
        for name in [
            "t3_thread_wait",
            "mcp__t3-code__t3_thread_wait",
            "t3-code.t3_thread_wait",
            "T3_Code · t3_thread_wait",
            "t3code__t3_thread_wait",
            "mcp-t3-code-t3_thread_wait",
            "t3-code-sse_t3_thread_wait",
            "t3_thread_wait completed",
        ] {
            assert!(is_tool(name, "t3_thread_wait"), "{name}");
        }
        for name in ["mcp__other__t3_thread_wait", "thread_wait", "Bash", ""] {
            assert!(!is_tool(name, "t3_thread_wait"), "{name}");
        }
    }

    #[test]
    fn replies_are_read_through_their_envelopes() {
        let sent = json!([{"type":"text","text":"{\"sentMessage\":\"Hi\"}"}]);
        assert!(is_tool_reply(Some("mcp__t3-code__send_to_user"), &sent));
        assert!(!is_tool_reply(Some("Bash"), &sent));
        assert!(!is_tool_reply(
            Some("send_to_user"),
            &json!({"isError": true, "content": sent})
        ));
        let page = json!({"htmlRender":{"attachmentId":"a","title":"t","height":10}});
        assert!(is_tool_reply(Some("html_render"), &page));
        assert!(!is_tool_reply(Some("send_to_user"), &page));
    }
}
