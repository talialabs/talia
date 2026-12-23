//! One file watcher for the server, shared by whoever wants to know when a
//! file directly in some folder changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use notify::event::{ModifyKind, RenameMode};
use notify::{
    Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher as _,
};
use tokio::sync::mpsc;

/// Something happened to a file in a watched folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FolderEvent {
    File {
        name: String,
        /// Deleted, or renamed to something else.
        removed: bool,
    },
    /// The folder itself is gone, and nothing more will come.
    Gone,
    /// Events were lost, so anything may have changed: the folder may be gone,
    /// or be another of the same name than the one watched.
    Changed,
}

type Listener = (u64, mpsc::UnboundedSender<FolderEvent>);

#[derive(Default)]
struct Listeners {
    next: u64,
    folders: HashMap<PathBuf, Vec<Listener>>,
}

/// Apart from the watcher itself: it calls in from its own thread, on which
/// adding a folder waits.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Listeners>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Listeners> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn received(&self, event: &Event) {
        let removed = matches!(
            event.kind,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From))
        );
        let mut listeners = self.lock();
        for path in &event.paths {
            if removed && let Some(known) = listeners.folders.get(path) {
                // macOS can tell of the end of a folder again after another
                // was made under its name and watched: with one there, which
                // one is meant cannot be told.
                let unsure = cfg!(target_os = "macos") && path.is_dir();
                let told = if unsure {
                    FolderEvent::Changed
                } else {
                    FolderEvent::Gone
                };
                for (_, listener) in known {
                    let _ = listener.send(told.clone());
                }
                if !unsure {
                    listeners.folders.remove(path);
                }
            }
            let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            for (_, listener) in listeners.folders.get(folder).into_iter().flatten() {
                let _ = listener.send(FolderEvent::File {
                    name: name.to_string_lossy().into_owned(),
                    removed,
                });
            }
        }
    }

    fn lost(&self) {
        for (_, listener) in self.lock().folders.values().flatten() {
            let _ = listener.send(FolderEvent::Changed);
        }
    }
}

struct Inner {
    shared: Shared,
    watcher: Mutex<Option<RecommendedWatcher>>,
}

/// Clones share the watcher, which starts with the first folder.
#[derive(Clone)]
pub(crate) struct Folders(Arc<Inner>);

impl Default for Folders {
    fn default() -> Self {
        Self(Arc::new(Inner {
            shared: Shared::default(),
            watcher: Mutex::new(None),
        }))
    }
}

/// The events of one folder, until dropped.
pub(crate) struct FolderWatch {
    pub events: mpsc::UnboundedReceiver<FolderEvent>,
    folder: PathBuf,
    id: u64,
    owner: Weak<Inner>,
}

impl Inner {
    fn watcher(&self) -> MutexGuard<'_, Option<RecommendedWatcher>> {
        self.watcher.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self) -> notify::Result<RecommendedWatcher> {
        let shared = self.shared.clone();
        // Reading a file must not count: git reads `HEAD` all the time.
        let config = Config::default().with_event_kinds(EventKindMask::CORE);
        RecommendedWatcher::new(
            move |event: notify::Result<Event>| match event {
                Ok(event) if event.need_rescan() => shared.lost(),
                Ok(event) => shared.received(&event),
                Err(error) => tracing::warn!(%error, "the file watcher failed"),
            },
            config,
        )
    }

    /// Whether the folder has to be watched because nobody else listens yet.
    fn listen(&self, folder: &Path, events: mpsc::UnboundedSender<FolderEvent>) -> (u64, bool) {
        let mut listeners = self.shared.lock();
        listeners.next += 1;
        let id = listeners.next;
        let known = listeners.folders.entry(folder.to_owned()).or_default();
        known.push((id, events));
        (id, known.len() == 1)
    }

    /// Whether nobody listens to the folder any more.
    fn leave(&self, folder: &Path, id: u64) -> bool {
        let mut listeners = self.shared.lock();
        let Some(known) = listeners.folders.get_mut(folder) else {
            // Taken out when the folder went away, which the system, still
            // watching one that was renamed, has yet to hear.
            return true;
        };
        known.retain(|(listener, _)| *listener != id);
        let last = known.is_empty();
        if last {
            listeners.folders.remove(folder);
        }
        last
    }
}

impl Folders {
    /// Watches the files directly in `folder`. Once this returns no change is
    /// missed.
    pub fn watch(&self, folder: &Path) -> notify::Result<FolderWatch> {
        self.add(folder, false)
    }

    /// The same after `Gone`, or with `lost` after `Changed`: then nobody was
    /// taken off the folder, and what has its name now is watched although
    /// others still listen.
    pub fn watch_again(&self, folder: &Path, lost: bool) -> notify::Result<FolderWatch> {
        self.add(folder, lost)
    }

    fn add(&self, folder: &Path, anew: bool) -> notify::Result<FolderWatch> {
        let (sender, events) = mpsc::unbounded_channel();
        // Held throughout, so that a folder somebody leaves meanwhile is not
        // forgotten after it was added here.
        let mut watcher = self.0.watcher();
        let (id, first) = self.0.listen(folder, sender);
        if first || anew {
            let added = match watcher.as_mut() {
                Some(watcher) => {
                    // It may still hold the name for a folder that was renamed
                    // away or deleted, and would leave it at that.
                    let _ = watcher.unwatch(folder);
                    watcher.watch(folder, RecursiveMode::NonRecursive)
                }
                None => self.0.start().and_then(|mut started| {
                    started.watch(folder, RecursiveMode::NonRecursive)?;
                    *watcher = Some(started);
                    Ok(())
                }),
            };
            if let Err(error) = added {
                self.0.leave(folder, id);
                return Err(error);
            }
        }
        Ok(FolderWatch {
            events,
            folder: folder.to_owned(),
            id,
            owner: Arc::downgrade(&self.0),
        })
    }
}

impl Drop for FolderWatch {
    fn drop(&mut self) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut watcher = owner.watcher();
        if owner.leave(&self.folder, self.id)
            && let Some(watcher) = watcher.as_mut()
        {
            // Fails when the folder went away first.
            let _ = watcher.unwatch(&self.folder);
        }
    }
}

#[cfg(test)]
impl Folders {
    /// Ends the system's watch without telling anybody, as when the events
    /// that told of its end were lost.
    pub(crate) fn deafen(&self, folder: &Path) -> bool {
        let mut watcher = self.0.watcher();
        watcher
            .as_mut()
            .is_some_and(|watcher| watcher.unwatch(folder).is_ok())
    }

    /// As when the system's queue of events overflows.
    pub(crate) fn lose(&self) {
        self.0.shared.lost();
    }
}

/// Whether a folder could not be watched because it is not there.
pub(crate) fn is_missing(error: &notify::Error) -> bool {
    match &error.kind {
        notify::ErrorKind::PathNotFound => true,
        notify::ErrorKind::Io(error) => error.kind() == std::io::ErrorKind::NotFound,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn next(watch: &mut FolderWatch) -> FolderEvent {
        let heard = tokio::time::timeout(LIMIT, watch.events.recv()).await;
        heard.expect("an event").expect("the watch goes on")
    }

    /// Far beyond what an event takes.
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

    /// A folder that was renamed away is let go of, and what has its name
    /// next is heard.
    #[tokio::test]
    async fn a_folder_renamed_away_leaves_no_watch() {
        let top = tempfile::tempdir().unwrap();
        let top = top.path().canonicalize().unwrap();
        let folder = top.join("watched");
        std::fs::create_dir(&folder).unwrap();
        let folders = Folders::default();
        let mut one = folders.watch(&folder).unwrap();
        std::fs::rename(&folder, top.join("away")).unwrap();
        while next(&mut one).await != FolderEvent::Gone {}

        // While the old watch is still held, as by a task that has not yet
        // heard.
        std::fs::create_dir(&folder).unwrap();
        let mut two = folders.watch(&folder).unwrap();
        std::fs::write(folder.join("index"), "x").unwrap();
        assert!(matches!(next(&mut two).await, FolderEvent::File { .. }));
        drop(two);
        drop(one);

        let mut three = folders.watch(&folder).unwrap();
        std::fs::rename(&folder, top.join("away again")).unwrap();
        while next(&mut three).await != FolderEvent::Gone {}
        drop(three);
        assert!(!folders.deafen(&folder), "the system still watched it");
    }

    #[tokio::test]
    async fn says_what_happens_to_the_files_of_a_folder() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let folders = Folders::default();
        let mut one = folders.watch(&folder).unwrap();
        let two = folders.watch(&folder).unwrap();
        drop(two);

        std::fs::write(folder.join("HEAD.lock"), "x").unwrap();
        assert_eq!(
            next(&mut one).await,
            FolderEvent::File {
                name: "HEAD.lock".into(),
                removed: false
            }
        );
        std::fs::remove_file(folder.join("HEAD.lock")).unwrap();
        loop {
            if let FolderEvent::File { removed: true, .. } = next(&mut one).await {
                break;
            }
        }
        std::fs::remove_dir(&folder).unwrap();
        while next(&mut one).await != FolderEvent::Gone {}
        drop(one);
        assert!(is_missing(&folders.watch(&folder).err().unwrap()));
        std::fs::create_dir(&folder).unwrap();
        let mut again = folders.watch(&folder).unwrap();
        std::fs::write(folder.join("index"), "x").unwrap();
        let mut heard = next(&mut again).await;
        // A Mac may tell again that the one before was removed.
        while cfg!(target_os = "macos") && heard == FolderEvent::Changed {
            heard = next(&mut again).await;
        }
        assert!(matches!(heard, FolderEvent::File { .. }), "{heard:?}");
    }
}
