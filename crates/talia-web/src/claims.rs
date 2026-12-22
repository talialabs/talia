//! Uploaded files become the thread's own before a command names them
//! (`AttachmentClaims.ts`). The upload stays where it is, so a command that
//! fails can be sent again. Attachments are the wire's objects here. The text
//! extracted from a document is copied with it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use talia_documents::extracted_text_path;
use talia_prims::UuidSource;

use crate::store;

/// `PROVIDER_SEND_TURN_MAX_ATTACHMENTS`
const MAX_ATTACHMENTS: usize = 100;
/// `PROVIDER_SEND_TURN_MAX_TOTAL_IMAGE_BYTES`
const MAX_TOTAL_IMAGE_BYTES: u64 = 80 * 1024 * 1024;

fn text<'a>(attachment: &'a Value, key: &str) -> &'a str {
    attachment[key].as_str().unwrap_or_default()
}

/// The file's size. One over the usual cap travels as `sizeBytes` held at that
/// cap, with its real size beside it.
fn size_of(attachment: &Value) -> Option<u64> {
    let size = attachment["fullSizeBytes"].as_u64();
    size.filter(|_| attachment["type"] == "file")
        .or_else(|| attachment["sizeBytes"].as_u64())
}

/// Whether it is still an upload that no thread took.
#[must_use]
pub fn is_pending(attachment: &Value) -> bool {
    store::parse_id(text(attachment, "id")).is_some_and(|id| id.segment == store::PENDING)
}

/// `getProviderAttachmentLimitError`
///
/// # Errors
///
/// The message for the user.
pub fn check_limits(attachments: &[Value]) -> Result<(), String> {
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
        .filter_map(size_of)
        .fold(0, u64::saturating_add);
    if image_bytes > MAX_TOTAL_IMAGE_BYTES {
        return Err("Images can total up to 80 MiB per message or question response. Use smaller images or send fewer at once.".to_owned());
    }
    Ok(())
}

/// The attachments as the thread names them.
#[derive(Debug)]
pub struct Claimed {
    pub attachments: Vec<Value>,
    /// The copies made, to remove when the command is not accepted.
    pub paths: Vec<PathBuf>,
}

/// Copies each pending upload under an id of the thread's
/// (`claimPendingAttachments`).
///
/// # Errors
///
/// The message for the user. No copy is left then.
pub async fn claim(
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
    let Some(parsed) = store::parse_id(id) else {
        return Err(cannot("invalid attachment id"));
    };
    let segment = store::thread_segment(thread_id).ok_or_else(|| cannot("invalid thread id"))?;
    let current = store::path_by_id(directory, id)
        .await
        .ok_or_else(|| cannot("attachment not found (removed or expired)"))?;
    let suffix = parsed
        .extension
        .map_or_else(String::new, |extension| format!("-{extension}"));
    let final_id = format!("{segment}-{}{suffix}", uuids.v4());
    let extension = current
        .extension()
        .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    let target = directory.join(format!("{final_id}{extension}"));

    let size = tokio::fs::metadata(&current)
        .await
        .map_err(|_| cannot("attachment not found"))?
        .len();
    if size_of(attachment) != Some(size) {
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
    let sidecar = extracted_text_path(&current);
    if tokio::fs::try_exists(&sidecar).await.unwrap_or(false) {
        let copy = extracted_text_path(&target);
        if tokio::fs::copy(&sidecar, &copy).await.is_ok() {
            paths.push(copy);
        } else {
            store::remove(&copy).await;
        }
    }
    Ok(normalized)
}

/// Where an attachment of a message is stored (`resolveAttachmentPath`).
#[must_use]
pub fn path_of(directory: &Path, attachment: &Value) -> Option<PathBuf> {
    let id = text(attachment, "id");
    if id.is_empty() || id.contains(['/', '\\', '.', '\0']) {
        return None;
    }
    let name = text(attachment, "name");
    let extension = match attachment["type"].as_str()? {
        "image" => store::image_extension(text(attachment, "mimeType"), Some(name)).to_owned(),
        "file" => store::file_extension(name),
        _ => return None,
    };
    Some(directory.join(format!("{id}{extension}")))
}

/// Removes copies, with any text stored beside them.
pub async fn release(paths: &[PathBuf]) {
    for path in paths {
        store::remove(path).await;
    }
}

/// Removes the copies no accepted command names: a retry's
/// (`releaseUnusedClaims`).
pub async fn release_unused(directory: &Path, paths: &[PathBuf], accepted: &[Value]) {
    let kept: HashSet<PathBuf> = accepted
        .iter()
        .filter_map(|attachment| path_of(directory, attachment))
        .flat_map(|path| [extracted_text_path(&path), path])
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
pub fn remap_context(context: &mut Value, before: &[Value], after: &[Value]) {
    let ids: HashMap<&str, &str> = before
        .iter()
        .zip(after)
        .map(|(before, after)| (text(before, "id"), text(after, "id")))
        .collect();
    let records = context.get_mut("records").and_then(Value::as_array_mut);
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
    use serde_json::json;
    use talia_contracts::ChatAttachment;
    use talia_prims::UuidSource;

    #[derive(Debug)]
    struct Ids;

    impl UuidSource for Ids {
        fn v4(&self) -> String {
            "0".to_owned()
        }

        fn v7(&self) -> String {
            self.v4()
        }
    }

    /// The command is written again as it came over the wire before its
    /// uploads are claimed.
    #[tokio::test]
    async fn claims_a_file_over_the_usual_cap_by_its_real_size() {
        let size = 50 * 1024 * 1024 + 1;
        let id = "pending-1ca17f25-8a20-49f1-98d9-a04e79dc8025-bin";
        let temp = tempfile::tempdir().expect("a folder");
        let file = std::fs::File::create(temp.path().join(format!("{id}.bin"))).expect("a file");
        file.set_len(size).expect("its size");
        let sent: ChatAttachment = serde_json::from_value(json!({
            "type": "file", "id": id, "name": "large.bin",
            "mimeType": "application/octet-stream", "sizeBytes": size,
        }))
        .expect("an attachment");
        let wire = json!(sent);
        assert_ne!(wire["sizeBytes"], json!(size));

        let claimed = super::claim(temp.path(), "thread", &[wire], &Ids)
            .await
            .expect("claimed");
        assert_eq!(claimed.attachments[0]["fullSizeBytes"], json!(size));
        assert_eq!(claimed.paths.len(), 1);
    }
}
