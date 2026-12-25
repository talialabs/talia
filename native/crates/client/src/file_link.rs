//! Links of a message that name a file of the thread's folder, and reading that file
//! (`parseMarkdownFileLink`, `projects.readFile`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::client::Call;
use crate::code_path;

/// What a link opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// From the thread's folder, or from the root for a file outside it.
    pub path: String,
    /// The line it names, from 1.
    pub line: Option<u32>,
}

/// What of its folders says which file each is, for the paths that share a file name: at least two
/// folders, where there are two (`buildFileLinkParentSuffixByPath`). The paths are written with
/// `/`, from the root.
#[must_use]
pub fn parent_suffixes(paths: &[String]) -> BTreeMap<String, String> {
    let parts = |path: &str| -> Vec<String> {
        let parts = path.split('/').filter(|part| !part.is_empty());
        parts.map(str::to_owned).collect()
    };
    let mut names: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for path in paths {
        if let Some(name) = parts(path).pop() {
            names.entry(name).or_default().insert(path);
        }
    }
    let mut suffixes = BTreeMap::new();
    for same in names.values().filter(|same| same.len() > 1) {
        let folders: Vec<(&str, Vec<String>)> = (same.iter())
            .map(|path| {
                let mut folders = parts(path);
                folders.pop();
                (*path, folders)
            })
            .collect();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (_, folders) in &folders {
            for depth in 1..=folders.len() {
                let end = folders[folders.len() - depth..].join("/");
                *counts.entry(end).or_default() += 1;
            }
        }
        for (path, folders) in &folders {
            let length = folders.len();
            if length == 0 {
                continue;
            }
            let apart = |depth: &usize| counts[&folders[length - depth..].join("/")] == 1;
            let depth = (1..=length).find(apart).unwrap_or(length);
            let depth = depth.max(2).min(length);
            suffixes.insert((*path).to_owned(), folders[length - depth..].join("/"));
        }
    }
    suffixes
}

/// The path a link is written with, where it begins at the thread's folder and stays in it: such a
/// file may be elsewhere ([`crate::file_by_name`]).
#[must_use]
pub fn written(href: &str) -> Option<String> {
    let href = href.trim();
    if href.starts_with(['#', '/']) || has_scheme(href) {
        return None;
    }
    let path = &href[..href.find(['#', '?']).unwrap_or(href.len())];
    let decoded = decode(path);
    let path = position(&decoded).0;
    (!code_path::is_absolute(path) && !leaves(path)).then(|| path.to_owned())
}

/// A path of the host as one from the folder `cwd`, where it is in it.
#[must_use]
pub fn from_folder<'a>(path: &'a str, cwd: &str) -> &'a str {
    path.strip_prefix(cwd.trim_end_matches('/'))
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|rest| !cwd.is_empty() && !leaves(rest))
        .unwrap_or(path)
}

/// The file a link names, if it names one. `cwd` is the thread's folder.
#[must_use]
pub fn target(href: &str, cwd: &str) -> Option<Target> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') || href.starts_with("//") {
        return None;
    }
    let href = match href.strip_prefix("file://") {
        Some(path) => path,
        None if has_scheme(href) => return None,
        None => href,
    };
    let (rest, hash) = href.split_once('#').unwrap_or((href, ""));
    let rest = rest.split_once('?').map_or(rest, |(path, _)| path);
    let decoded = decode(rest);
    let (path, suffix) = position(&decoded);
    let line = suffix.or_else(|| {
        let digits = hash.strip_prefix('L')?;
        digits
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    });
    let name = path.rsplit('/').next().unwrap_or_default();
    // A folder has no name at its end, and a bare word is no file but for a line of `Makefile`.
    let known = || line.is_some() && code_path::parse(href).is_some();
    if name.is_empty() || !(path.contains('/') || name.contains('.') || known()) {
        return None;
    }
    Some(Target {
        path: settled(from_folder(path, cwd)),
        line: line.filter(|line| *line > 0),
    })
}

/// A path from a folder without its `.` and `..`, where it stays in the folder.
fn settled(path: &str) -> String {
    let path = path.strip_prefix("./").unwrap_or(path);
    let dots = |part: &str| matches!(part, "." | "..");
    let to_folder = path.rsplit('/').next().is_some_and(dots);
    let rooted = path.starts_with('~') || code_path::is_absolute(path);
    if rooted || to_folder || !path.split('/').any(dots) || leaves(path) {
        return path.to_owned();
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// Whether a path from a folder climbs out of it with `..`.
pub(crate) fn leaves(path: &str) -> bool {
    let mut depth = 0u32;
    for part in path.split('/') {
        match part {
            ".." => match depth.checked_sub(1) {
                Some(less) => depth = less,
                None => return true,
            },
            "" | "." => {}
            _ => depth += 1,
        }
    }
    false
}

/// `http:`, `mailto:` and the like. A single letter is a Windows drive.
fn has_scheme(href: &str) -> bool {
    let Some((scheme, rest)) = href.split_once(':') else {
        return false;
    };
    let word = scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-".contains(c));
    // `Makefile:12` is a line of a file.
    word && !rest.starts_with(|c: char| c.is_ascii_digit())
}

/// Whether it starts with a scheme's name, whatever follows.
pub(crate) fn has_scheme_word(href: &str) -> bool {
    let Some((scheme, _)) = href.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

/// Splits `:line` or `:line:column` off the end.
fn position(path: &str) -> (&str, Option<u32>) {
    let number = |path: &'_ str| -> Option<(usize, u32)> {
        let (before, digits) = path.rsplit_once(':')?;
        let start = digits.split('-').next()?;
        Some((before.len(), start.parse().ok()?))
    };
    let Some((end, last)) = number(path) else {
        return (path, None);
    };
    match number(&path[..end]) {
        Some((end, line)) => (&path[..end], Some(line)),
        None => (&path[..end], Some(last)),
    }
}

/// The text with its `%xx` read.
#[must_use]
pub fn decode(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let mut ahead = bytes.clone();
        let hex = |byte: u8| char::from(byte).to_digit(16);
        let code = ahead.next().and_then(hex).zip(ahead.next().and_then(hex));
        match code.and_then(|(high, low)| u8::try_from(high * 16 + low).ok()) {
            Some(code) => {
                out.push(code);
                bytes = ahead;
            }
            None => out.push(byte),
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The tag of the refusal of [`read`] for a file that is not text. The server says it in the
/// words of any failed read, and only in its field `failure`.
pub const BINARY: &str = "ProjectReadFileError/binary_file";

/// Reads a file of `cwd`; [`contents`] reads the answer.
#[must_use]
pub fn read(cwd: &str, path: &str) -> Call {
    Call::read(
        "projects.readFile",
        json!({"cwd": cwd, "relativePath": path}),
    )
}

/// What a file says, and whether only its beginning came.
#[must_use]
pub fn contents(answer: &Value) -> Option<(&str, bool)> {
    let contents = answer["contents"].as_str()?;
    Some((contents, answer["truncated"] == true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_one_name_are_told_apart_as_in_the_web_app() {
        let sets: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/link_suffixes.json"
        ))
        .expect("the recorded answers");
        for set in sets.as_array().expect("a list") {
            let paths: Vec<String> = serde_json::from_value(set["paths"].clone()).expect("paths");
            let expected: BTreeMap<String, String> =
                serde_json::from_value(set["suffixes"].clone()).expect("suffixes");
            assert_eq!(parent_suffixes(&paths), expected, "{paths:?}");
        }
    }

    fn read_as(href: &str) -> Option<(String, Option<u32>)> {
        target(href, "/work/app").map(|target| (target.path, target.line))
    }

    #[test]
    fn a_link_from_the_folder_says_its_path_as_it_is_written() {
        let path = |href: &str| written(href);
        assert_eq!(path("lamp.rs:4").as_deref(), Some("lamp.rs"));
        assert_eq!(path("./a%20b.rs#L4").as_deref(), Some("./a b.rs"));
        for none in [
            "/etc/hosts",
            "file:///etc/hosts",
            "https://example.com/a.rs",
            "C:/a.rs",
            "../a.rs",
            "a/../../b.rs",
        ] {
            assert_eq!(path(none), None, "{none}");
        }
    }

    #[test]
    fn a_link_to_a_file_is_told_from_one_to_a_page() {
        let at = |path: &str, line| Some((path.to_owned(), line));
        assert_eq!(read_as("src/signal.rs"), at("src/signal.rs", None));
        assert_eq!(read_as("./src/signal.rs:41"), at("src/signal.rs", Some(41)));
        assert_eq!(read_as("src/signal.rs:41:7"), at("src/signal.rs", Some(41)));
        assert_eq!(
            read_as("src/signal.rs#L12-L20"),
            at("src/signal.rs", Some(12))
        );
        assert_eq!(read_as("/work/app/Makefile:3"), at("Makefile", Some(3)));
        assert_eq!(read_as("file:///work/app/a%20b.txt"), at("a b.txt", None));
        assert_eq!(read_as("/etc/hosts"), at("/etc/hosts", None));
        assert_eq!(read_as("Makefile:12"), at("Makefile", Some(12)));
        assert_eq!(read_as("a/../c.ts"), at("c.ts", None));
        assert_eq!(read_as("src/a/../../c.ts:3"), at("c.ts", Some(3)));
        assert_eq!(read_as("a/../../x.ts"), at("a/../../x.ts", None));
        for none in [
            "https://example.com/a.rs",
            "mailto:a@b.c",
            "#part",
            "//host/x",
            "docs/",
            "word",
            "word:12",
            "localhost:3000",
        ] {
            assert_eq!(read_as(none), None, "{none}");
        }
    }
}
