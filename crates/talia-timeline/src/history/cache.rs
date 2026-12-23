//! The whole indexes a server read last, each good until one of the threads it
//! came from has a new event (`readSnapshotTimelineIndex`).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use talia_model::ThreadId;
use talia_store::rusqlite::Connection;

use crate::error::Result;
use crate::fold::{Facts, FactsOf};
use crate::projection::Projection;
use crate::{read, records, visibility};

/// `TIMELINE_INDEX_CACHE_LIMIT`.
const KEPT: usize = 8;

/// One for each database it reads.
#[derive(Default)]
pub struct HistoryCache(Mutex<Vec<Kept>>);

/// The whole index of a thread.
pub(super) struct Index {
    pub projection: Projection,
    /// Read when a page first folds.
    facts: OnceLock<FactsOf>,
}

impl Index {
    pub fn read(conn: &Connection, thread: &ThreadId) -> Result<Self> {
        Ok(Self {
            projection: read::history_projection(conn, thread)?,
            facts: OnceLock::new(),
        })
    }

    /// What folding asks of the rows, the inherited ones included.
    pub fn facts(&self, conn: &Connection) -> Result<&FactsOf> {
        if let Some(facts) = self.facts.get() {
            return Ok(facts);
        }
        let rows = &self.projection.visible_turn_items;
        let threads: HashSet<&ThreadId> = rows.iter().map(|row| &row.source_thread_id).collect();
        let mut facts = FactsOf::new();
        for thread in threads {
            facts.extend(Facts::read(conn, thread, 0..=i64::MAX)?);
        }
        Ok(self.facts.get_or_init(|| facts))
    }
}

struct Kept {
    thread: ThreadId,
    /// The last event of the thread and of each it forked from.
    sequences: Vec<(ThreadId, u64)>,
    index: Arc<Index>,
}

impl HistoryCache {
    fn held(&self) -> MutexGuard<'_, Vec<Kept>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The index held of `thread`, when nothing happened since it was read.
    pub(super) fn current(
        &self,
        conn: &Connection,
        thread: &ThreadId,
    ) -> Result<Option<Arc<Index>>> {
        let held = {
            let mut held = self.held();
            held.iter()
                .position(|kept| kept.thread == *thread)
                .map(|at| {
                    let kept = held.remove(at);
                    let found = (kept.sequences.clone(), Arc::clone(&kept.index));
                    held.push(kept);
                    found
                })
        };
        let Some((sequences, index)) = held else {
            return Ok(None);
        };
        for (thread, sequence) in sequences {
            if read::snapshot_sequence(conn, &thread)? != sequence {
                return Ok(None);
            }
        }
        Ok(Some(index))
    }

    /// Reads the whole index of `thread` and keeps it, the longest unused
    /// going first.
    pub(super) fn read(&self, conn: &Connection, thread: &ThreadId) -> Result<Arc<Index>> {
        // Before the rows: an event in between then ages the index, and never
        // hides behind it.
        let mut sequences = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Some(thread.clone());
        while let Some(id) = next.take() {
            if !seen.insert(id.clone()) {
                break;
            }
            let fork = visibility::inherited_fork(&records::thread(conn, &id)?);
            next = fork.map(|fork| fork.thread_id);
            let sequence = read::snapshot_sequence(conn, &id)?;
            sequences.push((id, sequence));
        }
        let index = Arc::new(Index::read(conn, thread)?);
        let mut held = self.held();
        held.retain(|kept| kept.thread != *thread);
        if held.len() >= KEPT {
            held.remove(0);
        }
        held.push(Kept {
            thread: thread.clone(),
            sequences,
            index: Arc::clone(&index),
        });
        Ok(index)
    }
}
