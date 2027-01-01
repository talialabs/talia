//! `projects.writeFile` (`workspace/WorkspaceFileSystem.ts`): a file below a
//! project's folder, reached by no link that leaves it and never inside a git
//! folder.

use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Seek, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, OFlags, flock};
use rustix::io::Errno;
use sha2::{Digest as _, Sha256};

use crate::errno::{NodeError, defect, native_realpath};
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

/// Whether the file is still what the client read. It is locked from here on, so
/// that two clients that read the same do not both write: [`save`] lets go of it.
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

/// What a write over a file that is already there needs of it.
trait Contents: Write + Seek {
    fn length(&mut self) -> io::Result<u64>;
    fn set_length(&mut self, length: u64) -> io::Result<()>;
}

impl Contents for File {
    fn length(&mut self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }

    fn set_length(&mut self, length: u64) -> io::Result<()> {
        self.set_len(length)
    }
}

#[derive(Debug)]
struct WriteFailed {
    cause: io::Error,
    /// The old contents could not be put back.
    lost: Option<io::Error>,
}

impl From<io::Error> for WriteFailed {
    fn from(cause: io::Error) -> Self {
        Self { cause, lost: None }
    }
}

/// The first `length` bytes of the file at `path`. `None` for one that may be
/// written and not read.
fn kept(path: &str, length: u64) -> io::Result<Option<Vec<u8>>> {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(flags.bits().cast_signed());
    let file = match options.open(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Ok(None),
        file => file?,
    };
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Gives `file`, which is at its start, `new` for its contents. It stays the same
/// file. When that fails (a full disk) it has its old contents again, which
/// upstream, emptying it first, does not.
fn replace(file: &mut impl Contents, path: &str, new: &[u8]) -> Result<(), WriteFailed> {
    let length = file.length()?;
    // What lies behind the new contents stays untouched until they are written.
    let old = kept(path, length.min(new.len() as u64))?;
    write_over(file, old.as_deref(), length, new)
}

fn write_over(
    file: &mut impl Contents,
    old: Option<&[u8]>,
    length: u64,
    new: &[u8],
) -> Result<(), WriteFailed> {
    let written = file
        .write_all(new)
        .and_then(|()| file.set_length(new.len() as u64));
    let Err(cause) = written else { return Ok(()) };
    let mut put_back = |old: &[u8]| {
        let start = file.rewind().and_then(|()| file.write_all(old));
        // Cuts off what was added, also when the start could not be written.
        start.and(file.set_length(length))
    };
    let lost = match old {
        Some(old) => put_back(old).err(),
        None => Some(io::ErrorKind::PermissionDenied.into()),
    };
    Err(WriteFailed { cause, lost })
}

/// Writes over `file`, which is the one at `path`. False: it is not what the client
/// `expected`, and is left as it was.
fn save(
    file: &mut File,
    path: &str,
    new: &[u8],
    expected: Option<&str>,
) -> Result<bool, WriteFailed> {
    let written = written_as_expected(file, path, new, expected);
    // By hand: a program that is started just now has a copy of the file for a
    // moment, and with it the lock. The next save would be refused.
    if expected.is_some() {
        let _ = flock(&*file, FlockOperation::Unlock);
    }
    written
}

fn written_as_expected(
    file: &mut File,
    path: &str,
    new: &[u8],
    expected: Option<&str>,
) -> Result<bool, WriteFailed> {
    // At once before the write, through the same handle.
    if let Some(expected) = expected
        && !check_expected(file, expected)?
    {
        return Ok(false);
    }
    // A FIFO or a device has no contents to put back.
    if file.metadata()?.is_file() {
        replace(file, path, new)?;
    } else {
        file.write_all(new)?;
    }
    Ok(true)
}

/// The folder that [`write`] would put the file in.
pub(crate) fn folder(request: &Request, process_cwd: &str) -> Result<PathBuf, FileError> {
    let Target { real, .. } = target(request, process_cwd)?;
    Ok(Path::new(&real)
        .parent()
        .map(Path::to_owned)
        .unwrap_or_default())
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
    // It is not emptied: what is there is written over, so that it can be put
    // back.
    options.write(true).custom_flags(flags.bits().cast_signed());
    match request.expected {
        None => options.create(true),
        Some(_) => options.read(true),
    };
    let contents = match keeps_bom {
        true => Cow::Owned([BOM, &request.contents].concat()),
        false => Cow::Borrowed(&request.contents),
    };
    let written = options
        .open(&real)
        .map_err(WriteFailed::from)
        .and_then(|mut file| {
            let expected = request.expected.as_deref();
            save(&mut file, &real, contents.as_bytes(), expected)
        });
    match written {
        Ok(true) => {}
        Ok(false) => return Err(FileError::Changed),
        Err(WriteFailed { cause, lost }) => {
            // Deleted since the look above.
            if request.expected.is_some() && cause.kind() == io::ErrorKind::NotFound {
                return Err(FileError::Changed);
            }
            let mut message = NodeError::new(&cause, "open", &real).message();
            if let Some(lost) = lost {
                let lost = NodeError::new(&lost, "write", &real).message();
                message = format!(
                    "{message}. Putting the old contents back failed too ({lost}): \
                     the file is damaged."
                );
            }
            return Err(failed("write-file", &real, defect("Error", &message, None)));
        }
    }
    Ok(Written {
        relative,
        created: !existed,
    })
}

#[cfg(test)]
mod tests {
    use std::io::SeekFrom;

    use super::*;

    /// A file on a disk that fails: it grows to `room` bytes at most, as on a
    /// full one, and after `good` bytes written one write fails. A `dead` one
    /// takes nothing from then on.
    struct Disk {
        bytes: Vec<u8>,
        at: usize,
        room: usize,
        good: Option<usize>,
        dead: bool,
    }

    impl Write for Disk {
        fn write(&mut self, new: &[u8]) -> io::Result<usize> {
            let room = self.room.max(self.bytes.len()).saturating_sub(self.at);
            let count = new.len().min(room).min(self.good.unwrap_or(usize::MAX));
            if count == 0 && !new.is_empty() {
                if !self.dead {
                    self.good = None;
                }
                return Err(Errno::NOSPC.into());
            }
            if self.bytes.len() < self.at + count {
                self.bytes.resize(self.at + count, 0);
            }
            self.bytes[self.at..self.at + count].copy_from_slice(&new[..count]);
            self.at += count;
            self.good = self.good.map(|good| good - count);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Disk {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            let SeekFrom::Start(to) = to else {
                return Err(io::ErrorKind::Unsupported.into());
            };
            self.at = usize::try_from(to).map_err(io::Error::other)?;
            Ok(to)
        }
    }

    impl Contents for Disk {
        fn length(&mut self) -> io::Result<u64> {
            Ok(self.bytes.len() as u64)
        }

        fn set_length(&mut self, length: u64) -> io::Result<()> {
            let length = usize::try_from(length).map_err(io::Error::other)?;
            self.bytes.resize(length, 0);
            Ok(())
        }
    }

    #[test]
    fn a_copy_of_a_saved_file_keeps_no_later_save_out() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("file");
        std::fs::write(&path, "first").unwrap();
        let open = || {
            let mut options = OpenOptions::new();
            options.read(true).write(true).open(&path).unwrap()
        };
        let save = |file: &mut File, old: &str, new: &str| {
            let expected = digest(old.as_bytes());
            let path = path.to_str().unwrap();
            super::save(file, path, new.as_bytes(), Some(&expected)).unwrap()
        };
        let mut file = open();
        // As a program has it that is started during the save.
        let _copy = file.try_clone().unwrap();
        assert!(save(&mut file, "first", "second"));
        drop(file);
        assert!(save(&mut open(), "second", "third"));

        // Also after one that was refused.
        let mut file = open();
        let _copy = file.try_clone().unwrap();
        assert!(!save(&mut file, "second", "other"));
        drop(file);
        assert!(save(&mut open(), "third", "fourth"));
        assert_eq!(std::fs::read(&path).unwrap(), b"fourth");
    }

    /// Saves `new` over "old text" on a disk that `spoil` set up.
    fn save(new: &str, spoil: impl FnOnce(&mut Disk)) -> (Disk, Result<(), WriteFailed>) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("file");
        std::fs::write(&path, "old text").unwrap();
        let mut disk = Disk {
            bytes: "old text".into(),
            at: 0,
            room: usize::MAX,
            good: None,
            dead: false,
        };
        spoil(&mut disk);
        let result = replace(&mut disk, path.to_str().unwrap(), new.as_bytes());
        (disk, result)
    }

    #[test]
    fn a_failed_save_leaves_the_old_bytes() {
        type Spoil = fn(&mut Disk);
        let cases: [(&str, Spoil); 3] = [
            ("a much longer text than before", |disk| disk.room = 11),
            ("a much longer text than before", |disk| disk.good = Some(3)),
            ("short", |disk| disk.good = Some(3)),
        ];
        for (new, spoil) in cases {
            let (disk, result) = save(new, spoil);
            assert_eq!(disk.bytes, b"old text", "{new}");
            let failed = result.unwrap_err();
            assert_eq!(
                failed.cause.raw_os_error(),
                Some(Errno::NOSPC.raw_os_error())
            );
            assert!(failed.lost.is_none());
        }
    }

    #[test]
    fn a_disk_that_takes_nothing_back_is_said() {
        let (_, result) = save("new words", |disk| {
            disk.good = Some(3);
            disk.dead = true;
        });
        assert!(result.unwrap_err().lost.is_some());
    }

    #[test]
    fn a_save_that_works_has_only_the_new_bytes() {
        for new in ["a much longer text than before", "short", ""] {
            let (disk, result) = save(new, |_| {});
            result.unwrap();
            assert_eq!(disk.bytes, new.as_bytes());
        }
    }
}
