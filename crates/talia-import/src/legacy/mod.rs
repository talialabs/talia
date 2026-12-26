//! Threads that T3 Code stored in its old format
//! (`orchestration-v2/legacy/LegacyV1ThreadImporter.ts`). At a start every such
//! thread gets a shell: its record and its latest messages. The whole
//! transcript follows in the background, or at once when something reads or
//! changes the thread before that. The old tables are only read.

mod records;

use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::json;
use talia_app::{Need, Phase, Registry, Want};
use talia_kernel::{
    Cause, Env, EventSink, FirstSweep, KeyedLocks, LegacyTranscripts, LifecycleNotices, Write,
    cause,
};
use talia_model::*;
use talia_store::rusqlite::{self, Connection, ErrorCode, Row, params};
use talia_store::{Store, WriteTx};

use records::{MessageRow, PREFIX, THREAD_COLUMNS, ThreadRow, item_id};

/// Messages per write, so that a long thread does not hold up the writer.
const BATCH: i64 = 50;

/// What is left to convert has no `thread.created` event yet.
const UNSHELLED: &str = "NOT EXISTS (
    SELECT 1
    FROM orchestration_events AS event INDEXED BY orchestration_events_v2_created_threads_idx
    WHERE event.application_event_version = 2
      AND event.aggregate_kind = 'thread'
      AND event.stream_id = thread.thread_id
      AND event.event_type = 'thread.created'
  )";

/// A message and how many of its thread come no later.
const NUMBERED_MESSAGE: &str = "
  SELECT
    message.message_id,
    message.role,
    message.text,
    message.attachments_json,
    message.context_json,
    message.is_streaming,
    message.created_at,
    message.updated_at,
    (
      SELECT COUNT(*)
      FROM projection_thread_messages AS earlier
      WHERE earlier.thread_id = message.thread_id
        AND earlier.role IN ('user', 'assistant')
        AND (
          earlier.created_at < message.created_at
          OR (
            earlier.created_at = message.created_at
            AND earlier.message_id <= message.message_id
          )
        )
    ) AS ordinal
  FROM projection_thread_messages AS message
  WHERE message.thread_id = ?1";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Sink(#[from] talia_kernel::SinkError),
    #[error(transparent)]
    Record(#[from] serde_json::Error),
    #[error(transparent)]
    Id(#[from] talia_contracts::BlankStringError),
    #[error("talia-schema has no schema named {0}")]
    NoSchema(&'static str),
}

impl Error {
    /// Whether one old row is to blame, so that the other threads can go on.
    fn of_one_row(&self) -> bool {
        match self {
            Self::Record(_) | Self::Id(_) => true,
            Self::Store(talia_store::Error::Sqlite(error)) => unreadable(error),
            Self::Store(_) | Self::Sink(_) | Self::NoSchema(_) => false,
        }
    }
}

/// A value of a type that its column should not hold.
fn unreadable(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::InvalidColumnType(..)
            | rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::IntegralValueOutOfRange(..)
            | rusqlite::Error::Utf8Error(..)
    )
}

/// The old row of a thread, or why that row does not read.
type ReadRow = Result<ThreadRow, rusqlite::Error>;

fn thread_row(conn: &Connection, rowid: i64) -> Result<ReadRow, talia_store::Error> {
    let sql = format!(
        "SELECT {THREAD_COLUMNS} FROM projection_threads AS thread WHERE thread.rowid = ?1"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    match statement.query_row([rowid], ThreadRow::read) {
        Ok(row) => Ok(Ok(row)),
        // The statement is good, so a plain error is about what the row holds:
        // JSON in the list of pull requests that SQLite cannot take.
        Err(error)
            if unreadable(&error) || error.sqlite_error_code() == Some(ErrorCode::Unknown) =>
        {
            Ok(Err(error))
        }
        Err(error) => Err(error.into()),
    }
}

/// The old threads that are not deleted and not converted yet, by what the
/// first start will make of them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Counted {
    pub listed: i64,
    /// Their ids.
    pub left_out: Vec<String>,
}

/// Reads each as the conversion does, and writes nothing.
pub(crate) fn unconverted(conn: &Connection, now: Timestamp) -> Result<Counted, Error> {
    let sql = format!(
        "SELECT thread.rowid, CAST(thread.thread_id AS TEXT) FROM projection_threads AS thread
         WHERE thread.deleted_at IS NULL AND {UNSHELLED}"
    );
    let mut counted = Counted::default();
    let read = |row: &Row| {
        let id = row.get_ref(1)?.as_bytes_or_null()?.unwrap_or_default();
        Ok((
            row.get::<_, i64>(0)?,
            String::from_utf8_lossy(id).into_owned(),
        ))
    };
    for (rowid, id) in rows(conn, &sql, [], read)? {
        match converts(conn, rowid, now) {
            Ok(true) => counted.listed += 1,
            Ok(false) => counted.left_out.push(id),
            Err(error) if error.of_one_row() => counted.left_out.push(id),
            Err(error) => return Err(error),
        }
    }
    Ok(counted)
}

/// Whether a shell can be made of this row and its latest messages.
fn converts(conn: &Connection, rowid: i64, now: Timestamp) -> Result<bool, Error> {
    let Ok(row) = thread_row(conn, rowid)? else {
        return Ok(false);
    };
    let thread = records::thread(&row, now)?;
    for message in latest(conn, &row.thread_id)? {
        records::message_events(&thread.id, &message, now)?;
    }
    Ok(true)
}

/// An old thread that stays as it is. The next start tries it again.
fn skipped(thread: &str, error: &dyn std::fmt::Display) {
    tracing::warn!(thread, %error, "left out an old thread that does not read");
}

/// What one step converted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Converted {
    pub threads: u64,
    pub messages: u64,
}

/// Converts the old threads of one database.
pub struct LegacyImporter {
    store: Need<Store>,
    sink: Need<dyn EventSink>,
    env: Need<Env>,
    /// One conversion of a thread at a time.
    locks: KeyedLocks<ThreadId>,
    /// Threads that have nothing left. A transcript once imported stays, and
    /// only a start makes new ones to import.
    done: Mutex<HashSet<ThreadId>>,
}

fn rows<T>(
    conn: &Connection,
    sql: &str,
    params: impl talia_store::rusqlite::Params,
    read: impl Fn(&Row) -> talia_store::rusqlite::Result<T>,
) -> Result<Vec<T>, talia_store::Error> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement.query_map(params, read)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn message(row: &Row, ordinal: i64) -> talia_store::rusqlite::Result<MessageRow> {
    Ok(MessageRow {
        message_id: row.get("message_id")?,
        role: row.get("role")?,
        text: row.get("text")?,
        attachments_json: row.get("attachments_json")?,
        context_json: row.get("context_json")?,
        is_streaming: row.get("is_streaming")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        ordinal,
    })
}

/// The latest message of the user and the latest one of all, which a shell shows.
fn latest(conn: &Connection, thread_id: &str) -> Result<Vec<MessageRow>, talia_store::Error> {
    let mut found: Vec<MessageRow> = Vec::new();
    for roles in ["'user'", "'user', 'assistant'"] {
        let sql = format!(
            "{NUMBERED_MESSAGE} AND message.role IN ({roles})
             ORDER BY message.created_at DESC, message.message_id DESC LIMIT 1"
        );
        let read = |row: &Row| message(row, row.get("ordinal")?);
        for one in rows(conn, &sql, [thread_id], read)? {
            if found.iter().all(|other| other.message_id != one.message_id) {
                found.push(one);
            }
        }
    }
    Ok(found)
}

/// Where the next batch begins.
type Cursor = (String, String);

/// A batch of a transcript: the next messages in order, and of those the ones
/// that are not converted.
struct Batch {
    seen: i64,
    cursor: Option<Cursor>,
    messages: Vec<MessageRow>,
}

fn batch(
    conn: &Connection,
    thread_id: &str,
    after: Option<&Cursor>,
    before: i64,
) -> Result<Batch, talia_store::Error> {
    let past = match after {
        Some(_) => "AND (message.created_at, message.message_id) > (?3, ?4)",
        None => "AND ?3 IS NULL AND ?4 IS NULL",
    };
    // The text of a converted message is not read again.
    let sql = format!(
        "SELECT
           message.message_id,
           message.role,
           CASE WHEN item.turn_item_id IS NULL THEN message.text END AS text,
           CASE WHEN item.turn_item_id IS NULL THEN message.attachments_json END AS attachments_json,
           CASE WHEN item.turn_item_id IS NULL THEN message.context_json END AS context_json,
           message.is_streaming,
           message.created_at,
           message.updated_at,
           item.turn_item_id IS NOT NULL AS imported
         FROM projection_thread_messages AS message
         LEFT JOIN orchestration_v2_projection_turn_items AS item
           ON item.turn_item_id = ?2 || message.message_id
          AND item.thread_id = message.thread_id
         WHERE message.thread_id = ?1
           AND message.role IN ('user', 'assistant')
           {past}
         ORDER BY message.created_at, message.message_id
         LIMIT {BATCH}"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let (created_at, message_id) = after.map(|(at, id)| (at, id)).unzip();
    let mut found = statement.query(params![thread_id, item_id(""), created_at, message_id])?;
    let mut out = Batch {
        seen: 0,
        cursor: None,
        messages: Vec::new(),
    };
    while let Some(row) = found.next()? {
        out.seen += 1;
        if out.seen == BATCH {
            out.cursor = Some((row.get("created_at")?, row.get("message_id")?));
        }
        if !row.get::<_, bool>("imported")? {
            out.messages.push(message(row, before + out.seen)?);
        }
    }
    Ok(out)
}

/// Keeps the numbers of the messages for their items: what is said later comes
/// after them, whenever they are written.
fn reserve(
    tx: &WriteTx<'_>,
    thread_id: &ThreadId,
    messages: &[MessageRow],
) -> Result<(), talia_store::Error> {
    let mut insert = tx.prepare_cached(
        "INSERT INTO orchestration_v2_turn_item_positions (thread_id, turn_item_id, ordinal)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(thread_id, turn_item_id) DO NOTHING",
    )?;
    for message in messages {
        insert.execute(params![
            thread_id.as_str(),
            item_id(&message.message_id),
            message.ordinal
        ])?;
    }
    Ok(())
}

impl LegacyImporter {
    pub fn new(store: Need<Store>, sink: Need<dyn EventSink>, env: Need<Env>) -> Self {
        Self {
            store,
            sink,
            env,
            locks: KeyedLocks::default(),
            done: Mutex::default(),
        }
    }

    fn now(&self) -> Timestamp {
        self.env.get().now()
    }

    async fn write(&self, events: Vec<Event>) -> Result<(), Error> {
        let write = Write {
            events,
            ..Write::default()
        };
        self.sink.get().write(write).await?;
        Ok(())
    }

    /// Threads that have no shell, or a shell without the whole transcript.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub async fn pending(&self) -> Result<i64, Error> {
        let sql = format!(
            "SELECT COUNT(*) FROM (
               SELECT thread.thread_id FROM projection_threads AS thread WHERE {UNSHELLED}
               UNION
               SELECT thread_id FROM orchestration_v2_legacy_imports
               WHERE transcript_imported_at IS NULL
             )"
        );
        let count = self
            .store
            .get()
            .read(move |conn| -> Result<i64, talia_store::Error> {
                Ok(conn.query_row(&sql, [], |row| row.get(0))?)
            });
        Ok(count.await?)
    }

    /// `reconcileShells`: every old thread gets a shell, and shells of an older
    /// upstream get the fields they lack. Nothing may run commands meanwhile.
    ///
    /// # Errors
    ///
    /// When the database cannot be read or written.
    pub async fn reconcile_shells(&self) -> Result<Converted, Error> {
        let now = self.now();
        let mut converted = self.repair(now).await?;
        // `quote`: the id of a bad row need not be text.
        let sql = format!(
            "SELECT thread.rowid, quote(thread.thread_id) FROM projection_threads AS thread
             WHERE {UNSHELLED}
             ORDER BY thread.created_at ASC, thread.thread_id ASC"
        );
        let threads = self.store.get().read(move |conn| {
            rows(conn, &sql, [], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
        });
        for (rowid, name) in threads.await? {
            let shell = match self.row(rowid).await? {
                Ok(row) => self.shell(row, now).await,
                Err(error) => {
                    skipped(&name, &error);
                    continue;
                }
            };
            match shell {
                Ok(messages) => {
                    converted.messages += messages;
                    converted.threads += 1;
                }
                Err(error) if error.of_one_row() => skipped(&name, &error),
                Err(error) => return Err(error),
            }
        }
        Ok(converted)
    }

    async fn row(&self, rowid: i64) -> Result<ReadRow, Error> {
        let row = self.store.get().read(move |conn| thread_row(conn, rowid));
        Ok(row.await?)
    }

    async fn repair(&self, now: Timestamp) -> Result<Converted, Error> {
        // Read the marks in import order to keep the lookups near each other.
        let sql = "SELECT thread.rowid, quote(thread.thread_id), projection.payload_json
             FROM orchestration_v2_legacy_imports AS legacy_import NOT INDEXED
             CROSS JOIN orchestration_v2_projection_threads AS projection
               ON projection.thread_id = legacy_import.thread_id
             CROSS JOIN projection_threads AS thread
               ON thread.thread_id = legacy_import.thread_id
             WHERE json_type(projection.payload_json, '$.pinnedAt') IS NULL
                OR json_type(projection.payload_json, '$.pinOrderKey') IS NULL
                OR json_type(projection.payload_json, '$.snoozedUntil') IS NULL
                OR json_type(projection.payload_json, '$.snoozedAt') IS NULL
                OR json_type(projection.payload_json, '$.unsettledAt') IS NULL
                OR json_type(projection.payload_json, '$.linkedPullRequest') IS NULL
                OR json_type(projection.payload_json, '$.pullRequests') IS NULL
                OR json_type(projection.payload_json, '$.branchPullRequest') IS NULL
                OR json_type(projection.payload_json, '$.activeOrderKey') IS NULL
             ORDER BY thread.created_at ASC, thread.thread_id ASC";
        let stale = self.store.get().read(move |conn| {
            rows(conn, sql, [], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
        });
        let mut converted = Converted::default();
        for (rowid, name, payload) in stale.await? {
            let row = match self.row(rowid).await? {
                Ok(row) => row,
                Err(error) => {
                    skipped(&name, &error);
                    continue;
                }
            };
            let thread = match records::repaired(&payload, &row, now) {
                Ok(Some(thread)) => thread,
                Ok(None) => continue,
                Err(error) if error.of_one_row() => {
                    skipped(&name, &error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let id = format!(
                "{PREFIX}:thread:{}:metadata-repair:{}",
                row.thread_id,
                self.env.get().uuids.v4()
            );
            let thread_id = thread.id.clone();
            let instance = thread.provider_instance_id.clone();
            let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
            let mut event = records::event(id, &thread_id, now, body)?;
            event.draft.provider_instance_id = Some(instance);
            self.write(vec![event]).await?;
            converted.threads += 1;
        }
        Ok(converted)
    }

    /// Returns how many messages the shell has.
    async fn shell(&self, row: ThreadRow, now: Timestamp) -> Result<u64, Error> {
        let thread = records::thread(&row, now)?;
        let thread_id = thread.id.clone();
        let id = row.thread_id.clone();
        let previews = self.store.get().read(move |conn| latest(conn, &id)).await?;

        let event = |suffix: &str, at, body: fn(Box<Thread>) -> EventBody| {
            let id = format!("{PREFIX}:thread:{}:{suffix}", row.thread_id);
            let instance = thread.provider_instance_id.clone();
            records::event(id, &thread_id, at, body(Box::new(thread.clone()))).map(|mut event| {
                event.draft.provider_instance_id = Some(instance);
                event
            })
        };
        let mut events = vec![event(
            "created",
            thread.created_at,
            EventBody::ThreadCreated,
        )?];
        for preview in &previews {
            events.extend(records::message_events(&thread_id, preview, now)?);
        }
        events.push(event(
            "shell",
            thread.updated_at,
            EventBody::ThreadMetadataUpdated,
        )?);

        // Before the events: a stop in between leaves a thread without a shell,
        // which the next start does again. The other way round it would have a
        // shell that nothing says is incomplete.
        let count = previews.len() as u64;
        let (id, updated_at) = (thread_id.clone(), row.updated_at.clone());
        self.store
            .get()
            .write(move |tx| -> Result<(), talia_store::Error> {
                reserve(tx, &id, &previews)?;
                tx.execute(
                    "INSERT INTO orchestration_v2_legacy_imports (
                       thread_id, source_updated_at, shell_imported_at,
                       transcript_imported_at, imported_message_count, last_error
                     ) VALUES (?1, ?2, ?3, NULL, ?4, NULL)
                     ON CONFLICT(thread_id) DO NOTHING",
                    params![
                        id.as_str(),
                        updated_at,
                        now.to_string(),
                        previews.len() as i64
                    ],
                )?;
                Ok(())
            })
            .await?;
        self.write(events).await?;
        Ok(count)
    }

    fn done(&self) -> std::sync::MutexGuard<'_, HashSet<ThreadId>> {
        self.done.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `ensureTranscript`: every message of the thread is there when this
    /// returns. A conversion that stopped half way goes on where it was.
    ///
    /// # Errors
    ///
    /// When the database cannot be read or written; a later call tries again.
    pub async fn transcript(&self, thread_id: &ThreadId) -> Result<Converted, Error> {
        if self.done().contains(thread_id) {
            return Ok(Converted::default());
        }
        let _lock = self.locks.lock(thread_id.clone()).await;
        let id = thread_id.clone();
        let pending = self
            .store
            .get()
            .read(move |conn| -> Result<bool, talia_store::Error> {
                Ok(conn
                    .prepare_cached(
                        "SELECT EXISTS (SELECT 1 FROM orchestration_v2_legacy_imports
                         WHERE thread_id = ?1 AND transcript_imported_at IS NULL)",
                    )?
                    .query_row([id.as_str()], |row| row.get(0))?)
            });
        if !pending.await? {
            self.done().insert(thread_id.clone());
            return Ok(Converted::default());
        }
        let imported_at = self.now();
        let mut cursor: Option<Cursor> = None;
        let (mut seen, mut written) = (0, 0);
        loop {
            let (id, after) = (thread_id.clone(), cursor.take());
            let next = self
                .store
                .get()
                .read(move |conn| batch(conn, id.as_str(), after.as_ref(), seen))
                .await?;
            seen += next.seen;
            cursor = next.cursor;
            if !next.messages.is_empty() {
                let mut events = Vec::with_capacity(next.messages.len() * 2);
                for message in &next.messages {
                    events.extend(records::message_events(thread_id, message, imported_at)?);
                }
                written += next.messages.len() as u64;
                let id = thread_id.clone();
                let messages = next.messages;
                self.store
                    .get()
                    .write(move |tx| reserve(tx, &id, &messages))
                    .await?;
                self.write(events).await?;
            }
            if cursor.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
        let (id, now) = (thread_id.clone(), self.now().to_string());
        self.store
            .get()
            .write(move |tx| -> Result<(), talia_store::Error> {
                tx.execute(
                    "UPDATE orchestration_v2_legacy_imports
                     SET transcript_imported_at = ?2, imported_message_count = ?3, last_error = NULL
                     WHERE thread_id = ?1",
                    params![id.as_str(), now, seen],
                )?;
                Ok(())
            })
            .await?;
        self.done().insert(thread_id.clone());
        Ok(Converted {
            threads: 1,
            messages: written,
        })
    }

    /// `importPendingTranscripts`: the transcripts that are left, one thread
    /// after the other. A thread that fails is left for later.
    pub async fn pending_transcripts(&self) -> Converted {
        let mut converted = Converted::default();
        let ids = self.store.get().read(|conn| {
            rows(
                conn,
                "SELECT thread_id FROM orchestration_v2_legacy_imports
                 WHERE transcript_imported_at IS NULL
                 ORDER BY shell_imported_at ASC, thread_id ASC",
                [],
                |row| row.get::<_, String>(0),
            )
        });
        let ids = match ids.await {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(%error, "could not convert the old transcripts");
                return converted;
            }
        };
        for id in ids {
            let Ok(thread_id) = ThreadId::new(id) else {
                continue;
            };
            match self.transcript(&thread_id).await {
                Ok(one) => {
                    converted.threads += one.threads;
                    converted.messages += one.messages;
                }
                Err(error) => {
                    tracing::warn!(thread = %thread_id, %error,
                        "could not convert the transcript of an old thread");
                    self.failed(&thread_id).await;
                }
            }
            tokio::task::yield_now().await;
        }
        converted
    }

    /// [`pending_transcripts`](Self::pending_transcripts) once settlement's
    /// first sweep is over, where there is one. As upstream's server has it:
    /// what settles at a start settles first, and its transcript then puts its
    /// old time back.
    pub async fn transcripts_after(&self, first_sweep: Option<&Arc<dyn FirstSweep>>) -> Converted {
        if let Some(first_sweep) = first_sweep {
            first_sweep.swept().await;
        }
        self.pending_transcripts().await
    }

    async fn failed(&self, thread_id: &ThreadId) {
        let id = thread_id.clone();
        let noted = self
            .store
            .get()
            .write(move |tx| -> Result<(), talia_store::Error> {
                tx.execute(
                    "UPDATE orchestration_v2_legacy_imports
                     SET last_error = 'Transcript hydration failed; retry on next open.'
                     WHERE thread_id = ?1",
                    [id.as_str()],
                )?;
                Ok(())
            });
        if let Err(error) = noted.await {
            tracing::warn!(thread = %thread_id, %error, "could not note the failure");
        }
    }
}

#[async_trait]
impl LegacyTranscripts for LegacyImporter {
    async fn ensure_transcript(&self, thread_id: &ThreadId) -> Result<(), Cause> {
        match self.transcript(thread_id).await {
            Ok(_) => Ok(()),
            Err(error) => {
                tracing::warn!(thread = %thread_id, %error,
                    "could not convert the transcript of an old thread");
                Err(cause(error))
            }
        }
    }
}

/// Provides [`LegacyTranscripts`], makes the shells before anything can ask for
/// a thread, and converts the transcripts once the server is up and settlement
/// has had its first look.
pub(crate) fn register(app: &mut Registry) {
    let importer = Arc::new(LegacyImporter::new(
        app.needs::<Store>(),
        app.needs::<dyn EventSink>(),
        app.needs::<Env>(),
    ));
    app.provides::<dyn LegacyTranscripts>(importer.clone());
    // For the clients' "Migrating threads" toast: how many there were to do.
    let notices = app.wants::<dyn LifecycleNotices>();
    let found = Arc::new(AtomicI64::new(0));
    let shells = (Arc::clone(&importer), notices.clone(), Arc::clone(&found));
    app.on_start(Phase::Recover, move |_stop| {
        let (importer, notices, found) = shells.clone();
        async move {
            let pending = importer.pending().await?;
            found.store(pending, Ordering::Relaxed);
            tell(&notices, "running", pending);
            let converted = importer.reconcile_shells().await?;
            if converted.threads > 0 {
                tracing::info!(
                    threads = converted.threads,
                    messages = converted.messages,
                    "took over old threads"
                );
            }
            Ok(())
        }
    });
    let first_sweep = app.wants::<dyn FirstSweep>();
    app.on_start(Phase::Background, move |stop| {
        let (importer, notices, found) =
            (Arc::clone(&importer), notices.clone(), Arc::clone(&found));
        let first_sweep = first_sweep.clone();
        tokio::spawn(async move {
            let converted = tokio::select! {
                () = stop.cancelled() => return,
                converted = importer.transcripts_after(first_sweep.get()) => converted,
            };
            if converted.threads > 0 {
                tracing::info!(
                    threads = converted.threads,
                    messages = converted.messages,
                    "converted the transcripts of old threads"
                );
            }
            tell(&notices, "complete", found.load(Ordering::Relaxed));
        });
        async { Ok(()) }
    });
}

fn tell(notices: &Want<dyn LifecycleNotices>, status: &str, total: i64) {
    if let Some(notices) = notices.get()
        && total > 0
    {
        let payload = json!({ "status": status, "totalThreadCount": total });
        notices.publish_notice("legacyThreadMigration", payload);
    }
}
