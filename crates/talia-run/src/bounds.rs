//! What is changed in an agent's report before it is stored: how long a plan's
//! steps took (`withPlanStepDurations`), how much of a diff is kept
//! (`boundFileChangeForStorage`), and which image bytes
//! (`toolOutputImageBytes.ts`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};
use talia_contracts::{
    OrchestrationV2PlanArtifactTodoList as TodoList, OrchestrationV2PlanStep as Step,
    OrchestrationV2PlanStepStatus as StepStatus,
};
use talia_model::{Timestamp, TurnItem};
use talia_prims::js;

use crate::items::given;

/// Fills in when each step began and how long the finished ones took. Agents
/// report only the list; the times come from comparing it with the last one.
pub(crate) fn with_step_durations(plan: &mut TodoList, previous: Option<&TodoList>, at: Timestamp) {
    // Step ids may be positions, so another text is another step.
    let prior = |step: &Step| -> Option<&Step> {
        let steps = &previous?.steps;
        let same_id = steps.iter().rev().find(|prior| prior.id == step.id);
        same_id.filter(|prior| prior.text == step.text)
    };
    let completed = |step: Option<&Step>| step.is_some_and(|s| s.status == StepStatus::Completed);
    let new_completion = plan
        .steps
        .iter()
        .any(|step| completed(Some(step)) && !completed(prior(step)));
    let now = at.to_string();
    let mut fallback_used = false;
    let steps = plan.steps.iter().map(|step| {
        let prior = prior(step);
        let anchor = |step: &Step| given(&step.duration_anchor_at).cloned();
        let (mut began, mut took) = (None, None);
        match step.status {
            StepStatus::Completed if completed(prior) => {
                took = prior.and_then(|prior| given(&prior.duration_ms).copied());
            }
            StepStatus::Completed => {
                let was_running = prior.is_some_and(|prior| prior.status == StepStatus::Running);
                let anchor = if was_running || !fallback_used {
                    prior.and_then(anchor)
                } else {
                    Some(now.clone())
                };
                fallback_used = true;
                let start = anchor.and_then(|anchor| Timestamp::parse(&anchor).ok());
                let millis = start.map_or(0, |start| at.epoch_millis() - start.epoch_millis());
                took = u64::try_from(millis).ok().filter(|millis| *millis > 0);
            }
            StepStatus::Running => {
                let running = prior.filter(|prior| prior.status == StepStatus::Running);
                began = running.and_then(anchor).or(Some(now.clone()));
            }
            StepStatus::Pending => {
                let pending =
                    prior.filter(|prior| prior.status == StepStatus::Pending && !new_completion);
                began = pending.and_then(anchor).or(Some(now.clone()));
            }
        }
        Step {
            id: step.id.clone(),
            text: step.text.clone(),
            status: step.status,
            duration_anchor_at: began.map(Some),
            duration_ms: took.map(Some),
        }
    });
    plan.steps = steps.collect();
}

const MAX_DETAIL_BYTES: usize = 32_768;
const TRUNCATION_MARKER: &str = "\n… output truncated for transport";

pub(crate) fn bound_for_storage(item: &mut TurnItem) {
    match item {
        TurnItem::FileChange(item) => {
            for text in [&mut item.diff_str, &mut item.old_str, &mut item.new_str] {
                if let Some(Some(text)) = text
                    && text.len() > MAX_DETAIL_BYTES
                {
                    // The marker counts, so cutting twice changes nothing.
                    let budget = MAX_DETAIL_BYTES - TRUNCATION_MARKER.len();
                    text.truncate(text.floor_char_boundary(budget));
                    text.push_str(TRUNCATION_MARKER);
                }
            }
        }
        TurnItem::DynamicTool(item) => {
            if let Some(Some(output)) = &mut item.output {
                let previewed = given(&item.viewed_image_path).is_some_and(|path| previews(path));
                strip_output(output, previewed);
            }
        }
        _ => {}
    }
}

const MIME_KEYS: [&str; 4] = ["mimeType", "mime_type", "media_type", "type"];
const BODY_KEYS: [&str; 3] = ["data", "blob", "base64"];
const MAX_DEPTH: usize = 32;
const MIN_BODY_LENGTH: usize = 64;
const MAX_SERVED_IMAGES: usize = 8;
/// 10 MiB as base64.
const MAX_SERVED_LENGTH: usize = (10 * 1024 * 1024_usize).div_ceil(3) * 4;
const SERVED_MIME_TYPES: [&str; 4] = ["image/gif", "image/jpeg", "image/png", "image/webp"];
const PREVIEW_EXTENSIONS: [&str; 15] = [
    ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg", ".png",
    ".svg", ".tif", ".tiff", ".webp",
];

/// `viewedImagePreviewPath`: clients load the file itself.
fn previews(path: &str) -> bool {
    static SCHEME: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]+://").ok());
    let path = js::trim(path);
    let lower = js::to_lower_case(path);
    let remote = SCHEME.as_ref().is_some_and(|scheme| scheme.is_match(path));
    js::utf16_len(path) <= 4096
        && !path.contains(['\r', '\n'])
        && (!remote || lower.starts_with("file:"))
        && PREVIEW_EXTENSIONS.iter().any(|end| lower.ends_with(end))
}

fn is_base64(text: &str) -> bool {
    let body = text
        .strip_suffix("==")
        .or(text.strip_suffix('='))
        .unwrap_or(text);
    text.len() >= MIN_BODY_LENGTH
        && !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'_' | b'-'))
}

fn decoded_length(encoded: &str) -> usize {
    encoded.trim_end_matches('=').len() * 3 / 4
}

fn starts_with_image(text: &str) -> bool {
    js::to_lower_case(text).starts_with("image/")
}

fn is_image_body(record: &Map<String, Value>, key: Option<&str>) -> bool {
    let kind = record.get("type");
    if kind.and_then(Value::as_str) == Some("image") || key == Some("image") {
        return true;
    }
    let has_mime = MIME_KEYS.iter().any(|key| {
        record
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(starts_with_image)
    });
    has_mime
        && kind.is_none_or(|kind| {
            kind.as_str()
                .is_some_and(|kind| kind == "base64" || starts_with_image(kind))
        })
}

/// The body of a `data:image/…;base64,` URL.
fn data_url_body(value: &Value) -> Option<&str> {
    static PREFIX: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i-u)^data:image/[0-9A-Z_.+-]{1,64};base64,").ok());
    let text = value.as_str()?;
    let body = &text[PREFIX.as_ref()?.find(text)?.end()..];
    is_base64(body).then_some(body)
}

/// `readToolOutputImage`: an image clients can load from the stored output, and
/// its data.
fn readable_image(block: &Value) -> Option<Option<&str>> {
    let text = |record: &Value, key: &str| record.get(key)?.as_str().map(str::to_owned);
    if text(block, "type")? != "image" {
        return None;
    }
    let source = block.get("source").filter(|source| source.is_object());
    let (record, mime_key) = match source {
        Some(source) if text(source, "type").as_deref() != Some("base64") => return None,
        Some(source) => (source, "media_type"),
        None => (block, "mimeType"),
    };
    let mime = js::to_lower_case(&text(record, mime_key)?);
    SERVED_MIME_TYPES
        .contains(&mime.as_str())
        .then(|| record.get("data").and_then(Value::as_str))
}

fn address(value: &Value) -> usize {
    std::ptr::from_ref(value).addr()
}

/// The blocks clients load, by where they are in memory: stripping changes no
/// value's address before it is done with it.
fn served_blocks(output: &Value) -> Vec<usize> {
    // An MCP app gets `result` as its tool result.
    let source = match output.get("result") {
        Some(result) if output.get("t3McpApp").is_some_and(is_mcp_app) => result,
        _ => output,
    };
    let blocks = match source {
        Value::Array(blocks) => blocks.as_slice(),
        Value::Object(record) => match record.get("content") {
            Some(Value::Array(blocks)) => blocks,
            _ => std::slice::from_ref(source),
        },
        _ => &[],
    };
    blocks
        .iter()
        .filter_map(|block| Some((block, readable_image(block)?)))
        .take(MAX_SERVED_IMAGES)
        .filter(|(_, data)| data.is_none_or(|data| js::utf16_len(data) <= MAX_SERVED_LENGTH))
        .map(|(block, _)| address(block))
        .collect()
}

/// `readMcpAppReference(value) !== undefined`
fn is_mcp_app(value: &Value) -> bool {
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    ["attachmentId", "server", "tool"].iter().all(|key| {
        text(key).is_some_and(|name| !js::trim(name).is_empty() && js::utf16_len(name) <= 256)
    }) && text("resourceUri")
        .is_some_and(|uri| js::utf16_len(uri) <= 4096 && uri.starts_with("ui://"))
}

/// Tools often report an image twice. Only the blocks clients can load keep
/// their bytes; `previewed` means they load the file, so none does.
fn strip_output(output: &mut Value, previewed: bool) {
    let served = if previewed {
        Vec::new()
    } else {
        served_blocks(output)
    };
    strip(output, None, &served, previewed, 0);
}

fn strip(value: &mut Value, key: Option<&str>, served: &[usize], data_urls: bool, depth: usize) {
    if depth > MAX_DEPTH || served.contains(&address(value)) {
        return;
    }
    let record = match value {
        Value::Array(entries) => {
            for entry in entries {
                strip(entry, None, served, data_urls, depth + 1);
            }
            return;
        }
        Value::Object(record) => record,
        _ => return,
    };
    let image = is_image_body(record, key);
    let mut removed = Vec::new();
    let mut size = None;
    for (key, entry) in &mut *record {
        let own = entry
            .as_str()
            .filter(|text| image && BODY_KEYS.contains(&key.as_str()) && is_base64(text));
        let body = own.or_else(|| data_url_body(entry).filter(|_| data_urls));
        if let Some(body) = body {
            size = Some(decoded_length(body));
            removed.push(key.clone());
        } else {
            strip(entry, Some(key), served, data_urls, depth + 1);
        }
    }
    for key in removed {
        record.shift_remove(&key);
    }
    if let Some(size) = size {
        record.insert("sizeBytes".to_owned(), size.into());
    }
}
