//! The pictures from outside a project's folder that are its icon, which upstream does not have:
//! there only a path is stored, and that is a path of one machine. A client with several machines
//! uploads the picture to each as an attachment and names the upload in the `project.update`
//! (`faviconUpload`); the server keeps it in its own folder and sets that path.
//!
//! A picture is named by its contents, so that a command sent again finds the same path, and the
//! same picture has the same name on every machine. The upload is left to the sweep of the
//! unclaimed ones, as upstream leaves it when a message takes a file.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use talia_contracts_rpc::ProjectMutationProjectUpdate;
use talia_kernel::PendingUploads;
use talia_store::Query as _;
use talia_store::rusqlite::{self, Row};
use tokio::sync::Mutex;

use crate::error::ProjectError;
use crate::rows::ProjectRow;
use crate::service::Projects;

/// In the server's data folder. The native app knows a kept picture by this name.
const FOLDER: &str = "project-icons";
/// Upstream's limit of a picture in a message.
const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Held from the writing of a picture until its project names it, and while the unused are removed.
pub(crate) type Lock = Mutex<()>;

/// What the contents are, as the end of a file name: the name of an upload proves nothing.
fn kind(bytes: &[u8]) -> Option<&'static str> {
    let brand = || bytes.get(4..12);
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("webp"),
        [0, 0, 1, 0, ..] => Some("ico"),
        [b'i', b'c', b'n', b's', ..] => Some("icns"),
        [b'B', b'M', ..] => Some("bmp"),
        _ if matches!(brand(), Some(b"ftypavif" | b"ftypavis")) => Some("avif"),
        _ => is_svg(bytes).then_some("svg"),
    }
}

/// Whether its first element is `svg`.
fn is_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        let end = if rest.starts_with("<?") {
            "?>"
        } else if rest.starts_with("<!--") {
            "-->"
        } else if rest.starts_with("<!") {
            // A document type can have declarations of its own.
            let own = rest.find('[').is_some_and(|at| Some(at) < rest.find('>'));
            if own { "]>" } else { ">" }
        } else {
            break;
        };
        let Some(at) = rest.find(end) else {
            return false;
        };
        rest = rest[at + end.len()..].trim_start();
    }
    let after = rest.strip_prefix("<svg");
    after.is_some_and(|rest| rest.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/'))
}

/// `<sha256>.<kind>`, or that under way.
fn is_ours(name: &str) -> bool {
    let digest = name.split('.').next().unwrap_or_default();
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct Icon(String);

impl talia_store::FromRow for Icon {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

impl Projects {
    fn pictures_folder(&self) -> std::io::Result<PathBuf> {
        std::path::absolute(self.state_dir().join(FOLDER))
    }

    /// Keeps an uploaded picture; its path, or why it is not taken.
    async fn keep_picture(&self, upload: &str) -> Result<String, String> {
        const GONE: &str = "The picture did not arrive. Choose it again.";
        let failed = |error: std::io::Error| {
            tracing::error!(%error, "could not keep the picture of a project");
            "The picture could not be saved.".to_owned()
        };
        let uploads: &dyn PendingUploads = &**self.uploads.get().ok_or(GONE)?;
        let uploaded = uploads.path(upload).await.ok_or(GONE)?;
        let size = tokio::fs::metadata(&uploaded).await.map_err(failed)?.len();
        if size > MAX_BYTES {
            return Err("The picture of a project can have up to 10 MB.".to_owned());
        }
        let bytes = tokio::fs::read(&uploaded).await.map_err(failed)?;
        let kind = kind(&bytes).ok_or("This file cannot be the picture of a project.")?;
        let mut name = String::new();
        for byte in Sha256::digest(&bytes) {
            let _ = write!(name, "{byte:02x}");
        }
        let folder = self.pictures_folder().map_err(failed)?;
        tokio::fs::create_dir_all(&folder).await.map_err(failed)?;
        let path = folder.join(format!("{name}.{kind}"));
        let part = folder.join(format!("{name}.part"));
        tokio::fs::write(&part, &bytes).await.map_err(failed)?;
        tokio::fs::rename(&part, &path).await.map_err(failed)?;
        let path = path.into_os_string().into_string();
        path.map_err(|_| "The server's data folder has a name that cannot be written.".to_owned())
    }

    /// The update with the uploaded picture as the icon.
    pub(crate) async fn update_with_picture(
        &self,
        input: &ProjectMutationProjectUpdate,
        upload: &str,
    ) -> Result<ProjectRow, ProjectError> {
        let _kept = self.pictures.lock().await;
        let invalid = |detail: String| ProjectError::Invalid {
            project_id: input.project_id.as_str().to_owned(),
            detail,
        };
        let path = self.keep_picture(upload).await.map_err(invalid)?;
        let mut input = input.clone();
        let path = talia_contracts::NonBlankString::new(path);
        input.favicon_path = Some(Some(path.map_err(|error| invalid(error.to_string()))?));
        input.project_icon = Some(None);
        let done = self.change(&input).await;
        // Also after a refusal: then nothing names the new one.
        self.remove_unused_pictures().await;
        done
    }

    /// After a project got another icon or is gone.
    pub(crate) async fn drop_unused_pictures(&self) {
        let _kept = self.pictures.lock().await;
        self.remove_unused_pictures().await;
    }

    /// Removes the kept pictures that no project names. The lock is held. Only the names are
    /// compared: the data folder may be reached by another path than when one was kept.
    async fn remove_unused_pictures(&self) {
        let Ok(folder) = self.pictures_folder() else {
            return;
        };
        // Most servers have none.
        let Ok(mut entries) = tokio::fs::read_dir(&folder).await else {
            return;
        };
        let used = self.store().read(|conn| {
            conn.all::<Icon>(
                "SELECT favicon_path FROM projection_projects
                 WHERE deleted_at IS NULL AND favicon_path IS NOT NULL",
                [],
            )
        });
        let used: HashSet<OsString> = match used.await {
            Ok(used) => { used.iter() }
                .filter_map(|path| Some(Path::new(&path.0).file_name()?.to_owned()))
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "could not look for unused pictures of projects");
                return;
            }
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name();
            if !name.to_str().is_some_and(is_ours) || used.contains(&name) {
                continue;
            }
            if let Err(error) = tokio::fs::remove_file(entry.path()).await {
                tracing::warn!(%error, "could not remove an unused picture of a project");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::kind;

    #[test]
    fn a_picture_is_known_by_its_contents() {
        let svg: [&[u8]; 4] = [
            b"<svg/>",
            b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- a > b -->\n<svg xmlns=\"x\"></svg>",
            b"<!DOCTYPE svg PUBLIC \"a\" \"b\">\n<svg>",
            b"<!DOCTYPE svg [<!ENTITY a \"b\">]><svg>",
        ];
        for one in svg {
            assert_eq!(kind(one), Some("svg"), "{}", String::from_utf8_lossy(one));
        }
        assert_eq!(kind(b"\x89PNG\r\n\x1a\n..."), Some("png"));
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(kind(b"\0\0\0\x1cftypavif"), Some("avif"));
        let others: [&[u8]; 6] = [
            b"",
            b"<!DOCTYPE html><html><svg/></html>",
            b"<svgs>",
            b"<!-- <svg>",
            b"RIFF\0\0\0\0WAVE",
            b"#!/bin/sh",
        ];
        for one in others {
            assert_eq!(kind(one), None, "{}", String::from_utf8_lossy(one));
        }
    }
}
