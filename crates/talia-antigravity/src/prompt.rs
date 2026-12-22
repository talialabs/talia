//! A message with files for `agy` (`buildAntigravityPrompt`).

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, INVALID_PARAMS};
use talia_claude::prompt::sniff_image;
use talia_contracts::ChatAttachment;
use talia_prims::js::{to_lower_case, trim};

const MIB: u64 = 1024 * 1024;
const MAX_IMAGE: u64 = 10 * MIB;
const MAX_AUDIO: u64 = 20 * MIB;
const MAX_TEXT: u64 = MIB;
const MAX_TOTAL: u64 = 50 * MIB;
/// More decoded media in one prompt is refused.
const MAX_MEDIA: u64 = 30 * MIB;

const IMAGES: [&str; 4] = ["image/bmp", "image/jpeg", "image/png", "image/webp"];
const AUDIO: [&str; 11] = [
    "audio/aac",
    "audio/flac",
    "audio/mp3",
    "audio/mpeg",
    "audio/mp4",
    "audio/m4a",
    "audio/x-m4a",
    "audio/ogg",
    "audio/wav",
    "audio/x-wav",
    "audio/webm",
];
const TEXTS: [&str; 8] = [
    "application/json",
    "application/ld+json",
    "application/javascript",
    "application/typescript",
    "application/xml",
    "application/yaml",
    "application/x-yaml",
    "application/x-sh",
];
const TEXT_EXTENSIONS: [&str; 44] = [
    "txt", "md", "mdx", "json", "jsonl", "yaml", "yml", "toml", "xml", "csv", "tsv", "js", "jsx",
    "mjs", "cjs", "ts", "tsx", "html", "css", "scss", "less", "py", "rs", "go", "java", "kt",
    "swift", "c", "h", "cc", "cpp", "hpp", "cs", "rb", "php", "sh", "bash", "zsh", "sql",
    "graphql", "svelte", "vue", "log", "diff",
];
const MORE_EXTENSIONS: [&str; 3] = ["patch", "ini", "conf"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Image,
    Audio,
    Pdf,
    Text,
    /// The agent gets only its path, which is in the text.
    Path,
}

fn invalid(detail: String) -> AcpError {
    AcpError::request(INVALID_PARAMS, detail)
}

fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let (pairs, []) = bytes.as_chunks::<2>() else {
            return None;
        };
        String::from_utf16(&pairs.iter().map(|pair| read(*pair)).collect::<Vec<_>>()).ok()
    };
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes)?,
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes)?,
        [0xef, 0xbb, 0xbf, rest @ ..] | rest => std::str::from_utf8(rest).ok()?.to_owned(),
    };
    (!text.contains('\0')).then_some(text)
}

fn describe(item: &ChatAttachment) -> (&str, String, bool, bool) {
    let mime = |mime: &str| {
        let mime = mime.split(';').next().unwrap_or("");
        to_lower_case(trim(mime))
    };
    match item {
        ChatAttachment::ChatImageAttachment(it) => {
            (it.name.as_str(), mime(it.mime_type.as_str()), true, false)
        }
        ChatAttachment::ChatFileAttachment(it) => {
            let pasted = matches!(it.source, Some(Some(_)));
            (it.name.as_str(), mime(it.mime_type.as_str()), false, pasted)
        }
        ChatAttachment::ChatUnknownAttachment(it) => {
            (it.name.as_str(), mime(it.mime_type.as_str()), false, true)
        }
    }
}

/// The blocks of a prompt. `offers` are the agent's `promptCapabilities`.
pub fn build(
    text: &str,
    files: &[(ChatAttachment, PathBuf)],
    offers: &Value,
) -> Result<Vec<Value>, AcpError> {
    let mut blocks = Vec::new();
    let text = trim(text);
    if !text.is_empty() {
        blocks.push(json!({"type": "text", "text": text}));
    }
    let offered = |key: &str| offers[key] == true;
    let (mut total, mut media) = (0, 0);
    for (item, path) in files {
        let (name, mime, image, pasted) = describe(item);
        let extension = Path::new(name)
            .extension()
            .and_then(|it| it.to_str())
            .map(to_lower_case);
        let extension = extension.as_deref().unwrap_or("");
        let is_text = mime.starts_with("text/")
            || TEXTS.contains(&&*mime)
            || TEXT_EXTENSIONS.contains(&extension)
            || MORE_EXTENSIONS.contains(&extension);
        let kind = if image {
            if IMAGES.contains(&&*mime) && offered("image") {
                Kind::Image
            } else {
                Kind::Path
            }
        } else if pasted {
            Kind::Path
        } else if AUDIO.contains(&&*mime) {
            if offered("audio") {
                Kind::Audio
            } else {
                Kind::Path
            }
        } else if !offered("embeddedContext") {
            Kind::Path
        } else if mime == "application/pdf" {
            Kind::Pdf
        } else if is_text {
            Kind::Text
        } else {
            Kind::Path
        };
        let unreadable = || invalid(format!("Could not read attachment '{name}'."));
        let info = std::fs::metadata(path).map_err(|_| unreadable())?;
        if !info.is_file() {
            return Err(unreadable());
        }
        let size = info.len();
        let limit = match kind {
            Kind::Path => continue,
            Kind::Image => MAX_IMAGE,
            Kind::Audio => MAX_AUDIO,
            Kind::Pdf => MAX_TOTAL,
            Kind::Text => MAX_TEXT,
        };
        if !image && (size > limit || total + size > MAX_TOTAL) {
            continue;
        }
        let is_media = matches!(kind, Kind::Image | Kind::Audio);
        if is_media && size <= limit && media + size > MAX_MEDIA {
            continue;
        }
        if size > limit || total + size > MAX_TOTAL {
            return Err(invalid(format!(
                "Image '{name}' is too large. Antigravity accepts images up to 10 MiB and 50 MiB of native attachments per message."
            )));
        }
        let uri = url::Url::from_file_path(path)
            .map_err(|()| invalid(format!("Invalid attachment '{name}'.")))?;
        if kind == Kind::Pdf {
            total += size;
            blocks.push(json!({
                "type": "resource_link", "uri": uri.as_str(), "name": name, "mimeType": mime, "size": size,
            }));
            continue;
        }
        let bytes = std::fs::read(path).map_err(|_| unreadable())?;
        let length = bytes.len() as u64;
        if length > limit || total + length > MAX_TOTAL || (is_media && media + length > MAX_MEDIA)
        {
            return Err(invalid(format!(
                "Attachment '{name}' changed while being read and is too large."
            )));
        }
        match kind {
            Kind::Image => {
                let mime = sniff_image(&bytes).unwrap_or(&mime);
                blocks.push(
                    json!({"type": "image", "data": STANDARD.encode(&bytes), "mimeType": mime}),
                );
            }
            Kind::Audio => {
                blocks.push(
                    json!({"type": "audio", "data": STANDARD.encode(&bytes), "mimeType": mime}),
                );
            }
            _ => {
                // The agent reads other encodings with tools of its own.
                let Some(text) = decode(&bytes) else { continue };
                blocks.push(json!({
                    "type": "resource", "resource": {"uri": uri.as_str(), "mimeType": mime, "text": text},
                }));
            }
        }
        total += length;
        if is_media {
            media += length;
        }
    }
    if blocks.is_empty() {
        return Err(invalid(
            "A turn requires text or supported attachments.".to_owned(),
        ));
    }
    Ok(blocks)
}
