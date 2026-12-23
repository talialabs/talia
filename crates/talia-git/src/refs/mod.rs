//! The branch picker's list (`listRefs`): one snapshot per repository, kept for
//! two minutes, over which each folder's current branch is read every time.

mod digest;
mod search;
mod switch;
pub(crate) mod worktrees;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_contracts_rpc::{
    GitRefName, NonBlankString, VcsListRefsInput, VcsListRefsInputRefKind, VcsListRefsResult,
    VcsRef,
};

use crate::core::{Exec, KeyedLocks};
use crate::driver::GitDriver;
use crate::error::{Error, Result};
use crate::status::{is_missing_folder, or_default};
use crate::text::ascii_trim;

pub(crate) use digest::Digests;
pub use digest::refs_digest;

const SNAPSHOT_TTL: Duration = Duration::from_secs(2 * 60);
/// Explicit refreshes this close together share one read.
const REFRESH_COALESCE: Duration = Duration::from_secs(5);
const SNAPSHOT_CAPACITY: usize = 64;
const DEFAULT_LIMIT: u64 = 100;
const REFS_MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Branch {
    name: String,
    is_remote: bool,
    remote_name: Option<String>,
    upstream_ref: Option<String>,
    is_default: bool,
    worktree_path: Option<PathBuf>,
    /// Unix seconds; zero or less where git does not say.
    committed: i64,
}

#[derive(Debug)]
struct Snapshot {
    default_branch: Option<String>,
    locals: Vec<Branch>,
    remotes: Vec<Branch>,
    has_remote: bool,
    worktree_stamp: Option<String>,
}

#[derive(Debug)]
struct Cached {
    snapshot: Arc<Snapshot>,
    generation: u64,
    loaded: Duration,
    refreshed: Option<Duration>,
}

#[derive(Debug, Default)]
pub(crate) struct RefsState {
    snapshots: Mutex<HashMap<PathBuf, Cached>>,
    loads: KeyedLocks,
    pub(crate) digests: Digests,
}

/// Which of the remote branches the list shows.
#[derive(Clone, Copy, PartialEq)]
enum RemoteView {
    All,
    Remote,
    /// Checkout takes a local branch over a remote one of the same short name.
    Mixed,
}

struct Entry<'a> {
    branch: &'a Branch,
    current: bool,
    worktree_path: Option<&'a Path>,
}

impl Entry<'_> {
    /// `None` for a name the wire refuses.
    fn wire(&self) -> Option<VcsRef> {
        let name = |name: &str| GitRefName::new(name).ok();
        Some(VcsRef {
            name: name(&self.branch.name)?,
            is_remote: Some(Some(self.branch.is_remote)),
            remote_name: self.branch.remote_name.as_deref().and_then(name).map(Some),
            upstream_ref: self.branch.upstream_ref.as_deref().and_then(name).map(Some),
            current: self.current,
            is_default: self.branch.is_default,
            last_commit_at: u64::try_from(self.branch.committed)
                .ok()
                .filter(|at| *at > 0)
                .map(Some),
            worktree_path: self
                .worktree_path
                .and_then(|path| NonBlankString::new(path.to_string_lossy().into_owned()).ok()),
        })
    }
}

/// An origin branch whose short name is taken locally.
fn shadowed_by_local(branch: &Branch, locals: &HashSet<&str>) -> bool {
    branch.remote_name.as_deref() == Some("origin")
        && branch
            .name
            .split_once('/')
            .is_some_and(|(remote, short)| remote == "origin" && locals.contains(short))
}

fn new_local(name: &str, default: Option<&str>, worktree: Option<&Path>) -> Branch {
    Branch {
        name: name.to_owned(),
        is_remote: false,
        remote_name: None,
        upstream_ref: None,
        is_default: Some(name) == default,
        worktree_path: worktree.map(Path::to_owned),
        committed: 0,
    }
}

/// Pages the joined segments after the filter, counting every match.
fn page(
    segments: &[Vec<Entry<'_>>],
    query: Option<&str>,
    cursor: u64,
    limit: u64,
) -> (Vec<VcsRef>, u64) {
    let matcher = query.map(search::Matcher::new);
    let end = cursor.saturating_add(limit);
    let mut refs = Vec::new();
    let mut total = 0;
    let found = segments.iter().flatten().filter(|entry| {
        matcher
            .as_ref()
            .is_none_or(|matcher| matcher.matches(&entry.branch.name))
    });
    for entry in found {
        if total >= cursor && total < end {
            refs.extend(entry.wire());
        }
        total += 1;
    }
    (refs, total)
}

impl GitDriver {
    async fn load_snapshot(&self, common_dir: &Path) -> Result<Snapshot> {
        let fetch_cwd = Self::folder_of(common_dir);
        let git_dir = |args: &[&str]| -> Vec<OsString> {
            let mut all: Vec<OsString> = vec!["--git-dir".into(), common_dir.into()];
            all.extend(args.iter().map(Into::into));
            all
        };
        // Occupancy first, so a worktree added meanwhile changes the stamp.
        let worktrees = self.worktree_branches(common_dir).await?;
        let listing = Exec::new(
            "GitVcsDriver.listRefs.snapshotRefs",
            fetch_cwd,
            git_dir(&[
                "for-each-ref",
                "--format=%(refname)%09%(committerdate:unix)%09%(symref)%09%(upstream)",
                "refs/heads",
                "refs/remotes",
            ]),
        )
        .stable()
        .timeout(Duration::from_secs(30))
        .max_output(REFS_MAX_BYTES)
        .fallback("Git ref snapshot enumeration failed.");
        let names = Exec::new(
            "GitVcsDriver.listRefs.remoteNames",
            fetch_cwd,
            git_dir(&["remote"]),
        )
        .timeout(Duration::from_secs(5))
        .allow_failure();
        let (listing, names) = tokio::join!(self.run_git(listing), self.run_git(names));
        // A missing tip can be restored without moving the ref, so every
        // worktree of the repository has to reload.
        if let Err(Error::Git(error)) = &listing
            && error.exit_code == Some(128)
        {
            self.branch_list.digests.fail(common_dir);
        }
        let (listing, names) = (listing?, names?);

        let mut names_in_order: Vec<&str> = Vec::new();
        if names.exit_code == 0 {
            names_in_order.extend(
                names
                    .stdout
                    .split('\n')
                    .map(ascii_trim)
                    .filter(|name| !name.is_empty()),
            );
        } else if !names.stderr.trim().is_empty() {
            tracing::warn!(
                exit_code = names.exit_code,
                "remote name lookup failed; listing without remotes"
            );
        }
        // A remote name can hold slashes, so the longest match wins.
        let mut remote_names: Vec<String> =
            names_in_order.iter().map(|&name| name.to_owned()).collect();
        remote_names.sort_by_key(|name| std::cmp::Reverse(name.encode_utf16().count()));

        let rows: Vec<Vec<&str>> = listing
            .stdout
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(|line| line.split('\t').collect())
            .collect();
        let origin_head = rows
            .iter()
            .filter(|row| row[0] == "refs/remotes/origin/HEAD")
            .find_map(|row| row.get(2).filter(|target| !target.is_empty()));
        let mut default_branch = origin_head.and_then(|target| {
            ascii_trim(target)
                .strip_prefix("refs/remotes/origin/")
                .filter(|name| !name.is_empty() && *name != "HEAD")
                .map(str::to_owned)
        });
        let mut default_remote = "origin";
        if default_branch.is_none()
            && !names_in_order.contains(&"origin")
            && let Some(first) = names_in_order.first()
        {
            default_remote = first;
            default_branch = self
                .default_branch_of(fetch_cwd, first, Some(common_dir))
                .await?;
        }

        let mut locals: Vec<(i64, Branch)> = Vec::new();
        let mut remotes: Vec<(i64, Branch)> = Vec::new();
        for row in &rows {
            let field = |index: usize| row.get(index).copied().unwrap_or_default();
            let (full, symref, upstream) = (field(0), field(2), field(3));
            if full.is_empty() || !symref.is_empty() {
                continue;
            }
            let committed = field(1).parse::<i64>().unwrap_or_default();
            if let Some(name) = full.strip_prefix("refs/heads/") {
                let worktree = worktrees.as_ref().and_then(|w| w.paths.get(name));
                let mut branch = new_local(
                    name,
                    default_branch.as_deref(),
                    worktree.map(PathBuf::as_path),
                );
                branch.upstream_ref = Some(upstream.to_owned()).filter(|u| !u.is_empty());
                branch.committed = committed;
                locals.push((committed, branch));
            } else if let Some(name) = full.strip_prefix("refs/remotes/") {
                let parsed = crate::worktrees::parse_remote_ref(name, &remote_names);
                let is_default = parsed.as_ref().is_some_and(|parsed| {
                    parsed.remote == default_remote
                        && Some(&parsed.branch) == default_branch.as_ref()
                });
                let branch = Branch {
                    name: name.to_owned(),
                    is_remote: true,
                    remote_name: parsed.map(|parsed| parsed.remote),
                    upstream_ref: None,
                    is_default,
                    worktree_path: None,
                    committed,
                };
                remotes.push((committed, branch));
            }
        }
        let by_recency_then_name = |mut branches: Vec<(i64, Branch)>| -> Vec<Branch> {
            branches.sort_by(|(left_at, left), (right_at, right)| {
                right_at
                    .cmp(left_at)
                    .then_with(|| talia_prims::collate::locale_compare(&left.name, &right.name))
            });
            branches.into_iter().map(|(_, branch)| branch).collect()
        };
        Ok(Snapshot {
            default_branch,
            locals: by_recency_then_name(locals),
            remotes: by_recency_then_name(remotes),
            has_remote: !remote_names.is_empty(),
            worktree_stamp: worktrees.map(|w| w.stamp),
        })
    }

    async fn snapshot(&self, common_dir: &Path, refresh: bool) -> Result<Arc<Snapshot>> {
        let _load = self.branch_list.loads.lock(common_dir.as_os_str()).await;
        loop {
            let generation = self.refs_generation(common_dir);
            let now = self.clock.monotonic();
            let (known, cached) = {
                let snapshots = self.branch_list.snapshots.lock();
                let snapshots = snapshots.unwrap_or_else(PoisonError::into_inner);
                let entry = snapshots.get(common_dir);
                let cached = entry
                    .filter(|c| c.generation == generation && now < c.loaded + SNAPSHOT_TTL)
                    .map(|c| (Arc::clone(&c.snapshot), c.refreshed));
                (entry.is_some(), cached)
            };
            if let Some((snapshot, refreshed)) = cached {
                if !refresh {
                    return Ok(snapshot);
                }
                if refreshed.is_some_and(|at| now < at + REFRESH_COALESCE) {
                    // The shared read may predate a worktree change.
                    let worktrees = or_default(self.worktree_branches(common_dir).await)?;
                    if worktrees.is_none_or(|w| snapshot.worktree_stamp.as_ref() == Some(&w.stamp))
                    {
                        return Ok(snapshot);
                    }
                    self.refs_changed(common_dir);
                    continue;
                }
            }
            let snapshot = Arc::new(self.load_snapshot(common_dir).await?);
            if self.refs_generation(common_dir) != generation {
                continue;
            }
            let snapshots = self.branch_list.snapshots.lock();
            let mut snapshots = snapshots.unwrap_or_else(PoisonError::into_inner);
            if snapshots.len() >= SNAPSHOT_CAPACITY && !snapshots.contains_key(common_dir) {
                snapshots.clear();
            }
            let entry = Cached {
                snapshot: Arc::clone(&snapshot),
                generation,
                loaded: now,
                refreshed: (refresh || !known).then_some(now),
            };
            snapshots.insert(common_dir.to_owned(), entry);
            return Ok(snapshot);
        }
    }

    /// Forgets what is cached about `cwd`'s refs and remotes, after something
    /// that may have changed them (`invalidateRefs`).
    pub async fn invalidate_refs(&self, cwd: &Path) {
        // Also after a cancelled command, which may have done its work.
        let git = self.with_cancel(self.lifetime.clone());
        if let Ok(Some(common)) = git.common_dir(cwd).await {
            self.refs_changed(&common);
        }
        if let Err(error) = git.invalidate_status(cwd).await {
            tracing::debug!(%error, "could not forget the status caches");
        }
    }

    /// The branches of `cwd`'s repository: the current one first, then the
    /// default, then the rest by how recent they are.
    pub async fn list_refs(&self, input: &VcsListRefsInput) -> Result<VcsListRefsResult> {
        let cwd = Path::new(input.cwd.as_str());
        let refresh = input.refresh.flatten() == Some(true);
        let paths = match self.repository_paths(cwd).await {
            Err(error) if !error.is_cancelled() && is_missing_folder(cwd).await => None,
            paths => paths?,
        };
        let Some(paths) = paths else {
            return Ok(VcsListRefsResult {
                is_at_repository_root: None,
                refs: Vec::new(),
                is_repo: false,
                has_primary_remote: false,
                next_cursor: None,
                total_count: 0,
            });
        };
        let (snapshot, current) = tokio::join!(
            self.snapshot(&paths.common_dir, refresh),
            self.head_branch(cwd)
        );
        let (snapshot, current) = (snapshot?, or_default(current)?);
        let root = paths.worktree_root.as_deref();
        let query = input.query.as_ref().and_then(Option::as_ref);
        let query = query.map(GitRefName::as_str);
        let default = snapshot.default_branch.as_deref();

        let listed: HashSet<&str> = snapshot.locals.iter().map(|b| b.name.as_str()).collect();
        // The snapshot misses a branch made elsewhere until it is read again,
        // and an unborn HEAD names a branch with no ref yet.
        let mut extra: Vec<(Branch, bool)> = Vec::new();
        if let Some(name) = current.as_deref()
            && !listed.contains(name)
            && or_default(self.branch_exists(cwd, name).await)?
        {
            extra.push((new_local(name, default, root), true));
        }
        if refresh
            && let Some(name) = query
            && Some(name) != current.as_deref()
            && !listed.contains(name)
            && or_default(self.branch_exists(cwd, name).await)?
        {
            extra.push((new_local(name, default, None), false));
        }
        // A detached checkout still holds the branch it is rebasing.
        let operation = match (&current, root) {
            (None, Some(root)) => worktrees::operation_branch(root).await,
            _ => None,
        };

        let mut current_locals = Vec::new();
        let mut default_locals = Vec::new();
        let mut other_locals = Vec::new();
        let mut add = |entry| {
            let entry: Entry<'_> = entry;
            if entry.current {
                current_locals.push(entry);
            } else if entry.branch.is_default {
                default_locals.push(entry);
            } else {
                other_locals.push(entry);
            }
        };
        for (branch, is_current) in &extra {
            add(Entry {
                branch,
                current: *is_current,
                worktree_path: branch.worktree_path.as_deref(),
            });
        }
        for branch in &snapshot.locals {
            let is_current = current.as_deref() == Some(branch.name.as_str());
            let listed_at = branch.worktree_path.as_deref();
            let worktree_path = match root {
                None => listed_at,
                Some(root) if is_current || operation.as_ref() == Some(&branch.name) => Some(root),
                Some(root) => listed_at.filter(|path| *path != root),
            };
            add(Entry {
                branch,
                current: is_current,
                worktree_path,
            });
        }

        let kind = input.ref_kind.flatten();
        let view = if input.include_matching_remote_refs.flatten() == Some(true) {
            RemoteView::All
        } else if kind == Some(VcsListRefsInputRefKind::Remote) {
            RemoteView::Remote
        } else {
            RemoteView::Mixed
        };
        let mut names = listed;
        names.extend(extra.iter().map(|(branch, _)| branch.name.as_str()));
        let (mut remote_defaults, mut remote_rest) = (Vec::new(), Vec::new());
        for branch in &snapshot.remotes {
            let hidden = view != RemoteView::All
                && ((view == RemoteView::Mixed && names.contains(branch.name.as_str()))
                    || shadowed_by_local(branch, &names));
            if hidden {
                continue;
            }
            let entry = Entry {
                branch,
                current: false,
                worktree_path: None,
            };
            if branch.is_default {
                remote_defaults.push(entry);
            } else {
                remote_rest.push(entry);
            }
        }
        // Locals ahead of remotes in each tier.
        let segments = match kind {
            Some(VcsListRefsInputRefKind::Local) => {
                vec![current_locals, default_locals, other_locals]
            }
            Some(VcsListRefsInputRefKind::Remote) => vec![remote_defaults, remote_rest],
            _ => vec![
                current_locals,
                default_locals,
                remote_defaults,
                other_locals,
                remote_rest,
            ],
        };
        let cursor = input.cursor.flatten().unwrap_or(0);
        let limit = input.limit.flatten().unwrap_or(DEFAULT_LIMIT);
        let (refs, total) = page(&segments, query, cursor, limit);
        let next = cursor.saturating_add(refs.len() as u64);
        Ok(VcsListRefsResult {
            is_at_repository_root: paths.is_at_repository_root.map(Some),
            next_cursor: (next < total).then_some(next),
            refs,
            is_repo: true,
            has_primary_remote: snapshot.has_remote,
            total_count: total,
        })
    }
}
