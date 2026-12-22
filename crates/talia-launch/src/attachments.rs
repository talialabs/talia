//! Uploaded files become the thread's own before its first message names them
//! (`AttachmentClaims.ts`, `attachmentStore.ts`, `attachmentPaths.ts`). The
//! upload stays where it is, so a launch that fails can be sent again.
//!
//! Upstream also extracts the text of documents here; this server does not.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use talia_prims::UuidSource;

/// `PROVIDER_SEND_TURN_MAX_ATTACHMENTS`
const MAX_ATTACHMENTS: usize = 100;
/// `PROVIDER_SEND_TURN_MAX_TOTAL_IMAGE_BYTES`
const MAX_TOTAL_IMAGE_BYTES: u64 = 80 * 1024 * 1024;
const PENDING: &str = "pending";
const SEGMENT_MAX_CHARS: usize = 80;
/// `SAFE_IMAGE_FILE_EXTENSIONS`, in upstream's order.
const IMAGE_EXTENSIONS: [&str; 12] = [
    "avif", "bmp", "gif", "heic", "heif", "ico", "jpeg", "jpg", "png", "svg", "tiff", "webp",
];

#[allow(clippy::unwrap_used, reason = "the pattern is fixed")]
static ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^([a-z0-9_]+(?:-[a-z0-9_]+)*)-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?:-([a-z0-9]{1,10}))?$",
    )
    .unwrap()
});

/// The thread segment and the file extension an id names.
fn parts(id: &str) -> Option<(String, Option<String>)> {
    let found = ID.captures(id)?;
    let extension = found.get(2).map(|m| m.as_str().to_ascii_lowercase());
    Some((found[1].to_ascii_lowercase(), extension))
}

pub(crate) fn is_pending(attachment: &Value) -> bool {
    parts(text(attachment, "id")).is_some_and(|(segment, _)| segment == PENDING)
}

fn text<'a>(attachment: &'a Value, key: &str) -> &'a str {
    attachment[key].as_str().unwrap_or_default()
}

/// `getProviderAttachmentLimitError`
pub(crate) fn check_limits(attachments: &[Value]) -> Result<(), String> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(format!(
            "You can attach up to {MAX_ATTACHMENTS} files per message or question response."
        ));
    }
    let image_bytes: u64 = attachments
        .iter()
        .filter(|attachment| {
            attachment["type"] == "image"
                || matches!(
                    text(attachment, "mimeType").to_lowercase().as_str(),
                    "image/gif" | "image/jpeg" | "image/png" | "image/webp"
                )
        })
        .filter_map(|attachment| attachment["sizeBytes"].as_u64())
        .fold(0, u64::saturating_add);
    if image_bytes > MAX_TOTAL_IMAGE_BYTES {
        return Err("Images can total up to 80 MiB per message or question response. Use smaller images or send fewer at once.".to_owned());
    }
    Ok(())
}

pub(crate) struct Claimed {
    pub attachments: Vec<Value>,
    /// The copies made, to remove when the message is not accepted.
    pub paths: Vec<PathBuf>,
}

/// Copies each pending upload under an id of the thread's.
pub(crate) async fn claim(
    directory: &Path,
    thread_id: &str,
    attachments: &[Value],
    uuids: &dyn UuidSource,
) -> Result<Claimed, String> {
    check_limits(attachments)?;
    let distinct: HashSet<&str> = attachments.iter().map(|a| text(a, "id")).collect();
    if distinct.len() != attachments.len() {
        return Err("Duplicate attachment ids are not allowed.".to_owned());
    }
    let mut claimed = Claimed {
        attachments: Vec::with_capacity(attachments.len()),
        paths: Vec::new(),
    };
    for attachment in attachments {
        if !is_pending(attachment) {
            claimed.attachments.push(attachment.clone());
            continue;
        }
        match claim_one(directory, thread_id, attachment, uuids, &mut claimed.paths).await {
            Ok(normalized) => claimed.attachments.push(normalized),
            Err(error) => {
                release(&claimed.paths).await;
                return Err(error);
            }
        }
    }
    Ok(claimed)
}

async fn claim_one(
    directory: &Path,
    thread_id: &str,
    attachment: &Value,
    uuids: &dyn UuidSource,
    paths: &mut Vec<PathBuf>,
) -> Result<Value, String> {
    let name = text(attachment, "name");
    let cannot = |reason: &str| format!("Attachment '{name}' cannot be sent: {reason}.");
    let id = text(attachment, "id");
    let Some((_, extension)) = parts(id) else {
        return Err(cannot("invalid attachment id"));
    };
    let segment = thread_segment(thread_id).ok_or_else(|| cannot("invalid thread id"))?;
    let current = stored_path(directory, id, extension.as_deref())
        .await
        .ok_or_else(|| cannot("attachment not found (removed or expired)"))?;
    let suffix = extension.map_or_else(String::new, |extension| format!("-{extension}"));
    let final_id = format!("{segment}-{}{suffix}", uuids.v4());
    let target = directory.join(format!("{final_id}{}", dotted_extension(&current)));

    let size = tokio::fs::metadata(&current)
        .await
        .map_err(|_| cannot("attachment not found"))?
        .len();
    if attachment["sizeBytes"].as_u64() != Some(size) {
        return Err(cannot("stored size does not match"));
    }
    let mut normalized = attachment.clone();
    let mime = text(attachment, "mimeType");
    let is_svg = mime
        .split(';')
        .next()
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("image/svg+xml"));
    if attachment["type"] == "file" && is_svg && !name.to_ascii_lowercase().ends_with(".svg") {
        normalized["name"] = json!(format!("{name}.svg"));
    }
    normalized["mimeType"] = json!(mime.to_lowercase());
    normalized["id"] = json!(final_id);
    if path_of(directory, &normalized).as_ref() != Some(&target) {
        return Err(cannot("attachment type does not match the upload"));
    }
    if tokio::fs::copy(&current, &target).await.is_err() {
        return Err(format!(
            "Failed to claim attachment '{name}' for this thread."
        ));
    }
    paths.push(target.clone());
    let sidecar = text_path(&current);
    if tokio::fs::try_exists(&sidecar).await.unwrap_or(false) {
        let copy = text_path(&target);
        if tokio::fs::copy(&sidecar, &copy).await.is_ok() {
            paths.push(copy);
        } else {
            remove(&copy).await;
        }
    }
    Ok(normalized)
}

/// `toSafeThreadAttachmentSegment`
fn thread_segment(thread_id: &str) -> Option<String> {
    let mut segment = String::new();
    for c in thread_id.trim().to_lowercase().chars() {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
            c
        } else {
            '-'
        };
        if !(c == '-' && segment.ends_with('-')) {
            segment.push(c);
        }
    }
    let edge = ['-', '_'];
    let cut: String = segment
        .trim_matches(edge)
        .chars()
        .take(SEGMENT_MAX_CHARS)
        .collect();
    let cut = cut.trim_end_matches(edge);
    match cut {
        "" => None,
        PENDING => Some("_pending".to_owned()),
        other => Some(other.to_owned()),
    }
}

/// `resolveAttachmentPathById`
async fn stored_path(directory: &Path, id: &str, extension: Option<&str>) -> Option<PathBuf> {
    let candidates: Vec<&str> = match extension {
        Some(extension) => vec![extension],
        None => IMAGE_EXTENSIONS.into_iter().chain(["bin"]).collect(),
    };
    for extension in candidates {
        let path = directory.join(format!("{id}.{extension}"));
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return Some(path);
        }
    }
    None
}

/// Where an attachment of a message is stored (`resolveAttachmentPath`).
pub(crate) fn path_of(directory: &Path, attachment: &Value) -> Option<PathBuf> {
    let id = text(attachment, "id");
    if id.is_empty() || id.contains(['/', '\\', '.', '\0']) {
        return None;
    }
    let extension = match attachment["type"].as_str()? {
        "image" => image_extension(text(attachment, "mimeType"), text(attachment, "name")),
        "file" => file_extension(text(attachment, "name")),
        _ => return None,
    };
    Some(directory.join(format!("{id}{extension}")))
}

/// The extension with its dot, as `NodePath.extname` takes it.
fn dotted_extension(path: &Path) -> String {
    path.extension()
        .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()))
}

/// `attachmentFileExtension`
fn file_extension(name: &str) -> String {
    let extension = dotted_extension(Path::new(name)).to_lowercase();
    let usable = extension.len() > 1
        && extension.len() <= 11
        && extension[1..].bytes().all(|b| b.is_ascii_alphanumeric())
        // Reserved for uploads in progress.
        && extension != ".part";
    if usable { extension } else { ".bin".to_owned() }
}

/// `inferImageExtension`
fn image_extension(mime: &str, name: &str) -> String {
    let known = match mime.to_lowercase().as_str() {
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/gif" => "gif",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/svg+xml" => "svg",
        "image/tiff" => "tiff",
        "image/webp" => "webp",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        _ => "",
    };
    if !known.is_empty() {
        return format!(".{known}");
    }
    let named = dotted_extension(Path::new(name.trim())).to_lowercase();
    if IMAGE_EXTENSIONS
        .iter()
        .any(|e| named.strip_prefix('.') == Some(e))
    {
        named
    } else {
        ".bin".to_owned()
    }
}

/// The version of the extracted text upstream keeps beside a document.
fn text_version(path: &Path) -> Option<u32> {
    Some(match dotted_extension(path).to_lowercase().as_str() {
        ".docx" => 33,
        ".pptx" | ".epub" => 27,
        ".odt" => 23,
        ".rtf" => 16,
        ".odp" => 12,
        ".ipynb" => 11,
        ".ods" | ".xlsx" => 7,
        _ => return None,
    })
}

fn versioned_text(path: &Path, version: u32) -> PathBuf {
    let whole = path.to_string_lossy();
    let extension = dotted_extension(path);
    let stem = whole.strip_suffix(&extension).unwrap_or(&whole);
    PathBuf::from(format!("{stem}{}-v{version}.txt", extension.to_lowercase()))
}

fn plain_text(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.txt", path.to_string_lossy()))
}

/// `extractedTextPath`
fn text_path(path: &Path) -> PathBuf {
    text_version(path).map_or_else(|| plain_text(path), |v| versioned_text(path, v))
}

async fn remove(path: &Path) {
    // A file that is not there needs no removing.
    let _ = tokio::fs::remove_file(path).await;
}

/// Removes copies, with any text stored beside them.
pub(crate) async fn release(paths: &[PathBuf]) {
    for path in paths {
        remove(path).await;
        remove(&plain_text(path)).await;
        for version in 2..=text_version(path).unwrap_or(0) {
            remove(&versioned_text(path, version)).await;
        }
    }
}

/// Removes the copies no accepted message names: a retry's.
pub(crate) async fn release_unused(directory: &Path, paths: &[PathBuf], accepted: &[Value]) {
    let kept: HashSet<PathBuf> = accepted
        .iter()
        .filter_map(|attachment| path_of(directory, attachment))
        .flat_map(|path| [text_path(&path), path])
        .collect();
    let unused: Vec<PathBuf> = paths
        .iter()
        .filter(|path| !kept.contains(*path))
        .cloned()
        .collect();
    release(&unused).await;
}

/// `remapComposerContextAttachments`: the composer's records follow their files
/// to the new ids.
pub(crate) fn remap_context(context: &mut Value, before: &[Value], after: &[Value]) {
    let ids: HashMap<&str, &str> = before
        .iter()
        .zip(after)
        .map(|(before, after)| (text(before, "id"), text(after, "id")))
        .collect();
    let records = context["records"].as_array_mut();
    for record in records.into_iter().flatten() {
        if record["kind"] != "image" && record["kind"] != "file" {
            continue;
        }
        if let Some(id) = record["attachmentId"].as_str().and_then(|id| ids.get(id)) {
            record["attachmentId"] = json!(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_and_extensions_follow_upstream() {
        assert_eq!(thread_segment("thread:web").as_deref(), Some("thread-web"));
        assert_eq!(thread_segment(" __Pending-- ").as_deref(), Some("_pending"));
        assert_eq!(thread_segment("::"), None);
        assert_eq!(file_extension("A.TXT"), ".txt");
        assert_eq!(file_extension("upload.part"), ".bin");
        assert_eq!(file_extension(".env"), ".bin");
        assert_eq!(image_extension("image/x-raw", "photo.JPEG"), ".jpeg");
        assert_eq!(
            text_path(Path::new("/a/x.DOCX")),
            Path::new("/a/x.docx-v33.txt")
        );
        assert_eq!(text_path(Path::new("/a/x.pdf")), Path::new("/a/x.pdf.txt"));
    }
}
