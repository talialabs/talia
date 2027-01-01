//! What is read from the Keychain. It may ask the person, for as long as they like, and ask them again
//! at the next read. So whoever reads says so here, where the read is made and not where its answer is
//! waited for: that one may have given up long before the person answers.

use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use super::account::lock;
use crate::store::Store;
use crate::store::connect::Trouble;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Entry {
    /// What opens the account.
    SignIn,
    /// This device's key.
    Key,
    /// What opens machines while the account service is out.
    Sessions,
}

#[derive(Default)]
pub(super) struct Reads {
    /// How many are under way.
    open: AtomicUsize,
    /// How often it said no.
    noes: AtomicUsize,
    /// What it did not give when it was last asked.
    refused: Mutex<HashSet<Entry>>,
}

/// Somebody who waits for a read.
#[derive(Clone)]
pub(super) struct Wish {
    /// Gone with whoever waits.
    asker: Weak<()>,
    /// [`Reads::noes`] when they asked.
    noes: usize,
}

impl Wish {
    pub(super) fn is_over(&self) -> bool {
        self.asker.strong_count() == 0
    }
}

struct Open<'a>(&'a AtomicUsize);

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Reads {
    /// The first is held for as long as somebody waits.
    pub(super) fn wish(&self) -> (Arc<()>, Wish) {
        let waits = Arc::new(());
        let asker = Arc::downgrade(&waits);
        let noes = self.noes.load(Ordering::SeqCst);
        (waits, Wish { asker, noes })
    }

    /// Reads `entry` for whoever waits. Not when they have given up in the meantime, nor after a no
    /// that came while they waited: that would be the same question once more.
    pub(super) fn read_for<T>(
        &self,
        wish: &Wish,
        store: &Store,
        entry: Entry,
        read: impl FnOnce() -> Result<T, Trouble>,
    ) -> Result<T, Trouble> {
        if store.asks() {
            if wish.is_over() {
                return Err(Trouble::Busy);
            }
            if wish.noes != self.noes.load(Ordering::SeqCst) {
                return Err(io::Error::other("The Keychain has just refused.").into());
            }
        }
        self.read(store, entry, read)
    }

    pub(super) fn read<T>(
        &self,
        store: &Store,
        entry: Entry,
        read: impl FnOnce() -> Result<T, Trouble>,
    ) -> Result<T, Trouble> {
        if !store.asks() {
            return read();
        }
        self.open.fetch_add(1, Ordering::SeqCst);
        let _open = Open(&self.open);
        let given = read();
        match &given {
            Ok(_) => {
                lock(&self.refused).remove(&entry);
            }
            // The sessions are only for an outage, and a file that cannot be written asks nobody.
            Err(Trouble::Io(_)) if entry == Entry::Sessions => {}
            Err(Trouble::Io(why) | Trouble::Keychain(why))
                if why.kind() != io::ErrorKind::NotFound =>
            {
                lock(&self.refused).insert(entry);
                self.noes.fetch_add(1, Ordering::SeqCst);
            }
            Err(_) => {}
        }
        given
    }

    pub(super) fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst) > 0
    }

    pub(super) fn is_refused(&self, entry: Entry) -> bool {
        lock(&self.refused).contains(&entry)
    }

    pub(super) fn is_any_refused(&self) -> bool {
        !lock(&self.refused).is_empty()
    }

    /// The person wants it, or is another one: it may be asked once more.
    pub(super) fn forget(&self) {
        lock(&self.refused).clear();
    }
}
