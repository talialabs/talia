//! What a letter keeps for the next one (`ThreadSearch.ts`,
//! `olderSettledCandidates` and `reuseSubjects`): the older settled threads
//! while nothing is written, and after a write every thread whose scored
//! fields are as they were.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use talia_store::rusqlite::Connection;

use crate::SearchError;
use crate::subjects::{Candidate, OlderSettled, older_settled_candidate, older_settled_rows};

/// Upstream's bounds: past either, nothing is kept.
const SUBJECTS_KEPT: usize = 20_000;
/// In UTF-16 units of the fields and project titles.
const SUBJECT_CHARS_KEPT: usize = 8_000_000;

type Candidates = Arc<Vec<Arc<Candidate>>>;

/// A thread as it was last read.
struct Subject {
    fields: String,
    candidate: Arc<Candidate>,
}

impl Subject {
    fn is(&self, fields: &str, project: &str, project_id: &str, label: Option<&str>) -> bool {
        self.fields == fields
            && self.candidate.project_id == project_id
            && self.candidate.subject.project_title.as_deref() == Some(project)
            && self.candidate.subject.environment_label.as_deref() == label
    }
}

/// The last search's candidates and what they were read with.
struct Last {
    version: u64,
    before: String,
    project_ids: Option<String>,
    label: Option<String>,
    candidates: Candidates,
}

#[derive(Default)]
struct State {
    subjects: Arc<HashMap<String, Arc<Subject>>>,
    last: Option<Last>,
}

/// The older settled threads of the last search, shared by every search of a
/// server.
#[derive(Clone, Default)]
pub(crate) struct Older {
    state: Arc<Mutex<State>>,
    #[cfg(test)]
    pub(crate) reads: Arc<Reads>,
}

/// The rows read from the database, and those of them that had to be decoded.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Reads {
    pub(crate) rows: std::sync::atomic::AtomicUsize,
    pub(crate) decoded: std::sync::atomic::AtomicUsize,
}

impl Older {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The older settled threads in row order. `version` is the store's before
    /// `conn`'s snapshot was taken; without one nothing is reused unread.
    pub(crate) fn candidates(
        &self,
        conn: &Connection,
        version: Option<u64>,
        older: &OlderSettled,
        label: Option<&str>,
    ) -> Result<Candidates, SearchError> {
        let previous = {
            let state = self.state();
            if let Some(last) = &state.last
                && Some(last.version) == version
                && last.before == older.before
                && last.project_ids == older.project_ids
                && last.label.as_deref() == label
            {
                return Ok(last.candidates.clone());
            }
            state.subjects.clone()
        };
        let rows = older_settled_rows(conn, older)?;
        #[cfg(test)]
        self.reads
            .rows
            .fetch_add(rows.len(), std::sync::atomic::Ordering::SeqCst);
        let mut candidates = Vec::with_capacity(rows.len());
        let mut next = HashMap::with_capacity(rows.len());
        let mut chars = 0;
        for row in rows {
            chars += talia_prims::js::utf16_len(&row.fields)
                + talia_prims::js::utf16_len(&row.project_title);
            let kept = previous
                .get(&row.thread_id)
                .filter(|kept| kept.is(&row.fields, &row.project_title, &row.project_id, label));
            let subject = match kept {
                Some(kept) => kept.clone(),
                None => {
                    let candidate = Arc::new(older_settled_candidate(&row, label)?);
                    #[cfg(test)]
                    self.reads
                        .decoded
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Arc::new(Subject {
                        fields: row.fields,
                        candidate,
                    })
                }
            };
            candidates.push(subject.candidate.clone());
            next.insert(row.thread_id, subject);
        }
        let candidates = Arc::new(candidates);
        let mut state = self.state();
        if next.len() <= SUBJECTS_KEPT && chars <= SUBJECT_CHARS_KEPT {
            state.subjects = Arc::new(next);
            state.last = version.map(|version| Last {
                version,
                before: older.before.clone(),
                project_ids: older.project_ids.clone(),
                label: label.map(str::to_owned),
                candidates: candidates.clone(),
            });
        } else {
            *state = State::default();
        }
        Ok(candidates)
    }
}
