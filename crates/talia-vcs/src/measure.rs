//! A walk through a folder that may be deleted: how much that frees, and what
//! must not go with it.

use std::os::unix::fs::MetadataExt;
use std::path::Path;

const MOST_ENTRIES: usize = 2_000_000;
const REPOSITORIES: [&str; 3] = [".git", ".jj", ".hg"];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Measured {
    pub bytes: u64,
    /// Why the folder has to stay.
    pub keep: Option<&'static str>,
}

fn is_bare_repository(names: &[std::ffi::OsString]) -> bool {
    let has = |name: &str| names.iter().any(|it| it == name);
    has("HEAD") && has("objects") && has("refs")
}

fn walk(root: &Path) -> std::io::Result<Measured> {
    let disk = std::fs::symlink_metadata(root)?.dev();
    let mut found = Measured::default();
    let mut folders = vec![root.to_owned()];
    let mut entries = 0;
    while let Some(folder) = folders.pop() {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            entries += 1;
            if entries > MOST_ENTRIES {
                return Err(std::io::Error::other("too many files"));
            }
            // Of a link itself, never of where it leads.
            let metadata = entry.metadata()?;
            if metadata.dev() != disk {
                return Err(std::io::Error::other("another disk is mounted in it"));
            }
            if metadata.is_dir() {
                folders.push(entry.path());
            } else if metadata.nlink() == 1 {
                // Another name of the file would keep its blocks.
                found.bytes += metadata.blocks() * 512;
            }
            names.push(entry.file_name());
        }
        let inside = folder != root;
        let has_own = names
            .iter()
            .any(|name| REPOSITORIES.iter().any(|it| name == it));
        if inside && (has_own || is_bare_repository(&names)) {
            found.keep = Some("contains a nested Git repository");
        }
    }
    Ok(found)
}

pub(crate) async fn measure(folder: &Path) -> Measured {
    let folder = folder.to_owned();
    let walked = tokio::task::spawn_blocking(move || walk(&folder)).await;
    match walked {
        Ok(Ok(measured)) => measured,
        Ok(Err(_)) | Err(_) => Measured {
            bytes: 0,
            keep: Some("worktree could not be fully inspected"),
        },
    }
}
