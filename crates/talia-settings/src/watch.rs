//! Edits of `settings.json` and `keybindings.json` made beside the server
//! (upstream's `startWatcher`s). Upstream watches the directory and waits
//! 100 ms for a burst of events to end; talia has no file watcher among its
//! dependencies, so one task looks at both files every two seconds, and reads
//! one once it has stopped changing for 100 ms. After a write of the server's
//! own it looks at once.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::keybindings::Keybindings;
use crate::service::SettingsService;

/// Between two looks: a server on a laptop should not wake it up more often.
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

/// Has each file read again after it changes, until `shutdown`.
pub(crate) async fn watch(
    settings: Arc<SettingsService>,
    mut settings_file: Watched,
    keybindings: Arc<Keybindings>,
    mut keybindings_file: Watched,
    shutdown: CancellationToken,
) {
    let look = async {
        loop {
            // Upstream hears of the server's own writes as of all others, and
            // reading them again marks the projects' settings as folded.
            tokio::select! {
                () = tokio::time::sleep(EVERY) => {}
                () = settings.wrote.notified() => {}
            }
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
        }
    };
    tokio::select! {
        () = shutdown.cancelled() => {}
        () = look => {}
    }
}
