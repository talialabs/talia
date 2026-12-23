//! What `thread.copyReference` copies, after the web app's `resolveActiveReferenceCopyTarget`: the
//! thing the side panel shows if it has an address of its own, else the thread's pull request, else
//! the link that opens the thread.

/// What the panel's shown tab is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown<'a> {
    /// No tab, or one with nothing of its own to copy.
    #[default]
    Nothing,
    /// The tree of the folder.
    Files { root: &'a str },
    /// A file, by its path in the folder.
    File { path: &'a str, root: &'a str },
    /// A pull request, by its address; empty while that is not known.
    Pull(&'a str),
    /// An issue, likewise.
    Issue(&'a str),
    /// A page of the preview browser.
    Browser(&'a str),
    /// The one commit the diff shows.
    Commit(&'a str),
    /// A side chat, by the link that opens it.
    Side(&'a str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// As the palette lists it.
    pub title: &'static str,
    pub value: String,
    /// What is said once it is on the clipboard.
    pub done: &'static str,
    /// The words the palette finds it by.
    pub terms: &'static [&'static str],
}

fn target(title: &'static str, value: impl Into<String>, done: &'static str) -> Target {
    let terms: &[&str] = match title {
        "Copy file path" => &["copy", "file", "path", "link", "reference"],
        "Copy folder path" => &["copy", "folder", "directory", "path", "files", "reference"],
        "Copy issue link" => &["copy", "issue", "link", "url", "reference"],
        "Copy browser URL" => &["copy", "browser", "preview", "url", "link", "reference"],
        "Copy commit SHA" => &["copy", "commit", "sha", "hash", "diff", "reference"],
        "Copy thread" => &["copy", "thread", "thread id", "link", "reference"],
        _ => &[
            "copy",
            "pull request",
            "pr",
            "mr",
            "link",
            "url",
            "reference",
        ],
    };
    Target {
        terms,
        title,
        value: value.into(),
        done,
    }
}

/// `isWindowsAbsolutePath`.
fn windows(path: &str) -> bool {
    let mut bytes = path.bytes();
    let drive = bytes.next().is_some_and(|one| one.is_ascii_alphabetic())
        && bytes.next() == Some(b':')
        && matches!(bytes.next(), Some(b'/' | b'\\'));
    drive || path.starts_with("\\\\")
}

fn pull(url: &str) -> Target {
    if url.contains("/-/merge_requests/") {
        target("Copy MR link", url, "MR link copied")
    } else {
        target("Copy PR link", url, "PR link copied")
    }
}

/// The thread's own link, where the server has one.
#[must_use]
pub fn thread(link: &str) -> Target {
    target("Copy thread", link, "Thread copied")
}

/// `request` is the thread's pull request, `link` the link that opens the thread.
#[must_use]
pub fn reference(shown: Shown, request: Option<&str>, link: Option<&str>) -> Option<Target> {
    match shown {
        Shown::File { path, root } if !path.trim().is_empty() => {
            let host = if root.is_empty() {
                path.to_owned()
            } else {
                format!("{root}/{path}")
            };
            let value = if windows(root) || windows(&host) {
                path.replace('/', "\\")
            } else {
                path.to_owned()
            };
            Some(target("Copy file path", value, "File path copied"))
        }
        Shown::Files { root } if !root.trim().is_empty() => Some(target(
            "Copy folder path",
            root.trim(),
            "Folder path copied",
        )),
        // While the pane still loads, nothing else is copied in its place.
        Shown::Pull(url) => Some(url.trim()).filter(|url| !url.is_empty()).map(pull),
        Shown::Issue(url) => Some(url.trim())
            .filter(|url| !url.is_empty())
            .map(|url| target("Copy issue link", url, "Issue link copied")),
        Shown::Browser(url) if !url.trim().is_empty() => {
            Some(target("Copy browser URL", url.trim(), "Browser URL copied"))
        }
        Shown::Commit(sha) if !sha.trim().is_empty() => {
            Some(target("Copy commit SHA", sha, "Commit SHA copied"))
        }
        Shown::Side(link) => Some(thread(link)),
        _ => match request.filter(|url| !url.is_empty()) {
            Some(url) => Some(pull(url)),
            None => link.map(thread),
        },
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// What the web app's own code copies (`tests/upstream/copy-reference.mjs`).
    const EXPECTED: &str = include_str!("../tests/upstream/expected/copy-reference.json");

    #[test]
    fn what_is_copied_is_what_the_web_app_copies() {
        let cases: Value = serde_json::from_str(EXPECTED).expect("the recording");
        for case in cases.as_array().expect("cases") {
            let surface = &case["surface"];
            let text = |name: &str| surface[name].as_str().unwrap_or_default();
            let (root, url) = (text("root"), text("url"));
            let shown = match text("kind") {
                "files" => Shown::Files { root },
                "file" => Shown::File {
                    path: text("path"),
                    root,
                },
                "pull" => Shown::Pull(url),
                "issue" => Shown::Issue(url),
                "browser" => Shown::Browser(url),
                "commit" => Shown::Commit(text("sha")),
                "side" => Shown::Side("link:side"),
                _ => Shown::Nothing,
            };
            let first = reference(shown, case["pull"].as_str(), Some("link:open"));
            let own = Some(thread("link:open"))
                .filter(|own| first.as_ref().is_none_or(|one| one.value != own.value));
            let row = |one: Option<Target>| {
                one.map_or(Value::Null, |one| {
                    serde_json::json!([one.title, one.value, one.terms])
                })
            };
            assert_eq!(
                serde_json::json!([row(first), row(own)]),
                case["rows"],
                "{case}"
            );
        }
    }
}
