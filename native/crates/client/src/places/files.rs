//! A file that is not a picture, on its way to a message: the server is asked where it may be put,
//! it is sent there, and the message names it (`useComposerAttachmentIntake.ts` and
//! `attachmentUploadQueue.ts` of the web app).

use std::sync::Arc;

use serde_json::{Value, json};

use crate::client::Call;
use crate::time::Millis;

/// The largest file the server takes over a connection of this kind.
pub const LARGEST_FILE: u64 = 50 * 1024 * 1024;

/// The server throws away an upload that no message named within a day (`PENDING_MAX_AGE`); one
/// is sent up again from an hour before that.
const KEPT_FOR: Millis = 23 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// Of this app, to find it again.
    pub tag: u64,
    /// By which the words name it, also after a restart. Empty: they cannot.
    pub id: String,
    pub name: String,
    pub mime: &'static str,
    pub bytes: Arc<[u8]>,
    pub upload: Upload,
    /// When the server took it, by this app's clock. None: not known.
    pub stored: Option<Millis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Upload {
    UnderWay,
    /// The server has it under this id.
    Done(String),
    Failed(String),
}

/// What a file of this name is, for attaching it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Goes with the message as a picture.
    Picture,
    File,
    /// A picture of a type the agents do not take.
    OtherPicture,
}

fn extension(name: &str) -> String {
    let (_, after) = name.rsplit_once('.').unwrap_or_default();
    after.to_ascii_lowercase()
}

#[must_use]
pub fn kind(name: &str) -> Kind {
    match extension(name).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Kind::Picture,
        "avif" | "bmp" | "heic" | "heif" | "ico" | "tif" | "tiff" => Kind::OtherPicture,
        _ => Kind::File,
    }
}

/// The type a browser would give a file of this name.
#[must_use]
pub fn mime_of(name: &str) -> &'static str {
    match extension(name).as_str() {
        "c" | "h" | "rs" | "toml" | "log" | "txt" => "text/plain",
        "css" => "text/css",
        "csv" => "text/csv",
        "dng" => "image/x-adobe-dng",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "gz" => "application/gzip",
        "html" | "htm" => "text/html",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "m4a" => "audio/mp4",
        "md" => "text/markdown",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "pdf" => "application/pdf",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "py" => "text/x-python",
        "sh" => "application/x-sh",
        "svg" => "image/svg+xml",
        "tar" => "application/x-tar",
        "wav" => "audio/wav",
        "webm" => "video/webm",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xml" => "text/xml",
        "yaml" | "yml" => "application/yaml",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

impl File {
    #[must_use]
    pub fn new(tag: u64, name: &str, bytes: Vec<u8>) -> Self {
        // The server takes names of up to 255 characters, and none that is empty.
        let name: String = name.trim().chars().take(255).collect();
        let name = if name.is_empty() {
            "file".to_owned()
        } else {
            name
        };
        Self {
            tag,
            id: String::new(),
            mime: mime_of(&name),
            name,
            bytes: bytes.into(),
            upload: Upload::UnderWay,
            stored: None,
        }
    }

    /// The server has likely thrown the upload away, and there are bytes to send again.
    #[must_use]
    pub fn outdated(&self, now: Millis) -> bool {
        let done = matches!(self.upload, Upload::Done(_));
        done && !self.bytes.is_empty() && self.stored.is_none_or(|at| now - at >= KEPT_FOR)
    }

    #[must_use]
    pub fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    /// Asks where the file may be put; [`address`] reads the answer.
    #[must_use]
    pub fn ask(&self) -> Call {
        let payload = json!({
            "type": "file",
            "name": self.name,
            "mimeType": self.mime,
            "sizeBytes": self.size(),
        });
        Call::read("attachments.createUploadUrl", payload)
    }

    /// How a message names it. None until the server has it.
    #[must_use]
    pub fn named(&self) -> Option<Value> {
        let Upload::Done(id) = &self.upload else {
            return None;
        };
        Some(json!({
            "type": "file",
            "id": id,
            "name": self.name,
            "mimeType": self.mime,
            "sizeBytes": self.size(),
        }))
    }
}

/// Whether a refusal says that the server no longer has what `name` was uploaded as.
#[must_use]
pub fn gone(refusal: &str, name: &str) -> bool {
    refusal.contains(&format!("Attachment '{name}'"))
        && (refusal.contains("attachment not found") || refusal.contains("no longer available"))
}

/// The attachment's id and the path to send its bytes to.
#[must_use]
pub fn address(answer: &Value) -> Option<(&str, &str)> {
    let id = answer["attachmentId"].as_str()?;
    Some((id, answer["relativeUrl"].as_str()?))
}

/// Puts the files after the pictures of a message, as `assets.persistChatAttachments` answered
/// those.
#[must_use]
pub fn with(pictures: Value, files: &[File]) -> Value {
    let mut all = match pictures {
        Value::Array(all) => all,
        _ => Vec::new(),
    };
    all.extend(files.iter().filter_map(File::named));
    Value::Array(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_what_a_file_is() {
        assert_eq!(kind("Shot.PNG"), Kind::Picture);
        assert_eq!(kind("scan.tiff"), Kind::OtherPicture);
        assert_eq!(kind("diagram.svg"), Kind::File);
        assert_eq!(kind("Makefile"), Kind::File);
        assert_eq!(mime_of("notes.md"), "text/markdown");
        assert_eq!(mime_of("Makefile"), "application/octet-stream");
    }

    #[test]
    fn a_message_names_a_file_once_the_server_has_it() {
        let mut file = File::new(1, "log.csv", b"a,b\n".to_vec());
        assert_eq!(file.ask().payload["sizeBytes"], 4);
        assert_eq!(with(json!([]), std::slice::from_ref(&file)), json!([]));
        let answer = json!({"attachmentId": "a1", "relativeUrl": "/api/attachments/upload/t.s"});
        let (id, path) = address(&answer).expect("an address");
        assert_eq!(path, "/api/attachments/upload/t.s");
        file.upload = Upload::Done(id.to_owned());
        let named = with(json!([{"type": "image", "id": "p"}]), &[file]);
        assert_eq!(named[1]["id"], "a1");
        assert_eq!(named[1]["mimeType"], "text/csv");
        assert_eq!(named.as_array().map(Vec::len), Some(2));
    }
}
