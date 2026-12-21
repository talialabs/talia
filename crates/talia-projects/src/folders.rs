//! The folders a project tracks besides its own
//! (`ProjectService.normalizeTrackedFolders`). Blocks.
//!
//! Upstream also lists the repositories it finds inside the project's folder
//! (`workspace/WorkspaceFolders.ts`); talia does not look for them yet, so a
//! found one stays only as long as the folder it was found in is the
//! project's.

use std::collections::HashSet;

use talia_contracts::{NonBlankString, ProjectTrackedFolder};

use crate::paths;

const MAX_FOLDERS: usize = 128;

fn real_path(path: &str) -> String {
    std::fs::canonicalize(path)
        .ok()
        .and_then(|real| real.into_os_string().into_string().ok())
        .unwrap_or_else(|| path.to_owned())
}

fn is_found(folder: &ProjectTrackedFolder) -> bool {
    folder.discovered == Some(Some(true))
}

/// `resolve` for a path that was checked to be absolute.
pub(crate) fn absolute(path: &str) -> String {
    paths::resolve("/", path)
}

/// Checks the added folders among `folders` and returns the list to store. The
/// error is the sentence for the user. `known` is what the project tracks now,
/// for one that may have gone missing since; `found` what it was found to hold.
pub(crate) fn normalize(
    root: &str,
    folders: &[ProjectTrackedFolder],
    known: &[ProjectTrackedFolder],
    found: &[ProjectTrackedFolder],
) -> Result<Vec<ProjectTrackedFolder>, String> {
    // Compared by what a symlink points at, so an alias cannot pass for another folder.
    let real_root = real_path(root);
    let mut added: Vec<ProjectTrackedFolder> = Vec::new();
    let mut seen = HashSet::new();
    for folder in folders.iter().filter(|folder| !is_found(folder)) {
        if !folder.path.starts_with('/') {
            return Err(format!(
                "Tracked folder '{}' must be an absolute path.",
                &*folder.path
            ));
        }
        let path = absolute(&folder.path);
        let real = real_path(&path);
        if paths::is_within(root, &path) || paths::is_within(&real_root, &real) {
            return Err(if path == root || real == real_root {
                "The project's own folder is always part of it; track other folders.".to_owned()
            } else {
                format!("Tracked folder '{path}' contains the project's own folder.")
            });
        }
        if !seen.insert(real) {
            return Err(format!("Tracked folder '{path}' is listed twice."));
        }
        added.push(ProjectTrackedFolder {
            path: NonBlankString::new(path).map_err(|error| error.to_string())?,
            name: folder.name.clone(),
            discovered: None,
        });
    }
    if added.len() > MAX_FOLDERS {
        return Err(format!(
            "A project tracks at most {MAX_FOLDERS} added folders; {} were given.",
            added.len()
        ));
    }
    // Only a folder being added has to be there.
    for folder in &added {
        let is_known = known.iter().any(|existing| existing.path == folder.path);
        if !is_known && !std::fs::metadata(&*folder.path).is_ok_and(|found| found.is_dir()) {
            return Err(format!(
                "'{}' is not a folder on this machine.",
                &*folder.path
            ));
        }
    }
    Ok(merge(found, added))
}

/// `mergeProjectFolders`: the found folders, then the added ones, which win
/// when both do not fit.
fn merge(
    found: &[ProjectTrackedFolder],
    added: Vec<ProjectTrackedFolder>,
) -> Vec<ProjectTrackedFolder> {
    let found: Vec<_> = found.iter().filter(|folder| is_found(folder)).collect();
    let paths: HashSet<&str> = found.iter().map(|folder| &*folder.path).collect();
    let added: Vec<_> = added
        .into_iter()
        .filter(|folder| !paths.contains(&*folder.path))
        .take(MAX_FOLDERS)
        .collect();
    let room = MAX_FOLDERS - added.len();
    let mut merged: Vec<_> = found.into_iter().take(room).cloned().collect();
    merged.extend(added);
    merged
}
