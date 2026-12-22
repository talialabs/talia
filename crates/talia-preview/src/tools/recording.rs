//! What `preview_recording_stop` does with the video the browser saved
//! (`claimPreviewRecording`): it becomes the thread's attachment.

use std::path::Path;

use serde_json::{Value, json};
use talia_mcp::ToolError;
use talia_prims::ids::attachment_thread_segment;

/// `PREVIEW_RECORDING_STOP_TIMEOUT_MS`.
pub(super) const STOP_TIMEOUT_MS: u64 = 120_000;
/// `PROVIDER_SEND_TURN_MAX_FILE_BYTES`.
pub(super) const MAX_BYTES: u64 = 50 * 1024 * 1024;

fn not_saved() -> ToolError {
    ToolError::Failure {
        tag: "PreviewAutomationRecordingTransferError".to_owned(),
        text: "Preview recording could not be saved to the agent environment.".to_owned(),
    }
}

/// The uuid and extension of a pending upload of the server's browser. Nothing
/// else becomes a path.
fn pending(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("pending-")?;
    let (uuid, extension) = rest.rsplit_once('-')?;
    let plain = uuid.len() == 36
        && uuid.char_indices().all(|(at, char)| match at {
            8 | 13 | 18 | 23 => char == '-',
            _ => char.is_ascii_hexdigit(),
        });
    (plain && matches!(extension, "mp4" | "webm")).then_some((uuid, extension))
}

/// Renames the pending upload to the thread's and answers with it.
pub(super) async fn claim(
    directory: &Path,
    thread_id: &str,
    mut saved: Value,
) -> Result<Value, ToolError> {
    let size = saved["sizeBytes"].as_u64().ok_or_else(not_saved)?;
    let uploaded = saved
        .as_object_mut()
        .and_then(|saved| saved.shift_remove("uploadedAttachmentId"))
        .and_then(|id| id.as_str().map(str::to_owned))
        .ok_or_else(not_saved)?;
    let (uuid, extension) = pending(&uploaded).ok_or_else(not_saved)?;
    let segment = attachment_thread_segment(thread_id).ok_or_else(not_saved)?;
    let id = format!("{segment}-{uuid}-{extension}");
    let from = directory.join(format!("{uploaded}.{extension}"));
    let to = directory.join(format!("{id}.{extension}"));
    let valid = async |path: &Path| {
        tokio::fs::metadata(path)
            .await
            .is_ok_and(|file| file.is_file() && file.len() == size && size > 0 && size <= MAX_BYTES)
    };
    // A call that is made again finds it renamed already.
    if valid(&from).await {
        tokio::fs::rename(&from, &to)
            .await
            .map_err(|_| not_saved())?;
    } else if !valid(&to).await {
        return Err(not_saved());
    }
    saved["id"] = json!(id);
    saved["path"] = json!(to.to_string_lossy());
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_saved_video_becomes_the_threads_attachment() {
        let home = tempfile::tempdir().unwrap();
        let uploaded = "pending-01234567-89ab-cdef-0123-456789abcdef-webm";
        std::fs::write(home.path().join(format!("{uploaded}.webm")), b"video").unwrap();
        let saved = json!({ "id": uploaded, "sizeBytes": 5, "uploadedAttachmentId": uploaded });
        for _ in 0..2 {
            let claimed = claim(home.path(), "Thread:One", saved.clone())
                .await
                .unwrap();
            assert_eq!(
                claimed["id"],
                "thread-one-01234567-89ab-cdef-0123-456789abcdef-webm"
            );
            assert!(
                home.path()
                    .join("thread-one-01234567-89ab-cdef-0123-456789abcdef-webm.webm")
                    .is_file()
            );
            assert!(claimed.get("uploadedAttachmentId").is_none());
        }
        let outside = json!({ "sizeBytes": 5, "uploadedAttachmentId": "pending-../x-webm" });
        assert_eq!(claim(home.path(), "t", outside).await, Err(not_saved()));
    }
}
