//! What of the reads outlives a restart (`PullRequestReadCache`): summaries and
//! stacks, a file each in `caches/pull-requests/`, good for a minute from the
//! start of the read. A file is named by the hash of what it answers, the
//! login's fingerprint among it, so that one account's answer is never
//! another's. The directory and its files are the owner's alone.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use talia_prims::Clock;

use crate::answers::About;
use crate::list::lock;

/// Upstream's `ENTRY_TTL_MILLIS`.
const KEPT_MS: i64 = 60_000;
/// How many files there are at most.
const HELD: usize = 512;

#[derive(Serialize, Deserialize)]
struct Stored {
    about: About,
    until: i64,
    value: Value,
}

#[derive(Default)]
struct Index {
    /// The files, the oldest first; `None` before the directory was read.
    files: Option<IndexMap<String, About>>,
    /// How often something was forgotten.
    forgotten: u64,
}

pub struct Kept {
    directory: PathBuf,
    clock: Arc<dyn Clock>,
    index: Mutex<Index>,
}

fn name(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Kept {
    /// `directory` is made at the first write.
    pub fn new(directory: PathBuf, clock: Arc<dyn Clock>) -> Self {
        Self {
            directory,
            clock,
            index: Mutex::default(),
        }
    }

    /// The files of an earlier run that are still good, the rest removed.
    fn read_directory(&self) -> IndexMap<String, About> {
        let now = self.clock.now_millis();
        let entries = fs::read_dir(&self.directory).into_iter().flatten();
        let mut found: Vec<(i64, String, About)> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let ours = name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit());
                ours.then_some(name)
            })
            .filter_map(|name| {
                let path = self.directory.join(&name);
                let stored = fs::read(&path).ok();
                let stored = stored.and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok());
                match stored {
                    Some(stored) if stored.until > now => Some((stored.until, name, stored.about)),
                    _ => {
                        remove(&path);
                        None
                    }
                }
            })
            .collect();
        found.sort_by_key(|(until, ..)| *until);
        let found = found.into_iter().map(|(_, name, about)| (name, about));
        found.collect()
    }

    /// What a read takes at its start, for [`Kept::put`].
    pub(crate) fn mark(&self) -> u64 {
        lock(&self.index).forgotten
    }

    /// The answer kept for `key`, and until when it is good.
    pub(crate) fn get(&self, key: &str) -> Option<(Value, i64)> {
        let name = name(key);
        let mut index = lock(&self.index);
        let files = index.files.get_or_insert_with(|| self.read_directory());
        files.get(&name)?;
        let path = self.directory.join(&name);
        let stored = fs::read(&path).ok();
        let stored = stored.and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok());
        match stored {
            Some(stored) if stored.until > self.clock.now_millis() => {
                Some((stored.value, stored.until))
            }
            _ => {
                files.shift_remove(&name);
                remove(&path);
                None
            }
        }
    }

    /// Keeps what a read that began at `started` gave, unless something was
    /// forgotten since it took `mark`.
    pub(crate) fn put(&self, key: &str, about: About, value: &Value, started: i64, mark: u64) {
        let name = name(key);
        let mut index = lock(&self.index);
        if index.forgotten != mark {
            return;
        }
        let files = index.files.get_or_insert_with(|| self.read_directory());
        files.shift_remove(&name);
        while files.len() >= HELD
            && let Some((oldest, _)) = files.shift_remove_index(0)
        {
            remove(&self.directory.join(oldest));
        }
        let stored = Stored {
            about: about.clone(),
            until: started + KEPT_MS,
            value: value.clone(),
        };
        match self.write(&name, &stored) {
            Ok(()) => {
                files.insert(name, about);
            }
            // The answer is read again after a restart, that is all.
            Err(error) => tracing::debug!(%error, "a pull request answer was not kept"),
        }
    }

    fn write(&self, name: &str, stored: &Stored) -> std::io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        builder
            .recursive(true)
            .mode(0o700)
            .create(&self.directory)?;
        fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))?;
        let part = self.directory.join(format!("{name}.part"));
        remove(&part);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part)?;
        file.write_all(&serde_json::to_vec(stored)?)?;
        fs::rename(part, self.directory.join(name))
    }

    /// Removes the answers `which` names.
    pub(crate) fn forget(&self, which: impl Fn(&About) -> bool) {
        let mut index = lock(&self.index);
        index.forgotten += 1;
        let files = index.files.get_or_insert_with(|| self.read_directory());
        files.retain(|name, about| {
            let forgotten = which(about);
            if forgotten {
                remove(&self.directory.join(name));
            }
            !forgotten
        });
    }
}

fn remove(path: &std::path::Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "a kept pull request answer could not be removed");
    }
}
