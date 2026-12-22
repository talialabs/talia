//! Keeps what `agy` reports about a tool within limits
//! (`sanitizeAntigravityToolPayload` of `AntigravityProtocol.ts`).

use serde_json::Value;
use talia_acp::js::{Object, head, tail};
use talia_prims::js::utf16_len;

pub const TEXT_LIMIT: usize = 8_000;
pub const TEXT_CUT: &str = "[Earlier output truncated]\n\n";
pub const COMMAND_CUT: &str = "\n\n[Command truncated]";

const MAX_IMAGES: usize = 8;
const MAX_IMAGE_BASE64: usize = (10 * 1024 * 1024_usize).div_ceil(3) * 4;

pub fn text(text: &str, limit: usize) -> String {
    if utf16_len(text) <= limit {
        return text.to_owned();
    }
    format!("{TEXT_CUT}{}", tail(text, limit))
}

/// Text cut once is not cut again.
pub fn output(value: &str, limit: usize) -> String {
    if utf16_len(value) <= limit + TEXT_CUT.len() && value.starts_with(TEXT_CUT) {
        return value.to_owned();
    }
    text(value, limit)
}

/// The program and its target are at the start of a command, so that is kept.
pub fn command(text: &str, limit: usize) -> String {
    let len = utf16_len(text);
    if len <= limit || (len <= limit + COMMAND_CUT.len() && text.ends_with(COMMAND_CUT)) {
        return text.to_owned();
    }
    let kept = head(text, limit);
    format!(
        "{}{COMMAND_CUT}",
        kept.strip_suffix('\u{fffd}').unwrap_or(&kept)
    )
}

/// What one payload may still take up.
pub struct Budget {
    nodes: usize,
    text: usize,
    images: usize,
}

impl Budget {
    pub fn payload() -> Self {
        Self {
            nodes: 512,
            text: 64_000,
            images: MAX_IMAGES,
        }
    }

    pub fn content() -> Self {
        Self {
            nodes: 512,
            text: 32_000,
            images: MAX_IMAGES,
        }
    }
}

fn is_kept_image(data: &str) -> bool {
    let body = data.trim_end_matches('=');
    (1..=MAX_IMAGE_BASE64).contains(&data.len())
        && data.len().is_multiple_of(4)
        && data.len() - body.len() <= 2
        && !body.is_empty()
        && body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}

/// `sanitizeToolValue`
pub fn value(
    given: &Value,
    budget: &mut Budget,
    depth: usize,
    field: Option<&str>,
) -> Option<Value> {
    if depth > 12 || budget.nodes == 0 {
        return None;
    }
    budget.nodes -= 1;
    match given {
        Value::String(given) => {
            let start = given.get(..11);
            if start.is_some_and(|start| start.eq_ignore_ascii_case("data:image/"))
                || budget.text == 0
            {
                return None;
            }
            let limit = TEXT_LIMIT.min(budget.text);
            let bounded = match field {
                Some("CommandLine" | "command_line" | "commandLine" | "command") => {
                    command(given, limit)
                }
                Some(
                    "aggregatedOutput" | "combinedOutput" | "combined_output" | "output" | "text",
                ) => output(given, limit),
                _ => text(given, limit),
            };
            budget.text = budget.text.saturating_sub(utf16_len(&bounded));
            Some(Value::String(bounded))
        }
        Value::Array(entries) => {
            let mut kept = Vec::new();
            for entry in entries {
                if budget.nodes == 0 {
                    break;
                }
                kept.extend(value(entry, budget, depth + 1, None));
            }
            Some(Value::Array(kept))
        }
        Value::Object(record) => {
            let mut kept = Object::new();
            let is_image = record.get("type").is_some_and(|kind| kind == "image");
            let mime = record.get("mimeType").and_then(Value::as_str);
            for (key, entry) in record {
                if budget.nodes == 0 {
                    break;
                }
                // Screenshots do not count as text.
                if is_image
                    && key == "data"
                    && budget.images > 0
                    && entry.as_str().is_some_and(is_kept_image)
                {
                    budget.images -= 1;
                    kept.insert(key.clone(), entry.clone());
                    continue;
                }
                let bytes = is_image && (key == "data" || key == "blob");
                let image = key == "blob" && mime.is_some_and(|mime| mime.starts_with("image/"));
                let repeated = matches!(key.as_str(), "formatted_output" | "formattedOutput")
                    && ["combinedOutput", "combined_output"]
                        .iter()
                        .any(|other| record.get(*other) == Some(entry));
                if bytes || image || repeated {
                    continue;
                }
                if let Some(entry) = value(entry, budget, depth + 1, Some(key)) {
                    kept.insert(key.clone(), entry);
                }
            }
            Some(Value::Object(kept))
        }
        other => Some(other.clone()),
    }
}

pub fn payload(given: &Value) -> Option<Value> {
    value(given, &mut Budget::payload(), 0, None)
}
