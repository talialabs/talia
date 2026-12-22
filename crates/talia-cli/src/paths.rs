//! Node's `path` functions, as far as the commands use them.

use std::path::{Component, Path, PathBuf};

/// `path.resolve(base, value)`: absolute, without `.` and `..`; links are not
/// followed.
pub(crate) fn resolve(base: &Path, value: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for part in base.join(value).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            part => resolved.push(part),
        }
    }
    resolved
}

/// `expandHomePath`.
pub(crate) fn expand_home(value: &str, home: Option<&Path>) -> PathBuf {
    match home {
        Some(home) if value == "~" => home.to_owned(),
        Some(home) => match value.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(value),
        },
        None => PathBuf::from(value),
    }
}

/// The links resolved, or the path as it is.
pub(crate) fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// `None` for a path that is not there.
pub(crate) fn real_existing(path: &Path) -> Option<PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(real) => Some(real),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(path.to_owned()),
    }
}
