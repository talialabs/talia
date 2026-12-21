//! `stripUnservedToolOutputImageBytes`: tool results store image bytes twice,
//! and only the ones the server serves are kept.

use serde_json::{Map, Value};

use super::{js_trim, utf16_len};

const MAX_DEPTH: usize = 32;
const MIN_BODY: usize = 64;
const MAX_IMAGES: usize = 8;
/// The base64 length of the largest image a provider may be sent, 10 MiB.
const MAX_IMAGE_BASE64: usize = (10usize * 1024 * 1024).div_ceil(3) * 4;
const SERVED_TYPES: [&str; 4] = ["image/gif", "image/jpeg", "image/png", "image/webp"];
const PREVIEW_EXTENSIONS: [&str; 15] = [
    ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg", ".png",
    ".svg", ".tif", ".tiff", ".webp",
];

/// The item with its unserved image bytes removed, or `None` when it has none.
pub(crate) fn strip_item_image_bytes(item: &Value) -> Option<Value> {
    if item.get("type")?.as_str()? != "dynamic_tool" {
        return None;
    }
    let output = item.get("output")?;
    if !(output.is_array() || output.is_object()) {
        return None;
    }
    let previewed = item
        .get("viewedImagePath")
        .is_some_and(previews_viewed_image);
    let served = if previewed {
        Vec::new()
    } else {
        served_blocks(served_source(output))
    };
    let context = Context {
        served,
        strip_data_urls: previewed,
    };
    let stripped = context.strip(output, None, 0)?;
    let mut item = item.clone();
    item["output"] = stripped;
    Some(item)
}

fn previews_viewed_image(path: &Value) -> bool {
    let Some(path) = path.as_str() else {
        return false;
    };
    let path = js_trim(path);
    if utf16_len(path) > 4096 || path.contains(['\r', '\n']) || is_remote_url(path) {
        return false;
    }
    let lower = path.to_lowercase();
    PREVIEW_EXTENSIONS
        .iter()
        .any(|extension| lower.ends_with(extension))
}

/// `^(?!file:)[a-z][a-z\d+.-]+:\/\/`, ignoring case.
fn is_remote_url(path: &str) -> bool {
    let Some((scheme, _)) = path.split_once("://") else {
        return false;
    };
    scheme.len() >= 2
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
        && !scheme.eq_ignore_ascii_case("file")
}

/// An MCP app receives `result` as its tool result, so those images are served.
fn served_source(output: &Value) -> &Value {
    match (output.get("result"), output.get("t3McpApp")) {
        (Some(result), Some(app)) if is_mcp_app(app) => result,
        _ => output,
    }
}

fn is_mcp_app(app: &Value) -> bool {
    let text = |key: &str| app.get(key).and_then(Value::as_str);
    let named = |key: &str| {
        text(key).is_some_and(|name| !js_trim(name).is_empty() && utf16_len(name) <= 256)
    };
    named("attachmentId")
        && named("server")
        && named("tool")
        && text("resourceUri").is_some_and(|uri| utf16_len(uri) <= 4096 && uri.starts_with("ui://"))
}

/// The bytes of a block the server would serve as an image: `Some(None)` for
/// a servable block that holds no data.
fn image_data(block: &Value) -> Option<Option<&str>> {
    if block.get("type")?.as_str()? != "image" {
        return None;
    }
    let source = block.get("source").filter(|source| source.is_object());
    let (mime, data) = match source {
        Some(source) => {
            if source.get("type")?.as_str()? != "base64" {
                return None;
            }
            (source.get("media_type"), source.get("data"))
        }
        None => (block.get("mimeType"), block.get("data")),
    };
    let mime = mime?.as_str()?.to_lowercase();
    SERVED_TYPES
        .contains(&mime.as_str())
        .then(|| data.and_then(Value::as_str))
}

fn served_blocks(output: &Value) -> Vec<&Value> {
    let blocks = match (output, output.get("content")) {
        (Value::Array(items), _) => items,
        (_, Some(Value::Array(items))) => items,
        _ => std::slice::from_ref(output),
    };
    blocks
        .iter()
        .filter(|block| image_data(block).is_some())
        .take(MAX_IMAGES)
        .collect()
}

fn is_base64_body(text: &str) -> bool {
    let body = text.trim_end_matches('=');
    text.len() >= MIN_BODY
        && text.len() - body.len() <= 2
        && !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'_' | b'-'))
}

/// The base64 part of a `data:image/…;base64,` URL.
fn data_url_body(text: &str) -> Option<&str> {
    let head = text.get(..11)?;
    if !head.eq_ignore_ascii_case("data:image/") {
        return None;
    }
    let (subtype, rest) = text[11..].split_once(';')?;
    let subtype_ok = (1..=64).contains(&subtype.len())
        && subtype
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'));
    let marker = rest.get(..7)?;
    let body = &rest[7..];
    (subtype_ok && marker.eq_ignore_ascii_case("base64,") && is_base64_body(body)).then_some(body)
}

fn decoded_length(encoded: &str) -> u64 {
    (encoded.trim_end_matches('=').len() * 3 / 4) as u64
}

fn has_image_mime(record: &Value) -> bool {
    ["mimeType", "mime_type", "media_type", "type"]
        .iter()
        .any(|key| {
            record
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|mime| mime.to_lowercase().starts_with("image/"))
        })
}

fn is_image_body(record: &Value, key: Option<&str>) -> bool {
    let kind = record.get("type");
    let kind_text = kind.and_then(Value::as_str);
    if kind_text == Some("image") || key == Some("image") {
        return true;
    }
    has_image_mime(record)
        && (kind.is_none()
            || kind_text
                .is_some_and(|kind| kind == "base64" || kind.to_lowercase().starts_with("image/")))
}

struct Context<'a> {
    served: Vec<&'a Value>,
    strip_data_urls: bool,
}

impl<'a> Context<'a> {
    fn is_served(&self, record: &Value) -> bool {
        // The same block of the output, not merely an equal one.
        self.served.iter().any(|block| std::ptr::eq(*block, record))
            && image_data(record)
                .flatten()
                .is_none_or(|data| utf16_len(data) <= MAX_IMAGE_BASE64)
    }

    /// The changed value, or `None` when nothing under it was removed.
    fn strip(&self, value: &'a Value, key: Option<&str>, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        match value {
            Value::Array(items) => {
                let mut next: Option<Vec<Value>> = None;
                for (index, item) in items.iter().enumerate() {
                    if let Some(stripped) = self.strip(item, None, depth + 1) {
                        next.get_or_insert_with(|| items.clone())[index] = stripped;
                    }
                }
                next.map(Value::Array)
            }
            Value::Object(entries) => {
                let is_image = value.get("type").and_then(Value::as_str) == Some("image");
                if is_image && self.is_served(value) {
                    return None;
                }
                let image_body = is_image_body(value, key);
                let mut next = Map::new();
                let mut changed = false;
                let mut removed = None;
                for (name, entry) in entries {
                    let text = entry.as_str();
                    if image_body
                        && matches!(name.as_str(), "data" | "blob" | "base64")
                        && let Some(body) = text.filter(|text| is_base64_body(text))
                    {
                        removed = Some(decoded_length(body));
                        changed = true;
                        continue;
                    }
                    if self.strip_data_urls
                        && let Some(body) = text.and_then(data_url_body)
                    {
                        removed = Some(decoded_length(body));
                        changed = true;
                        continue;
                    }
                    let stripped = self.strip(entry, Some(name), depth + 1);
                    changed |= stripped.is_some();
                    next.insert(name.clone(), stripped.unwrap_or_else(|| entry.clone()));
                }
                if !changed {
                    return None;
                }
                // A key that is there keeps its place.
                if let Some(bytes) = removed {
                    next.insert("sizeBytes".to_owned(), bytes.into());
                }
                Some(Value::Object(next))
            }
            _ => None,
        }
    }
}
