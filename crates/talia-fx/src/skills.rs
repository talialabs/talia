//! The skills fx reads in a folder, for the `$` picker (`skills.ts`): the
//! `SKILL.md` folders on disk, so that no session starts for a menu.

use std::collections::HashSet;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use talia_prims::js::trim;

/// A folder that holds skills, under the workspace or the home. fx's menu
/// lists rank 0 first.
struct Root {
    relative: &'static str,
    rank: u8,
    follows_links: bool,
}

const fn root(relative: &'static str, rank: u8) -> Root {
    Root {
        relative,
        rank,
        follows_links: true,
    }
}

const WORKSPACE_ROOTS: [Root; 7] = [
    root(".fx/skills", 1),
    root("skills", 1),
    root(".opencode/skills", 2),
    root(".codex/skills", 2),
    root(".claude/skills", 2),
    root(".agents/skills", 2),
    root(".claw/skills", 2),
];
const HOME_ROOTS: [Root; 6] = [
    Root {
        relative: ".fx/skills",
        rank: 0,
        follows_links: false,
    },
    root(".config/opencode/skills", 2),
    root(".codex/skills", 2),
    root(".claude/skills", 2),
    root(".agents/skills", 2),
    root(".claw/skills", 2),
];

const MAX_FRONTMATTER_BYTES: usize = 64 * 1024;
const MAX_NAME_BYTES: usize = 256;

/// fx reads bytes: a byte-order mark means no frontmatter, and invalid UTF-8
/// makes a value invalid, so such a line ends in a NUL, which the parser
/// rejects.
fn decode(bytes: &[u8]) -> String {
    let lines: Vec<String> = bytes
        .split(|&byte| byte == b'\n')
        .map(|line| match std::str::from_utf8(line) {
            Ok(line) => line.to_owned(),
            Err(_) => format!("{}\0", String::from_utf8_lossy(line)),
        })
        .collect();
    lines.join("\n")
}

/// fx trims only spaces and tabs.
fn trim_space_tab(text: &str) -> &str {
    text.trim_matches([' ', '\t'])
}

fn has_control(text: &str) -> bool {
    text.chars().any(|c| c < ' ' || c == '\u{7f}')
}

/// One quoted or bare scalar, no YAML (`parseRecognizedValue`).
fn recognized(raw: &str) -> Option<&str> {
    if raw.starts_with(['|', '>']) {
        return None;
    }
    if !raw.starts_with(['\'', '"']) && !raw.ends_with(['\'', '"']) {
        return Some(raw);
    }
    let first = raw.chars().next()?;
    let inner = raw.strip_prefix(first)?.strip_suffix(first)?;
    Some(inner)
}

/// `|` keeps line breaks; `>` and `>-` join neighbouring lines with a space and
/// turn a blank line into a break.
fn block_description(lines: &[Option<&str>], style: &str) -> String {
    let Some(last) = lines.iter().rposition(Option::is_some) else {
        return String::new();
    };
    let mut text = String::new();
    for (index, line) in lines.iter().enumerate().take(last + 1) {
        if index > 0 {
            let joined = style != "|" && lines[index - 1].is_some() && line.is_some();
            text.push(if joined { ' ' } else { '\n' });
        }
        text.push_str(line.unwrap_or(""));
    }
    trim(&text).to_owned()
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !has_control(name)
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
}

/// A skill's name and description.
#[derive(Debug, PartialEq, Eq)]
pub struct Metadata {
    pub name: String,
    pub description: Option<String>,
}

/// Reads `SKILL.md` as fx does (`parseSkillFile`): a line-based header, not
/// YAML. Without frontmatter the folder names the skill; a header that cannot
/// be read skips it.
#[must_use]
pub fn metadata(contents: &str, folder: &str) -> Option<Metadata> {
    let opening = ["---\n", "---\r\n"]
        .into_iter()
        .find(|opening| contents.starts_with(opening))
        .or((contents == "---").then_some("---"));
    let Some(opening) = opening else {
        return valid_name(folder).then(|| Metadata {
            name: folder.to_owned(),
            description: None,
        });
    };
    // A line's trailing `\r` counts only before a newline.
    let lines: Vec<&str> = contents[opening.len()..].split('\n').collect();
    let unterminated = |index: usize| index + 1 == lines.len();
    let closing = lines.iter().enumerate().position(|(index, line)| {
        let line = match unterminated(index) {
            true => line,
            false => line.strip_suffix('\r').unwrap_or(line),
        };
        line == "---"
    })?;
    let through: usize = opening.len()
        + lines[..=closing]
            .iter()
            .map(|line| line.len())
            .sum::<usize>()
        + closing;
    if through + usize::from(!unterminated(closing)) > MAX_FRONTMATTER_BYTES {
        return None;
    }
    let header: Vec<&str> = lines[..closing]
        .iter()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    header_metadata(&header)
}

fn header_metadata(header: &[&str]) -> Option<Metadata> {
    let mut name = None;
    let mut description: Option<String> = None;
    let (mut saw_name, mut saw_description, mut previous) = (false, false, false);
    let mut index = 0;
    while index < header.len() {
        let line = header[index];
        index += 1;
        let trimmed = trim_space_tab(line);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if previous && line.starts_with([' ', '\t']) {
            return None;
        }
        previous = false;
        let Some((key, raw)) = trimmed.split_once(':') else {
            continue;
        };
        let (key, raw) = (trim_space_tab(key), trim_space_tab(raw));
        if key == "name" {
            if std::mem::replace(&mut saw_name, true) {
                return None;
            }
            name = Some(recognized(raw)?.to_owned());
            previous = true;
        } else if key == "description" {
            if std::mem::replace(&mut saw_description, true) {
                return None;
            }
            if !matches!(raw, ">" | ">-" | "|") {
                let value = recognized(raw)?;
                if has_control(value) {
                    return None;
                }
                description = Some(value.to_owned());
                previous = true;
                continue;
            }
            // The following space-indented lines; a tab or a shrinking indent
            // among them rejects the file. Blank lines stay part of the block.
            let mut block: Vec<Option<&str>> = Vec::new();
            let mut base = None;
            while index < header.len() {
                let next = header[index];
                if trim_space_tab(next).is_empty() {
                    block.push(None);
                    index += 1;
                    continue;
                }
                let indent = next.len() - next.trim_start_matches(' ').len();
                if next[indent..].starts_with('\t') {
                    return None;
                }
                if indent == 0 {
                    break;
                }
                let base = *base.get_or_insert(indent);
                if indent < base {
                    return None;
                }
                let content = &next[base..];
                if has_control(content) {
                    return None;
                }
                block.push(Some(content));
                index += 1;
            }
            description = Some(block_description(&block, raw));
        }
    }
    let name = name.filter(|name| valid_name(name))?;
    Some(Metadata {
        name,
        description: description.filter(|text| !text.is_empty()),
    })
}

/// The roots of each folder from the workspace up to, not including, the home,
/// then those of the home.
fn roots(cwd: &Path, home: &Path) -> Vec<(PathBuf, &'static str, &'static Root)> {
    let mut all = Vec::new();
    let mut current = Some(cwd);
    while let Some(folder) = current.filter(|&folder| folder != home) {
        let of = WORKSPACE_ROOTS.iter();
        all.extend(of.map(|root| (folder.join(root.relative), "project", root)));
        current = folder.parent();
    }
    let of = HOME_ROOTS.iter();
    all.extend(of.map(|root| (home.join(root.relative), "user", root)));
    all
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|found| found.file_type().is_symlink())
}

fn unreadable(path: &Path, error: &std::io::Error) {
    if error.kind() != std::io::ErrorKind::NotFound {
        tracing::warn!(path = %path.display(), kind = ?error.kind(), "fx skill scan skipped an unreadable path");
    }
}

/// The start of a file, enough for its metadata.
fn head(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let most = MAX_FRONTMATTER_BYTES as u64 + 1;
    fs::File::open(path)?.take(most).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// A skill, and the real folder it was found in.
struct Found {
    name: String,
    folder: PathBuf,
    shown: Value,
}

fn in_root(directory: &Path, scope: &str, follows_links: bool) -> Vec<Found> {
    // fx gives its own root no right to read through a link.
    if !follows_links && fs::canonicalize(directory).is_ok_and(|real| real != directory) {
        return Vec::new();
    }
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            unreadable(directory, &error);
            return Vec::new();
        }
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    // fx reads a root's folders in byte order.
    names.sort_unstable();
    let mut found = Vec::new();
    for entry in names {
        let child = directory.join(&entry);
        let skill = child.join("SKILL.md");
        if !follows_links && (is_link(&child) || is_link(&skill)) {
            continue;
        }
        if !child.is_dir() {
            continue;
        }
        match fs::metadata(&skill) {
            Ok(file) if file.is_file() => {}
            Ok(_) => continue,
            Err(error) => {
                unreadable(&skill, &error);
                continue;
            }
        }
        let prefix = head(&skill).inspect_err(|error| unreadable(&skill, error));
        let read = prefix
            .ok()
            .and_then(|bytes| metadata(&decode(&bytes), &entry));
        let Some(read) = read else {
            continue;
        };
        let folder = fs::canonicalize(&child).unwrap_or(child);
        let mut shown = json!({
            "name": read.name,
            "path": skill.to_string_lossy(),
            "scope": scope,
            "enabled": true,
        });
        if let Some(description) = read.description {
            shown["description"] = json!(description);
        }
        found.push(Found {
            name: read.name,
            folder,
            shown,
        });
    }
    found
}

/// The skills of `cwd` in fx's menu order; none without a home. A folder
/// reached twice counts once, and of two skills of a name the first in fx's
/// scan is listed, which is the one `$name` loads. Reads the disk.
#[must_use]
pub fn discover(cwd: &str, home: Option<&str>) -> Vec<Value> {
    let Some(home) = home.map(trim).filter(|home| !home.is_empty()) else {
        return Vec::new();
    };
    let real = |path: &str| fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    let (home, cwd) = (real(home), real(cwd));
    let mut folders = HashSet::new();
    let mut names = HashSet::new();
    let mut all: Vec<(u8, Value)> = Vec::new();
    for (directory, scope, root) in roots(&cwd, &home) {
        for found in in_root(&directory, scope, root.follows_links) {
            if folders.insert(found.folder) && names.insert(found.name) {
                all.push((root.rank, found.shown));
            }
        }
    }
    all.sort_by_key(|(rank, _)| *rank);
    all.into_iter().map(|(_, skill)| skill).collect()
}
