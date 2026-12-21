//! Project changes for the clients that follow the log.

use std::collections::VecDeque;

use futures_util::stream::{self, BoxStream};
use talia_contracts::OrchestrationProjectShell;
use talia_store::Store;
use tokio::sync::watch;

use crate::log::{self, LoggedProject};
use crate::rows::{self, RowError};

const PAGE: u32 = 256;

/// One project event, with the project as it is now.
#[derive(Clone, Debug)]
pub struct Change {
    /// The event's sequence in the log.
    pub sequence: i64,
    pub project_id: String,
    /// `None` once the project is deleted.
    pub project: Option<OrchestrationProjectShell>,
}

#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Row(#[from] RowError),
}

struct Follower {
    store: Store,
    committed: watch::Receiver<i64>,
    cursor: i64,
    pending: VecDeque<LoggedProject>,
}

impl Follower {
    async fn next(&mut self) -> Result<Option<Change>, FeedError> {
        let logged = loop {
            if let Some(logged) = self.pending.pop_front() {
                break logged;
            }
            // Marked seen before the read, so a commit during it wakes again.
            self.committed.mark_unchanged();
            let after = self.cursor;
            let page = self
                .store
                .read(move |conn| log::project_events_after(conn, after, PAGE))
                .await?;
            if page.is_empty() {
                if self.committed.changed().await.is_err() {
                    return Ok(None);
                }
                continue;
            }
            self.cursor = page.last().map_or(after, |last| last.sequence);
            self.pending = page.into();
        };
        let id = logged.project_id.clone();
        let row = self.store.read(move |conn| rows::get(conn, &id)).await?;
        let project = row
            .filter(|row| row.deleted_at.is_none())
            .map(|row| row.to_shell())
            .transpose()?;
        Ok(Some(Change {
            sequence: logged.sequence,
            project_id: logged.project_id,
            project,
        }))
    }
}

/// Every project event after `after_sequence`, in order and without end. It
/// reads the log, so a slow reader misses nothing.
pub(crate) fn follow(
    store: Store,
    committed: watch::Receiver<i64>,
    after_sequence: i64,
) -> BoxStream<'static, Result<Change, FeedError>> {
    let follower = Follower {
        store,
        committed,
        cursor: after_sequence,
        pending: VecDeque::new(),
    };
    Box::pin(stream::unfold(Some(follower), |follower| async {
        let mut follower = follower?;
        match follower.next().await {
            Ok(change) => change.map(|change| (Ok(change), Some(follower))),
            // The error is the last item.
            Err(error) => Some((Err(error), None)),
        }
    }))
}
