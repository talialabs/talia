//! Git LFS files move as their pointers, so what they point at has to be on the
//! remote already.

use std::collections::HashSet;
use std::path::Path;

use super::run::Repo;
use crate::refusal::Refusal;

const POINTER_MAX_BYTES: u64 = 1024;
const GREP_BATCH: usize = 250;

/// The blobs of `tree` that are LFS pointers.
async fn pointer_blobs(repo: &Repo, top: &Path, tree: &str) -> Result<HashSet<String>, Refusal> {
    let args = ["ls-tree", "-r", "-l", "-z", "--full-tree", tree];
    let mut small = HashSet::new();
    for entry in repo.records(top, &args, 0).await? {
        let Some((about, _)) = entry.split_once('\t') else {
            continue;
        };
        let mut about = about.split_ascii_whitespace().skip(1);
        let (kind, oid, size) = (about.next(), about.next(), about.next());
        let size = size.and_then(|size| size.parse::<u64>().ok());
        if let (Some("blob"), Some(oid)) = (kind, oid)
            && size.is_some_and(|size| size < POINTER_MAX_BYTES)
        {
            small.insert(oid.to_owned());
        }
    }
    let small: Vec<String> = small.into_iter().collect();
    let mut pointers = HashSet::new();
    for batch in small.chunks(GREP_BATCH) {
        let mut args = vec![
            "grep",
            "--name-only",
            "-z",
            "--all-match",
            "--extended-regexp",
            "-e",
            "^version https://(git-lfs[.]github[.]com|hawser[.]github[.]com)/spec/v1\r?$",
            "-e",
            "^oid sha256:[0-9a-f]{64}\r?$",
            "-e",
            "^size [0-9]+\r?$",
        ];
        args.extend(batch.iter().map(String::as_str));
        args.push("--");
        let found = repo.answer(top, &args).await?;
        if found.exit_code > 1 || found.stdout_truncated {
            return Err(Refusal::refused(
                "The checkout could not be checked for Git LFS files.",
            ));
        }
        let names = found.stdout.split('\0').filter(|it| !it.is_empty());
        pointers.extend(names.map(str::to_owned));
    }
    Ok(pointers)
}

/// Refuses a submodule's tree that holds an LFS pointer: nothing there would
/// download its file.
pub(super) async fn require_none(repo: &Repo, top: &Path, tree: &str) -> Result<(), Refusal> {
    if pointer_blobs(repo, top, tree).await?.is_empty() {
        return Ok(());
    }
    Err(Refusal::refused(
        "Thread moves do not support Git LFS files inside submodules.",
    ))
}

/// Whether the trees hold LFS pointers; refused when the remote lacks what one
/// of them points at. `checkout` is the staged and the working tree.
pub(super) async fn require_on_remote(
    repo: &Repo,
    top: &Path,
    tip: &str,
    remote: Option<&str>,
    trees: &[&str],
    checkout: Option<(&str, &str)>,
) -> Result<bool, Refusal> {
    let mut pointers = HashSet::new();
    let trees: HashSet<&str> = trees.iter().copied().collect();
    for tree in trees {
        pointers.extend(pointer_blobs(repo, top, tree).await?);
    }
    if pointers.is_empty() {
        return Ok(false);
    }
    // A pull fills the index. An unstaged rename would bring back the old path
    // and leave the new one a pointer.
    let mut unstaged = false;
    if let Some((index, working)) = checkout
        && index != working
    {
        let args = [
            "diff-tree",
            "-r",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-z",
            index,
            working,
        ];
        for header in repo.records(top, &args, 0).await?.iter().step_by(2) {
            let mut about = header.split(' ').skip(2);
            let (before, after) = (about.next(), about.next());
            let pointer = |oid: Option<&str>| oid.is_some_and(|oid| pointers.contains(oid));
            unstaged |= before != after && (pointer(before) || pointer(after));
        }
    }
    if let Some(remote) = remote {
        let remotes = format!("--remotes={remote}");
        let lines = repo
            .records(
                top,
                &["rev-list", "--boundary", tip, "--not", &remotes],
                b'\n',
            )
            .await?;
        let mut bases: Vec<&str> = lines.iter().filter_map(|it| it.strip_prefix('-')).collect();
        if lines.is_empty() {
            bases.push(tip);
        }
        for base in bases {
            if pointers.is_empty() {
                break;
            }
            let args = [
                "ls-tree",
                "-r",
                "-z",
                "--full-tree",
                "--format=%(objectname)",
                base,
            ];
            for blob in repo.records(top, &args, 0).await? {
                pointers.remove(&blob);
            }
        }
        // A restored file can be in no boundary tree and still be in history.
        if !pointers.is_empty() {
            let args = ["rev-list", "--objects", "--no-object-names", &remotes];
            for oid in repo.records(top, &args, b'\n').await? {
                pointers.remove(oid.trim());
            }
        }
    }
    if !pointers.is_empty() {
        return Err(Refusal::refused(
            "Git LFS files changed here are not on the remote yet. Commit and push them, then move again.",
        ));
    }
    if unstaged {
        return Err(Refusal::refused(
            "Stage the changes to Git LFS files before moving, so git lfs pull preserves the same files there.",
        ));
    }
    Ok(true)
}
