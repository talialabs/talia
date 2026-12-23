//! A walk through a folder that may be deleted: how much that frees, and what
//! must not go with it.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MOST_ENTRIES: usize = 2_000_000;
/// Compared without case, as upstream (`isNestedRepository`): on a Mac's disk
/// git opens a `.GIT` too.
const REPOSITORIES: [&str; 3] = [".git", ".jj", ".hg"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keep {
    /// A repository or worktree of its own. In an ignored folder the one around
    /// it says nothing of it.
    Repository,
    /// Not everything could be looked at, or another disk is mounted in it.
    NotInspected,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Measured {
    pub bytes: u64,
    /// Why the folder has to stay.
    pub keep: Option<Keep>,
}

fn is_bare_repository(names: &[std::ffi::OsString]) -> bool {
    let has = |name: &str| names.iter().any(|it| it.eq_ignore_ascii_case(name));
    has("HEAD") && has("objects") && has("refs")
}

fn walk(root: &Path, beside: &[PathBuf], submodules: &[PathBuf]) -> std::io::Result<Measured> {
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
                let path = entry.path();
                if !beside.contains(&path) {
                    folders.push(path);
                }
            } else if metadata.nlink() == 1 {
                // Another name of the file would keep its blocks.
                found.bytes += metadata.blocks() * 512;
            }
            names.push(entry.file_name());
        }
        // The submodules were asked about; what is inside their `.git` folders is
        // theirs.
        let own = |of: &PathBuf| folder == *of || folder.starts_with(of.join(".git"));
        let inside = folder != root && !submodules.iter().any(own);
        let has_own = names
            .iter()
            .any(|name| REPOSITORIES.iter().any(|it| name.eq_ignore_ascii_case(it)));
        if inside && (has_own || is_bare_repository(&names)) {
            found.keep = Some(Keep::Repository);
        }
    }
    Ok(found)
}

pub(crate) async fn measure(folder: &Path) -> Measured {
    measure_beside(folder, &[], &[]).await
}

/// [`measure`] without the folders `beside`, which are asked about by
/// themselves, and with these `submodules`, whose repositories do not keep it.
pub(crate) async fn measure_beside(
    folder: &Path,
    beside: &[PathBuf],
    submodules: &[PathBuf],
) -> Measured {
    let (folder, beside) = (folder.to_owned(), beside.to_vec());
    let submodules = submodules.to_vec();
    let walked = tokio::task::spawn_blocking(move || walk(&folder, &beside, &submodules)).await;
    match walked {
        Ok(Ok(measured)) => measured,
        Ok(Err(_)) | Err(_) => Measured {
            bytes: 0,
            keep: Some(Keep::NotInspected),
        },
    }
}
