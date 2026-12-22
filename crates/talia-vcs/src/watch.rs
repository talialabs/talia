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
            if removed && let Some(gone) = listeners.folders.get(path) {
                for (_, listener) in gone {
                    let _ = listener.send(FolderEvent::Gone);
                }
                listeners.folders.remove(path);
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

    /// Events were lost, so anything may have changed.
    fn lost(&self) {
        for (_, listener) in self.lock().folders.values().flatten() {
            let _ = listener.send(FolderEvent::File {
                name: "HEAD".to_owned(),
                removed: false,
            });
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

    /// Whether that was the last listener of the folder.
    fn leave(&self, folder: &Path, id: u64) -> bool {
        let mut listeners = self.shared.lock();
        let Some(known) = listeners.folders.get_mut(folder) else {
            return false;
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
        let (sender, events) = mpsc::unbounded_channel();
        // Held throughout, so that a folder somebody leaves meanwhile is not
        // forgotten after it was added here.
        let mut watcher = self.0.watcher();
        let (id, first) = self.0.listen(folder, sender);
        if first {
            let added = match watcher.as_mut() {
                Some(watcher) => watcher.watch(folder, RecursiveMode::NonRecursive),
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
        watch.events.recv().await.expect("the watch goes on")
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
        assert!(matches!(next(&mut again).await, FolderEvent::File { .. }));
    }
}
