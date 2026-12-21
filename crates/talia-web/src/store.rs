//! Attachment files and their ids (`attachmentStore.ts`, `attachmentPaths.ts`,
//! `imageMime.ts`).

use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use sha2::{Digest as _, Sha256};

use crate::mime;
use crate::static_files::normalize;

pub(crate) const PENDING: &str = "pending";
const SEGMENT_MAX: usize = 80;
const PENDING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const PARTIAL_MAX_AGE: Duration = Duration::from_secs(60 * 60);

pub(crate) const SAFE_IMAGE_EXTENSIONS: [&str; 12] = [
    ".avif", ".bmp", ".gif", ".heic", ".heif", ".ico", ".jpeg", ".jpg", ".png", ".svg", ".tiff",
    ".webp",
];

fn is_extension(text: &str) -> bool {
    (1..=10).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// `toSafeThreadAttachmentSegment`.
pub(crate) fn thread_segment(thread_id: &str) -> Option<String> {
    let mut out = String::new();
    for c in talia_prims::js::trim(thread_id).to_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    let edge = |c| c == '-' || c == '_';
    let mut out: String = out.trim_matches(edge).chars().take(SEGMENT_MAX).collect();
    out.truncate(out.trim_end_matches(edge).len());
    match out.as_str() {
        "" => None,
        PENDING => Some("_pending".to_owned()),
        _ => Some(out),
    }
}

/// `path.extname`: from the last dot of the last segment, unless it leads it.
fn extname(path: &str) -> &str {
    let name = path.trim_end_matches('/');
    let name = name.rsplit('/').next().unwrap_or(name);
    match name.rfind('.') {
        Some(at) if at > 0 && name != ".." => &name[at..],
        _ => "",
    }
}

/// `attachmentFileExtension`, with its dot. `.part` marks an upload under way.
pub(crate) fn file_extension(name: &str) -> String {
    let extension = extname(name).to_lowercase();
    match extension.strip_prefix('.') {
        Some(rest) if is_extension(rest) && rest != "part" => extension,
        _ => ".bin".to_owned(),
    }
}

/// `-<ext>` of a file attachment's id.
pub(crate) fn id_suffix(extension: Option<&str>) -> String {
    let Some(extension) = extension.filter(|e| !e.is_empty()) else {
        return String::new();
    };
    let normalized = extension
        .strip_prefix('.')
        .unwrap_or(extension)
        .to_lowercase();
    if is_extension(&normalized) {
        format!("-{normalized}")
    } else {
        "-bin".to_owned()
    }
}

/// An attachment id taken apart, all lower case.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ParsedId {
    /// As the path lookup uses it.
    pub normalized: String,
    pub segment: String,
    pub uuid: String,
    pub extension: Option<String>,
}

fn is_segment(text: &str) -> bool {
    text.split('-').all(|part| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// A name inside the attachments folder that is one plain segment.
fn plain_name(raw: &str) -> Option<String> {
    let normalized = normalize(raw);
    let normalized = normalized.trim_start_matches(['/', '\\']);
    let usable = !normalized.is_empty()
        && !normalized.starts_with("..")
        && !normalized.contains(['\0', '/', '\\', '.']);
    usable.then(|| normalized.to_owned())
}

/// `ATTACHMENT_ID_PATTERN`: `<segment>-<uuid>(-<extension>)?`.
pub(crate) fn parse_id(id: &str) -> Option<ParsedId> {
    let normalized = plain_name(id)?;
    if !normalized.is_ascii() {
        return None;
    }
    let split = |text: &str| -> Option<(String, String)> {
        let at = text.len().checked_sub(37)?;
        let (segment, rest) = text.split_at(at);
        let uuid = rest.strip_prefix('-')?;
        (is_uuid(uuid) && is_segment(segment))
            .then(|| (segment.to_ascii_lowercase(), uuid.to_ascii_lowercase()))
    };
    // Without an extension first, as the pattern's greedy segment would find it.
    let (segment, uuid, extension) = match split(&normalized) {
        Some((segment, uuid)) => (segment, uuid, None),
        None => {
            let (head, extension) = normalized.rsplit_once('-')?;
            let extension = extension.to_ascii_lowercase();
            if !is_extension(&extension) {
                return None;
            }
            let (segment, uuid) = split(head)?;
            (segment, uuid, Some(extension))
        }
    };
    Some(ParsedId {
        normalized,
        segment,
        uuid,
        extension,
    })
}

/// The stored file of an attachment id, if there is one.
pub(crate) async fn path_by_id(dir: &Path, id: &str) -> Option<PathBuf> {
    let name = plain_name(id)?;
    let candidates: Vec<String> = match parse_id(id).and_then(|parsed| parsed.extension) {
        Some(extension) => vec![format!("{name}.{extension}")],
        None => SAFE_IMAGE_EXTENSIONS
            .iter()
            .chain([&".bin"])
            .map(|extension| format!("{name}{extension}"))
            .collect(),
    };
    for candidate in candidates {
        let path = dir.join(candidate);
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return Some(path);
        }
    }
    None
}

/// Removes a file and the extracted-text files upstream keeps beside it.
pub(crate) async fn remove(path: &Path) {
    let mut paths = vec![path.to_owned()];
    let beside = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    paths.push(beside(".txt"));
    let versioned = [
        "rtf", "pptx", "odp", "odt", "ods", "ipynb", "xlsx", "docx", "epub",
    ];
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| versioned.contains(&e.to_ascii_lowercase().as_str()))
    {
        paths.extend((2..=33).map(|version| beside(&format!("-v{version}.txt"))));
    }
    for path in paths {
        if let Err(error) = tokio::fs::remove_file(&path).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %path.display(), "could not remove an attachment");
        }
    }
}

/// `createDeterministicAttachmentId`, keyed by message, place and content.
pub(crate) fn deterministic_id(
    thread_id: &str,
    message_id: &str,
    index: usize,
    bytes: &[u8],
) -> Option<String> {
    let segment = thread_segment(thread_id)?;
    let digest = hex(&Sha256::digest(bytes));
    let key = format!("{message_id}:{index}:{digest}");
    let named = talia_json::to_string(&[thread_id, &key]).ok()?;
    let hash = hex(&Sha256::digest(named.as_bytes()));
    Some(format!(
        "{segment}-{}-{}-{}-{}-{}",
        &hash[0..8],
        &hash[8..12],
        &hash[12..16],
        &hash[16..20],
        &hash[20..32]
    ))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `inferImageExtension`.
pub(crate) fn image_extension(mime_type: &str, file_name: Option<&str>) -> &'static str {
    let lower = mime_type.to_lowercase();
    let known = match lower.as_str() {
        "image/avif" => Some(".avif"),
        "image/bmp" => Some(".bmp"),
        "image/gif" => Some(".gif"),
        "image/heic" => Some(".heic"),
        "image/heif" => Some(".heif"),
        "image/jpeg" | "image/jpg" => Some(".jpg"),
        "image/png" => Some(".png"),
        "image/svg+xml" => Some(".svg"),
        "image/tiff" => Some(".tiff"),
        "image/webp" => Some(".webp"),
        _ => None,
    };
    let bare = lower.split(';').next().unwrap_or_default().trim();
    let by_name = || {
        let name = talia_prims::js::trim(file_name.unwrap_or_default()).to_lowercase();
        SAFE_IMAGE_EXTENSIONS
            .into_iter()
            .find(|extension| name.ends_with(extension))
    };
    known
        .or_else(|| {
            SAFE_IMAGE_EXTENSIONS
                .into_iter()
                .find(|extension| mime::standard_names(extension, bare))
        })
        .or_else(by_name)
        .unwrap_or(".bin")
}

/// Deletes pending uploads nobody claimed and parts of uploads that stopped.
pub(crate) async fn sweep(dir: &Path, now_millis: i64) -> usize {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return 0;
    };
    let now = UNIX_EPOCH + Duration::from_millis(u64::try_from(now_millis).unwrap_or(0));
    let mut deleted = 0;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let partial = name.ends_with(".part");
        if !partial {
            // `<id>.<ext>`, or its `<id>.<ext>.txt`.
            let stored = match name.strip_suffix(".txt") {
                Some(rest) if rest.contains('.') => rest,
                _ => &name,
            };
            let pending = stored
                .rsplit_once('.')
                .filter(|(id, _)| !id.is_empty())
                .and_then(|(id, _)| parse_id(id))
                .is_some_and(|id| id.segment == PENDING);
            if !pending {
                continue;
            }
        }
        let max = if partial {
            PARTIAL_MAX_AGE
        } else {
            PENDING_MAX_AGE
        };
        let age = entry
            .metadata()
            .await
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());
        if age.is_some_and(|age| age > max) && tokio::fs::remove_file(entry.path()).await.is_ok() {
            deleted += 1;
        }
    }
    deleted
}
