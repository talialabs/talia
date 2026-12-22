//! The search indexes of the folders being searched: one per folder and kind,
//! made at the first request, shared while it is being made, dropped after a
//! quarter of an hour without use (`WorkspaceEntries.ts`).

mod contents;
mod finder;
mod git_grep;
mod glob;
mod grep_query;
mod ignore_file;
mod index;
mod query;
mod ranges;
mod results;
mod symlinks;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_prims::Clock;
use tokio::sync::watch;

pub(crate) use contents::ContentResult;
pub(crate) use grep_query::ContentQuery;
pub(crate) use index::{Index, IndexError, blocking, is_icon_path};
pub(crate) use results::{Entry, Kind, Listing};

use crate::git::Git;

/// An index nobody has used for this long is dropped.
const IDLE: Duration = Duration::from_secs(15 * 60);
/// A refresh that follows a run only keeps an index searched this lately.
const PASSIVE_ACTIVE: Duration = Duration::from_secs(2 * 60);

type Key = (String, bool);
type Made = Result<Arc<Index>, IndexError>;

struct Slot {
    id: u64,
    made: watch::Receiver<Option<Made>>,
    users: usize,
    expires_at: Duration,
    reaping: bool,
}

#[derive(Default)]
struct Registry {
    live: HashMap<Key, Slot>,
    searched: HashMap<Key, Duration>,
    next_id: u64,
}

#[derive(Clone, Default)]
pub(crate) struct Indexes(Arc<Mutex<Registry>>);

/// A use of an index; the idle time runs from the last one's end.
struct Lease {
    indexes: Indexes,
    clock: Arc<dyn Clock>,
    key: Key,
    id: u64,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut registry = self.indexes.lock();
        let Some(slot) = registry.live.get_mut(&self.key).filter(|s| s.id == self.id) else {
            return;
        };
        slot.users -= 1;
        if slot.users > 0 {
            return;
        }
        slot.expires_at = self.clock.monotonic() + IDLE;
        if !slot.reaping
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            slot.reaping = true;
            runtime.spawn(reap(
                self.indexes.clone(),
                Arc::clone(&self.clock),
                self.key.clone(),
                self.id,
            ));
        }
    }
}

/// Drops the slot once it has been idle for [`IDLE`].
async fn reap(indexes: Indexes, clock: Arc<dyn Clock>, key: Key, id: u64) {
    loop {
        let wait = {
            let mut registry = indexes.lock();
            let Some(slot) = registry.live.get_mut(&key).filter(|s| s.id == id) else {
                return;
            };
            if slot.users > 0 {
                slot.reaping = false;
                return;
            }
            let now = clock.monotonic();
            if now >= slot.expires_at {
                registry.live.remove(&key);
                return;
            }
            slot.expires_at - now
        };
        clock.sleep(wait).await;
    }
}

impl Indexes {
    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn invalidate(&self, key: &Key) {
        self.lock().live.remove(key);
    }

    /// Records a search, from which passive refreshes measure idleness.
    pub(crate) fn mark_searched(&self, clock: &dyn Clock, cwd: &str, content: bool) {
        let now = clock.monotonic();
        let mut registry = self.lock();
        registry
            .searched
            .retain(|_, at| now.saturating_sub(*at) < IDLE);
        registry.searched.insert((cwd.to_owned(), content), now);
    }

    /// The index of `cwd`, made now if there is none. Requests that come
    /// while it is being made wait for the same one, and it goes on being
    /// made when they give up. A failure is kept like an index is.
    pub(crate) async fn with<T>(
        &self,
        git: &Git,
        clock: &Arc<dyn Clock>,
        cwd: &str,
        content: bool,
        run: impl AsyncFnOnce(Arc<Index>) -> Result<T, IndexError>,
    ) -> Result<T, IndexError> {
        let key = (cwd.to_owned(), content);
        let (mut made, _lease) = {
            let mut registry = self.lock();
            let registry = &mut *registry;
            let slot = registry.live.entry(key.clone()).or_insert_with(|| {
                registry.next_id += 1;
                let (done, made) = watch::channel(None);
                let (git, clock, cwd) = (git.clone(), Arc::clone(clock), cwd.to_owned());
                tokio::spawn(async move {
                    done.send_replace(Some(Index::make(cwd, content, git, clock).await));
                });
                Slot {
                    id: registry.next_id,
                    made,
                    users: 0,
                    expires_at: Duration::ZERO,
                    reaping: false,
                }
            });
            slot.users += 1;
            let lease = Lease {
                indexes: self.clone(),
                clock: Arc::clone(clock),
                key: key.clone(),
                id: slot.id,
            };
            (slot.made.clone(), lease)
        };
        let index = made
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|made| made.clone());
        match index {
            Some(Ok(index)) => run(index).await,
            Some(Err(error)) => Err(error),
            None => {
                // The task that was making it panicked.
                self.invalidate(&key);
                Err(IndexError::Create {
                    reason: "The search index could not be made.".to_owned(),
                })
            }
        }
    }

    /// `WorkspaceEntries.refresh`: rescans the indexes of `cwd` that are in
    /// use and drops the others.
    pub(crate) async fn refresh(
        &self,
        git: &Git,
        clock: &Arc<dyn Clock>,
        cwd: &str,
        passive: bool,
    ) {
        for content in [false, true] {
            let key = (cwd.to_owned(), content);
            let idle = if passive { PASSIVE_ACTIVE } else { IDLE };
            {
                let mut registry = self.lock();
                if !registry.live.contains_key(&key) {
                    continue;
                }
                let now = clock.monotonic();
                if registry
                    .searched
                    .get(&key)
                    .is_none_or(|at| now.saturating_sub(*at) >= idle)
                {
                    registry.searched.remove(&key);
                    registry.live.remove(&key);
                    continue;
                }
            }
            let refreshed = self
                .with(git, clock, cwd, content, async |index| {
                    index
                        .refresh(passive)
                        .await
                        .map_err(|reason| IndexError::Search { reason })
                })
                .await;
            if refreshed.is_err() {
                self.invalidate(&key);
            }
        }
    }
}
