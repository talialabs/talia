//! The repositories below a folder, and the folders that its `.code-workspace`
//! file lists (`scanFolders`, `workspace/WorkspaceFolders.ts`). It only reads.

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_git::{gitmodules_paths, resolve_path};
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

/// The places a scan could not look at. The settings go on without them, as
/// upstream; a move may not, or it would leave what is there behind unsaid.
#[derive(Default)]
pub(crate) struct Unread(pub Vec<PathBuf>);

impl Unread {
    /// The answer, or that nothing is there for this user: a missing or a
    /// closed folder holds no work of theirs. Anything else is noted.
    fn or_note<T>(&mut self, path: &Path, answer: io::Result<T>) -> Option<T> {
        use io::ErrorKind::{InvalidFilename, NotADirectory, NotFound, PermissionDenied};
        let error = match answer {
            Ok(answer) => return Some(answer),
            Err(error) => error,
        };
        let nothing_there = matches!(
            error.kind(),
            NotFound | NotADirectory | PermissionDenied | InvalidFilename
        ) || error.raw_os_error() == Some(libc::ELOOP);
        if !nothing_there {
            tracing::warn!(path = %path.display(), %error, "a scan could not look here");
            self.0.push(path.to_owned());
        }
        None
    }

    /// Only regular files: reading a pipe would never end.
    fn read_file(&mut self, path: &Path) -> Option<String> {
        let metadata = self.or_note(path, fs::metadata(path));
        metadata.filter(Metadata::is_file)?;
        let bytes = self.or_note(path, fs::read(path))?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

pub(crate) fn declared_submodules(folder: &Path) -> Vec<String> {
    // One that cannot be read declares nothing, so more is found, not less.
    let text = Unread::default().read_file(&folder.join(".gitmodules"));
    text.map_or_else(Vec::new, |text| gitmodules_paths(&text))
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
pub(crate) fn owns_history(folder: &Path, git: &Metadata, unread: &mut Unread) -> bool {
    if git.is_dir() {
        return true;
    }
    if !git.is_file() || git.len() > LARGEST_GITFILE {
        return false;
    }
    let Some(text) = unread.read_file(&folder.join(".git")) else {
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
fn repositories_at(folder: &Path, name: &str, unread: &mut Unread) -> Vec<Candidate> {
    if let Some(git) = unread.or_note(folder, fs::metadata(folder.join(".git"))) {
        let owns = owns_history(folder, &git, unread);
        return Vec::from_iter(owns.then(|| found(folder.to_owned(), name)));
    }
    if name.starts_with('.') {
        return Vec::new();
    }
    let entries = unread.or_note(folder, entries(folder)).unwrap_or_default();
    let names = folder_names(&entries).filter(|name| !name.starts_with('.'));
    let nested = names.filter_map(|name| {
        let nested = folder.join(name);
        let git = unread.or_note(&nested, fs::metadata(nested.join(".git")))?;
        owns_history(&nested, &git, unread).then(|| found(nested, name))
    });
    nested.collect()
}

/// What a `.code-workspace` file lists, or `None` for one that cannot be read.
fn listed_folders(root: &Path, file: &str, unread: &mut Unread) -> Option<Vec<Candidate>> {
    let document = talia_json::parse_lenient(&unread.read_file(&root.join(file))?).ok()?;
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

/// Looks through `root`, an absolute path, for as many folders as a project
/// may track. It blocks.
pub(crate) fn scan(root: &Path) -> io::Result<Scan> {
    let mut scan = scan_all(root, &mut Unread::default())?;
    scan.folders.truncate(MOST_FOLDERS);
    Ok(scan)
}

/// As [`scan`], without a limit, and noting what it could not look at.
pub(crate) fn scan_all(root: &Path, unread: &mut Unread) -> io::Result<Scan> {
    let entries = entries(root)?;
    // A file that cannot be read does not hide a good one after it.
    let mut workspace_files = entries
        .iter()
        .filter(|(name, _)| name.ends_with(".code-workspace"));
    let listed = workspace_files
        .find_map(|(name, _)| Some((root.join(name), listed_folders(root, name, unread)?)));
    let (workspace_file, mut candidates) =
        listed.map_or((None, Vec::new()), |(file, folders)| (Some(file), folders));
    // Mix clones what a project depends on into `deps`.
    let is_mix = entries.iter().any(|(name, _)| name == "mix.exs");
    for name in folder_names(&entries).filter(|name| !is_mix || *name != "deps") {
        candidates.extend(repositories_at(&root.join(name), name, unread));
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
        folders: there.collect(),
    })
}
