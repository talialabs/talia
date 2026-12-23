//! Who may get in, as it changes: for the access stream, and to end the
//! sockets of a session that is over.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::rows::{Link, Session};

#[derive(Clone, Debug)]
pub(crate) enum Change {
    LinkUpserted(Link),
    LinkRemoved(String),
    DevicesChanged,
    SessionUpserted { session: Session, connected: bool },
    SessionRemoved(String),
}

/// Publishes changes, in the order they were committed, and counts the open
/// sockets of each session.
#[derive(Default)]
pub(crate) struct Changes {
    listeners: Mutex<Vec<UnboundedSender<Change>>>,
    sockets: Mutex<HashMap<String, usize>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Changes {
    pub(crate) fn subscribe(&self) -> UnboundedReceiver<Change> {
        let (sender, receiver) = unbounded_channel();
        let mut listeners = locked(&self.listeners);
        // Watches come and go without a change: the gone ones leave here too.
        listeners.retain(|one| !one.is_closed());
        listeners.push(sender);
        receiver
    }

    /// Call it on the database's writer thread, once the change is committed.
    pub(crate) fn publish(&self, changes: &[Change]) {
        locked(&self.listeners)
            .retain(|listener| changes.iter().all(|one| listener.send(one.clone()).is_ok()));
    }

    pub(crate) fn connected(&self) -> Vec<String> {
        locked(&self.sockets).keys().cloned().collect()
    }

    pub(crate) fn is_connected(&self, session: &str) -> bool {
        locked(&self.sockets).contains_key(session)
    }

    /// Whether this is the session's only socket.
    pub(crate) fn socket_opened(&self, session: &str) -> bool {
        let mut sockets = locked(&self.sockets);
        let count = sockets.entry(session.to_owned()).or_default();
        *count += 1;
        *count == 1
    }

    pub(crate) fn socket_closed(&self, session: &str) {
        let mut sockets = locked(&self.sockets);
        if let Some(count) = sockets.get_mut(session) {
            *count -= 1;
            if *count == 0 {
                sockets.remove(session);
            }
        }
    }

    /// A session that is over has no sockets, whether or not they closed yet.
    pub(crate) fn forget(&self, session: &str) {
        locked(&self.sockets).remove(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listener_that_is_gone_is_not_kept() {
        let changes = Changes::default();
        let kept = changes.subscribe();
        for _ in 0..100 {
            drop(changes.subscribe());
        }
        let last = changes.subscribe();
        assert_eq!(locked(&changes.listeners).len(), 2);
        drop((kept, last));
    }
}
