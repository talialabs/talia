//! Edits of `settings.json` made beside the server (`startWatcher`,
//! `serverSettings.ts:1703-1770`). Upstream watches the directory and waits
//! 100 ms for a burst of events to end; talia looks at the file every 100 ms
//! and reads it once it has stopped changing.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::service::SettingsService;

const EVERY: Duration = Duration::from_millis(100);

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

/// Reloads the settings after each change of the file since `seen`, until
/// `shutdown`.
pub(crate) async fn watch(
    service: Arc<SettingsService>,
    mut seen: Option<Fingerprint>,
    shutdown: CancellationToken,
) {
    let mut unsettled = seen;
    loop {
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        let now = fingerprint(service.path());
        // A file still being written is left for the next look.
        if now != seen && now == unsettled {
            seen = now;
            if let Err(error) = service.revalidate().await {
                tracing::warn!(%error, "failed to read changed settings");
            }
        }
        unsettled = now;
    }
}
