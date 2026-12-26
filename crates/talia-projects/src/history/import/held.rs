//! What threads here hold of the sessions on the machine: the list marks those,
//! and they are not brought in a second time.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;

use serde_json::Value;
use talia_store::rusqlite::{Connection, Result, Row};
use talia_store::{FromRow, Query as _};

use super::read::Identity;
use super::recorded;

/// What a session on the machine is to talia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    New,
    /// A thread holds it.
    Here,
    /// A thread holds it as it was: more was said in it since.
    Changed,
    /// Its thread was deleted.
    Deleted,
    /// A thread of an installed upstream app holds it, and comes with that.
    Elsewhere,
}

impl State {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Here => "here",
            Self::Changed => "changed",
            Self::Deleted => "deleted",
            Self::Elsewhere => "elsewhere",
        }
    }
}

struct Holder {
    /// It came from a session file.
    imported: bool,
    deleted: bool,
    /// Turns ran in it here.
    worked: bool,
}

struct Owner {
    native: String,
    holder: Holder,
}

const OWNERS: &str = "
SELECT json_extract(held.payload_json, '$.nativeThreadRef.nativeId'),
  coalesce(held.thread_id, '') LIKE 'import:%',
  thread.deleted_at IS NOT NULL,
  EXISTS (SELECT 1 FROM orchestration_v2_projection_runs run WHERE run.thread_id = held.thread_id)
FROM orchestration_v2_projection_provider_threads held
LEFT JOIN orchestration_v2_projection_threads thread ON thread.thread_id = held.thread_id
WHERE json_valid(held.payload_json)
  AND json_type(held.payload_json, '$.nativeThreadRef.nativeId') = 'text'
UNION ALL
SELECT substr(thread_id, 8 + instr(substr(thread_id, 8), ':')), 1, 1, 0
FROM orchestration_v2_projection_threads
WHERE thread_id LIKE 'import:%:%' AND deleted_at IS NOT NULL";

impl FromRow for Owner {
    fn from_row(row: &Row<'_>) -> Result<Self> {
        Ok(Self {
            native: row.get(0)?,
            holder: Holder {
                imported: row.get(1)?,
                deleted: row.get(2)?,
                worked: row.get(3)?,
            },
        })
    }
}

struct Payload(String);

impl FromRow for Payload {
    fn from_row(row: &Row<'_>) -> Result<Self> {
        Ok(Self(row.get(0)?))
    }
}

pub(crate) struct Held {
    /// By the agent's own id of the session.
    holders: HashMap<String, Vec<Holder>>,
    /// The files of earlier imports as they were read then.
    files: HashMap<String, Vec<Identity>>,
    /// The sessions of an installed upstream app.
    elsewhere: HashSet<String>,
}

impl Held {
    pub(crate) fn read(conn: &Connection) -> talia_store::Result<Self> {
        let mut holders: HashMap<String, Vec<Holder>> = HashMap::new();
        for owner in conn.all::<Owner>(OWNERS, [])? {
            holders.entry(owner.native).or_default().push(owner.holder);
        }
        let mut files: HashMap<String, Vec<Identity>> = HashMap::new();
        let payloads = conn.all::<Payload>(
            "SELECT runtime_payload_json FROM provider_session_runtime
             WHERE json_valid(runtime_payload_json)
               AND json_type(runtime_payload_json, '$.importedTranscripts') = 'array'",
            [],
        )?;
        for Payload(payload) in payloads {
            let payload: Value = serde_json::from_str(&payload).unwrap_or_default();
            let entries = payload["importedTranscripts"].as_array();
            for entry in entries.into_iter().flatten().filter_map(recorded) {
                let known = files.entry(entry.identity.path.clone()).or_default();
                known.push(entry.identity);
            }
        }
        Ok(Self {
            holders,
            files,
            elsewhere: HashSet::new(),
        })
    }

    pub(crate) fn beside(mut self, elsewhere: HashSet<String>) -> Self {
        self.elsewhere = elsewhere;
        self
    }

    /// Whether a thread that is no import holds the session, under whatever
    /// account.
    pub(super) fn is_own(&self, native: &str) -> bool {
        let holders = self.holders.get(native).into_iter().flatten();
        holders.into_iter().any(|one| !one.deleted && !one.imported)
    }

    pub(crate) fn state(&self, native: &str, path: &str, metadata: &Metadata) -> State {
        let holders = self.holders.get(native).map_or(&[][..], Vec::as_slice);
        let mut live = holders.iter().filter(|one| !one.deleted).peekable();
        if live.peek().is_some() {
            let now = Identity::of(path, metadata);
            let moved = |known: &Vec<Identity>| !known.contains(&now);
            let changed = live.all(|one| one.imported && !one.worked)
                && self.files.get(path).is_some_and(moved);
            return if changed { State::Changed } else { State::Here };
        }
        match () {
            () if self.elsewhere.contains(native) => State::Elsewhere,
            () if !holders.is_empty() => State::Deleted,
            () => State::New,
        }
    }
}
