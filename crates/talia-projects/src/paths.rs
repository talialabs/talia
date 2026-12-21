//! A project's folder as upstream reads it: Node's `path` functions,
//! `workspace/WorkspacePaths.ts` and `project/worktreeContainer.ts`.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use tokio::process::Command;

use crate::error::Defect;

/// `path.posix.resolve(base, path)`: absolute, without `.`, `..`, doubled or
/// trailing separators. Symlinks are not followed.
pub(crate) fn resolve(base: &str, path: &str) -> String {
    let joined = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{base}/{path}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `expandHomePath`.
pub(crate) fn expand_home(value: &str, home: &str) -> String {
    if value == "~" {
        return home.to_owned();
    }
    match value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        Some(rest) => resolve("/", &format!("{home}/{rest}")),
        None => value.to_owned(),
    }
}

/// `isWithinRoot` for two resolved paths.
pub(crate) fn is_within(candidate: &str, root: &str) -> bool {
    candidate == root
        || candidate
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/') || root.ends_with('/'))
}

/// What `fs.stat` of a path says, as the `PlatformError` of a failure.
fn stat_defect(path: &str, error: &io::Error) -> Defect {
    use io::ErrorKind;
    let (reason, code, text) = match error.kind() {
        ErrorKind::NotADirectory => ("BadResource", "ENOTDIR", "not a directory"),
        ErrorKind::PermissionDenied => ("PermissionDenied", "EACCES", "permission denied"),
        ErrorKind::InvalidFilename => ("BadResource", "ENAMETOOLONG", "name too long"),
        _ => return Defect::of(error),
    };
    Defect::new(
        "PlatformError",
        format!("{reason}: FileSystem.stat ({path})"),
    )
    .because(Defect::new(
        "Error",
        format!("{code}: {text}, stat '{path}'"),
    ))
}

/// `None` for a path that does not exist.
fn stat(path: &str, phase: &str) -> Result<Option<std::fs::Metadata>, Defect> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Defect::new(
            "WorkspaceRootStatFailedError",
            format!("Failed to stat workspace root '{path}' during '{phase}'."),
        )
        .because(stat_defect(path, &error))),
    }
}

/// `normalizeWorkspaceRoot` of an absolute or relative, already trimmed input.
/// Blocks.
pub(crate) fn normalize_workspace_root(
    input: &str,
    cwd: &str,
    home: &str,
    create_if_missing: bool,
) -> Result<String, Defect> {
    let root = resolve(cwd, &expand_home(input, home));
    let mut found = stat(&root, "validate-existing")?;
    if found.is_none() && create_if_missing {
        std::fs::create_dir_all(&root).map_err(|error| {
            Defect::new(
                "WorkspaceRootCreateFailedError",
                format!("Failed to create workspace root: {root}"),
            )
            .because(Defect::of(&error))
        })?;
        found = stat(&root, "verify-created")?;
    }
    match found {
        None => Err(Defect::new(
            "WorkspaceRootNotExistsError",
            format!("Workspace root does not exist: {root}"),
        )),
        Some(metadata) if !metadata.is_dir() => Err(Defect::new(
            "WorkspaceRootNotDirectoryError",
            format!("Workspace root is not a directory: {root}"),
        )),
        Some(_) => Ok(root),
    }
}

/// Variables that would point git at another repository than the folder's.
const REPOSITORY_SELECTORS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

async fn git(root: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(args).kill_on_drop(true);
    for name in REPOSITORY_SELECTORS {
        command.env_remove(name);
    }
    // `safe.bareRepository=explicit`, after any entries already in the
    // environment: a project can contain a fake bare repository whose config
    // runs commands.
    let count: usize = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
    command
        .env("GIT_CONFIG_COUNT", (count + 1).to_string())
        .env(format!("GIT_CONFIG_KEY_{count}"), "safe.bareRepository")
        .env(
            format!("GIT_CONFIG_VALUE_{count}"),
            OsString::from("explicit"),
        )
        .stdin(std::process::Stdio::null());
    let output = command.output().await.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The metadata folder a `.git` file points at, when that lies inside `root`.
/// A `.git` directory is an ordinary checkout.
fn inner_git_dir(root: &str) -> Option<(PathBuf, PathBuf)> {
    let contents = std::fs::read_to_string(Path::new(root).join(".git")).ok()?;
    let target = contents
        .strip_prefix("gitdir: ")?
        .trim_end_matches(['\r', '\n']);
    if target.is_empty() {
        return None;
    }
    let real_root = std::fs::canonicalize(root).ok()?;
    let git_dir = std::fs::canonicalize(resolve(root, target)).ok()?;
    (git_dir != real_root && git_dir.starts_with(&real_root)).then_some((real_root, git_dir))
}

/// Whether a folder only holds a repository's metadata and worktrees: its
/// `.git` file points at metadata inside it, a linked worktree lives inside it,
/// and either the repository is bare or it has commits but no index. Anything
/// that cannot be established answers false.
pub(crate) async fn is_worktree_container(root: &str) -> bool {
    let owned = root.to_owned();
    let found = tokio::task::spawn_blocking(move || inner_git_dir(&owned)).await;
    let Ok(Some((real_root, git_dir))) = found else {
        return false;
    };
    let Some(bare) = git(root, &["rev-parse", "--is-bare-repository"]).await else {
        return false;
    };
    if bare.trim() != "true" {
        let commit = git(root, &["rev-parse", "--quiet", "--verify", "HEAD^{commit}"]).await;
        if commit.is_none() || git_dir.join("index").try_exists().unwrap_or(true) {
            return false;
        }
    }
    let listed = match git(root, &["worktree", "list", "--porcelain", "-z"]).await {
        Some(listed) => listed,
        None => match git(root, &["worktree", "list", "--porcelain"]).await {
            Some(listed) => listed.replace('\n', "\0"),
            None => return false,
        },
    };
    // The first entry is the main worktree, reported as the metadata folder.
    listed
        .split('\0')
        .filter_map(|field| field.strip_prefix("worktree "))
        .skip(1)
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .any(|worktree| worktree != real_root && worktree.starts_with(&real_root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_as_node_does() {
        assert_eq!(resolve("/cwd", "/a/b/inside/.."), "/a/b");
        assert_eq!(resolve("/cwd", "//a///b/./"), "/a/b");
        assert_eq!(resolve("/cwd", "a/../../.."), "/");
        assert_eq!(resolve("/cwd", "x"), "/cwd/x");
        assert_eq!(expand_home("~", "/home/u"), "/home/u");
        assert_eq!(expand_home("~/a/../b/", "/home/u"), "/home/u/b");
        assert_eq!(expand_home("~other", "/home/u"), "~other");
        assert!(is_within("/a/b", "/a"));
        assert!(is_within("/a", "/"));
        assert!(!is_within("/ab", "/a"));
    }
}
