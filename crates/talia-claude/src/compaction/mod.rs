//! A compaction in the background: a copy of a session that is compacted
//! beside it, for the thread to move to once the session needs it.

pub(crate) mod files;
pub mod transcript;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::prompt::{Budget, MAX_PAGES, pdf_pages};
use transcript::Entry;

/// What the entries that a copy keeps already hold of the attachment limits
/// (`claudeRetainedBudget`).
#[must_use]
pub fn retained_budget(entries: &[&Entry]) -> Budget {
    let mut used = Budget { bytes: 0, pages: 0 };
    let size = |value: &Value| talia_json::stringify(value).len() as u64;
    for entry in entries {
        let entry = &entry.json;
        let attachment = entry.get("attachment");
        let queued = attachment.and_then(|it| it.get("type")?.as_str()) == Some("queued_command");
        let content = if queued {
            attachment.and_then(|it| it.get("prompt"))
        } else if entry.get("type").and_then(Value::as_str) == Some("user") {
            entry.get("message").and_then(|it| it.get("content"))
        } else {
            None
        };
        let blocks = match content {
            Some(text @ Value::String(_)) => {
                used.bytes += size(text);
                continue;
            }
            Some(Value::Array(blocks)) => blocks,
            _ => continue,
        };
        let kind = |block: &Value| block.get("type").and_then(Value::as_str).map(str::to_owned);
        let blocks: Vec<&Value> = blocks
            .iter()
            .filter(|block| kind(block).as_deref() != Some("tool_result"))
            .collect();
        if blocks.is_empty() {
            continue;
        }
        used.bytes += size(&blocks.iter().copied().cloned().collect());
        for block in blocks {
            if kind(block).as_deref() != Some("document") {
                continue;
            }
            let data = block.get("source").and_then(|it| it.get("data")?.as_str());
            let data = data.and_then(|data| STANDARD.decode(data).ok());
            used.pages += data
                .and_then(|bytes| pdf_pages(&bytes))
                .unwrap_or(MAX_PAGES);
        }
    }
    used
}
