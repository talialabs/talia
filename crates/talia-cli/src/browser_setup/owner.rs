//! Whom root runs a program as, taken from the way to it. The owner of the file
//! is no answer: whoever owns a folder on the way can put a link there between
//! the question and the start, to a program of anybody's. The first part of the
//! way that is not root's names a user who already decides what is below it, so
//! running it as that user gives them nothing, whatever they put there.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

/// The most links of root's that are followed, as the kernel.
const MOST_LINKS: usize = 40;
const KIND: u32 = 0o170_000;
const FOLDER: u32 = 0o040_000;
/// Only an entry's owner can rename or remove it, as in `/tmp`.
const STICKY: u32 = 0o1000;

/// One part of a path, itself and not what it leads to.
pub(super) struct Part {
    pub uid: u32,
    pub mode: u32,
    /// Where it leads, when it is a link.
    pub link: Option<PathBuf>,
}

/// The part at `path`, of this machine.
pub(super) fn part(path: &Path) -> io::Result<Part> {
    let found = std::fs::symlink_metadata(path)?;
    let link = found
        .file_type()
        .is_symlink()
        .then(|| std::fs::read_link(path))
        .transpose()?;
    Ok(Part {
        uid: found.uid(),
        mode: found.mode(),
        link,
    })
}

/// The components of `path`, the last first.
fn backwards(path: &Path) -> impl Iterator<Item = OsString> {
    path.components().rev().filter_map(|part| match part {
        Component::Normal(name) => Some(name.to_owned()),
        Component::ParentDir => Some("..".into()),
        Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
    })
}

/// The owner of the first part on the way from `/` to `file` that is not root's;
/// `None` when the whole way is root's. A link of root's is followed. A folder
/// of root's that others can write is passed only when it is sticky: anything
/// could be swapped in it otherwise.
pub(super) fn first_user(
    file: &Path,
    look: impl Fn(&Path) -> io::Result<Part>,
) -> Result<Option<u32>, String> {
    let file = std::path::absolute(file).map_err(|error| error.to_string())?;
    let mut ahead: Vec<OsString> = backwards(&file).collect();
    let mut at = PathBuf::from("/");
    let mut next = at.clone();
    let mut links = 0;
    loop {
        let found = look(&next).map_err(|error| error.to_string())?;
        if found.uid != 0 {
            return Ok(Some(found.uid));
        }
        if let Some(target) = found.link {
            links += 1;
            if links > MOST_LINKS {
                return Err(format!("{}: too many links", next.display()));
            }
            if target.is_absolute() {
                at = PathBuf::from("/");
            }
            ahead.extend(backwards(&target));
        } else {
            let others_write = found.mode & 0o022 != 0;
            if found.mode & KIND == FOLDER && others_write && found.mode & STICKY == 0 {
                return Err(format!(
                    "others can write in {}, and could put another program there",
                    next.display()
                ));
            }
            at = next;
        }
        // What is above a folder reached here has been looked at.
        loop {
            match ahead.pop() {
                None => return Ok(None),
                Some(name) if name == ".." => {
                    at.pop();
                }
                Some(name) => {
                    next = at.join(name);
                    break;
                }
            }
        }
    }
}
