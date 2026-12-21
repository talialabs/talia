//! The event log of the orchestration: every write is one transaction that
//! appends events and updates the read tables, and its events are published
//! after the commit, in commit order.

mod error;
mod events;
mod fold;
mod publish;
mod sink;
mod subscribe;

use std::sync::Arc;

use talia_app::Need;
use talia_store::Store;

pub use fold::{Fold, FoldError};

use events::Prompts;
use publish::Publisher;

struct Shared {
    store: Need<Store>,
    fold: Need<dyn Fold>,
    prompts: Prompts,
    publisher: Publisher,
}

/// The log of one database. Clones share it.
#[derive(Clone)]
pub struct Log(Arc<Shared>);

impl Log {
    pub fn new(store: Store, fold: Arc<dyn Fold>) -> Self {
        Self::from_needs(Need::ready(Arc::new(store)), Need::ready(fold))
    }

    fn from_needs(store: Need<Store>, fold: Need<dyn Fold>) -> Self {
        Self(Arc::new(Shared {
            store,
            fold,
            prompts: Prompts::default(),
            publisher: Publisher::default(),
        }))
    }

    fn store(&self) -> &Store {
        self.0.store.get()
    }

    fn publisher(&self) -> &Publisher {
        &self.0.publisher
    }
}
