//! Making cache entries in the background, pruning them and clearing them.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use tokio::task::JoinHandle;

use super::disk::{self, Restated};
use super::git::Described;
use super::{CheckoutCache, Step, Stop, blocking, exists, unchanged};
use crate::driver::GitDriver;
use crate::naming::is_uuid_v4;

const KEEP_PER_REPOSITORY: usize = 3;
/// Moving a cached checkout costs about 0.1 ms per changed file when a
/// worktree is created, while replacing it means writing and later deleting a
/// whole checkout, which slows the next clone.
const REBUILD_AFTER_CHANGED_FILES: usize = 500;
const UNUSED_REPOSITORY_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Older leftovers came from a crash, not from work in progress. A full build
/// of a huge repository can take minutes, and its staging folder's own time
/// does not change while files land inside.
const ABANDONED_STAGING_MS: i64 = 24 * 60 * 60 * 1000;
const ABANDONED_TRASH_MS: i64 = 10 * 60 * 1000;

/// A cached checkout, named `<tree>-<fingerprint>`: checkouts of one tree
/// under different settings never replace each other.
pub struct Entry {
    pub directory: PathBuf,
    pub tree: String,
    pub fingerprint: String,
    changed: i64,
}

fn entry_name(name: &str) -> Option<(&str, &str)> {
    let (tree, fingerprint) = name.split_once('-')?;
    (is_hex(tree, 40) && is_hex(fingerprint, 16)).then_some((tree, fingerprint))
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What a crash can have left in a repository's folder.
fn is_leftover(name: &str) -> bool {
    name.starts_with(".staging-") || name.starts_with(".attributes-") || name.contains(".trash-")
}

/// A repository's folder is named by 16 hex digits.
fn is_bucket(name: &str) -> bool {
    is_hex(name, 16)
}

/// Newest first.
fn list(bucket: &Path) -> Vec<Entry> {
    let Ok(names) = disk::names(bucket) else {
        return Vec::new();
    };
    let mut entries: Vec<Entry> = names
        .iter()
        .filter_map(|name| {
            let (tree, fingerprint) = entry_name(name.to_str()?)?;
            let directory = bucket.join(name);
            let changed = disk::modified(&directory).ok()?;
            Some(Entry {
                tree: tree.to_owned(),
                fingerprint: fingerprint.to_owned(),
                directory,
                changed,
            })
        })
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.changed));
    entries
}

/// Forgets a pending build however it ends.
struct Pending {
    cache: CheckoutCache,
    worktree: PathBuf,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let pending = &self.cache.inner.pending;
        let mut pending = pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.remove(&self.worktree);
    }
}

impl CheckoutCache {
    pub(super) async fn entries(&self, bucket: &Path) -> Vec<Entry> {
        let bucket = bucket.to_owned();
        blocking(move || Ok(list(&bucket)))
            .await
            .unwrap_or_default()
    }

    /// Caches the worktree's checkout in the background, so that the next
    /// worktree can clone it. `generation` is from before the checkout.
    pub(crate) fn schedule(
        &self,
        git: &GitDriver,
        worktree: &Path,
        generation: u64,
        workers: &str,
    ) -> Option<JoinHandle<()>> {
        let new = self
            .inner
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(worktree.to_owned());
        if !new {
            return None;
        }
        let pending = Pending {
            cache: self.clone(),
            worktree: worktree.to_owned(),
        };
        // The build outlives the request and its cancel.
        let git = git.with_cancel(git.lifetime.clone());
        let workers = workers.to_owned();
        Some(tokio::spawn(async move {
            let _building = pending.cache.inner.builds.lock().await;
            let built = pending
                .cache
                .build(&git, &pending.worktree, generation, &workers)
                .await;
            if let Err(error) = built {
                tracing::warn!(%error, "could not cache a checkout");
            }
        }))
    }

    /// Deletes every cached checkout in the background; a build already
    /// running is dropped.
    pub fn clear(&self) -> Option<JoinHandle<()>> {
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        let cache = self.clone();
        Some(tokio::spawn(async move {
            let _building = cache.inner.builds.lock().await;
            if exists(&cache.inner.cache_dir).await {
                cache.discard(cache.inner.cache_dir.clone()).await;
            }
            cache.remove_left_by_clear().await;
        }))
    }

    /// Caches the tree checked out in `worktree`, unless a cached checkout is
    /// already close to it.
    pub(super) async fn build(
        &self,
        git: &GitDriver,
        worktree: &Path,
        generation: u64,
        workers: &str,
    ) -> Step<()> {
        if !self.git_supported(git).await? {
            return Ok(());
        }
        let Some(target) = self.describe(git, worktree, "HEAD").await? else {
            return Ok(());
        };
        let Some(fingerprint) = self.fingerprint(git, worktree, &target.common_dir).await? else {
            return Ok(());
        };
        let bucket = target.bucket.clone();
        blocking(move || std::fs::create_dir_all(bucket)).await?;
        let compatible: Vec<Entry> = self
            .entries(&target.bucket)
            .await
            .into_iter()
            .filter(|entry| entry.fingerprint == fingerprint)
            .collect();
        if compatible.iter().any(|entry| entry.tree == target.tree) {
            return Ok(());
        }
        // Skipped when a cached checkout is close enough to move forward
        // cheaply.
        let mut base = None;
        for entry in &compatible {
            let changes = self
                .changed_paths(git, worktree, &entry.tree, &target.tree)
                .await?;
            let Some(changes) = changes.filter(|changes| !changes.attributes) else {
                continue;
            };
            if changes.count < REBUILD_AFTER_CHANGED_FILES {
                return Ok(());
            }
            base = base.or(Some(entry));
        }
        if self
            .uses_filter(git, worktree, &target.bucket, &target.tree)
            .await?
        {
            return Ok(());
        }
        self.remove_leftovers(&target.bucket).await?;

        let staging = target
            .bucket
            .join(format!(".staging-{}", self.inner.ids.v4()));
        let folder = staging.clone();
        blocking(move || std::fs::create_dir(folder)).await?;
        let filled = self
            .fill(git, worktree, &target, &staging, base, workers)
            .await;
        // Settings changed meanwhile wrote files that the name would not say.
        let after = match filled {
            Ok(()) => self.fingerprint(git, worktree, &target.common_dir).await,
            Err(stop) => Err(stop),
        };
        let published = match after {
            Ok(now) if now.as_deref() != Some(fingerprint.as_str()) => Err(Stop::Io(
                io::Error::other("the checkout settings changed during the build"),
            )),
            Ok(_) if self.generation() != generation => {
                Err(Stop::Io(io::Error::other("the cache was cleared")))
            }
            Ok(_) => {
                let name = format!("{}-{fingerprint}", target.tree);
                let (from, to) = (staging.clone(), target.bucket.join(name));
                blocking(move || disk::publish(&from, &to))
                    .await
                    .map_err(Stop::from)
            }
            Err(stop) => Err(stop),
        };
        if let Err(stop) = published {
            self.discard(staging).await;
            return Err(stop);
        }
        self.prune(&target).await
    }

    /// Writes the files and index of a new entry into `staging`.
    async fn fill(
        &self,
        git: &GitDriver,
        worktree: &Path,
        target: &Described,
        staging: &Path,
        base: Option<&Entry>,
        workers: &str,
    ) -> Step<()> {
        let files = staging.join(disk::FILES);
        let index = staging.join(disk::INDEX);
        let mut built = false;
        if let Some(base) = base
            && unchanged(&base.directory).await
        {
            built = self
                .move_forward(git, worktree, target, &files, &index, base, workers)
                .await
                .unwrap_or(false);
            if !built {
                let (files, index) = (files.clone(), index.clone());
                blocking(move || {
                    disk::remove_if_there(&files);
                    disk::remove_if_there(&index);
                    Ok(())
                })
                .await?;
            }
        }
        if !built {
            let folder = files.clone();
            blocking(move || std::fs::create_dir(folder)).await?;
            let wrote = self
                .write_tree(git, worktree, &files, &index, workers, None, &target.tree)
                .await?;
            if !wrote {
                return Err(io::Error::other("git read-tree failed").into());
            }
        }
        // The files' own stat data; git leaves racily written entries for a
        // later re-read.
        let (entry, id) = (staging.to_owned(), self.inner.ids.v4());
        let recorded = blocking(move || {
            let restated: Option<Restated> = disk::restate(&index, &index, &files, false, &id)?;
            match restated {
                Some(restated) => disk::record_directories(&entry, &restated),
                None => Ok(false),
            }
        })
        .await?;
        if !recorded {
            return Err(io::Error::other(
                "the cache index has an unsupported format or colliding paths",
            )
            .into());
        }
        Ok(())
    }

    /// Fills `staging` from an older entry. `false` when it cannot be done.
    #[allow(clippy::too_many_arguments)]
    async fn move_forward(
        &self,
        git: &GitDriver,
        worktree: &Path,
        target: &Described,
        files: &Path,
        index: &Path,
        base: &Entry,
        workers: &str,
    ) -> Step<bool> {
        let cloner = std::sync::Arc::clone(&self.inner.cloner);
        let (from, to) = (base.directory.join(disk::FILES), files.to_owned());
        blocking(move || cloner.clone_path(&from, &to)).await?;
        if !unchanged(&base.directory).await {
            return Ok(false);
        }
        let (source, target_index, root, id) = (
            base.directory.join(disk::INDEX),
            index.to_owned(),
            files.to_owned(),
            self.inner.ids.v4(),
        );
        let restated =
            blocking(move || disk::restate(&source, &target_index, &root, true, &id)).await?;
        if restated.is_none() {
            return Ok(false);
        }
        let wrote = self
            .write_tree(
                git,
                worktree,
                files,
                index,
                workers,
                Some(&base.tree),
                &target.tree,
            )
            .await?;
        Ok(wrote)
    }

    /// What a clear that was killed left beside the cache: folders named
    /// `<cache>.trash-<uuid>`, and no other.
    async fn remove_left_by_clear(&self) {
        let (cache_dir, now) = (self.inner.cache_dir.clone(), self.inner.clock.now_millis());
        let done = blocking(move || {
            let (Some(parent), Some(name)) = (cache_dir.parent(), cache_dir.file_name()) else {
                return Ok(());
            };
            let Some(name) = name.to_str() else {
                return Ok(());
            };
            let prefix = format!("{name}.trash-");
            for found in disk::names(parent)? {
                let id = found.to_str().and_then(|found| found.strip_prefix(&prefix));
                if id.is_some_and(is_uuid_v4) {
                    disk::remove_if_abandoned(&parent.join(&found), ABANDONED_TRASH_MS, now);
                }
            }
            Ok(())
        })
        .await;
        if let Err(error) = done
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "could not look for what a clear left behind");
        }
    }

    async fn remove_leftovers(&self, bucket: &Path) -> io::Result<()> {
        let (bucket, now) = (bucket.to_owned(), self.inner.clock.now_millis());
        blocking(move || {
            for name in disk::names(&bucket)? {
                let Some(text) = name.to_str().filter(|name| is_leftover(name)) else {
                    continue;
                };
                let age = if text.contains(".trash-") {
                    ABANDONED_TRASH_MS
                } else {
                    ABANDONED_STAGING_MS
                };
                disk::remove_if_abandoned(&bucket.join(&name), age, now);
            }
            Ok(())
        })
        .await
    }

    /// Keeps a few entries of this repository, and drops those of one that has
    /// not been used for a month.
    async fn prune(&self, target: &Described) -> Step<()> {
        let now = self.inner.clock.now_millis();
        let bucket = target.bucket.clone();
        blocking(move || {
            disk::touch(&bucket, now);
            Ok(())
        })
        .await?;
        for entry in self
            .entries(&target.bucket)
            .await
            .into_iter()
            .skip(KEEP_PER_REPOSITORY)
        {
            self.discard(entry.directory).await;
        }
        let (cache_dir, current) = (self.inner.cache_dir.clone(), target.bucket.clone());
        let unused = blocking(move || {
            let mut unused = Vec::new();
            for name in disk::names(&cache_dir)? {
                let Some(text) = name.to_str() else { continue };
                let bucket = cache_dir.join(&name);
                if bucket == current {
                    continue;
                }
                if text.contains(".trash-") {
                    disk::remove_if_abandoned(&bucket, ABANDONED_TRASH_MS, now);
                } else if is_bucket(text)
                    && disk::modified(&bucket)
                        .is_ok_and(|used| now.saturating_sub(used) > UNUSED_REPOSITORY_MS)
                {
                    unused.push(bucket);
                }
            }
            Ok(unused)
        })
        .await?;
        for bucket in unused {
            self.discard(bucket).await;
        }
        self.remove_left_by_clear().await;
        Ok(())
    }
}
