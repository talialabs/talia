//! Links between the homes: looking at one, following one, taking one out.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::{HomeError, failed};

/// As many as Linux follows before it gives up.
const MOST_LINKS: usize = 40;

pub(super) enum Entry {
    Missing,
    Real,
    Link(PathBuf),
}

/// `readLinkState`
pub(super) fn entry(path: &Path) -> Result<Entry, HomeError> {
    match std::fs::read_link(path) {
        Ok(target) => Ok(Entry::Link(target)),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound => Ok(Entry::Missing),
            io::ErrorKind::InvalidInput => Ok(Entry::Real),
            _ => Err(failed("readLink", path)(error)),
        },
    }
}

/// Only ever called for a link. One that is gone already is as good. The log
/// is all that still knows where it led.
pub(super) fn unlink(link: &Path, target: &Path) -> Result<(), HomeError> {
    match std::fs::remove_file(link) {
        Ok(()) => {
            tracing::info!(
                link = %link.display(),
                target = %target.display(),
                "took a link out of the home of a Codex account"
            );
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(failed("remove", link)(error)),
    }
}

/// A name on the way to a file, in the folder that really holds it.
pub(super) struct Place {
    pub path: PathBuf,
    pub is_link: bool,
}

/// Every place that is passed on the way to `path`. The last is where the file
/// is, or would be made.
pub(super) fn way(path: &Path) -> Result<Vec<Place>, HomeError> {
    let mut rest: VecDeque<OsString> = VecDeque::new();
    let mut at = PathBuf::from("/");
    let mut places = Vec::new();
    let mut links = 0;
    let steps = |path: &Path| -> Vec<OsString> {
        path.components()
            .map(|step| step.as_os_str().to_owned())
            .collect()
    };
    rest.extend(steps(path));
    while let Some(step) = rest.pop_front() {
        match Path::new(&step).components().next() {
            Some(Component::RootDir) => at = PathBuf::from("/"),
            Some(Component::ParentDir) => {
                at.pop();
            }
            Some(Component::Normal(name)) => {
                let path = at.join(name);
                let target = match std::fs::read_link(&path) {
                    Ok(target) => Some(target),
                    Err(error) => match error.kind() {
                        io::ErrorKind::NotFound
                        | io::ErrorKind::InvalidInput
                        | io::ErrorKind::NotADirectory => None,
                        _ => return Err(failed("readLink", &path)(error)),
                    },
                };
                let is_link = target.is_some();
                places.push(Place {
                    path: path.clone(),
                    is_link,
                });
                let Some(target) = target else {
                    at = path;
                    continue;
                };
                links += 1;
                if links > MOST_LINKS {
                    break;
                }
                for step in steps(&target).into_iter().rev() {
                    rest.push_front(step);
                }
            }
            _ => {}
        }
    }
    Ok(places)
}

/// Where the file at `path` is, or would be made.
pub(super) fn end(path: &Path) -> Result<PathBuf, HomeError> {
    let last = way(path)?.pop();
    Ok(last.map_or_else(|| PathBuf::from("/"), |place| place.path))
}
