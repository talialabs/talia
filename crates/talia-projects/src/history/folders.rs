//! Which project a folder with sessions in it belongs to
//! (`resolveDirectoryProjects`): a linked worktree's is its main checkout.

use std::fs::{self, Metadata};
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use talia_contracts_rpc::AgentSessionProjectGit;
use talia_prims::js;

use super::Places;
use crate::identity::remote;
use crate::paths::{expand_home, resolve};

const MAX_GIT_FILE_BYTES: u64 = 1024 * 1024;

/// `normalizeProjectPathForComparison` of a resolved path.
pub(super) fn comparable(path: &str) -> String {
    let path = js::trim(path);
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { path } else { trimmed }.to_owned()
}

fn identity_of(metadata: &Metadata) -> String {
    format!("inode:{}:{}", metadata.dev(), metadata.ino())
}

/// What stays the same however a folder is reached (`directoryIdentity`).
pub(super) fn identity(path: &str) -> String {
    match fs::metadata(path) {
        Ok(metadata) => identity_of(&metadata),
        Err(_) => format!("path:{}", comparable(&real(path))),
    }
}

fn real(path: &str) -> String {
    fs::canonicalize(path).map_or_else(
        |_| path.to_owned(),
        |real| real.to_string_lossy().into_owned(),
    )
}

fn is_below(path: &str, folder: &str) -> bool {
    format!("{path}/").starts_with(&format!("{folder}/"))
}

/// The folders that are nobody's project: the home itself, temporary folders,
/// downloads, Codex's scratch folders and what the server made.
pub(super) struct Excluded {
    home: String,
    roots: Vec<String>,
    ancestors: [String; 2],
    base: String,
    real_base: String,
}

impl Excluded {
    pub(super) fn new(places: &Places) -> Self {
        let temporary = ["TMPDIR", "TMP", "TEMP"]
            .iter()
            .filter_map(|name| places.env.get(std::ffi::OsStr::new(name)))
            .map(|path| path.to_string_lossy().into_owned())
            .find(|path| !path.is_empty())
            .unwrap_or_else(|| "/tmp".to_owned());
        let base = resolve("/", &places.base_dir.to_string_lossy());
        Self {
            home: places.home.clone(),
            roots: [&places.home, &temporary, "/tmp", "/private/tmp"]
                .map(|path| comparable(&resolve("/", path)))
                .into(),
            ancestors: ["Downloads", "Documents/Codex"]
                .map(|name| format!("{}/{name}", places.home)),
            real_base: real(&base),
            base,
        }
    }

    fn is_scratch(&self, path: &str) -> bool {
        self.roots.contains(&comparable(path))
            || self.ancestors.iter().any(|folder| is_below(path, folder))
    }

    fn is_own(path: &str, base: &str) -> bool {
        is_below(path, base) || format!("{path}/").contains("/.t3/worktrees/")
    }

    /// `isExcludedProjectPath`: scratch, or the server's own.
    pub(super) fn excludes(&self, path: &str) -> bool {
        self.is_scratch(path) || Self::is_own(path, &self.base)
    }

    /// Whether a session's folder says nothing about its project, though the
    /// server did not make it (`projectCwd`).
    pub(super) fn is_only_scratch(&self, cwd: &str) -> bool {
        let path = resolve("/", &expand_home(cwd, &self.home));
        self.is_scratch(&path)
            && !Self::is_own(&path, &self.base)
            && !Self::is_own(&real(&path), &self.real_base)
    }

    /// The folder, when it is there and may be somebody's project. A symlink
    /// can hide a folder that may not.
    fn project_folder(&self, path: &str) -> Result<Metadata, Outside> {
        let may = |path: &str, base: &str| match () {
            () if Self::is_own(path, base) => Err(Outside::OtherServer),
            () if self.is_scratch(path) => Err(Outside::NoProject),
            () => Ok(()),
        };
        may(path, &self.base)?;
        let metadata = fs::metadata(path).ok().filter(Metadata::is_dir);
        let metadata = metadata.ok_or(Outside::Gone)?;
        may(&real(path), &self.real_base)?;
        Ok(metadata)
    }
}

/// A small file git wrote; empty when it cannot be read. A pipe in its place
/// would never end.
fn git_file(path: &str) -> String {
    let mut bytes = Vec::new();
    if fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
        && let Ok(file) = fs::File::open(path)
    {
        let read = file.take(MAX_GIT_FILE_BYTES).read_to_end(&mut bytes);
        if read.is_err() {
            bytes.clear();
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

static SECTION: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?s)^\[\s*([^\]]*?)\s*\](.*)$"));
static REMOTE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?is)^\[\s*remote(?:\s+"((?:\\.|[^"\\])+)"|\.([^\]\s]+))\s*\](.*)$"#)
});
static ESCAPED: LazyLock<Regex> = LazyLock::new(|| pattern(r"\\(.)"));
static URL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?is)^url\s*=(.*)$"));
static EMPTY: LazyLock<Regex> = LazyLock::new(|| pattern(r#"^(?:[ \t\r]|"")*(?:[#;]|$)"#));
static BARE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?is)^bare\s*(?:=(.*)|[#;].*)?$"));

/// A git config's lines, those joined that end in a backslash
/// (`gitConfigLines`).
fn lines(config: &str) -> Vec<String> {
    let config = config.strip_prefix('\u{feff}').unwrap_or(config);
    let mut lines = Vec::new();
    let (mut pending, mut quoted) = (String::new(), false);
    for line in config.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut continued = false;
        if line.ends_with('\\') || !pending.is_empty() {
            let mut chars = line.chars();
            while let Some(char) = chars.next() {
                match char {
                    '\\' => continued = chars.next().is_none(),
                    '"' => quoted = !quoted,
                    '#' | ';' if !quoted => break,
                    _ => {}
                }
            }
        }
        if continued {
            pending.push_str(&line[..line.len() - 1]);
            continue;
        }
        if !quoted {
            lines.push(format!("{pending}{line}"));
        }
        pending.clear();
        quoted = false;
    }
    if !pending.is_empty() && !quoted {
        lines.push(pending);
    }
    lines
}

const SPACE: [char; 6] = [' ', '\t', '\n', '\r', '\u{c}', '\u{b}'];

/// `parseGitConfigValue`.
fn value(raw: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut chars = raw.chars();
    while let Some(char) = chars.next() {
        match char {
            '\\' => out.push(match chars.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some('b') => '\u{8}',
                Some(char) => char,
                None => '\\',
            }),
            '"' => quoted = !quoted,
            '#' | ';' if !quoted => break,
            char => out.push(char),
        }
    }
    out.trim_matches(SPACE).to_owned()
}

/// `isTrueGitConfigValue`, for the numbers people write.
fn is_true(value: &str) -> bool {
    matches!(value, "true" | "yes" | "on") || value.parse::<i32>().is_ok_and(|number| number != 0)
}

/// `isBareGitConfig`.
fn is_bare(config: &str) -> bool {
    let (mut in_core, mut bare) = (false, false);
    for line in lines(config) {
        let mut line = js::trim(&line).to_owned();
        if let Some(header) = SECTION.captures(&line) {
            in_core = header[1].eq_ignore_ascii_case("core");
            line = js::trim(&header[2]).to_owned();
        }
        if !in_core {
            continue;
        }
        if let Some(found) = BARE.captures(&line) {
            bare = found
                .get(1)
                .is_none_or(|raw| is_true(&value(raw.as_str()).to_lowercase()));
        }
    }
    bare
}

/// `parseOriginUrlFromGitConfig`: `origin`'s URL, else the first remote's.
fn origin(config: &str) -> Option<String> {
    let mut section: Option<String> = None;
    let mut urls: Vec<(String, String)> = Vec::new();
    for line in lines(config) {
        let mut line = line.trim_start_matches(SPACE).to_owned();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = REMOTE.captures(&line) {
            section = match (header.get(1), header.get(2)) {
                (Some(name), _) => Some(ESCAPED.replace_all(name.as_str(), "$1").into_owned()),
                (None, Some(name)) => Some(name.as_str().to_lowercase()),
                (None, None) => None,
            };
            line = header[3].trim_start_matches(SPACE).to_owned();
        } else if line.starts_with('[') {
            section = None;
            continue;
        }
        let Some(name) = &section else { continue };
        let Some(found) = URL.captures(&line) else {
            continue;
        };
        let raw = &found[1];
        if EMPTY.is_match(raw) {
            urls.retain(|(known, _)| known != name);
        } else if !urls.iter().any(|(known, _)| known == name) {
            let url = value(raw);
            if !url.is_empty() {
                urls.push((name.clone(), url));
            }
        }
    }
    let first = urls.first().cloned();
    urls.into_iter()
        .find(|(name, _)| name == "origin")
        .or(first)
        .map(|(_, url)| url)
}

/// What a folder's `.git` says it is.
enum Checkout {
    Plain,
    Repository(AgentSessionProjectGit),
    Worktree {
        main: Option<String>,
        git: Option<AgentSessionProjectGit>,
    },
}

/// The metadata folder of a linked worktree lies in its repository's.
fn is_linked(git_dir: &str) -> bool {
    let mut parts = git_dir.rsplit('/');
    parts.next().is_some_and(|name| !name.is_empty())
        && parts.next() == Some("worktrees")
        && parts.next().is_some()
}

fn checkout(folder: &str) -> Checkout {
    let pointer = format!("{folder}/.git");
    let Ok(metadata) = fs::metadata(&pointer) else {
        return Checkout::Plain;
    };
    let mut linked = false;
    let mut git_dir = pointer.clone();
    if !metadata.is_dir() {
        let text = git_file(&pointer);
        let target = text
            .strip_prefix("gitdir: ")
            .map(|target| target.trim_end_matches(['\r', '\n']))
            .filter(|target| !target.is_empty());
        let Some(target) = target else {
            return Checkout::Plain;
        };
        git_dir = resolve(folder, target);
        if is_linked(&git_dir) {
            linked = true;
            let common = git_file(&format!("{git_dir}/commondir"));
            let common = js::trim(&common);
            if common.is_empty() {
                return Checkout::Worktree {
                    main: None,
                    git: None,
                };
            }
            git_dir = resolve(&git_dir, common);
        }
    }
    let config = git_file(&format!("{git_dir}/config"));
    let url = origin(&config);
    let git = AgentSessionProjectGit {
        remote_key: url.as_deref().map(remote::key),
        repository: url.as_deref().and_then(remote::written_path),
    };
    // A bare repository has no checkout of its own, so its worktrees are
    // projects themselves.
    if !linked || is_bare(&config) {
        return Checkout::Repository(git);
    }
    let path = Path::new(&git_dir);
    let main = (!config.is_empty() && path.file_name().is_some_and(|name| name == ".git"))
        .then(|| path.parent())
        .flatten()
        .map(|parent| parent.to_string_lossy().into_owned());
    Checkout::Worktree {
        main,
        git: Some(git),
    }
}

/// The metadata folder of a linked worktree, `None` for any other folder.
pub(super) fn worktree_git_dir(folder: &str) -> Option<String> {
    let pointer = format!("{folder}/.git");
    if fs::metadata(&pointer).ok()?.is_dir() {
        return None;
    }
    let text = git_file(&pointer);
    let target = text.strip_prefix("gitdir: ")?;
    let target = target.trim_end_matches(['\r', '\n']);
    let git_dir = resolve(folder, target);
    (!target.is_empty() && is_linked(&git_dir)).then_some(git_dir)
}

/// Why a folder counts toward no project.
#[derive(Clone, Copy)]
pub(super) enum Outside {
    /// It is not there any more.
    Gone,
    /// The home itself, a temporary folder, a download.
    NoProject,
    /// A server made it for a thread of its own.
    OtherServer,
}

/// The project a folder counts toward.
pub(super) struct Project {
    pub key: String,
    pub path: String,
    pub git: Option<AgentSessionProjectGit>,
}

/// The project of a resolved folder, or why there is none to offer.
pub(super) fn project_of(path: &str, excluded: &Excluded) -> Result<Project, Outside> {
    let metadata = excluded.project_folder(path)?;
    let (path, metadata, git) = match checkout(path) {
        Checkout::Plain => (path.to_owned(), metadata, None),
        Checkout::Repository(git) => (path.to_owned(), metadata, Some(git)),
        Checkout::Worktree { main, git } => {
            let main = main.ok_or(Outside::Gone)?;
            let metadata = excluded.project_folder(&main)?;
            (main, metadata, git)
        }
    };
    Ok(Project {
        key: identity_of(&metadata),
        path,
        git,
    })
}
