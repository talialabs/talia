//! A home as upstream's app leaves it, made with `talia-store`, which upgrades
//! databases as upstream does (its own tests compare the two).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_import::{Import, Progress, Report, Result};
use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_prims::ManualClock;
use talia_store::rusqlite::Connection;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

pub const NOW: i64 = 1_798_000_000_000;

pub struct Home {
    dir: TempDir,
    from: &'static str,
    to: &'static str,
}

pub fn env() -> Env {
    Env {
        clock: Arc::new(ManualClock::at(NOW)),
        uuids: Arc::new(CountingUuids::default()),
    }
}

impl Home {
    /// Without a database.
    pub fn bare() -> Self {
        // By its own name: macOS reaches the temporary folder through a link.
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        std::fs::create_dir_all(dir.path().join("from/userdata")).unwrap();
        Self {
            dir,
            from: "from",
            to: "to",
        }
    }

    /// With a database at this migration, and no server on it.
    pub async fn at(migration: u32) -> Self {
        let home = Self::bare();
        let mut options = Options::new(StateDir::new(home.state()));
        options.migrate_through = migration;
        Store::open(options).await.unwrap().close().await;
        for entry in std::fs::read_dir(home.state()).unwrap().flatten() {
            if entry.file_name().to_string_lossy().contains("owner") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        home
    }

    pub fn path(&self, below: &str) -> PathBuf {
        self.dir.path().join(below)
    }

    pub fn from(&self) -> PathBuf {
        self.path(self.from)
    }

    pub fn state(&self) -> PathBuf {
        self.from().join("userdata")
    }

    pub fn to(&self) -> PathBuf {
        self.path(self.to)
    }

    pub fn database(&self) -> Connection {
        Connection::open(self.state().join("statev2.sqlite")).unwrap()
    }

    /// Of the first generation.
    pub fn first_database(&self) -> Connection {
        Connection::open(self.state().join("state.sqlite")).unwrap()
    }

    pub fn write(&self, below: &str, text: &str) {
        let path = self.path(below);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub async fn import(&self) -> Result<Report> {
        self.import_with(false).await
    }

    pub async fn import_with(&self, replace: bool) -> Result<Report> {
        self.run(replace, Box::new(|_| {})).await
    }

    pub async fn import_hearing(&self, progress: Progress) -> Result<Report> {
        self.run(false, progress).await
    }

    pub async fn run(&self, replace: bool, progress: Progress) -> Result<Report> {
        let import = Import {
            from: self.from(),
            to: self.to(),
            replace,
        };
        talia_import::import(import, &env(), progress).await
    }

    /// The next import copies what this one made.
    pub fn imported_becomes_source(&mut self) {
        (self.from, self.to) = (self.to, "next");
    }

    pub fn imported(&self) -> Connection {
        Connection::open(self.to().join("userdata/statev2.sqlite")).unwrap()
    }
}

/// Every file and folder below `root` with its bytes. A link has its target.
pub fn contents(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            let path = entry.path();
            let bytes = if let Ok(link) = std::fs::read_link(&path) {
                Some(link.into_os_string().into_encoded_bytes())
            } else if path.is_dir() {
                folders.push(path.clone());
                None
            } else {
                Some(std::fs::read(&path).unwrap())
            };
            found.insert(path, bytes);
        }
    }
    found
}

/// What is not the same in both, or in one only.
pub fn changed(
    before: &BTreeMap<PathBuf, Option<Vec<u8>>>,
    after: &BTreeMap<PathBuf, Option<Vec<u8>>>,
) -> Vec<PathBuf> {
    let paths = before.keys().chain(after.keys());
    let mut changed: Vec<PathBuf> = { paths.filter(|path| before.get(*path) != after.get(*path)) }
        .cloned()
        .collect();
    changed.dedup();
    changed
}
