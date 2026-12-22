//! The repositories below a folder, and the folders that its `.code-workspace`
//! file lists (`scanFolders`, `workspace/WorkspaceFolders.ts`). It only reads.

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use talia_git::resolve_path;
use talia_json::utf16::utf16_units;
use talia_prims::js::{trim, trim_end, utf16_len};
use unicode_segmentation::UnicodeSegmentation as _;

/// What a project may track (`PROJECT_TRACKED_FOLDERS_MAX`).
const MOST_FOLDERS: usize = 128;
/// UTF-16 units of a tracked folder's name.
const LONGEST_NAME: usize = 128;
/// Git itself reads no longer ones.
const LARGEST_GITFILE: u64 = 1024 * 1024;

pub(crate) struct Scan {
    pub root: PathBuf,
    pub is_repository: bool,
    pub workspace_file: Option<PathBuf>,
    pub folders: Vec<Found>,
}

pub(crate) struct Found {
    pub path: PathBuf,
    pub name: String,
    pub is_repository: bool,
    /// Listed by the `.code-workspace` file rather than found.
    pub is_listed: bool,
}

struct Candidate {
    path: PathBuf,
    name: String,
    is_listed: bool,
}

/// Cut between graphemes; one that is longer than all is cut itself.
fn bounded(name: &str) -> String {
    let name = trim(name);
    if utf16_len(name) <= LONGEST_NAME {
        return name.to_owned();
    }
    let fitting = |pieces: &mut dyn Iterator<Item = &str>| {
        let (mut end, mut units) = (0, 0);
        for piece in pieces {
            units += utf16_len(piece);
            if units > LONGEST_NAME {
                break;
            }
            end += piece.len();
        }
        end
    };
    let end = match fitting(&mut name.graphemes(true)) {
        0 => fitting(&mut name.split_inclusive(|_: char| true)),
        end => end,
    };
    trim_end(&name[..end]).to_owned()
}

fn base_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    bounded(&name.to_string_lossy())
}

/// The paths that a `.gitmodules` file declares, as git reads it
/// (`parseGitmodulesPaths`).
fn submodule_paths(text: &str) -> Vec<String> {
    static SECTION: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r#"(?s)^\s*\[((?:"(?:\\.|[^"\\])*"|[^\]"])*)\]"#).ok());
    static SUBMODULE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r#"(?s)^(?i-u:submodule)(?:\.([A-Za-z0-9.-]*))?(?:\s+"((?:\\.|[^"\\])*)")?$"#)
            .ok()
    });
    static ENTRY: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?s)^\s*([A-Za-z][A-Za-z0-9-]*)\s*=(.*)$").ok());
    let (Some(section), Some(submodule), Some(entry)) = (&*SECTION, &*SUBMODULE, &*ENTRY) else {
        return Vec::new();
    };

    let mut paths: Vec<(String, String)> = Vec::new();
    let mut current: Option<String> = None;
    let mut lines = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    while let Some(line) = lines.next() {
        // A key or another section may follow a section on its line.
        let mut rest = line;
        while let Some(header) = section.captures(rest) {
            let name = submodule.captures(header.get(1).map_or("", |name| name.as_str()));
            let (dotted, quoted) = name.map_or((None, None), |name| {
                let dotted = name.get(1).map(|it| it.as_str().to_lowercase());
                let quoted = name.get(2).map(|it| unescaped(it.as_str()));
                (dotted, quoted)
            });
            current = match (dotted, quoted) {
                (Some(dotted), Some(quoted)) => Some(format!("{dotted}.{quoted}")),
                (dotted, quoted) => dotted.or(quoted),
            };
            rest = &rest[header.get(0).map_or(rest.len(), |all| all.end())..];
        }
        let Some(entry) = entry.captures(rest) else {
            continue;
        };
        let value = config_value(&entry[2], || lines.next());
        if let Some(name) = &current
            && entry[1].eq_ignore_ascii_case("path")
        {
            let value = value.trim_end_matches('/').to_owned();
            match paths.iter_mut().find(|(known, _)| known == name) {
                Some((_, path)) => *path = value,
                None => paths.push((name.clone(), value)),
            }
        }
    }
    let paths = paths.into_iter().map(|(_, path)| path);
    paths.filter(|path| !path.is_empty()).collect()
}

/// `\x` as `x`.
fn unescaped(text: &str) -> String {
    let mut result = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        result.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    result
}

/// git's syntax: spaces outside of quotes are dropped at both ends, `#` and `;`
/// start a comment, a backslash escapes or goes on in the next line.
fn config_value<'a>(first: &'a str, mut next_line: impl FnMut() -> Option<&'a str>) -> String {
    let mut value = String::new();
    let mut blank = String::new();
    let mut quoted = false;
    let mut chars = first.chars();
    while let Some(c) = chars.next() {
        if !quoted && matches!(c, ' ' | '\t' | '\r') {
            if !value.is_empty() {
                blank.push(c);
            }
            continue;
        }
        if !quoted && matches!(c, '#' | ';') {
            break;
        }
        value.push_str(&std::mem::take(&mut blank));
        match c {
            '"' => quoted = !quoted,
            '\\' => match chars.next() {
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('b') => value.push('\u{8}'),
                Some(c) => value.push(c),
                None => chars = next_line().unwrap_or_default().chars(),
            },
            c => value.push(c),
        }
    }
    value
}

/// Only regular files: reading a pipe would never end.
fn read_file(path: &Path) -> Option<String> {
    fs::metadata(path).ok().filter(Metadata::is_file)?;
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub(crate) fn declared_submodules(folder: &Path) -> Vec<String> {
    let text = read_file(&folder.join(".gitmodules"));
    text.map_or_else(Vec::new, |text| submodule_paths(&text))
}

pub(crate) fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// Whether the closest repository above declares the folder.
fn is_declared_submodule(folder: &Path) -> bool {
    let repository = folder
        .ancestors()
        .skip(1)
        .find(|parent| fs::metadata(parent.join(".git")).is_ok());
    repository.is_some_and(|parent| {
        let relative = folder.strip_prefix(parent).unwrap_or(folder);
        declared_submodules(parent).contains(&relative.to_string_lossy().into_owned())
    })
}

/// Whether the folder is a repository of its own rather than a worktree or a
/// submodule of another. `git` is its `.git`.
pub(crate) fn owns_history(folder: &Path, git: &Metadata) -> bool {
    if git.is_dir() {
        return true;
    }
    if !git.is_file() || git.len() > LARGEST_GITFILE {
        return false;
    }
    let Some(text) = read_file(&folder.join(".git")) else {
        return false;
    };
    let target = text.strip_prefix("gitdir: ").unwrap_or_default();
    let target = target.trim_end_matches(['\r', '\n']);
    if target.is_empty() {
        return false;
    }
    let checkout = real(folder);
    let git_dir = resolve_path(&checkout, target);
    // The metadata of a linked worktree names the repository it belongs to.
    if git_dir.join("commondir").exists() {
        return false;
    }
    git_dir.join("HEAD").is_file()
        && git_dir.join("objects").is_dir()
        && git_dir.join("refs").is_dir()
        && !is_declared_submodule(&checkout)
}

/// What is in a folder: the names, and whether each can be a folder.
fn entries(folder: &Path) -> io::Result<Vec<(String, bool)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type();
        let may_be_folder = kind.map_or(true, |kind| kind.is_dir() || kind.is_symlink());
        found.push((
            entry.file_name().to_string_lossy().into_owned(),
            may_be_folder,
        ));
    }
    found.sort_by(|(a, _), (b, _)| utf16_units(a).cmp(utf16_units(b)));
    Ok(found)
}

fn folder_names(entries: &[(String, bool)]) -> impl Iterator<Item = &str> {
    let folders = entries.iter().filter(|(_, may_be_folder)| *may_be_folder);
    folders
        .map(|(name, _)| name.as_str())
        .filter(|name| !matches!(*name, ".git" | "node_modules"))
}

fn found(path: PathBuf, name: &str) -> Candidate {
    Candidate {
        path,
        name: bounded(name),
        is_listed: false,
    }
}

/// The folder if it is a repository, else the repositories right inside it:
/// they are often kept under `src` or `packages`. Nothing is looked for in one
/// whose name starts with a dot.
fn repositories_at(folder: &Path, name: &str) -> Vec<Candidate> {
    if let Ok(git) = fs::metadata(folder.join(".git")) {
        let owns = owns_history(folder, &git);
        return Vec::from_iter(owns.then(|| found(folder.to_owned(), name)));
    }
    if name.starts_with('.') {
        return Vec::new();
    }
    let entries = entries(folder).unwrap_or_default();
    let names = folder_names(&entries).filter(|name| !name.starts_with('.'));
    let nested = names.filter_map(|name| {
        let nested = folder.join(name);
        let git = fs::metadata(nested.join(".git")).ok()?;
        owns_history(&nested, &git).then(|| found(nested, name))
    });
    nested.collect()
}

/// What a `.code-workspace` file lists, or `None` for one that cannot be read.
fn listed_folders(root: &Path, file: &str) -> Option<Vec<Candidate>> {
    let document = talia_json::parse_lenient(&read_file(&root.join(file))?).ok()?;
    let text = |folder: &Value, key: &str| match folder.get(key) {
        None => Some(None),
        Some(value) => value.as_str().map(|text| Some(text.to_owned())),
    };
    let mut listed = Vec::new();
    for folder in document.get("folders")?.as_array()? {
        folder.as_object()?;
        let (path, name) = (text(folder, "path")?, text(folder, "name")?);
        let Some(path) = path.filter(|path| !path.is_empty()) else {
            continue;
        };
        let path = resolve_path(root, &path);
        let written = path.to_string_lossy();
        if trim(&written) != written {
            continue;
        }
        let name = bounded(&name.unwrap_or_default());
        listed.push(Candidate {
            name: match name.is_empty() {
                true => base_name(&path),
                false => name,
            },
            path,
            is_listed: true,
        });
    }
    Some(listed)
}

/// Looks through `root`, an absolute path. It blocks.
pub(crate) fn scan(root: &Path) -> io::Result<Scan> {
    let entries = entries(root)?;
    // A file that cannot be read does not hide a good one after it.
    let mut workspace_files = entries
        .iter()
        .filter(|(name, _)| name.ends_with(".code-workspace"));
    let listed =
        workspace_files.find_map(|(name, _)| Some((root.join(name), listed_folders(root, name)?)));
    let (workspace_file, mut candidates) =
        listed.map_or((None, Vec::new()), |(file, folders)| (Some(file), folders));
    // Mix clones what a project depends on into `deps`.
    let is_mix = entries.iter().any(|(name, _)| name == "mix.exs");
    for name in folder_names(&entries).filter(|name| !is_mix || *name != "deps") {
        candidates.extend(repositories_at(&root.join(name), name));
    }

    // Submodules follow the repository they are in.
    let submodules = declared_submodules(root);
    let real_root = real(root);
    let mut seen = HashSet::new();
    candidates.retain(|candidate| {
        let real = real(&candidate.path);
        // Neither the folder itself nor one around it, whatever a link calls it.
        if real_root.starts_with(&real) || !seen.insert(real) {
            return false;
        }
        let relative = candidate.path.strip_prefix(root);
        !relative.is_ok_and(|path| {
            submodules
                .iter()
                .any(|it| it.as_str() == path.to_string_lossy())
        })
    });
    let there = candidates.into_iter().filter_map(|candidate| {
        let is_repository = candidate.path.join(".git").exists();
        (is_repository || candidate.path.exists()).then_some(Found {
            path: candidate.path,
            name: candidate.name,
            is_repository,
            is_listed: candidate.is_listed,
        })
    });
    Ok(Scan {
        root: root.to_owned(),
        is_repository: root.join(".git").exists(),
        workspace_file,
        folders: there.take(MOST_FOLDERS).collect(),
    })
}
