//! The feed of which terminals there are (`subscribeMetadata` upstream).

use std::collections::VecDeque;
use std::sync::Arc;

use talia_contracts_rpc as wire;
use talia_contracts_rpc::{TerminalMetadataStreamEvent as Event, TerminalSummary, lit};
use tokio::sync::Notify;

use super::{Inner, Key, State, Terminals};

/// Changes a slow reader may be behind by before it gets the whole list again.
const MAX_PENDING: usize = 256;

#[derive(Debug)]
pub(super) struct Watcher {
    changes: VecDeque<(Key, bool)>,
    /// The next thing to send is the whole list.
    stale: bool,
    wake: Arc<Notify>,
}

impl State {
    pub(super) fn metadata_changed(&mut self, key: &Key) {
        self.offer(key, false);
    }

    pub(super) fn metadata_removed(&mut self, key: &Key) {
        self.offer(key, true);
    }

    fn offer(&mut self, key: &Key, removed: bool) {
        for watcher in self.watchers.values_mut() {
            if watcher.changes.len() < MAX_PENDING {
                watcher.changes.push_back((key.clone(), removed));
            } else {
                watcher.stale = true;
            }
            watcher.wake.notify_one();
        }
    }

    /// The newest first.
    fn summaries(&self) -> Vec<TerminalSummary> {
        let mut all: Vec<_> = self.sessions.values().map(|s| s.summary()).collect();
        // Sessions are in the order of their ids, which a stable sort keeps.
        all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        all
    }
}

/// One reader of the feed. The first event is the whole list.
pub struct MetadataStream {
    inner: Arc<Inner>,
    id: u64,
    wake: Arc<Notify>,
}

impl std::fmt::Debug for MetadataStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetadataStream").finish_non_exhaustive()
    }
}

impl MetadataStream {
    /// Waits for the next event. Dropping the future loses nothing.
    pub async fn next(&mut self) -> Event {
        loop {
            if let Some(event) = self.ready() {
                return event;
            }
            self.wake.notified().await;
        }
    }

    fn ready(&mut self) -> Option<Event> {
        let mut state = self.inner.state();
        let watcher = state.watchers.get_mut(&self.id)?;
        if std::mem::take(&mut watcher.stale) {
            watcher.changes.clear();
            return Some(Event::Snapshot(wire::TerminalMetadataStreamEventSnapshot {
                r#type: lit::Snapshot,
                terminals: state.summaries(),
                manager_id: Some(Some(self.inner.id.clone())),
            }));
        }
        loop {
            let (key, removed) = state.watchers.get_mut(&self.id)?.changes.pop_front()?;
            // What the session is now, not what it was at the change.
            match (removed, state.sessions.get(&key)) {
                (true, None) => {
                    return Some(Event::Remove(wire::TerminalMetadataStreamEventRemove {
                        r#type: lit::Remove,
                        thread_id: key.0,
                        terminal_id: key.1,
                    }));
                }
                (false, Some(session)) => {
                    let upsert = wire::TerminalMetadataStreamEventUpsert {
                        r#type: lit::Upsert,
                        terminal: session.summary(),
                    };
                    return Some(Event::Upsert(Box::new(upsert)));
                }
                _ => {}
            }
        }
    }
}

impl Drop for MetadataStream {
    fn drop(&mut self) {
        self.inner.state().watchers.remove(&self.id);
    }
}

impl Terminals {
    #[must_use]
    pub fn watch_metadata(&self) -> MetadataStream {
        let mut state = self.0.state();
        let id = state.next_id();
        let wake = Arc::new(Notify::new());
        state.watchers.insert(
            id,
            Watcher {
                changes: VecDeque::new(),
                stale: true,
                wake: Arc::clone(&wake),
            },
        );
        MetadataStream {
            inner: Arc::clone(&self.0),
            id,
            wake,
        }
    }
}
