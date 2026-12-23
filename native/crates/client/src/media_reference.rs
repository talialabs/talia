//! What a picture or a video of a message is: a file of the server's machine or an address. Its
//! menu copies one or the other (`mediaReference.ts`, `formatFilePathForClipboard`).

use crate::pictures::{self, Named};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reference {
    File {
        path: String,
        /// Below the thread's folder, when the file is inside it.
        relative: Option<String>,
    },
    Url(String),
}

/// What the answer's `source` names. `cwd` is the thread's folder. `None` for one that is in the
/// words themselves or is never asked for.
#[must_use]
pub fn of(source: &str, cwd: Option<&str>) -> Option<Reference> {
    match pictures::named(source, cwd) {
        Named::Web(address) => Some(Reference::Url(address)),
        Named::File { path, .. } => Some(file(&path, cwd)),
        Named::Data(_) | Named::Blocked => None,
    }
}

/// `mediaFileReference`.
#[must_use]
pub fn file(path: &str, root: Option<&str>) -> Reference {
    let relative = root.and_then(|root| below(path, root));
    Reference::File {
        path: path.to_owned(),
        relative,
    }
}

/// The path as it is copied: a Windows host's has its own slashes.
#[must_use]
pub fn for_clipboard(path: &str, host_path: &str) -> String {
    if windows(host_path) {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    }
}

/// `isWindowsAbsolutePath`: a drive's or a share's.
fn windows(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with("\\\\")
        || matches!(bytes, [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

struct Parts {
    root: String,
    segments: Vec<String>,
    windows: bool,
}

/// `absolutePathParts`.
fn parts(path: &str) -> Option<Parts> {
    let windows = windows(path) || path.starts_with("//");
    let path = if windows {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let prefix = if !windows {
        usize::from(path.starts_with('/'))
    } else if let Some(share) = path.strip_prefix("//") {
        let mut pieces = share.splitn(3, '/');
        let server = pieces.next().filter(|server| !server.is_empty())?;
        let name = pieces.next().filter(|name| !name.is_empty())?;
        let slash = usize::from(pieces.next().is_some());
        2 + server.len() + 1 + name.len() + slash
    } else {
        3
    };
    if prefix == 0 {
        return None;
    }
    let mut segments = Vec::new();
    for segment in path.get(prefix..)?.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment.to_owned()),
        }
    }
    let root = &path[..prefix];
    let root = root.strip_suffix('/').unwrap_or(root);
    Some(Parts {
        root: if windows {
            root.to_lowercase()
        } else {
            root.to_owned()
        },
        segments,
        windows,
    })
}

fn below(path: &str, root: &str) -> Option<String> {
    let (target, root) = (parts(path)?, parts(root)?);
    let inside = target.windows == root.windows
        && target.root == root.root
        && target.segments.len() > root.segments.len()
        && root.segments.iter().zip(&target.segments).all(|(a, b)| {
            if root.windows {
                a.to_lowercase() == b.to_lowercase()
            } else {
                a == b
            }
        });
    inside.then(|| target.segments[root.segments.len()..].join("/"))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_files_paths_are_the_web_apps() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/media-reference.json"
        ))
        .expect("JSON");
        for case in cases.as_array().expect("cases") {
            let text = |name: &str| case[name].as_str().map(str::to_owned);
            let (path, root) = (text("path").expect("a path"), text("root"));
            let Reference::File { relative, .. } = file(&path, root.as_deref()) else {
                panic!("a file");
            };
            assert_eq!(relative, text("relative"), "{case}");
            assert_eq!(for_clipboard(&path, &path), text("copied").expect("words"));
        }
    }
}
