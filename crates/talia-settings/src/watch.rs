//! Edits of `settings.json` and `keybindings.json` made beside the server
//! (upstream's `startWatcher`s). As upstream, the folders of the files are
//! watched, also those that links lead to, and a file is read once it has
//! stopped changing for 100 ms. What nothing tells of, such as another folder
//! put in the place of a watched one, is found by a look every two seconds.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher as _};
use talia_prims::SystemClock;
use talia_watch::WatchThread;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::keybindings::Keybindings;
use crate::service::SettingsService;

/// Between two looks that nothing asked for: a server on a laptop should not wake it up more often.
const EVERY: Duration = Duration::from_secs(2);
/// How long a changed file has to stay as it is to be read.
const SETTLED: Duration = Duration::from_millis(100);

/// What tells one version of the file from the next, through a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
}

/// `None` for a file that is not there.
pub(crate) fn fingerprint(path: &Path) -> Option<Fingerprint> {
    let metadata = fs::metadata(path).ok()?;
    Some(Fingerprint {
        device: metadata.dev(),
        inode: metadata.ino(),
        length: metadata.len(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
    })
}

/// One file as it was last read.
pub(crate) struct Watched {
    seen: Option<Fingerprint>,
}

impl Watched {
    /// To be taken before the file is read, so that no later edit goes
    /// unnoticed.
    pub(crate) fn new(path: &Path) -> Self {
        Self {
            seen: fingerprint(path),
        }
    }

    /// Whether the file changed since it was seen. Waits for a file that is
    /// still being written.
    async fn changed(&mut self, path: &Path) -> bool {
        let mut now = fingerprint(path);
        if now == self.seen {
            return false;
        }
        loop {
            tokio::time::sleep(SETTLED).await;
            let again = fingerprint(path);
            if again == now {
                break;
            }
            now = again;
        }
        self.seen = now;
        true
    }
}

/// A folder and which one stands there: a watch stays with the folder it was
/// made on.
type Standing = (PathBuf, u64, u64);

/// The watch on the folders of some files.
struct Folders {
    files: [PathBuf; 2],
    names: Vec<OsString>,
    standing: Vec<Standing>,
    watcher: WatchThread<Option<RecommendedWatcher>>,
    told: Arc<Notify>,
}

impl Folders {
    fn new(files: [PathBuf; 2]) -> Self {
        Self {
            files,
            names: Vec::new(),
            standing: Vec::new(),
            // The real time, as everywhere in this file.
            watcher: WatchThread::new(Arc::new(SystemClock::new())),
            told: Arc::default(),
        }
    }

    /// Watches the folders the files are in now, and are linked to.
    async fn arm(&mut self) {
        let mut names: Vec<OsString> = Vec::new();
        let mut standing: Vec<Standing> = Vec::new();
        let linked = self
            .files
            .iter()
            .filter_map(|file| file.canonicalize().ok());
        for file in self.files.iter().cloned().chain(linked) {
            let (Some(name), Some(folder)) = (file.file_name(), file.parent()) else {
                continue;
            };
            if !names.iter().any(|known| known == name) {
                names.push(name.to_owned());
            }
            if let Ok(info) = fs::metadata(folder) {
                let folder = (folder.to_owned(), info.dev(), info.ino());
                if !standing.contains(&folder) {
                    standing.push(folder);
                }
            }
        }
        if standing == self.standing && names == self.names {
            return;
        }
        // Tried once for each set of folders: what cannot be watched is looked at.
        let (folders, wanted) = (standing.clone(), names.clone());
        let told = self.told.clone();
        let made = self.watcher.put(move || watched(&folders, wanted, told));
        if let Err(error) = made.await {
            tracing::warn!(%error, "the settings files are not watched");
        }
        self.standing = standing;
        self.names = names;
    }
}

/// The database is in the same folder. Its writes are left out where the system
/// tells when a file that was written is closed.
fn kinds() -> EventKindMask {
    let written = if cfg!(target_os = "linux") {
        EventKindMask::ACCESS_CLOSE
    } else {
        EventKindMask::MODIFY_DATA
    };
    EventKindMask::CREATE | EventKindMask::REMOVE | EventKindMask::MODIFY_NAME | written
}

fn watched(
    folders: &[Standing],
    names: Vec<OsString>,
    told: Arc<Notify>,
) -> notify::Result<RecommendedWatcher> {
    let changed = move |event: notify::Result<notify::Event>| {
        let ours = |path: &PathBuf| names.iter().any(|name| path.file_name() == Some(name));
        // Without a path it says that events were lost.
        if event.map_or(true, |event| {
            event.paths.is_empty() || event.paths.iter().any(ours)
        }) {
            told.notify_one();
        }
    };
    let config = Config::default().with_event_kinds(kinds());
    let mut watcher = RecommendedWatcher::new(changed, config)?;
    for (folder, _, _) in folders {
        watcher.watch(folder, RecursiveMode::NonRecursive)?;
    }
    Ok(watcher)
}

/// Has each file read again after it changes, until `shutdown`.
pub(crate) async fn watch(
    settings: Arc<SettingsService>,
    settings_file: Watched,
    keybindings: Arc<Keybindings>,
    keybindings_file: Watched,
    shutdown: CancellationToken,
) {
    watch_every(
        EVERY,
        settings,
        settings_file,
        keybindings,
        keybindings_file,
        shutdown,
    )
    .await;
}

async fn watch_every(
    every: Duration,
    settings: Arc<SettingsService>,
    mut settings_file: Watched,
    keybindings: Arc<Keybindings>,
    mut keybindings_file: Watched,
    shutdown: CancellationToken,
) {
    let files = [settings.path(), keybindings.path()].map(Path::to_owned);
    let mut folders = Folders::new(files);
    let told = folders.told.clone();
    let look = async {
        loop {
            // Before the look, so that no edit falls between the two.
            folders.arm().await;
            if keybindings_file.changed(keybindings.path()).await {
                let changed = keybindings.clone();
                if let Err(error) = tokio::task::spawn_blocking(move || changed.revalidate()).await
                {
                    tracing::warn!(%error, "failed to read changed keybindings");
                }
            }
            if settings_file.changed(settings.path()).await
                && let Err(error) = settings.revalidate().await
            {
                tracing::warn!(%error, "failed to read changed settings");
            }
            // Upstream hears of the server's own writes as of all others, and
            // reading them again marks the projects' settings as folded.
            tokio::select! {
                () = tokio::time::sleep(every) => {}
                () = told.notified() => {}
                () = settings.wrote.notified() => {}
            }
        }
    };
    tokio::select! {
        () = shutdown.cancelled() => {}
        () = look => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use tokio::sync::broadcast;

    use super::*;

    /// Longer than any test: only what the folders tell counts.
    const NEVER: Duration = Duration::from_secs(24 * 60 * 60);

    struct Running {
        settings: Arc<SettingsService>,
        changed: broadcast::Receiver<Arc<Value>>,
        shutdown: CancellationToken,
    }

    impl Running {
        async fn new(state: &Path) -> Self {
            let settings = Arc::new(SettingsService::new(state));
            let keybindings = Arc::new(Keybindings::new(state));
            let keybindings_file = Watched::new(keybindings.path());
            let settings_file = Watched::new(settings.path());
            settings.load().await.unwrap();
            let changed = settings.changed();
            let shutdown = CancellationToken::new();
            tokio::spawn(watch_every(
                NEVER,
                settings.clone(),
                settings_file,
                keybindings,
                keybindings_file,
                shutdown.clone(),
            ));
            // It watches from its first turn on.
            tokio::task::yield_now().await;
            Self {
                settings,
                changed,
                shutdown,
            }
        }

        async fn reads(&mut self, mode: &str) {
            let read = async {
                while self.settings.wire().unwrap()["defaultThreadEnvMode"] != mode {
                    self.changed.recv().await.unwrap();
                }
            };
            tokio::time::timeout(Duration::from_secs(30), read)
                .await
                .unwrap_or_else(|_| panic!("{mode} was not read"));
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.shutdown.cancel();
        }
    }

    fn put(file: &Path, mode: &str) {
        fs::write(file, format!(r#"{{"defaultThreadEnvMode":"{mode}"}}"#)).unwrap();
    }

    #[tokio::test]
    async fn an_edit_beside_the_server_is_read_without_waiting_for_a_look() {
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("settings.json");
        let mut running = Running::new(state.path()).await;
        put(&file, "worktree");
        running.reads("worktree").await;
        put(&file, "local");
        running.reads("local").await;
        // As an editor saves.
        let beside = state.path().join("settings.json.new");
        put(&beside, "worktree");
        fs::rename(&beside, &file).unwrap();
        running.reads("worktree").await;
    }

    #[tokio::test]
    async fn an_edit_of_the_file_a_link_leads_to_is_read_too() {
        let (state, dotfiles) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (first, second) = (
            dotfiles.path().join("a.json"),
            dotfiles.path().join("b.json"),
        );
        put(&first, "local");
        put(&second, "local");
        let link = state.path().join("settings.json");
        std::os::unix::fs::symlink(&first, &link).unwrap();
        let mut running = Running::new(state.path()).await;
        put(&first, "worktree");
        running.reads("worktree").await;
        // Led elsewhere, it is followed.
        let beside = state.path().join("beside");
        std::os::unix::fs::symlink(&second, &beside).unwrap();
        fs::rename(&beside, &link).unwrap();
        running.reads("local").await;
        put(&second, "worktree");
        running.reads("worktree").await;
    }
}
