//! What is on the disk about the server on this computer: the record it writes of itself, and
//! what the app remembers of it.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store::Store;

/// `userdata/server-runtime.json`, as far as it is needed here.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub pid: u32,
    pub port: u16,
    pub origin: String,
    pub started_at: String,
}

/// The record of the server of this data folder. One that was killed leaves it: only asking the
/// server says whether it is there.
#[must_use]
pub fn record(base_dir: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(base_dir.join("userdata/server-runtime.json")).ok()?;
    serde_json::from_str(text.trim()).ok()
}

/// What the app remembers of the server on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Marker {
    /// The server that is "this computer" among the saved ones.
    pub environment_id: Option<String>,
    /// Kept, so that the address stays the same.
    pub port: Option<u16>,
    /// The process this app started, so that one that outlived an app that was killed is still
    /// the app's to stop.
    pub pid: Option<u32>,
    pub started_at: Option<String>,
    /// The app that started it. While that one runs, no other stops the server.
    pub by: Option<u32>,
    /// The server the app has had a sign-in for. When that is gone, the person removed it: it
    /// is not signed in to again unless asked.
    pub signed_in: Option<String>,
    /// The version of the server that was last asked for every scope beside a sign-in without them,
    /// or that did not give them. It is not asked again: only another version may answer otherwise.
    pub asked_every_scope: Option<String>,
    /// The session, by its id, that the app's sign-in took the place of. It is ended once the app
    /// goes by the new one.
    pub replaces: Option<String>,
}

impl Marker {
    fn file(store: &Store) -> PathBuf {
        store.folder().join("local-server.json")
    }

    /// Empty when there is none or it cannot be read.
    #[must_use]
    pub fn read(store: &Store) -> Self {
        let text = std::fs::read(Self::file(store)).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn write(&self, store: &Store) -> io::Result<()> {
        store.make_folder()?;
        let file = Self::file(store);
        let beside = file.with_extension(format!("json.new-{}", std::process::id()));
        let _ = std::fs::remove_file(&beside);
        let written = private(&beside).and_then(|mut open| {
            open.write_all(&serde_json::to_vec(self)?)?;
            open.sync_all()?;
            std::fs::rename(&beside, &file)
        });
        if written.is_err() {
            let _ = std::fs::remove_file(&beside);
        }
        written
    }
}

/// A new file that only its owner can read.
pub(super) fn private(file: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)
}

/// Whether the app looks after a server on this computer: it has no server yet, or one of its
/// servers is the one on this computer. Another that was removed stays removed.
#[must_use]
pub fn wanted(store: &Store) -> bool {
    let machines = store.machines();
    let local = Marker::read(store).environment_id;
    machines.is_empty() || { machines.iter() }
        .any(|one| Some(&one.environment_id) == local.as_ref())
}
