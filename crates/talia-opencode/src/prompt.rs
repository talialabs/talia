//! What OpenCode gets with a user's message: the system prompt of a turn and
//! the parts of the message (`adapter.ts`).

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;
use std::sync::LazyLock;

use serde_json::{Value, json};
use talia_claude::mcp::offered;
use talia_claude::prompt::{attachment_path, sniff_image};
use talia_contracts::ChatAttachment;

#[derive(serde::Deserialize)]
struct Texts {
    orchestration: String,
    browser: String,
    device: String,
}

static TEXTS: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/instructions.json"))
        .expect("the embedded texts are generated and tested")
});

/// `t3OrchestrationSystemPrompt`, without what speaks of tools this server does
/// not offer.
pub(crate) fn orchestration(device: bool, browser: bool, missing: &BTreeSet<&str>) -> String {
    let mut text = offered(&TEXTS.orchestration, missing).into_owned();
    if browser {
        let part = offered(&TEXTS.browser, missing);
        if !part.is_empty() {
            text.push_str(&format!("\n{}\n", talia_prims::js::trim(&part)));
        }
    }
    if device {
        let part = offered(&TEXTS.device, missing);
        if !part.is_empty() {
            text.push_str(&format!("\n{part}\n"));
        }
    }
    let text = talia_agent_names::text(&text);
    let whose = talia_agent_names::WHOSE_TOOLS;
    format!("{whose}\n\n{}\n\n{text}", talia_agent_names::ASK_ANY)
}

/// The largest file OpenCode takes as a part.
const MAX_PART_BYTES: u64 = 20 * 1024 * 1024;

fn native_image(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

/// The attachments OpenCode reads itself (`toOpenCodeFileParts`). Reads files,
/// so it belongs on a blocking thread.
pub(crate) fn file_parts(attachments: &[ChatAttachment], dir: &Path) -> Vec<Value> {
    attachments
        .iter()
        .filter_map(|item| {
            let (name, mime, size) = match item {
                ChatAttachment::ChatImageAttachment(it) => {
                    (it.name.as_str(), it.mime_type.as_str(), it.size_bytes)
                }
                ChatAttachment::ChatFileAttachment(it) => {
                    if matches!(it.source, Some(Some(_))) {
                        return None;
                    }
                    (it.name.as_str(), it.mime_type.as_str(), it.size_bytes)
                }
                ChatAttachment::ChatUnknownAttachment(it) => {
                    (it.name.as_str(), it.mime_type.as_str(), it.size_bytes)
                }
            };
            let lower = talia_prims::js::to_lower_case(talia_prims::js::trim(mime));
            let native =
                native_image(&lower) || lower == "text/plain" || lower == "application/pdf";
            if !native || size > MAX_PART_BYTES {
                return None;
            }
            let path = attachment_path(item, dir)?;
            // The bytes say what an image is: a wrong name is refused.
            let sniffed = native_image(&lower)
                .then(|| {
                    let mut head = Vec::new();
                    let file = std::fs::File::open(&path).ok()?;
                    file.take(12).read_to_end(&mut head).ok()?;
                    sniff_image(&head)
                })
                .flatten();
            let url = url::Url::from_file_path(&path).ok()?;
            Some(json!({
                "type": "file",
                "mime": sniffed.unwrap_or(mime),
                "filename": name,
                "url": url.as_str(),
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_told_no_old_name() {
        let told = orchestration(true, true, &BTreeSet::new());
        assert_eq!(talia_agent_names::old_name(&told), None, "{told}");
    }
}
