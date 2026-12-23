//! Upstream's cache of checkouts (`vcs/worktreeCheckoutCache.ts`): a new
//! worktree is cloned copy-on-write from a private checkout that git wrote,
//! and the index's stat data is rewritten so that git trusts the clones
//! without reading them. An older cached checkout is moved to the wanted
//! commit with `read-tree -m -u`.
//!
//! Every doubt ends in git's ordinary checkout. A worktree that is being
//! filled here carries git's lock and has no `index`: the index takes its name
//! last, when all files are there, so a cut off clone is never taken for a
//! whole one.

mod build;
mod cloner;
mod disk;
mod git;
mod index_stat;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use talia_prims::{Clock, UuidSource};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

pub use cloner::{CheckoutCloner, native_cloner};

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path};
use crate::error::{Error, GitCommandError, Result};
use git::Described;

const NULL_OID: &str = "0000000000000000000000000000000000000000";

/// Why the cache cannot make this worktree.
#[derive(Debug, thiserror::Error)]
enum Stop {
    #[error(transparent)]
    Git(#[from] Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

type Step<T> = std::result::Result<T, Stop>;

/// Runs blocking file work.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(std::io::Error::other)?
}

/// The cache of one server. Clones are one cache.
#[derive(Clone)]
pub struct CheckoutCache {
    inner: Arc<Inner>,
}

struct Inner {
    cache_dir: PathBuf,
    cloner: Arc<dyn CheckoutCloner>,
    home: PathBuf,
    xdg_config_home: Option<PathBuf>,
    ids: Arc<dyn UuidSource>,
    clock: Arc<dyn Clock>,
    /// One build or clear at a time.
    builds: tokio::sync::Mutex<()>,
    pending: Mutex<HashSet<PathBuf>>,
    /// Bumped by `clear`, so that a build that started before it does not
    /// publish its result.
    generation: AtomicU64,
    git_supported: OnceCell<bool>,
    system_attributes: OnceCell<Option<PathBuf>>,
}

impl std::fmt::Debug for CheckoutCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckoutCache")
            .field("cache_dir", &self.inner.cache_dir)
            .finish_non_exhaustive()
    }
}

/// One worktree to make.
pub(crate) struct Creation<'a> {
    pub cwd: &'a Path,
    pub worktree: &'a Path,
    pub ref_name: &'a str,
    /// `checkout.workers` for the files the cache has git write.
    pub workers: &'a str,
    /// The creator's own lock on the worktree, which it takes off itself.
    pub lock_reason: Option<&'a str>,
}

impl CheckoutCache {
    /// A cache under `cache_dir`, which nothing else writes into. `home` and
    /// `xdg_config_home` are where git looks for the user's attributes.
    pub fn new(
        cache_dir: PathBuf,
        cloner: Arc<dyn CheckoutCloner>,
        home: PathBuf,
        xdg_config_home: Option<PathBuf>,
        ids: Arc<dyn UuidSource>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                cache_dir,
                cloner,
                home,
                xdg_config_home: xdg_config_home.filter(|folder| !folder.as_os_str().is_empty()),
                ids,
                clock,
                builds: tokio::sync::Mutex::new(()),
                pending: Mutex::default(),
                generation: AtomicU64::new(0),
                git_supported: OnceCell::new(),
                system_attributes: OnceCell::new(),
            }),
        }
    }

    /// Passed to `schedule` from before a checkout starts.
    pub(crate) fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::SeqCst)
    }

    /// Creates the worktree from the cache. `false` means that nothing was
    /// created, or that what was is removed again, and the caller runs
    /// `git worktree add`.
    pub(crate) async fn create(&self, git: &GitDriver, creation: Creation<'_>) -> Result<bool> {
        let cancelled = |step: Stop| match step {
            Stop::Git(error) if error.is_cancelled() => Err(error),
            Stop::Git(error) => {
                tracing::warn!(%error, "worktree checkout cache failed; using git worktree add");
                Ok(())
            }
            Stop::Io(error) => {
                tracing::warn!(%error, "worktree checkout cache failed; using git worktree add");
                Ok(())
            }
        };
        let cwd = creation.cwd;
        let worktree = resolve_path(cwd, &creation.worktree.to_string_lossy());
        let requested = match self.ready(git, cwd, &worktree, creation.ref_name).await {
            Ok(Some(requested)) => requested,
            Ok(None) => return Ok(false),
            Err(stop) => return cancelled(stop).map(|()| false),
        };
        // Registration and the rollback that undoes it are not cut short.
        let finishing = git.with_cancel(CancellationToken::new());
        // The form of every creation's lock, which `worktrees/remove.rs` knows.
        let own_reason = format!("t3-create-{}", self.inner.ids.v4());
        let reason = creation.lock_reason.unwrap_or(&own_reason);
        let register: [&OsStr; 9] = [
            "worktree".as_ref(),
            "add".as_ref(),
            "--no-checkout".as_ref(),
            "--lock".as_ref(),
            "--reason".as_ref(),
            reason.as_ref(),
            "--".as_ref(),
            worktree.as_os_str(),
            creation.ref_name.as_ref(),
        ];
        let registered = Exec::new("WorktreeCheckoutCache.git.register", cwd, register)
            .allow_failure()
            .no_timeout();
        let registered = finishing.run_git(registered).await;
        if !registered.is_ok_and(|ran| ran.exit_code == 0) {
            return Ok(false);
        }
        let filled = self.populate(git, &creation, &worktree, requested).await;
        match filled {
            Ok(Some(target)) => {
                // The worktree is whole, so a lock that stays is no reason to
                // take it back.
                if creation.lock_reason.is_none()
                    && let Err(error) = finishing.unlock_worktree(cwd, &worktree).await
                {
                    tracing::warn!(%error, "could not unlock a created worktree");
                }
                self.run_post_checkout(git, cwd, &worktree, &target.commit)
                    .await?;
                Ok(true)
            }
            Ok(None) => {
                finishing.roll_back(cwd, &worktree).await;
                Ok(false)
            }
            Err(stop) => {
                finishing.roll_back(cwd, &worktree).await;
                cancelled(stop).map(|()| false)
            }
        }
    }

    /// `git worktree add --no-checkout` skips this hook; a normal add runs it.
    async fn run_post_checkout(
        &self,
        git: &GitDriver,
        cwd: &Path,
        worktree: &Path,
        commit: &str,
    ) -> Result<()> {
        let args = [
            "hook",
            "run",
            "--ignore-missing",
            "post-checkout",
            "--",
            NULL_OID,
            commit,
            "1",
        ];
        // A hook may print without bound.
        let hook = Exec::new("GitVcsDriver.createWorktree.postCheckout", worktree, args)
            .stable()
            .truncate()
            .allow_failure()
            .no_timeout();
        let ran = git.run_git(hook).await?;
        if ran.exit_code == 0 {
            return Ok(());
        }
        Err(GitCommandError {
            exit_code: Some(ran.exit_code),
            stderr_length: Some(ran.stderr.encode_utf16().count()),
            ..GitCommandError::new(
                "GitVcsDriver.createWorktree",
                "git worktree add",
                cwd,
                "git worktree add failed: the post-checkout hook failed",
            )
        }
        .into())
    }

    /// What is asked of a cache before anything is created.
    async fn ready(
        &self,
        git: &GitDriver,
        cwd: &Path,
        worktree: &Path,
        ref_name: &str,
    ) -> Step<Option<Described>> {
        if !self.git_supported(git).await? {
            return Ok(None);
        }
        let Some(requested) = self.describe(git, cwd, ref_name).await? else {
            return Ok(None);
        };
        if self.entries(&requested.bucket).await.is_empty() {
            return Ok(None);
        }
        // Only for a folder that is not there yet: the rollback removes the
        // folder, which must then be one that this creation made. A clone
        // also only works within one volume.
        let Some(parent) = worktree.parent().map(Path::to_owned) else {
            return Ok(None);
        };
        let (bucket, folder) = (requested.bucket.clone(), worktree.to_owned());
        let usable = blocking(move || {
            use std::os::unix::fs::MetadataExt;
            match std::fs::symlink_metadata(folder) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Ok(false),
            }
            std::fs::create_dir_all(&parent).ok();
            Ok(std::fs::metadata(bucket)?.dev() == std::fs::metadata(parent)?.dev())
        })
        .await
        .unwrap_or(false);
        Ok(usable.then_some(requested))
    }

    /// Fills the registered, empty worktree. `None` when it cannot be done.
    async fn populate(
        &self,
        git: &GitDriver,
        creation: &Creation<'_>,
        worktree: &Path,
        requested: Described,
    ) -> Step<Option<Described>> {
        // What git checked out, which can differ from `requested` when a tag
        // shares the branch's name.
        let Some(target) = self.describe(git, worktree, "HEAD").await? else {
            return Ok(None);
        };
        if exists(&target.index_hook).await {
            return Ok(None);
        }
        let Some(fingerprint) = self.fingerprint(git, worktree, &target.common_dir).await? else {
            return Ok(None);
        };
        let compatible: Vec<_> = self
            .entries(&requested.bucket)
            .await
            .into_iter()
            .filter(|entry| entry.fingerprint == fingerprint)
            .collect();
        let mut base = compatible.iter().find(|entry| entry.tree == target.tree);
        let mut changes = None;
        if base.is_none() {
            for entry in &compatible {
                changes = self
                    .changed_paths(git, worktree, &entry.tree, &target.tree)
                    .await?;
                if changes.as_ref().is_some_and(|changes| !changes.attributes) {
                    base = Some(entry);
                    break;
                }
            }
        }
        let Some(base) = base else {
            return Ok(None);
        };
        if !unchanged(&base.directory).await {
            self.reject(&base.directory).await;
            return Ok(None);
        }
        let (directory, bucket, now) = (
            base.directory.clone(),
            requested.bucket.clone(),
            self.inner.clock.now_millis(),
        );
        blocking(move || {
            disk::touch(&directory, now);
            disk::touch(&bucket, now);
            Ok(())
        })
        .await?;

        // The worktree's folder already holds git's `.git` file, so its
        // entries are cloned one by one.
        let files = base.directory.join(disk::FILES);
        let (cloner, destination, stop) = (
            Arc::clone(&self.inner.cloner),
            worktree.to_owned(),
            git.cancel().clone(),
        );
        blocking(move || {
            for name in disk::names(&files)? {
                if stop.is_cancelled() {
                    break;
                }
                cloner.clone_path(&files.join(&name), &destination.join(&name))?;
            }
            Ok(())
        })
        .await?;
        if git.cancel().is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        // Checked again: a file added during the clone would otherwise come
        // along unnoticed.
        if !unchanged(&base.directory).await {
            self.reject(&base.directory).await;
            return Ok(None);
        }
        // A tracked hooks folder only exists once the files do; git would have
        // run this hook.
        if exists(&target.index_hook).await {
            return Ok(None);
        }
        let record = self.record_of(worktree).await?;
        let index = record.join("index");
        // Under another name until the files are what they should be.
        let pending = disk::beside(&index, &format!(".t3-{}", self.inner.ids.v4()));
        let (source, temporary, root, id) = (
            base.directory.join(disk::INDEX),
            pending.clone(),
            worktree.to_owned(),
            self.inner.ids.v4(),
        );
        let restated =
            blocking(move || disk::restate(&source, &temporary, &root, true, &id)).await?;
        let Some(restated) = restated else {
            self.reject(&base.directory).await;
            return Ok(None);
        };
        if let Some(changes) = changes.filter(|_| base.tree != target.tree) {
            if !changes.fits(&restated) {
                return Ok(None);
            }
            // A smudge filter run here would see the cached index, not the one
            // git builds from scratch.
            if self
                .writes_with_filter(git, worktree, &pending, &changes.written)
                .await?
            {
                return Ok(None);
            }
            // Hooks off: a hook that the move adds would run with git's
            // checkout environment there, so its presence afterwards means the
            // caller falls back to that checkout.
            let moved = self
                .move_tree(
                    git,
                    worktree,
                    &pending,
                    creation.workers,
                    &base.tree,
                    &target.tree,
                )
                .await?;
            if !moved || exists(&target.index_hook).await {
                return Ok(None);
            }
        }
        if git.cancel().is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        blocking(move || disk::publish(&pending, &index)).await?;
        Ok(Some(target))
    }

    /// A cached file changed after git wrote it; it is never handed out again.
    async fn reject(&self, directory: &Path) {
        tracing::warn!(
            directory = %directory.display(),
            "worktree checkout cache entry changed; discarding it"
        );
        self.discard(directory.to_owned()).await;
    }

    async fn discard(&self, target: PathBuf) {
        let id = self.inner.ids.v4();
        let done = blocking(move || {
            disk::discard(&target, &id);
            Ok(())
        })
        .await;
        if let Err(error) = done {
            tracing::warn!(%error, "could not discard a cached checkout");
        }
    }

    /// The folder of `.git`'s record of a linked worktree.
    async fn record_of(&self, worktree: &Path) -> std::io::Result<PathBuf> {
        let worktree = worktree.to_owned();
        blocking(move || {
            let contents = std::fs::read_to_string(worktree.join(".git"))?;
            let contents = contents.trim_end_matches(['\r', '\n']);
            match contents.strip_prefix("gitdir: ") {
                Some(folder) if !folder.is_empty() => Ok(resolve_path(&worktree, folder)),
                _ => Err(std::io::Error::other("not a linked worktree")),
            }
        })
        .await
    }
}

async fn exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

async fn unchanged(entry: &Path) -> bool {
    let entry = entry.to_owned();
    blocking(move || Ok(disk::directories_unchanged(&entry)))
        .await
        .unwrap_or(false)
}
