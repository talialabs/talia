//! One file watcher for the server, shared by whoever wants to know when a
//! file directly in some folder changes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use notify::event::{ModifyKind, RenameMode};
use notify::{Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use talia_prims::Clock;
use talia_watch::WatchThread;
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
    /// Those of them that could not be watched anew: they are listened to, but
    /// the system tells nothing.
    refused: HashSet<PathBuf>,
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

    /// Whether the folder has to be watched because nobody else listens yet, or
    /// in vain.
    fn listen(&self, folder: &Path, events: mpsc::UnboundedSender<FolderEvent>) -> (u64, bool) {
        let mut listeners = self.lock();
        listeners.next += 1;
        let id = listeners.next;
        let refused = listeners.refused.contains(folder);
        let known = listeners.folders.entry(folder.to_owned()).or_default();
        known.push((id, events));
        (id, refused || known.len() == 1)
    }

    /// Whether nobody listens to the folder any more.
    fn leave(&self, folder: &Path, id: u64) -> bool {
        let mut listeners = self.lock();
        let Some(known) = listeners.folders.get_mut(folder) else {
            // Taken out when the folder went away, which the system, still
            // watching one that was renamed, has yet to hear.
            return true;
        };
        known.retain(|(listener, _)| *listener != id);
        let last = known.is_empty();
        if last {
            listeners.folders.remove(folder);
            listeners.refused.remove(folder);
        }
        last
    }
}

/// What a watcher calls with each of its events.
type Received = Box<dyn FnMut(notify::Result<Event>) + Send>;
type AnyWatcher = Box<dyn Watcher + Send>;
/// Makes a watcher. A test gives one that hangs.
type NewWatcher = Arc<dyn Fn(Received, Config) -> notify::Result<AnyWatcher> + Send + Sync>;

fn system(received: Received, config: Config) -> notify::Result<AnyWatcher> {
    Ok(Box::new(RecommendedWatcher::new(received, config)?))
}

struct Inner {
    shared: Shared,
    new: NewWatcher,
    /// Listeners come and go in its jobs too, one after another, so that a
    /// folder somebody leaves while another adds it is not forgotten.
    watcher: WatchThread<Option<AnyWatcher>>,
}

/// Clones share the watcher, which starts with the first folder.
#[derive(Clone)]
pub(crate) struct Folders(Arc<Inner>);

/// The events of one folder, until dropped.
pub(crate) struct FolderWatch {
    pub events: mpsc::UnboundedReceiver<FolderEvent>,
    folder: PathBuf,
    id: u64,
    owner: Weak<Inner>,
}

fn start(shared: Shared, new: &NewWatcher) -> notify::Result<AnyWatcher> {
    // Reading a file must not count: git reads `HEAD` all the time.
    let config = Config::default().with_event_kinds(EventKindMask::CORE);
    let received = move |event: notify::Result<Event>| match event {
        Ok(event) if event.need_rescan() => shared.lost(),
        Ok(event) => shared.received(&event),
        Err(error) => tracing::warn!(%error, "the file watcher failed"),
    };
    new(Box::new(received), config)
}

/// Watches `folder`, with a watcher made for it if there is none.
fn begin(
    watcher: &mut Option<AnyWatcher>,
    shared: &Shared,
    new: &NewWatcher,
    folder: &Path,
) -> notify::Result<()> {
    if let Some(watcher) = watcher {
        // It may still hold the name for a folder that was renamed away or
        // deleted, and would leave it at that.
        let _ = watcher.unwatch(folder);
        return watcher.watch(folder, RecursiveMode::NonRecursive);
    }
    let mut started = start(shared.clone(), new)?;
    started.watch(folder, RecursiveMode::NonRecursive)?;
    *watcher = Some(started);
    Ok(())
}

impl Folders {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::watched_by(Arc::new(system), clock)
    }

    pub(crate) fn watched_by(new: NewWatcher, clock: Arc<dyn Clock>) -> Self {
        Self(Arc::new(Inner {
            shared: Shared::default(),
            new,
            watcher: WatchThread::new(clock),
        }))
    }

    /// Watches the files directly in `folder`. Once this returns no change is
    /// missed. An error too when the system does not answer.
    pub async fn watch(&self, folder: &Path) -> notify::Result<FolderWatch> {
        self.add(folder, false).await
    }

    /// The same after `Changed`: then nobody was taken off the folder, and what
    /// has its name now is watched although others still listen.
    pub async fn watch_again(&self, folder: &Path) -> notify::Result<FolderWatch> {
        self.add(folder, true).await
    }

    async fn add(&self, folder: &Path, anew: bool) -> notify::Result<FolderWatch> {
        let (sender, events) = mpsc::unbounded_channel();
        let shared = self.0.shared.clone();
        let new = Arc::clone(&self.0.new);
        // Weak: the watcher's thread must not keep itself.
        let owner = Arc::downgrade(&self.0);
        let folder = folder.to_owned();
        let added = self.0.watcher.ask(move |watcher| {
            let (id, first) = shared.listen(&folder, sender);
            // From here on its drop takes it back, also when nobody waits for
            // it any more.
            let watch = FolderWatch {
                events,
                folder,
                id,
                owner,
            };
            if first || anew {
                if let Err(error) = begin(watcher, &shared, &new, &watch.folder) {
                    // Now, not with its drop: the next to add the folder would
                    // take it for a watched one.
                    if !shared.leave(&watch.folder, id) {
                        shared.lock().refused.insert(watch.folder.clone());
                    }
                    return Err(error);
                }
                shared.lock().refused.remove(&watch.folder);
            }
            Ok(watch)
        });
        added.await
    }
}

impl Drop for FolderWatch {
    /// Only sends word: the system may take its time, or never answer.
    fn drop(&mut self) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let shared = owner.shared.clone();
        let (folder, id) = (std::mem::take(&mut self.folder), self.id);
        owner.watcher.tell(move |watcher| {
            if shared.leave(&folder, id)
                && let Some(watcher) = watcher
            {
                // Fails when the folder went away first.
                let _ = watcher.unwatch(&folder);
            }
        });
    }
}

#[cfg(test)]
impl Default for Folders {
    fn default() -> Self {
        Self::new(Arc::new(talia_prims::SystemClock::new()))
    }
}

#[cfg(test)]
impl Folders {
    /// Ends the system's watch without telling anybody, as when the events
    /// that told of its end were lost.
    pub(crate) fn deafen(&self, folder: &Path) -> bool {
        let folder = folder.to_owned();
        let (answer, answered) = std::sync::mpsc::channel();
        self.0.watcher.tell(move |watcher| {
            let watcher = watcher.as_mut();
            let _ = answer.send(watcher.is_some_and(|it| it.unwatch(&folder).is_ok()));
        });
        answered.recv().unwrap()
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

/// A watcher whose calls do not return, as on a Mac when the end of its thread
/// was lost.
#[cfg(test)]
pub(crate) mod hanging {
    use std::sync::Condvar;

    use super::*;

    /// While it is shut no call returns.
    #[derive(Default)]
    pub(crate) struct Gate {
        shut: Mutex<bool>,
        moved: Condvar,
        /// The folder whose watch is refused.
        refused: Mutex<Option<PathBuf>>,
    }

    impl Gate {
        pub fn shut(&self, shut: bool) {
            *self.shut.lock().unwrap() = shut;
            self.moved.notify_all();
        }

        pub fn refuse(&self, folder: Option<&Path>) {
            *self.refused.lock().unwrap() = folder.map(Path::to_owned);
        }

        fn pass(&self) {
            let shut = self.shut.lock().unwrap();
            drop(self.moved.wait_while(shut, |shut| *shut).unwrap());
        }
    }

    struct Gated(Arc<Gate>, AnyWatcher);

    impl Watcher for Gated {
        fn new<F: notify::EventHandler>(_: F, _: Config) -> notify::Result<Self> {
            Err(notify::Error::generic("made by `folders`"))
        }

        fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
            self.0.pass();
            if self.0.refused.lock().unwrap().as_deref() == Some(path) {
                return Err(notify::Error::generic("refused"));
            }
            self.1.watch(path, mode)
        }

        fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
            self.0.pass();
            self.1.unwatch(path)
        }

        fn kind() -> notify::WatcherKind {
            RecommendedWatcher::kind()
        }
    }

    pub(crate) fn folders(gate: &Arc<Gate>, clock: Arc<dyn Clock>) -> Folders {
        let gate = Arc::clone(gate);
        let new = move |received: Received, config: Config| {
            let watcher = system(received, config)?;
            Ok(Box::new(Gated(Arc::clone(&gate), watcher)) as AnyWatcher)
        };
        Folders::watched_by(Arc::new(new), clock)
    }

    /// Runs `test` on a runtime with one thread. Fails when that is held up,
    /// where the test itself would only hang.
    pub(crate) fn on_one_thread<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            runtime.enable_all().build().unwrap().block_on(test());
            let _ = done.send(());
        });
        let ended = ended.recv_timeout(std::time::Duration::from_secs(60));
        ended.expect("the test failed, or the runtime's only thread was held up");
    }
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;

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
        let mut one = folders.watch(&folder).await.unwrap();
        std::fs::rename(&folder, top.join("away")).unwrap();
        while next(&mut one).await != FolderEvent::Gone {}

        // While the old watch is still held, as by a task that has not yet
        // heard.
        std::fs::create_dir(&folder).unwrap();
        let mut two = folders.watch(&folder).await.unwrap();
        std::fs::write(folder.join("index"), "x").unwrap();
        assert!(matches!(next(&mut two).await, FolderEvent::File { .. }));
        drop(two);
        drop(one);

        let mut three = folders.watch(&folder).await.unwrap();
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
        let mut one = folders.watch(&folder).await.unwrap();
        let two = folders.watch(&folder).await.unwrap();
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
        assert!(is_missing(&folders.watch(&folder).await.err().unwrap()));
        std::fs::create_dir(&folder).unwrap();
        let mut again = folders.watch(&folder).await.unwrap();
        std::fs::write(folder.join("index"), "x").unwrap();
        let mut heard = next(&mut again).await;
        // A Mac may tell again that the one before was removed.
        while cfg!(target_os = "macos") && heard == FolderEvent::Changed {
            heard = next(&mut again).await;
        }
        assert!(matches!(heard, FolderEvent::File { .. }), "{heard:?}");
    }
    #[test]
    fn a_watcher_that_hangs_holds_up_nobody_and_leaves_no_watch() {
        hanging::on_one_thread(|| async {
            let top = tempfile::tempdir().unwrap();
            let top = top.path().canonicalize().unwrap();
            let [a, b, c] = ["a", "b", "c"].map(|name| top.join(name));
            for folder in [&a, &b, &c] {
                std::fs::create_dir(folder).unwrap();
            }
            let gate = Arc::new(hanging::Gate::default());
            let clock = ManualClock::default();
            let folders = hanging::folders(&gate, Arc::new(clock.clone()));
            let one = folders.watch(&a).await.unwrap();

            gate.shut(true);
            // Its unwatch hangs from here on.
            drop(one);
            // One who goes away while waiting, one who waits to the end, and
            // one who comes when it is known.
            tokio::select! {
                biased;
                _ = folders.watch(&b) => panic!("it was answered"),
                () = tokio::task::yield_now() => {}
            }
            let (given_up, ()) = tokio::join!(folders.watch(&b), clock.advance(talia_watch::LIMIT));
            assert!(given_up.is_err());
            assert!(folders.watch(&c).await.is_err());

            gate.shut(false);
            let mut watch = loop {
                match folders.watch(&c).await {
                    Ok(watch) => break watch,
                    Err(_) => tokio::task::yield_now().await,
                }
            };
            std::fs::write(c.join("index"), "x").unwrap();
            assert!(matches!(next(&mut watch).await, FolderEvent::File { .. }));
            for left in [&a, &b] {
                assert!(!folders.deafen(left), "{left:?} is still watched");
            }
        });
    }

    /// One still listens, but the system lost the folder: the next to come has
    /// it watched.
    #[tokio::test]
    async fn a_folder_that_was_refused_anew_is_watched_for_the_next() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let gate = Arc::new(hanging::Gate::default());
        let folders = hanging::folders(&gate, Arc::new(ManualClock::default()));
        let _one = folders.watch(&folder).await.unwrap();
        gate.refuse(Some(&folder));
        assert!(folders.watch_again(&folder).await.is_err());
        gate.refuse(None);
        let mut two = folders.watch(&folder).await.unwrap();
        std::fs::write(folder.join("index"), "x").unwrap();
        assert!(matches!(next(&mut two).await, FolderEvent::File { .. }));
    }

    /// The one who comes next is not told that a folder is watched when it is
    /// not.
    #[tokio::test]
    async fn a_folder_that_could_not_be_watched_is_tried_again() {
        let top = tempfile::tempdir().unwrap();
        let folder = top.path().canonicalize().unwrap().join("missing");
        let folders = Folders::default();
        let (one, two) = tokio::join!(folders.watch(&folder), folders.watch(&folder));
        assert!(is_missing(&one.err().unwrap()));
        assert!(is_missing(&two.err().unwrap()));
    }
}
