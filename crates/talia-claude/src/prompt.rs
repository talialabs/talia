//! The user's message as Claude gets it: `ClaudeAdapter.ts:3496-3951`.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use talia_claude_cli::UserMessage;
use talia_claude_cli::message::{image_block, pdf_block, text_block};
use talia_contracts::ChatAttachment;
use talia_prims::js;
use talia_provider::AppContext;
use talia_rules::parse_goal_command;

use crate::skills::{self, Dispatch, Skills};

/// The prompt of a turn that continues one that was cut off.
pub const RESUME_PROMPT: &str = "Continue from where you left off.";

/// What a session may still send as image and document blocks. Claude keeps
/// them, and a request over 32 MB fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub bytes: u64,
    pub pages: u64,
}

const MAX_BYTES: u64 = 28 * 1024 * 1024;
pub(crate) const MAX_PAGES: u64 = 100;
const MAX_PDF_BYTES: u64 = 20 * 1024 * 1024;

impl Budget {
    fn bytes_left(self) -> u64 {
        MAX_BYTES.saturating_sub(self.bytes)
    }
    fn pages_left(self) -> u64 {
        MAX_PAGES.saturating_sub(self.pages)
    }
}

/// `SLASH_COMMAND_PATTERN`: `/word` at the start, up to whitespace or the end.
pub fn is_slash_command(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let word = rest
        .find(js::is_js_whitespace)
        .map_or(rest, |end| &rest[..end]);
    !word.is_empty() && !word.contains('/')
}

/// `trimMessageText`: leading blank lines go, the indentation of a first line
/// with more lines after it stays.
pub fn trim_message_text(text: &str) -> &str {
    let body = js::trim_start(text);
    let blank = &text[..text.len() - body.len()];
    let kept = blank.rfind('\n').map_or(0, |at| at + 1);
    let trimmed = js::trim_end(&text[kept..]);
    let body = js::trim_start(trimmed);
    if trimmed.contains('\n') && !is_slash_command(body) {
        trimmed
    } else {
        body
    }
}

/// `applyClaudePromptEffortPrefix`.
pub fn with_effort(text: &str, effort: Option<&str>) -> String {
    let trimmed = trim_message_text(text);
    if trimmed.is_empty()
        || effort != Some("ultrathink")
        || is_slash_command(trimmed)
        || js::trim_start(trimmed).starts_with("Ultrathink:")
    {
        return trimmed.to_owned();
    }
    format!("Ultrathink:\n{trimmed}")
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PromptError {
    #[error("Unsupported Claude image attachment type '{0}'")]
    ImageType(String),
    #[error("Invalid attachment id '{0}'")]
    Id(String),
    #[error("Failed to read attachment '{id}'")]
    Unreadable { id: String, reason: String },
}

pub struct Prompt {
    pub message: UserMessage,
    /// The budget once Claude has the message.
    pub budget: Budget,
    /// The notes in it that were new, all by digest.
    pub delivered: Option<IndexMap<String, String>>,
}

pub struct Draft<'a> {
    pub text: &'a str,
    pub attachments: &'a [ChatAttachment],
    pub attachments_dir: &'a Path,
    pub app_context: &'a [AppContext],
    /// Digests of the notes this session has seen.
    pub seen: &'a IndexMap<String, String>,
    pub budget: Budget,
    /// The skills the text can name, and the byte from which it does.
    pub skills: Option<(&'a Skills, usize)>,
}

/// `makeClaudeUserMessageWithAttachments` and `withClaudeAppContext`. Reads
/// files, so it belongs on a blocking thread.
pub fn compose(draft: Draft<'_>) -> Result<Prompt, PromptError> {
    let mut budget = draft.budget;
    let mut content = if draft.attachments.is_empty() {
        let dispatch = dispatch(&draft, draft.text);
        // Claude runs `/goal` only when it opens a prompt of one block.
        let is_goal = parse_goal_command(draft.text, &[]).is_some();
        let content = match dispatch {
            Some(Dispatch { leading, .. }) if is_goal => {
                Value::from(leading.unwrap_or_else(|| draft.text.to_owned()))
            }
            Some(Dispatch { leading, command }) => {
                let blocks = leading.iter().chain([&command]);
                Value::Array(blocks.map(|text| text_block(text)).collect())
            }
            None => Value::from(draft.text),
        };
        budget.bytes += json_len(&content);
        content
    } else {
        Value::Array(blocks(&draft, &mut budget)?)
    };

    let digests = digests(draft.app_context);
    let unseen: Vec<&AppContext> = draft
        .app_context
        .iter()
        .filter(|note| draft.seen.get(&note.key) != digests.get(&note.key))
        .collect();
    // A slash command only runs at the start of a plain prompt.
    let is_command = content.as_str().is_some_and(is_slash_command);
    let mut delivered = None;
    if !unseen.is_empty() && !is_command {
        let mut notes: Vec<Value> = unseen
            .iter()
            .map(|note| {
                let updated = note
                    .updated_at
                    .as_ref()
                    .map(|at| format!(" updated_at=\"{at}\""))
                    .unwrap_or_default();
                let (key, text) = (&note.key, &note.text);
                text_block(&format!("<external_{key}{updated}>{text}</external_{key}>"))
            })
            .collect();
        budget.bytes += json_len(&Value::Array(notes.clone()));
        match content {
            Value::Array(blocks) => notes.extend(blocks),
            text => notes.push(text_block(text.as_str().unwrap_or_default())),
        }
        content = Value::Array(notes);
        delivered = Some(digests);
    }
    Ok(Prompt {
        message: message(content),
        budget,
        delivered,
    })
}

fn dispatch(draft: &Draft<'_>, text: &str) -> Option<Dispatch> {
    let (skills, from) = draft.skills?;
    skills::plan(text, skills, from)
}

/// A command of Claude's own, such as `/compact`.
pub(crate) fn command_message(command: &str) -> UserMessage {
    message(json!([text_block(command)]))
}

pub fn resume_message() -> UserMessage {
    message(json!([text_block(RESUME_PROMPT)]))
}

fn message(content: Value) -> UserMessage {
    UserMessage::from_value(json!({
        "type": "user",
        "message": { "role": "user", "content": content },
        "parent_tool_use_id": null,
    }))
}

fn json_len(value: &Value) -> u64 {
    talia_json::stringify(value).len() as u64
}

/// `claudeAppContextDigests`.
fn digests(notes: &[AppContext]) -> IndexMap<String, String> {
    notes
        .iter()
        .map(|note| {
            let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(note.text.as_bytes()));
            (note.key.clone(), digest)
        })
        .collect()
}

/// The parts every kind of attachment has.
struct Attachment<'a> {
    kind: &'a str,
    id: &'a str,
    name: &'a str,
    mime: &'a str,
    path: Option<PathBuf>,
    pasted_text: bool,
}

fn attachment<'a>(attachment: &'a ChatAttachment, dir: &Path) -> Attachment<'a> {
    match attachment {
        ChatAttachment::ChatImageAttachment(image) => Attachment {
            kind: "image",
            id: image.id.as_str(),
            name: image.name.as_str(),
            mime: image.mime_type.as_str(),
            path: saved_path(
                dir,
                image.id.as_str(),
                &image_extension(image.mime_type.as_str(), image.name.as_str()),
            ),
            pasted_text: false,
        },
        ChatAttachment::ChatFileAttachment(file) => Attachment {
            kind: "file",
            id: file.id.as_str(),
            name: file.name.as_str(),
            mime: file.mime_type.as_str(),
            path: saved_path(dir, file.id.as_str(), &file_extension(file.name.as_str())),
            pasted_text: matches!(file.source, Some(Some(_))),
        },
        ChatAttachment::ChatUnknownAttachment(other) => Attachment {
            kind: other.r#type.as_str(),
            id: other.id.as_str(),
            name: other.name.as_str(),
            mime: other.mime_type.as_str(),
            path: None,
            pasted_text: false,
        },
    }
}

/// Where the file of an attachment is; `None` when its id names no file.
#[must_use]
pub fn attachment_path(item: &ChatAttachment, dir: &Path) -> Option<PathBuf> {
    attachment(item, dir).path
}

/// `providerMessageTextWithAttachmentPaths`, without what a captured window
/// says of itself.
#[must_use]
pub fn text_with_attachments(text: &str, items: &[ChatAttachment], dir: &Path) -> String {
    let items: Vec<Attachment<'_>> = items.iter().map(|it| attachment(it, dir)).collect();
    with_paths(text, &items)
}

/// `providerMessageTextWithAttachmentPaths`.
fn with_paths(text: &str, attachments: &[Attachment<'_>]) -> String {
    let mut text = text.to_owned();
    for item in attachments {
        let Attachment { kind, id, name, .. } = item;
        let line = match &item.path {
            Some(path) => {
                // The text of a document was extracted when it was uploaded.
                let text = talia_documents::extracted(path).map_or_else(String::new, |text| {
                    format!(" (text extracted to: {})", text.display())
                });
                format!(
                    "[Attached {kind} \"{name}\" is saved at: {}{text}]",
                    path.display()
                )
            }
            None => format!(
                "[Attached {kind} \"{name}\" is unavailable: could not resolve a saved path for attachment '{id}'.]"
            ),
        };
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&line);
    }
    text
}

/// A message for an agent that takes its pictures as data URLs: the text with
/// the place of every attachment, and the pictures. Reads files, so it belongs
/// on a blocking thread.
pub fn with_images(
    text: &str,
    attachments: &[ChatAttachment],
    dir: &Path,
) -> Result<(String, Vec<String>), PromptError> {
    let attachments: Vec<Attachment<'_>> =
        attachments.iter().map(|it| attachment(it, dir)).collect();
    let mut images = Vec::new();
    for item in &attachments {
        if item.kind != "image" || !is_supported_image(item.mime) {
            continue;
        }
        let Some(path) = &item.path else {
            return Err(PromptError::Id(item.id.to_owned()));
        };
        let bytes = std::fs::read(path).map_err(|error| PromptError::Unreadable {
            id: item.id.to_owned(),
            reason: error.to_string(),
        })?;
        let mime = sniff_image(&bytes).unwrap_or(item.mime);
        images.push(format!("data:{mime};base64,{}", STANDARD.encode(bytes)));
    }
    Ok((with_paths(text, &attachments), images))
}

fn blocks(draft: &Draft<'_>, budget: &mut Budget) -> Result<Vec<Value>, PromptError> {
    let attachments: Vec<Attachment<'_>> = draft
        .attachments
        .iter()
        .map(|item| attachment(item, draft.attachments_dir))
        .collect();
    let text = with_paths(draft.text, &attachments);
    let (leading, last) = match dispatch(draft, &text) {
        Some(Dispatch { leading, command }) => (leading, command),
        None => (None, text),
    };
    let texts: Vec<Value> = leading
        .iter()
        .chain([&last])
        .map(|it| text_block(it))
        .collect();
    budget.bytes += json_len(&Value::Array(texts));

    // Images take their share first, wherever they stand.
    let mut images: BTreeMap<usize, Value> = BTreeMap::new();
    for (at, item) in attachments.iter().enumerate() {
        if item.kind != "image" {
            continue;
        }
        if !is_supported_image(item.mime) {
            return Err(PromptError::ImageType(item.mime.to_owned()));
        }
        let Some(path) = &item.path else {
            return Err(PromptError::Id(item.id.to_owned()));
        };
        let bytes = std::fs::read(path).map_err(|error| PromptError::Unreadable {
            id: item.id.to_owned(),
            reason: error.to_string(),
        })?;
        let size = block_size(bytes.len() as u64);
        if size > budget.bytes_left() {
            continue;
        }
        budget.bytes += size;
        let mime = sniff_image(&bytes).unwrap_or(item.mime);
        images.insert(at, image_block(mime, &STANDARD.encode(bytes)));
    }

    let mut content: Vec<Value> = leading.iter().map(|it| text_block(it)).collect();
    for (at, item) in attachments.iter().enumerate() {
        if item.kind == "file" {
            content.extend(document(item, budget));
        } else {
            content.extend(images.remove(&at));
        }
    }
    // Last, or Claude would not expand a skill.
    if !last.is_empty() {
        content.push(text_block(&last));
    }
    Ok(content)
}

/// Base64 and the block around it.
fn block_size(bytes: u64) -> u64 {
    4 * bytes.div_ceil(3) + 128
}

/// A PDF as a document block, when it fits; Claude has its path otherwise.
fn document(item: &Attachment<'_>, budget: &mut Budget) -> Option<Value> {
    let mime = js::to_lower_case(item.mime);
    let mime = js::trim(mime.split(';').next().unwrap_or_default());
    if budget.pages_left() == 0 || mime != "application/pdf" || item.pasted_text {
        return None;
    }
    let path = item.path.as_ref()?;
    let limit = MAX_PDF_BYTES.min(budget.bytes_left().saturating_sub(1024) * 3 / 4);
    let info = std::fs::metadata(path).ok()?;
    if !info.is_file() || info.len() > limit || limit == 0 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let length = bytes.len() as u64;
    let pages = pdf_pages(&bytes)?;
    let size = block_size(length);
    if length > limit || pages > budget.pages_left() || size > budget.bytes_left() {
        return None;
    }
    budget.pages += pages;
    budget.bytes += size;
    Some(pdf_block(&STANDARD.encode(bytes)))
}

fn is_supported_image(mime: &str) -> bool {
    matches!(
        mime,
        "image/gif" | "image/jpeg" | "image/png" | "image/webp"
    )
}

/// `imageMimeTypeFromBytes`.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// `inferImageExtension`, for the types an attachment can have.
fn image_extension(mime: &str, name: &str) -> String {
    let known = match js::to_lower_case(mime).as_str() {
        "image/avif" => ".avif",
        "image/bmp" => ".bmp",
        "image/gif" => ".gif",
        "image/heic" => ".heic",
        "image/heif" => ".heif",
        "image/jpeg" | "image/jpg" => ".jpg",
        "image/png" => ".png",
        "image/svg+xml" => ".svg",
        "image/tiff" => ".tiff",
        "image/webp" => ".webp",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    const SAFE: [&str; 12] = [
        ".avif", ".bmp", ".gif", ".heic", ".heif", ".ico", ".jpeg", ".jpg", ".png", ".svg",
        ".tiff", ".webp",
    ];
    let own = js::trim(name)
        .rsplit_once('.')
        .map(|(_, extension)| format!(".{}", extension.to_ascii_lowercase()));
    own.filter(|own| SAFE.contains(&own.as_str()))
        .unwrap_or_else(|| ".bin".to_owned())
}

/// `attachmentFileExtension`.
fn file_extension(name: &str) -> String {
    let base = name.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let extension = Path::new(base)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(js::to_lower_case)
        .unwrap_or_default();
    let plain = (1..=10).contains(&extension.len())
        && extension
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if plain && extension != "part" {
        format!(".{extension}")
    } else {
        ".bin".to_owned()
    }
}

/// `resolveAttachmentPath`: never outside the directory.
fn saved_path(dir: &Path, id: &str, extension: &str) -> Option<PathBuf> {
    let relative = format!("{id}{extension}");
    let mut inside = PathBuf::new();
    for component in Path::new(relative.trim_start_matches(['/', '\\'])).components() {
        match component {
            Component::Normal(part) => inside.push(part),
            Component::CurDir => {}
            _ => {
                if !inside.pop() {
                    return None;
                }
            }
        }
    }
    let text = inside.to_str()?;
    if text.is_empty() || text.starts_with("..") || text.contains('\0') {
        return None;
    }
    Some(dir.join(inside))
}

/// `estimateClaudePdfPages`: the page count of a PDF that states it in the
/// open, `None` for any other. Nothing is decompressed to find out.
pub(crate) fn pdf_pages(bytes: &[u8]) -> Option<u64> {
    let find = |needle: &[u8], from: usize| {
        bytes
            .get(from..)?
            .windows(needle.len())
            .position(|window| window == needle)
            .map(|at| from + at)
    };
    let tail = bytes.len().saturating_sub(1024);
    if !bytes.starts_with(b"%PDF-") || find(b"%%EOF", tail).is_none() {
        return None;
    }
    let delimiter = |byte: u8| byte <= 32 || b"()<>[]{}/%".contains(&byte);
    let line_end = |from: usize| {
        bytes[from..]
            .iter()
            .position(|byte| matches!(byte, b'\n' | b'\r'))
            .map_or(bytes.len(), |at| from + at)
    };
    let (mut pages, mut count) = (0_u64, 0_u64);
    let (mut catalog, mut page_tree) = (false, false);
    let mut previous: &[u8] = b"";
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%' {
            i = line_end(i);
            continue;
        }
        if byte <= 32 {
            i += 1;
            continue;
        }
        if previous == b"/Type" && byte != b'/' {
            return None;
        }
        if previous == b"/Kids" {
            if byte != b'[' {
                return None;
            }
            previous = b"";
        }
        if byte == b'(' {
            let mut depth = 1;
            i += 1;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'\\' => i += 1,
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            if depth != 0 {
                return None;
            }
            previous = b"";
            continue;
        }
        if byte == b'<' {
            if bytes.get(i + 1) == Some(&b'<') {
                i += 2;
            } else {
                i = find(b">", i + 1)? + 1;
            }
            previous = b"";
            continue;
        }
        if delimiter(byte) && byte != b'/' {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while bytes.get(i).is_some_and(|byte| !delimiter(*byte)) {
            i += 1;
        }
        let token = &bytes[start..i];
        if token.len() > 64 || token.contains(&b'#') {
            return None;
        }
        if [&b"/ObjStm"[..], b"/XRef", b"/Encrypt", b"/Prev"].contains(&token) {
            return None;
        }
        if token == b"stream" {
            i = find(b"endstream", i)? + b"endstream".len();
            previous = b"";
            continue;
        }
        if previous == b"/Type" {
            match token {
                b"/Page" => pages += 1,
                b"/Catalog" => catalog = true,
                b"/Pages" => page_tree = true,
                _ => {}
            }
        }
        if previous == b"/Count" {
            let digits = token.iter().all(u8::is_ascii_digit);
            if !digits || token[0] == b'0' || token.len() > 9 {
                return None;
            }
            let mut next = i;
            while let Some(&byte) = bytes.get(next) {
                match byte {
                    0..=32 => next += 1,
                    b'%' => next = line_end(next),
                    _ => break,
                }
            }
            // A second number makes it a reference, not a count.
            if bytes.get(next).is_some_and(|byte| !delimiter(*byte)) {
                return None;
            }
            count = count.max(std::str::from_utf8(token).ok()?.parse().ok()?);
        }
        previous = token;
    }
    (catalog && page_tree && pages > 0 && count == pages).then_some(pages)
}

#[cfg(test)]
mod document_tests {
    use super::*;

    #[test]
    fn a_document_names_where_its_text_is() {
        let home = tempfile::tempdir().expect("a folder");
        let dir = home.path();
        let file: ChatAttachment = serde_json::from_value(serde_json::json!({
            "type": "file",
            "id": "a",
            "name": "report.docx",
            "mimeType": "application/octet-stream",
            "sizeBytes": 1,
        }))
        .expect("an attachment");
        let files = std::slice::from_ref(&file);
        let saved = format!("saved at: {}", dir.join("a.docx").display());
        assert!(text_with_attachments("", files, dir).ends_with(&format!("{saved}]")));
        let text = dir.join("a.docx-v33.txt");
        std::fs::write(&text, "words").expect("written");
        assert!(
            text_with_attachments("", files, dir)
                .ends_with(&format!("{saved} (text extracted to: {})]", text.display()))
        );
    }
}
