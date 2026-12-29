//! Watches the workflows folder and reloads when it changes.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use talia_kernel::Env;
use talia_watch::WatchThread;
use tokio::sync::mpsc;

use crate::definitions::Definitions;
use crate::service::RETRY;

/// An editor saves in several writes.
const SETTLE: Duration = Duration::from_millis(300);

/// Watches the folder, with its subfolders, where shared helpers live. Whether
/// that worked.
async fn start(
    watcher: &WatchThread<Option<RecommendedWatcher>>,
    definitions: &Definitions,
    events: mpsc::UnboundedSender<()>,
) -> bool {
    let folder = definitions.folder.directory.clone();
    let mode = if definitions.folder.single.is_some() {
        RecursiveMode::NonRecursive
    } else {
        RecursiveMode::Recursive
    };
    let made = watcher.put(move || watched(&folder, mode, events)).await;
    made.inspect_err(
        |error| tracing::warn!(%error, "workflow definitions are not watched for changes"),
    )
    .is_ok()
}

fn watched(
    folder: &Path,
    mode: RecursiveMode,
    events: mpsc::UnboundedSender<()>,
) -> notify::Result<RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // Reading a file is not a change of it.
        if !matches!(&event, Ok(event) if matches!(event.kind, EventKind::Access(_))) {
            let _ = events.send(());
        }
    })?;
    watcher.watch(folder, mode)?;
    Ok(watcher)
}

async fn is_there(folder: &Path) -> bool {
    tokio::fs::try_exists(folder).await.unwrap_or(false)
}

pub(crate) async fn watch(definitions: Arc<Definitions>, env: Arc<Env>) {
    let (send, mut events) = mpsc::unbounded_channel();
    let watcher = WatchThread::new(env.clock.clone());
    let mut watching = start(&watcher, &definitions, send.clone()).await;
    // A change between the first load and the watch is taken now.
    definitions.reload().await;
    loop {
        tokio::select! {
            event = events.recv() => {
                if event.is_none() {
                    return;
                }
                loop {
                    tokio::select! {
                        () = env.clock.sleep(SETTLE) => break,
                        more = events.recv() => if more.is_none() { return },
                    }
                }
                // A folder that was taken away is watched again once it is back.
                if !is_there(&definitions.folder.directory).await {
                    watcher.clear();
                    watching = false;
                }
                definitions.reload().await;
                if !watching {
                    watching = start(&watcher, &definitions, send.clone()).await;
                }
            }
            () = env.clock.sleep(RETRY) => {
                let lost = !watching || !is_there(&definitions.folder.directory).await;
                if lost || definitions.retries().await {
                    definitions.reload().await;
                }
                if lost {
                    watching = start(&watcher, &definitions, send.clone()).await;
                }
            }
        }
    }
}
