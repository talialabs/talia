//! What this machine keeps for notices, in one file among the server's secrets,
//! which no file view of a client opens: the push address of each phone, and
//! what was told of each thread, so that a restart does not tell it again.
//!
//! SECURITY: an address with its keys is all that is needed to call a phone.
//! Nothing here has a `Debug`, no error repeats what is in the file, and it is
//! for the owner only from the first byte on.

use std::collections::BTreeMap;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use talia_auth::Owner;
use talia_connect::Account;
use tempfile::NamedTempFile;

const FILE: &str = "secrets/phone-notices.bin";
/// So many names are kept of a thread: more than can wait at a time.
const NAMES: usize = 16;

/// The browser of one device. No `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Phone {
    pub owner: Owner,
    pub address: String,
    pub p256dh: String,
    pub auth: String,
    /// The key of the account service it is good for.
    pub public_key: String,
    pub only_when_needed: bool,
    /// When the device was here last.
    pub seen: i64,
}

impl Phone {
    /// Whether it is the same address of the same device, whatever else changed.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.address == other.address
            && self.p256dh == other.p256dh
            && self.auth == other.auth
            && self.public_key == other.public_key
    }
}

/// What was told of a thread.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Told {
    /// The oldest first.
    names: Vec<String>,
    /// When the last one was.
    at: i64,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Kept {
    /// The link with an account that the addresses were left under.
    pub account: Option<Account>,
    pub phones: Vec<Phone>,
    /// When the first of them came. What was before is not news.
    pub begun: i64,
    /// Whether what waited then was looked at, so that it is not news either.
    pub looked: bool,
    pub told: BTreeMap<String, Told>,
}

impl Kept {
    pub(crate) fn phone(&self, owner: &Owner) -> Option<&Phone> {
        self.phones.iter().find(|phone| phone.owner == *owner)
    }

    /// False if it was told already.
    pub(crate) fn tell(&mut self, thread: &str, name: &str, now: i64) -> bool {
        let told = self.told.entry(thread.to_owned()).or_default();
        if told.names.iter().any(|known| known == name) {
            return false;
        }
        told.names.push(name.to_owned());
        if told.names.len() > NAMES {
            told.names.remove(0);
        }
        told.at = now;
        true
    }

    /// Whether `stay` is true for every name.
    pub(crate) fn stays(&self, thread: &str, stay: impl Fn(&str) -> bool) -> bool {
        let told = self.told.get(thread);
        told.is_none_or(|told| told.names.iter().all(|name| stay(name)))
    }

    /// Forgets the names that `stay` is false for.
    pub(crate) fn untell(&mut self, thread: &str, stay: impl Fn(&str) -> bool) {
        if let Some(told) = self.told.get_mut(thread) {
            told.names.retain(|name| stay(name));
            if told.names.is_empty() {
                self.told.remove(thread);
            }
        }
    }

    /// Forgets what was told before `then` of the threads that `waits` is false
    /// for.
    pub(crate) fn prune(&mut self, then: i64, waits: impl Fn(&str) -> bool) {
        self.told
            .retain(|thread, told| told.at >= then || waits(thread));
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{path}: {why}")]
pub(crate) struct NotKept {
    path: PathBuf,
    why: String,
}

pub(crate) struct Book {
    path: PathBuf,
    kept: Mutex<Kept>,
    any: AtomicBool,
    /// Changes take turns, each until it is on the disk: also when nobody waits for
    /// it any more, or an older one could be written after a newer one. True while
    /// the disk does not have the last one.
    writing: Arc<tokio::sync::Mutex<bool>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Book {
    /// What cannot be read is as good as nothing: each phone brings its address
    /// again when the page is opened.
    pub(crate) async fn open(state_dir: &Path) -> Self {
        let path = state_dir.join(FILE);
        let from = path.clone();
        let read = tokio::task::spawn_blocking(move || std::fs::read(from)).await;
        let kept: Kept = match read.unwrap_or_else(|error| Err(error.into())) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_else(|error| {
                // Without the words of the error: they can quote the file.
                let line = error.line();
                tracing::warn!(line, "the addresses for notices on phones cannot be read");
                Kept::default()
            }),
            Err(error) => {
                if error.kind() != ErrorKind::NotFound {
                    tracing::warn!(%error, "the addresses for notices on phones cannot be read");
                }
                Kept::default()
            }
        };
        Self {
            path,
            any: AtomicBool::new(!kept.phones.is_empty()),
            kept: Mutex::new(kept),
            writing: Arc::default(),
        }
    }

    /// Whether anybody wants notices. Asked for each event.
    pub(crate) fn has_phones(&self) -> bool {
        self.any.load(Ordering::Acquire)
    }

    pub(crate) fn read<T>(&self, look: impl FnOnce(&Kept) -> T) -> T {
        look(&lock(&self.kept))
    }

    /// Does `change`, and returns when the disk has it. It counts from then on
    /// also when that fails, and the next change writes it.
    pub(crate) async fn change<T>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Kept) -> T,
    ) -> Result<T, NotKept> {
        let mut behind = Arc::clone(&self.writing).lock_owned().await;
        let (done, next) = {
            let mut kept = lock(&self.kept);
            let before = kept.clone();
            let done = change(&mut kept);
            // Without a phone there is nobody to tell anything.
            if kept.phones.is_empty() {
                *kept = Kept::default();
            }
            self.any.store(!kept.phones.is_empty(), Ordering::Release);
            (done, (*kept != before || *behind).then(|| kept.clone()))
        };
        let Some(next) = next else {
            return Ok(done);
        };
        *behind = true;
        let path = self.path.clone();
        // The turn goes with it: a caller who leaves ends the waiting, not this.
        let written = tokio::task::spawn_blocking(move || {
            let written = write(&path, &next);
            *behind = written.is_err();
            written
        });
        let written = written.await.unwrap_or_else(|error| Err(error.into()));
        written.map(|()| done).map_err(|error| NotKept {
            path: self.path.clone(),
            why: error.to_string(),
        })
    }
}

/// Whole or not at all, and there after a loss of power.
fn write(path: &Path, kept: &Kept) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    if kept.phones.is_empty() {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        sync(folder);
        return Ok(());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let mut file = NamedTempFile::new_in(folder)?;
    file.write_all(&talia_json::to_vec(kept)?)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    sync(folder);
    Ok(())
}

/// So that a loss of power does not bring back what was there before, as far as
/// the file system can promise that.
fn sync(folder: &Path) {
    let _ = std::fs::File::open(folder).and_then(|folder| folder.sync_all());
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn phone(name: &str) -> Phone {
        Phone {
            owner: Owner::Key(name.to_owned()),
            address: format!("https://fcm.googleapis.com/{name}"),
            p256dh: "a".to_owned(),
            auth: "b".to_owned(),
            public_key: "c".to_owned(),
            only_when_needed: false,
            seen: 5,
        }
    }

    #[tokio::test]
    async fn the_file_is_the_owners_and_goes_with_the_last_phone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let book = Arc::new(Book::open(dir.path()).await);
        assert!(!book.has_phones());
        let told = book.change(|kept| {
            kept.phones.push(phone("one"));
            kept.begun = 7;
            kept.tell("thread", "approval:1", 9) && !kept.tell("thread", "approval:1", 9)
        });
        assert!(told.await.unwrap());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let again = Arc::new(Book::open(dir.path()).await);
        assert!(again.has_phones());
        assert!(again.read(|kept| *kept == book.read(Kept::clone)));
        again.change(|kept| kept.phones.clear()).await.unwrap();
        assert!(!path.exists() && !again.has_phones());
        assert!(again.read(|kept| *kept == Kept::default()));

        std::fs::write(&path, "{ not that").unwrap();
        assert!(!Book::open(dir.path()).await.has_phones());
    }

    /// A client that leaves cancels its request, and the write goes on without it.
    #[test]
    fn a_change_that_nobody_waits_for_keeps_its_turn() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let book = Arc::new(Book::open(dir.path()).await);
            // The disk is slow.
            let (go, wait) = std::sync::mpsc::channel::<()>();
            let slow = tokio::task::spawn_blocking(move || wait.recv());
            {
                let mut on = std::pin::pin!(book.change(|kept| kept.phones.push(phone("one"))));
                assert!(futures_util::poll!(on.as_mut()).is_pending());
            }
            assert!(book.has_phones());
            let mut off = std::pin::pin!(book.change(|kept| kept.phones.clear()));
            assert!(futures_util::poll!(off.as_mut()).is_pending());
            assert!(book.has_phones(), "it is not its turn yet");
            go.send(()).unwrap();
            slow.await.unwrap().unwrap();
            off.await.unwrap();
            assert!(!dir.path().join(FILE).exists());
            assert!(!Book::open(dir.path()).await.has_phones());
        });
    }

    #[tokio::test]
    async fn what_the_disk_did_not_take_counts_and_is_written_later() {
        let dir = tempfile::tempdir().unwrap();
        let book = Arc::new(Book::open(dir.path()).await);
        let (secrets, path) = (dir.path().join("secrets"), dir.path().join(FILE));
        std::fs::write(&secrets, "in the way").unwrap();
        let failed = book.change(|kept| kept.phones.push(phone("one"))).await;
        assert!(failed.is_err() && book.has_phones());
        std::fs::remove_file(&secrets).unwrap();
        // Nothing new, but the disk does not have the last one.
        book.change(|_| ()).await.unwrap();
        assert!(path.exists());
    }

    #[test]
    fn what_was_told_is_forgotten_when_it_is_old_and_over() {
        let mut kept = Kept::default();
        for (thread, at) in [("old", 1), ("waits", 1), ("new", 9)] {
            kept.tell(thread, "input:", at);
        }
        kept.prune(5, |thread| thread == "waits");
        assert_eq!(kept.told.keys().collect::<Vec<_>>(), ["new", "waits"]);
        kept.untell("new", |name| name != "input:");
        assert!(!kept.told.contains_key("new"));
        for count in 0..2 * NAMES {
            kept.tell("new", &count.to_string(), 9);
        }
        assert_eq!(kept.told["new"].names.len(), NAMES);
    }
}
