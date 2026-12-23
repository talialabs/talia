use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use talia_prims::ManualClock;
use talia_provider_logs::{Limits, Store};
use tempfile::TempDir;

/// Some day, for the clock of a test.
pub const NOW: i64 = 1_900_000_000_000;

pub struct Logs {
    pub folder: TempDir,
    pub clock: ManualClock,
}

impl Logs {
    pub fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
            clock: ManualClock::at(NOW),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.folder.path().join("events.log")
    }

    pub fn file(&self, thread: &str) -> PathBuf {
        self.folder.path().join(format!("events.{thread}.log"))
    }

    /// Once the writer waits for its batch, lets the window pass. It may still
    /// be busy with the last one, and a window that begins after the clock has
    /// moved would never end.
    pub async fn window(&self) {
        until(|| self.clock.sleepers() == 1).await;
        self.clock.advance(Duration::from_secs(1)).await;
    }

    pub async fn open(&self, limits: Limits) -> Store {
        Store::open(&self.path(), limits, Arc::new(self.clock.clone()))
            .await
            .unwrap()
    }
}

/// What is in `folder`, by name, with the times of the lines left out.
pub fn untimed(folder: &Path) -> BTreeMap<String, String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let content = fs::read_to_string(entry.path()).unwrap();
            let lines = content.split_inclusive('\n').map(|line| {
                let rest = line.split_once("] ").map_or(line, |(_, rest)| rest);
                format!("[] {rest}")
            });
            (entry.file_name().into_string().unwrap(), lines.collect())
        })
        .collect()
}

/// Lets the writer run until `done`. It writes on a thread of its own.
pub async fn until(done: impl Fn() -> bool) {
    while !done() {
        tokio::task::yield_now().await;
    }
}
