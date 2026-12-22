//! Files in worktrees nested in a project, often in an ignored folder like
//! `.worktrees/x`, which the index skips. A path relative to such a worktree
//! is found only when it names an existing file exactly.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use rustix::fs::OFlags;
use talia_contracts::strings::js_trim;
use talia_git::Invoke;

use crate::errno::native_realpath;
use crate::git::Git;
use crate::host::is_windows_absolute;
use crate::node_path;
use crate::search::{Entry, Kind, blocking};

const HEAD_READ_LIMIT: usize = 512;

/// Whether `.git` alone shows there is no nested worktree to ask git about.
/// Nothing here follows a symlink, which may lead to a hung mount.
fn is_plain_main_checkout(cwd: &str) -> bool {
    let git = Path::new(cwd).join(".git");
    let missing = |name: &str| matches!(git.join(name).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    let searchable = |name: &str| {
        let directory = git.join(name);
        directory.symlink_metadata().is_ok_and(|info| info.is_dir())
            && rustix::fs::access(&directory, rustix::fs::Access::EXEC_OK).is_ok()
    };
    if !git.symlink_metadata().is_ok_and(|info| info.is_dir())
        || !missing("worktrees")
        || !missing("commondir")
        || !searchable("objects")
        || !searchable("refs")
    {
        return false;
    }
    let head = git.join("HEAD");
    if !head.symlink_metadata().is_ok_and(|info| info.is_file()) {
        return false;
    }
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(head)
    else {
        return false;
    };
    if !file.metadata().is_ok_and(|info| info.is_file()) {
        return false;
    }
    let mut buffer = [0; HEAD_READ_LIMIT];
    let Ok(read) = file.read(&mut buffer) else {
        return false;
    };
    let text = String::from_utf8_lossy(&buffer[..read]);
    let branch = text.strip_prefix("ref: refs/heads/");
    read < HEAD_READ_LIMIT
        && branch.is_some_and(|rest| {
            let name = rest.strip_suffix('\n').unwrap_or(rest);
            !name.is_empty() && !name.contains(['\0', '\n'])
        })
}

/// The path a query names, when it could name a file in a worktree.
fn candidate(query: &str, indexed: &[Entry]) -> Option<String> {
    let mut path = js_trim(query);
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    let below = format!("/{path}");
    let possible = path.contains('/')
        && !path.ends_with('/')
        && !path.starts_with('/')
        && !is_windows_absolute(path)
        && !path.split('/').any(|segment| segment == "..")
        && !indexed.iter().any(|entry| {
            entry.kind == Kind::File && (entry.path == path || entry.path.ends_with(&below))
        });
    possible.then(|| path.to_owned())
}

async fn list_worktrees(git: &Git, cwd: &str) -> Option<String> {
    let run = async |args: &[&str]| {
        let args = ["worktree", "list", "--porcelain"]
            .iter()
            .chain(args)
            .copied();
        let invoke = Invoke::new("WorkspaceEntries.listWorktrees", cwd.as_ref(), args)
            .allow_failure()
            .timeout(Duration::from_secs(5));
        git.attempt(invoke).await
    };
    let framed = run(&["-z"]).await?;
    match framed.exit_code {
        0 => Some(framed.stdout),
        // Git before 2.36 has no `-z` here, which is a usage error.
        129 => {
            let plain = run(&[]).await?;
            (plain.exit_code == 0).then(|| plain.stdout.replace('\n', "\0"))
        }
        _ => None,
    }
}

/// The worktrees of `listed` that are inside `cwd`, relative to it.
fn roots(listed: &str, cwd: &str) -> Vec<String> {
    listed
        .split("\0\0")
        .filter_map(|record| {
            let worktree = record
                .split('\0')
                .find_map(|field| field.strip_prefix("worktree "))?;
            // A `prunable` record's folder is gone; another checkout may sit
            // there now.
            if record
                .split('\0')
                .any(|field| field.starts_with("prunable"))
            {
                return None;
            }
            let relative = node_path::relative(cwd, worktree);
            (!relative.is_empty() && relative != ".." && !relative.starts_with("../"))
                .then_some(relative)
        })
        .collect()
}

/// The entries `query` adds to the `indexed` ones.
pub(crate) async fn find(git: &Git, cwd: &str, query: &str, indexed: &[Entry]) -> Vec<Entry> {
    let Some(path) = candidate(query, indexed) else {
        return Vec::new();
    };
    let checkout = cwd.to_owned();
    if blocking(move || is_plain_main_checkout(&checkout)).await {
        return Vec::new();
    }
    let Some(listed) = list_worktrees(git, cwd).await else {
        return Vec::new();
    };
    let cwd = cwd.to_owned();
    blocking(move || {
        let real = native_realpath(&cwd).unwrap_or(cwd);
        let roots = roots(&listed, &real);
        let is_file = |candidate: &str| {
            std::fs::metadata(node_path::join(&real, candidate)).is_ok_and(|info| info.is_file())
        };
        let file = |path: String| Entry {
            path,
            kind: Kind::File,
        };
        // A pasted path may already name the worktree. A checkout can also
        // hold a folder of its own name, so a miss still searches inside each.
        let named = roots.iter().any(|root| {
            path.strip_prefix(root.as_str())
                .is_some_and(|r| r.starts_with('/'))
        });
        if named && is_file(&path) {
            return vec![file(path)];
        }
        roots
            .iter()
            .map(|root| format!("{root}/{path}"))
            .filter(|candidate| is_file(candidate))
            .map(file)
            .collect()
    })
    .await
}

/// `^(?:[@/]|\.{1,2}(?=\/|$))+`, which a query is stripped of before it is
/// searched.
pub(crate) fn strip_path_prefix(query: &str) -> &str {
    let mut rest = query;
    loop {
        let dots = ["..", "."].iter().find_map(|dots| {
            rest.strip_prefix(dots)
                .filter(|next| next.is_empty() || next.starts_with('/'))
        });
        match rest.strip_prefix(['@', '/']).or(dots) {
            Some(next) => rest = next,
            None => return rest,
        }
    }
}
