//! Watches where `HEAD` of a followed folder is, so that a checkout, commit or
//! `git init` in a terminal shows at once.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_git::refresh::{checkout_retry_delay, head_event, reftable_event};
use tokio::sync::{mpsc, watch};

use super::state::HeadWatch;
use super::{Inner, RemoteRefresh};
use crate::error::Result;
use crate::watch::{FolderEvent, FolderWatch, is_missing};

const INIT_PROBE_INTERVAL: Duration = Duration::from_millis(100);
const INIT_PROBES: usize = 51;
/// How soon a folder that could not be watched is tried again; twice as long
/// each time.
const WATCH_AGAIN: Duration = Duration::from_secs(1);
const WATCH_AGAIN_AT_MOST: Duration = Duration::from_secs(30);

/// One subscriber's share of the folder's watch.
pub(super) struct WatchHold {
    inner: Arc<Inner>,
    cwd: String,
}

async fn is_folder(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|found| found.is_dir())
}

/// The `reftable` folders of a repository that keeps its refs there: such a
/// checkout never rewrites `HEAD`.
async fn reftable_folders(git_dir: &Path) -> Vec<PathBuf> {
    let own = git_dir.join("reftable");
    if !is_folder(&own).await {
        return Vec::new();
    }
    let mut folders = vec![own];
    if let Ok(common) = tokio::fs::read_to_string(git_dir.join("commondir")).await
        && !common.trim().is_empty()
    {
        let shared = git_dir.join(common.trim()).join("reftable");
        let shared = tokio::fs::canonicalize(&shared).await.unwrap_or(shared);
        if !folders.contains(&shared) && is_folder(&shared).await {
            folders.push(shared);
        }
    }
    folders
}

/// What the watches of a git folder have to say.
enum Heard {
    /// A file was written or removed; whether that may have moved `HEAD`.
    File(bool),
    /// A watched folder is gone, or with `lost` events were dropped: the git
    /// folder has to be looked at again.
    Folder { lost: bool },
}

/// The next event of whichever watch has one; `None` once `head` ended.
async fn next_event(head: &mut FolderWatch, reftables: &mut Vec<FolderWatch>) -> Option<Heard> {
    loop {
        let reftable = async {
            if reftables.is_empty() {
                return std::future::pending().await;
            }
            let events = reftables
                .iter_mut()
                .map(|watch| Box::pin(watch.events.recv()));
            let (event, at, _) = futures_util::future::select_all(events).await;
            (event, at)
        };
        tokio::select! {
            event = head.events.recv() => {
                return Some(match event? {
                    FolderEvent::Gone => Heard::Folder { lost: false },
                    FolderEvent::Changed => Heard::Folder { lost: true },
                    FolderEvent::File { name, removed } => Heard::File(head_event(&name, removed)),
                });
            }
            (event, at) = reftable => match event {
                Some(FolderEvent::File { name, removed }) => {
                    return Some(Heard::File(reftable_event(&name, removed)));
                }
                Some(FolderEvent::Gone) => return Some(Heard::Folder { lost: false }),
                Some(FolderEvent::Changed) => return Some(Heard::Folder { lost: true }),
                None => {
                    drop(reftables.remove(at));
                }
            }
        }
    }
}

/// Everything one watch does, for as long as somebody follows the folder.
struct Watching {
    inner: Arc<Inner>,
    cwd: String,
    id: u64,
    /// Dropped once subscribers need not wait any longer.
    ready: Mutex<Option<watch::Sender<()>>>,
}

/// The watches of a git folder.
struct GitWatch {
    head: FolderWatch,
    reftables: Vec<FolderWatch>,
    /// It took more than one try, and `HEAD` may have moved meanwhile.
    late: bool,
    /// Why a folder of the reftables is not among them.
    refused: Option<notify::Error>,
}

impl Watching {
    /// Subscribers need not wait any longer.
    fn release(&self) {
        let mut ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        *ready = None;
    }

    /// Watches `folder`, with `lost` after events were lost.
    async fn watch_once(&self, folder: &Path, lost: bool) -> notify::Result<FolderWatch> {
        let folders = &self.inner.folders;
        if lost {
            folders.watch_again(folder).await
        } else {
            folders.watch(folder).await
        }
    }

    /// The same until it works. Refused or not answered it tries again for as long as somebody follows
    /// the folder, who is not kept waiting for it: true when it had to. `None`
    /// when the folder is gone.
    async fn watched(&self, folder: &Path, lost: bool) -> Option<(FolderWatch, bool)> {
        let mut late = false;
        let mut gap = WATCH_AGAIN;
        loop {
            match self.watch_once(folder, lost).await {
                Ok(watch) => return Some((watch, late)),
                Err(error) if is_missing(&error) => return None,
                Err(error) => {
                    if !late {
                        tracing::warn!(%error, "could not watch a folder of a repository, trying again");
                    }
                    late = true;
                    self.release();
                }
            }
            self.inner.clock.sleep(gap).await;
            gap = (gap * 2).min(WATCH_AGAIN_AT_MOST);
        }
    }

    /// Waits for `git init` in a plain folder. `None` when the folder is gone.
    async fn wait_for_repository(&self) -> Option<PathBuf> {
        let folder = PathBuf::from(&self.cwd);
        let (mut watch, _) = self.watched(&folder, false).await?;
        self.release();
        // One made before the watch began sent no event, and may be unfinished.
        let mut look = tokio::fs::try_exists(folder.join(".git"))
            .await
            .unwrap_or(false);
        loop {
            // Git knows the repository only once `HEAD` and the refs are there.
            for _ in 0..if look { INIT_PROBES } else { 0 } {
                if let Ok(Some(head)) = self.inner.workflow.git.head_path(&folder).await {
                    return Some(head);
                }
                self.inner.clock.sleep(INIT_PROBE_INTERVAL).await;
            }
            let lost = match watch.events.recv().await? {
                FolderEvent::File { name, removed } => {
                    look = name == ".git" && !removed;
                    continue;
                }
                FolderEvent::Gone => false,
                FolderEvent::Changed => true,
            };
            if !is_folder(&folder).await {
                return None;
            }
            (watch, _) = self.watched(&folder, lost).await?;
            look = tokio::fs::try_exists(folder.join(".git"))
                .await
                .unwrap_or(false);
        }
    }

    /// Watches the git folder, and where it keeps reftables those folders too.
    /// `None` when there is no git folder. `lost` as for [`Self::watched`].
    async fn watch_git_dir(&self, git_dir: &Path, lost: bool) -> Option<GitWatch> {
        let (head, late) = self.watched(git_dir, lost).await?;
        let mut reftables = Vec::new();
        let mut refused = None;
        for folder in reftable_folders(git_dir).await {
            // Once: what is watched is to be heard meanwhile.
            match self.watch_once(&folder, lost).await {
                Ok(watch) => reftables.push(watch),
                Err(error) if is_missing(&error) => {}
                Err(error) => refused = Some(error),
            }
        }
        Some(GitWatch {
            head,
            reftables,
            late,
            refused,
        })
    }

    /// The same after `gap`, for the folders that were refused. Those that are
    /// watched already cost nothing.
    async fn watch_rest(
        &self,
        git_dir: &Path,
        lost: bool,
        gap: Option<Duration>,
    ) -> Option<GitWatch> {
        if let Some(gap) = gap {
            self.inner.clock.sleep(gap).await;
        }
        self.watch_git_dir(git_dir, lost).await
    }

    async fn run(self) {
        let folder = Path::new(&self.cwd).to_owned();
        let existing = match self.inner.workflow.git.head_path(&folder).await {
            Ok(head) => head,
            Err(_) => return,
        };
        let is_new = existing.is_none();
        let head = match existing {
            Some(head) => head,
            None => match self.wait_for_repository().await {
                Some(head) => head,
                None => return,
            },
        };
        let Some(git_dir) = head.parent() else {
            return;
        };
        let Some(found) = self.watch_git_dir(git_dir, false).await else {
            return;
        };
        let GitWatch {
            mut head,
            mut reftables,
            late,
            refused,
        } = found;
        if let Some(error) = &refused {
            tracing::warn!(%error, "could not watch the refs, trying again");
        }
        self.mark(|watch| watch.watching = refused.is_none());
        self.release();

        // Room for one: a rebase moves `HEAD` many times, and what arrives
        // during a read is answered by one more.
        let (moved, mut moves) = mpsc::channel::<()>(1);
        let (published, mut publications) = mpsc::channel::<()>(1);
        // It may have moved before the watch of a new repository, or a late one, began.
        if is_new || late {
            self.head_moved();
            let _ = moved.try_send(());
        }
        let watching = &self;
        let events = async {
            let mut open = true;
            // The watch that takes the place of this one, with whether events
            // were lost. This one is heard until it is there.
            let mut next = None;
            let mut any_lost = false;
            let mut gap = WATCH_AGAIN;
            if refused.is_some() {
                next = Some(Box::pin(watching.watch_rest(git_dir, false, Some(gap))));
            }
            while open || next.is_some() {
                let relevant = tokio::select! {
                    heard = next_event(&mut head, &mut reftables), if open => match heard {
                        Some(Heard::File(relevant)) => relevant,
                        // Upstream goes on as long as the folder is there
                        // (`watchHead`); one that was made again is another to
                        // the system.
                        Some(Heard::Folder { lost }) => {
                            watching.mark(|watch| watch.watching = false);
                            any_lost |= lost;
                            next = Some(Box::pin(watching.watch_rest(git_dir, any_lost, None)));
                            false
                        }
                        None => {
                            open = false;
                            false
                        }
                    },
                    found = async {
                        match &mut next {
                            Some(next) => next.await,
                            None => std::future::pending().await,
                        }
                    } => {
                        next = None;
                        if let Some(found) = found {
                            (head, reftables) = (found.head, found.reftables);
                            any_lost = false;
                            open = true;
                            let refused = found.refused.is_some();
                            watching.mark(|watch| watch.watching = !refused);
                            if refused {
                                gap = (gap * 2).min(WATCH_AGAIN_AT_MOST);
                                let rest = watching.watch_rest(git_dir, false, Some(gap));
                                next = Some(Box::pin(rest));
                            } else {
                                gap = WATCH_AGAIN;
                            }
                            // With a folder missing too: it is all that tells
                            // of its changes.
                            true
                        } else {
                            open = false;
                            // Lost events may have told of the removal.
                            any_lost
                        }
                    }
                };
                if relevant {
                    watching.head_moved();
                    let _ = moved.try_send(());
                }
            }
            drop(moved);
        };
        let branch = async {
            while moves.recv().await.is_some() {
                watching.retried(|| watching.publish_branch()).await;
                let _ = published.try_send(());
            }
            drop(published);
        };
        // The branch does not wait for the slower reads.
        let status = async {
            while publications.recv().await.is_some() {
                watching.retried(|| watching.reconcile()).await;
            }
        };
        tokio::join!(events, branch, status);
    }

    fn mark(&self, change: impl FnOnce(&mut HeadWatch)) {
        let mut state = self.inner.state();
        if let Some(folder) = state.folders.get_mut(&self.cwd)
            && let Some(watch) = &mut folder.watch
            && watch.id == self.id
        {
            change(watch);
        }
    }

    /// At once, since the cache has the old branch until it is read again.
    fn head_moved(&self) {
        let mut state = self.inner.state();
        let folder = state.folder(&self.cwd);
        folder.confirmed_under = None;
        folder.head_generation += 1;
    }

    /// A held `index.lock` fails a read, and its removal is no event, so this
    /// tries until it works.
    async fn retried<F: Future<Output = Result<()>>>(&self, read: impl Fn() -> F) {
        let mut attempt = 0;
        while let Err(error) = read().await {
            tracing::debug!(%error, "could not read a checkout that moved");
            self.inner.clock.sleep(checkout_retry_delay(attempt)).await;
            attempt = attempt.saturating_add(1);
        }
    }

    fn is_detailed(&self) -> bool {
        self.inner.state().folder(&self.cwd).detailed > 0
    }

    async fn publish_branch(&self) -> Result<()> {
        if !self.is_detailed() {
            return self.inner.refresh_branch(&self.cwd).await.map(drop);
        }
        let (branch, observation) = self.inner.head_branch(&self.cwd).await?;
        self.inner.publish_branch(&self.cwd, branch, observation);
        Ok(())
    }

    /// The remote part without a fetch, so that the new branch comes with its
    /// own counts.
    async fn reconcile(&self) -> Result<()> {
        if !self.is_detailed() {
            return Ok(());
        }
        if self.inner.cached_remote(&self.cwd).is_some() {
            let refresh = RemoteRefresh::default();
            return self.inner.refresh_remote(&self.cwd, refresh).await;
        }
        self.inner.refresh_local(&self.cwd).await.map(drop)
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.mark(|watch| {
            watch.finished = true;
            watch.watching = false;
        });
    }
}

impl Inner {
    /// Watches `cwd` until the last hold is dropped. Returns once a checkout
    /// can no longer go unseen.
    pub(super) async fn hold_watch(self: &Arc<Self>, cwd: &str) -> WatchHold {
        let (hold, mut ready) = {
            let mut state = self.state();
            let id = state.next();
            let folder = state.folder(cwd);
            let count = folder.watch.as_ref().map_or(0, |watch| watch.count);
            let live = folder.watch.as_mut().filter(|watch| !watch.finished);
            let ready = if let Some(watch) = live {
                watch.count += 1;
                watch.ready.clone()
            } else {
                let (sender, ready) = watch::channel(());
                folder.watch = Some(HeadWatch {
                    id,
                    count: count + 1,
                    watching: false,
                    finished: false,
                    ready: ready.clone(),
                    task: None,
                });
                let watching = Watching {
                    inner: Arc::clone(self),
                    cwd: cwd.to_owned(),
                    id,
                    ready: Mutex::new(Some(sender)),
                };
                let task = tokio::spawn(watching.run()).abort_handle();
                if let Some(watch) = &mut folder.watch {
                    watch.task = Some(task);
                }
                ready
            };
            let hold = WatchHold {
                inner: Arc::clone(self),
                cwd: cwd.to_owned(),
            };
            (hold, ready)
        };
        // Nothing is ever sent; it closes.
        let _ = ready.changed().await;
        hold
    }
}

impl Drop for WatchHold {
    fn drop(&mut self) {
        let mut state = self.inner.state();
        let Some(folder) = state.folders.get_mut(&self.cwd) else {
            return;
        };
        let Some(watch) = &mut folder.watch else {
            return;
        };
        watch.count -= 1;
        if watch.count == 0 {
            if let Some(task) = &watch.task {
                task.abort();
            }
            if folder.confirmed_under == Some(watch.id) {
                folder.confirmed_under = None;
            }
            folder.watch = None;
        }
        state.trim();
    }
}
