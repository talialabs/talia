//! Edits of `settings.json` and `keybindings.json` made beside the server
//! (upstream's `startWatcher`s). Upstream watches the directory and waits
//! 100 ms for a burst of events to end; talia looks at the file every 100 ms
//! and reads it once it has stopped changing.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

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
pub(crate) fn fingerprint(path: &std::path::Path) -> Option<Fingerprint> {
    let metadata = fs::metadata(path).ok()?;
    Some(Fingerprint {
        device: metadata.dev(),
        inode: metadata.ino(),
        length: metadata.len(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
    })
}

/// Calls `changed` after each change of the file since `seen`, until
/// `shutdown`.
pub(crate) async fn watch(
    path: PathBuf,
    mut seen: Option<Fingerprint>,
    shutdown: CancellationToken,
    mut changed: impl AsyncFnMut(),
) {
    let mut unsettled = seen;
    loop {
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        let now = fingerprint(&path);
        // A file still being written is left for the next look.
        if now != seen && now == unsettled {
            seen = now;
            changed().await;
        }
        unsettled = now;
    }
}
