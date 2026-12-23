//! Reading for a search without holding up anyone else: searches take turns
//! for the store's readers, and one a client gave up stops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use talia_store::Store;
use talia_store::rusqlite::types::ValueRef;
use talia_store::rusqlite::{Connection, InterruptHandle, Row};
use tokio::sync::Semaphore;

use crate::SearchError;

/// Of the store's four readers, how many searches may hold at once.
const SEARCH_READERS: usize = 2;

/// The turns every search of a server shares.
pub(crate) fn turns() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(SEARCH_READERS))
}

/// Set once the search it belongs to is given up.
#[derive(Clone, Default)]
pub(crate) struct Cancelled {
    flag: Arc<AtomicBool>,
    running: Arc<Mutex<Option<InterruptHandle>>>,
}

impl Cancelled {
    pub(crate) fn check(&self) -> Result<(), SearchError> {
        match self.flag.load(Ordering::SeqCst) {
            true => Err(SearchError::Cancelled),
            false => Ok(()),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<InterruptHandle>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        // Held while interrupting, so a later job of this connection is safe.
        if let Some(running) = self.slot().as_ref() {
            running.interrupt();
        }
    }
}

/// Cancels on drop: the future of a search that is no longer wanted.
#[derive(Default)]
pub(crate) struct CancelOnDrop(Cancelled);

impl CancelOnDrop {
    pub(crate) fn token(&self) -> Cancelled {
        self.0.clone()
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Clone)]
pub(crate) struct Reader {
    store: Store,
    turns: Arc<Semaphore>,
}

impl Reader {
    pub(crate) fn new(store: Store, turns: Arc<Semaphore>) -> Self {
        Self { store, turns }
    }

    /// Moves when the database is written ([`Store::commits`]).
    pub(crate) fn version(&self) -> Option<u64> {
        self.store.commits()
    }

    /// One snapshot of the database.
    pub(crate) async fn read<T: Send + 'static>(
        &self,
        cancelled: &Cancelled,
        work: impl FnOnce(&Connection) -> Result<T, SearchError> + Send + 'static,
    ) -> Result<T, SearchError> {
        let _turn = self
            .turns
            .acquire()
            .await
            .map_err(|_| SearchError::Cancelled)?;
        let cancelled = cancelled.clone();
        self.store
            .read(move |conn| {
                *cancelled.slot() = Some(conn.get_interrupt_handle());
                let result = cancelled.check().and_then(|()| work(conn));
                *cancelled.slot() = None;
                result
            })
            .await
    }
}

/// A text column, with what is not UTF-8 replaced.
pub(crate) fn text(row: &Row<'_>, index: usize) -> Result<Option<String>, SearchError> {
    match row.get_ref(index)? {
        ValueRef::Null => Ok(None),
        ValueRef::Text(bytes) => Ok(Some(String::from_utf8_lossy(bytes).into_owned())),
        ValueRef::Integer(number) => Ok(Some(number.to_string())),
        ValueRef::Real(number) => Ok(Some(number.to_string())),
        ValueRef::Blob(_) => Err(SearchError::Decode("a text column holds a blob".into())),
    }
}

pub(crate) fn required(row: &Row<'_>, index: usize) -> Result<String, SearchError> {
    text(row, index)?.ok_or_else(|| SearchError::Decode(format!("column {index} is null")))
}
