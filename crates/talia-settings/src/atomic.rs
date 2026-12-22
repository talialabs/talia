//! `writeFileStringAtomically` (`shared/atomicWrite.ts`): a reader sees the old
//! file or the new one, a symlink stays a symlink, and the file keeps its mode
//! (a new one is readable by its owner only).

use std::fs;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};

const MAX_SYMLINK_HOPS: usize = 40;

/// `path.resolve`: `.` and `..` removed without looking at the file system.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Where a write to `path` should go: the end of its chain of links.
pub(crate) fn resolve_symlink_target(path: &Path) -> io::Result<PathBuf> {
    let mut current = lexical(&std::path::absolute(path)?);
    for _ in 0..=MAX_SYMLINK_HOPS {
        let link = match fs::read_link(&current) {
            Ok(link) => link,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) =>
            {
                return Ok(current);
            }
            Err(error) => return Err(error),
        };
        // A relative target is relative to where the link really lives.
        let parent = current.parent().unwrap_or(Path::new("/"));
        let parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_owned());
        current = lexical(&parent.join(link));
    }
    Err(io::Error::other("Too many levels of symbolic links"))
}

/// Replaces the file at `path` with `contents`.
///
/// # Errors
///
/// When the folder, the temporary file or the rename fails; the file is then
/// as it was.
pub fn write_atomically(path: &Path, contents: &[u8]) -> io::Result<()> {
    let target = resolve_symlink_target(path)?;
    let directory = target
        .parent()
        .ok_or_else(|| io::Error::other("a file without a directory"))?;
    fs::create_dir_all(directory)?;
    let temporary = tempfile::Builder::new()
        .prefix("t3-write-")
        .tempdir_in(directory)?;
    let temporary_path = temporary.path().join("contents.tmp");
    let mut file = fs::File::create(&temporary_path)?;
    file.write_all(contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = match fs::metadata(&target) {
            Ok(metadata) => metadata.permissions().mode() & 0o777,
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0o600,
            Err(error) => return Err(error),
        };
        file.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    // Without the sync, a crash soon after the rename can leave the target empty.
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary_path, &target)?;
    // Persists the rename. The file is replaced already, so a failure here
    // does not fail the write.
    #[cfg(unix)]
    if let Err(error) = fs::File::open(directory).and_then(|directory| directory.sync_all()) {
        tracing::warn!(%error, "failed to sync the directory of a replaced file");
    }
    Ok(())
}
