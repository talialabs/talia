//! `projects.writeFile` (`workspace/WorkspaceFileSystem.ts`): a file below a
//! project's folder, reached by no link that leaves it and never inside a git
//! folder.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;

use rustix::fs::{FlockOperation, OFlags, flock};
use rustix::io::Errno;
use sha2::{Digest as _, Sha256};

use crate::errno::{NodeError, native_realpath};
use crate::file_errors::{Failed, FileError};
use crate::known::platform_error;
use crate::node_path;
use crate::workspace_paths::within_root;

const BOM: &str = "\u{feff}";

pub(crate) struct Request {
    pub cwd: String,
    pub path: String,
    pub contents: String,
    /// What [`digest`] gave for the file when the client read it.
    pub expected: Option<String>,
}

pub(crate) struct Written {
    /// From the project's folder.
    pub relative: String,
    /// The write made a file that was not there.
    pub created: bool,
}

struct Target {
    relative: String,
    real: String,
}

/// Where the write lands, links resolved.
fn target(request: &Request, process_cwd: &str) -> Result<Target, FileError> {
    let within =
        within_root(&request.cwd, &request.path, process_cwd).ok_or(FileError::OutsideRoot)?;
    let failed = |operation, resolved: &str, at: &str, error: &NodeError| {
        FileError::Operation(Box::new(Failed {
            operation,
            resolved: resolved.to_owned(),
            at: at.to_owned(),
            cause: error.defect(),
        }))
    };
    let named_root = node_path::resolve(process_cwd, &request.cwd);
    let root = native_realpath(&named_root).map_err(|error| {
        failed(
            "realpath-workspace-root",
            &within.absolute,
            &request.cwd,
            &error,
        )
    })?;
    let below = node_path::relative(&named_root, &within.absolute);
    let segments: Vec<&str> = below.split('/').collect();
    let joined = |base: &str, rest: &[&str]| node_path::join(base, &rest.join("/"));
    // Existing ancestors are resolved, and a dangling link is refused so that
    // creating cannot follow it out of the root.
    let mut real = None;
    for depth in (1..=segments.len()).rev() {
        let candidate = joined(&root, &segments[..depth]);
        match native_realpath(&candidate) {
            Ok(resolved) => {
                real = Some(joined(&resolved, &segments[depth..]));
                break;
            }
            Err(error) => {
                if !error.is_missing() || std::fs::symlink_metadata(&candidate).is_ok() {
                    return Err(failed(
                        "realpath-target",
                        &within.absolute,
                        &within.absolute,
                        &error,
                    ));
                }
            }
        }
    }
    let real = real.unwrap_or_else(|| joined(&root, &segments));
    // The path as named is checked too: a `.git/config` link resolves away
    // the `.git`.
    let named = joined(&root, &segments);
    let inside = {
        let relative = node_path::relative(&root, &real);
        relative != ".." && !relative.starts_with("../")
    };
    let in_git =
        |path: &str| is_in_git_folder(path).map_err(|error| failed("stat", &real, path, &error));
    if !inside || in_git(&real)? || in_git(&named)? {
        return Err(FileError::Escape {
            resolved_root: root,
            resolved: real,
        });
    }
    Ok(Target {
        relative: within.relative,
        real,
    })
}

/// A name Windows would also read as `.git`.
fn is_git_name(segment: &str) -> bool {
    let name = segment.split(':').next().unwrap_or_default();
    let name = name.trim_end_matches(['.', ' ']).to_uppercase();
    name == ".GIT" || name == "GIT~1"
}

/// Git folders are refused, renamed bare ones too, whose config and hooks can
/// run programs. A linked worktree's `.git` file ends the walk, since
/// worktrees can sit inside bare repositories.
fn is_in_git_folder(path: &str) -> Result<bool, NodeError> {
    if path.split('/').any(is_git_name) {
        return Ok(true);
    }
    let mut folder = node_path::dirname(path);
    loop {
        let entry = |name: &str| {
            let at = node_path::join(folder, name);
            match std::fs::symlink_metadata(&at) {
                Ok(info) => Ok(Some(info)),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    Ok(None)
                }
                // Anything else leaves the folder unknown, so the write is
                // refused.
                Err(error) => Err(NodeError::new(&error, "lstat", &at)),
            }
        };
        let head = entry("HEAD")?;
        let common = entry("commondir")?;
        let objects = entry("objects")?;
        let refs = entry("refs")?;
        let dot_git = entry(".git")?;
        if head.is_some() && (common.is_some() || (objects.is_some() && refs.is_some())) {
            return Ok(true);
        }
        let parent = node_path::dirname(folder);
        if dot_git.is_some_and(|info| info.is_file()) || parent == folder {
            return Ok(false);
        }
        folder = parent;
    }
}

fn starts_with_bom(path: &str) -> bool {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
    else {
        return false;
    };
    let mut start = Vec::new();
    file.take(3).read_to_end(&mut start).is_ok() && start == BOM.as_bytes()
}

/// `mkdir` with `recursive`, naming the folder that could not be made.
fn make_folders(path: &str) -> Result<(), (io::Error, String)> {
    let mut made = std::fs::create_dir(path);
    if made
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        let parent = node_path::dirname(path);
        if parent != path {
            make_folders(parent)?;
            made = std::fs::create_dir(path);
        }
    }
    match made {
        Err(error) if !std::fs::metadata(path).is_ok_and(|info| info.is_dir()) => {
            Err((error, path.to_owned()))
        }
        _ => Ok(()),
    }
}

/// The SHA-256 in hex of what `projects.readFile` answers for these bytes, which
/// leaves out a byte order mark. One that it cuts off or refuses matches nothing.
fn digest(bytes: &[u8]) -> String {
    let text = bytes.strip_prefix(BOM.as_bytes()).unwrap_or(bytes);
    let hash = Sha256::digest(text);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether the file is still what the client read. It stays locked until it is
/// closed, so that two clients that read the same do not both write.
fn check_expected(file: &mut File, expected: &str) -> io::Result<bool> {
    let mut bytes = Vec::new();
    // What is not a plain file may have no end.
    if !file.metadata()?.is_file() {
        return Ok(false);
    }
    // Where files cannot be locked it goes without.
    if flock(&*file, FlockOperation::NonBlockingLockExclusive) == Err(Errno::WOULDBLOCK) {
        return Ok(false);
    }
    file.read_to_end(&mut bytes)?;
    file.rewind()?;
    Ok(digest(&bytes) == expected)
}

/// Writes the file. Blocks.
pub(crate) fn write(request: &Request, process_cwd: &str) -> Result<Written, FileError> {
    let Target { relative, real } = target(request, process_cwd)?;
    let existed = std::fs::metadata(&real).is_ok();
    // A read drops the byte order mark, so saving would lose it.
    let keeps_bom = existed && !request.contents.starts_with(BOM) && starts_with_bom(&real);
    let failed = |operation, at: &str, cause| {
        FileError::Operation(Box::new(Failed {
            operation,
            resolved: real.clone(),
            at: at.to_owned(),
            cause,
        }))
    };
    if request.expected.is_some() && !existed {
        return Err(FileError::Changed);
    }
    let folder = node_path::dirname(&real);
    make_folders(folder).map_err(|(error, at)| {
        let error = NodeError::new(&error, "mkdir", &at);
        failed(
            "make-directory",
            folder,
            platform_error(&error, "makeDirectory", folder),
        )
    })?;
    // A link swapped in after the check is not followed. Without `NONBLOCK` a
    // FIFO nobody reads would hold the thread for ever.
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let mut options = OpenOptions::new();
    options.write(true).custom_flags(flags.bits().cast_signed());
    match request.expected {
        None => options.create(true).truncate(true),
        // It is emptied once it has been looked at.
        Some(_) => options.read(true),
    };
    let as_expected = |file: &mut File| match &request.expected {
        None => Ok(true),
        // At once before the write, through the same handle.
        Some(expected) => match check_expected(file, expected)? {
            true => file.set_len(0).map(|()| true),
            false => Ok(false),
        },
    };
    let written = options.open(&real).and_then(|mut file| {
        if !as_expected(&mut file)? {
            return Ok(false);
        }
        if keeps_bom {
            file.write_all(BOM.as_bytes())?;
        }
        file.write_all(request.contents.as_bytes())?;
        Ok(true)
    });
    match written {
        Ok(true) => {}
        Ok(false) => return Err(FileError::Changed),
        // Deleted since the look above.
        Err(error) if request.expected.is_some() && error.kind() == io::ErrorKind::NotFound => {
            return Err(FileError::Changed);
        }
        Err(error) => {
            let error = NodeError::new(&error, "open", &real);
            return Err(failed("write-file", &real, error.defect()));
        }
    }
    Ok(Written {
        relative,
        created: !existed,
    })
}
