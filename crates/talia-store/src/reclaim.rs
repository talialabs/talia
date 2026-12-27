//! Rewriting a database that cannot give its free pages back (upstream
//! `persistence/DatabaseMaintenance.ts`, which does it with the server
//! stopped; here it runs on the writer's connection, so writes wait and reads
//! go on). All that rewrites the database is in this file.
//!
//! `VACUUM` builds a copy in a temporary file and writes it back in one
//! transaction: a server killed halfway, or a full disk, leaves the database as
//! it was. It is refused while an agent works: what one says in the meantime
//! would wait in memory, and be lost with the server.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use rusqlite::types::Value;
use rustix::fs::Access;

use crate::migrations::table_exists;
use crate::{Error, Store};

/// The `auto_vacuum` of a database that only `VACUUM` can shrink.
const NONE: i64 = 0;

/// How big the database is, and whether it shrinks on its own.
#[derive(Debug, Clone, Copy)]
pub struct DatabaseSize {
    pub database_bytes: i64,
    pub free_bytes: i64,
    pub auto_vacuum: i64,
}

impl DatabaseSize {
    /// Whether only a rewrite gives the free space back.
    pub fn needs_rewrite(&self) -> bool {
        self.auto_vacuum == NONE
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RewriteError {
    #[error("This database already shrinks on its own. Nothing to reclaim.")]
    ShrinksByItself,
    #[error("Wait until no agent works, then try again.")]
    AgentsWorking,
    #[error("Could not check free disk space at {}. Check access and try again.", .0.display())]
    SpaceUnknown(PathBuf),
    #[error(
        "Reclaiming needs {} of free disk space in {}. {} is free.",
        format_bytes(*.needed),
        .directory.display(),
        format_bytes(*.free)
    )]
    NoRoom {
        directory: PathBuf,
        needed: u64,
        free: u64,
    },
    #[error(transparent)]
    Store(#[from] Error),
}

impl From<rusqlite::Error> for RewriteError {
    fn from(error: rusqlite::Error) -> Self {
        Error::from(error).into()
    }
}

/// `formatDatabaseBytes`: the unit is picked after rounding.
pub fn format_bytes(count: u64) -> String {
    let mebibytes = format!("{:.1}", count as f64 / 1_048_576.0);
    if mebibytes.parse::<f64>().is_ok_and(|shown| shown >= 1024.0) {
        format!("{:.2} GiB", count as f64 / 1_073_741_824.0)
    } else if count.div_ceil(1024) >= 1024 {
        format!("{mebibytes} MiB")
    } else {
        format!("{} KiB", count.div_ceil(1024))
    }
}

impl Store {
    pub async fn size(&self) -> Result<DatabaseSize, Error> {
        self.read(|conn| Ok::<_, Error>(size(conn)?)).await
    }

    /// Whether the database can be rewritten now: it cannot shrink on its own,
    /// no agent works and the disk has room for the copy.
    pub async fn check_rewrite(&self) -> Result<(), RewriteError> {
        self.read(check).await
    }

    /// Rewrites the database into incremental auto-vacuum, which takes as long
    /// as copying it. Writes wait until it is done.
    pub async fn rewrite(&self) -> Result<(), RewriteError> {
        self.rewrite_with("VACUUM").await
    }

    /// Writes the database anew into `target`, a file that is not there yet:
    /// without free pages, and shrinking on its own from then on. For a copy
    /// that takes the database's place, with nobody at work on it. It needs
    /// room for what the database holds once, beside `target`, and none in the
    /// temporary folder.
    pub async fn rewrite_into(&self, target: PathBuf) -> Result<(), RewriteError> {
        self.exclusive(move |conn| -> Result<(), RewriteError> {
            truncate_log(conn)?;
            if !write_into(conn, &target)? {
                Connection::open(&target)?.execute_batch(REBUILD_MESSAGE_SEARCH)?;
            }
            Ok(())
        })
        .await
    }

    /// [`Store::rewrite`] with `vacuum` as the statements that rewrite, so that
    /// a test can have them renumber the messages.
    #[doc(hidden)]
    pub async fn rewrite_with(&self, vacuum: &'static str) -> Result<(), RewriteError> {
        self.exclusive(move |conn| {
            // What the log holds goes into the file first, so that the room is
            // counted on a disk that has it back.
            truncate_log(conn)?;
            // Asked again here, where no write can come between.
            check(conn)?;
            let rewritten = rewrite(conn, vacuum);
            if !conn.is_autocommit() {
                conn.execute_batch("ROLLBACK")?;
            }
            // A disk that filled stays full while the log holds what was
            // written to it.
            if rewritten.is_err()
                && let Err(error) = truncate_log(conn)
            {
                tracing::warn!(%error, "could not empty the log after a failed rewrite");
            }
            // The writer keeps temporary tables in memory otherwise.
            conn.execute_batch("PRAGMA temp_store = MEMORY")?;
            Ok(rewritten?)
        })
        .await
    }
}

/// Lets `work` take rows out of a database that nobody else has open, and gives
/// all its free pages back at once: taking them one at a time looks through the
/// list of all free ones for each. No log is written, which would need as much
/// room again. So one that fails half way is damaged: this is for a copy that is
/// thrown away then.
pub fn shrink_copy(
    database: &Path,
    work: impl FnOnce(&Connection) -> Result<(), Error>,
) -> Result<(), Error> {
    let conn = Connection::open(database)?;
    let journal =
        |mode: &str| conn.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |_| Ok(()));
    journal("OFF")?;
    work(&conn)?;
    let size = size(&conn)?;
    if !size.needs_rewrite() && size.free_bytes > 0 {
        // The commit of this moves the pages, and nothing else is in it.
        conn.execute_batch("PRAGMA auto_vacuum = FULL; PRAGMA auto_vacuum = INCREMENTAL")?;
    }
    Ok(journal("WAL")?)
}

/// Writes what `conn` reads anew into `target`, a file that is not there yet:
/// without free pages, and shrinking on its own from then on. `conn` may be one
/// that only reads; it is one read transaction. Answers whether the messages
/// kept their row numbers, which the search indexes are keyed by.
pub fn write_into(conn: &Connection, target: &Path) -> rusqlite::Result<bool> {
    let mode: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    if mode == NONE {
        // Of this connection, the new file takes it.
        conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL")?;
    }
    let name = target.as_os_str().as_bytes();
    conn.execute("VACUUM INTO CAST(?1 AS TEXT)", [name])?;
    let written = Connection::open(target)?;
    if !table_exists(&written, "orchestration_v2_projection_messages")? {
        return Ok(true);
    }
    keep_their_rows(conn, &written)
}

const MESSAGE_ROWS: &str =
    "SELECT message_id, rowid FROM orchestration_v2_projection_messages ORDER BY message_id";

/// Whether each message that both databases have has the same row number: the
/// first may have been written since the second was made of it.
fn keep_their_rows(conn: &Connection, written: &Connection) -> rusqlite::Result<bool> {
    let (mut here, mut there) = (conn.prepare(MESSAGE_ROWS)?, written.prepare(MESSAGE_ROWS)?);
    let row = |row: &rusqlite::Row<'_>| Ok((row.get::<_, Value>(0)?, row.get::<_, i64>(1)?));
    let mut here = here.query_map([], row)?;
    let mut mine = here.next().transpose()?;
    for theirs in there.query_map([], row)? {
        let (id, number) = theirs?;
        // Both are in SQLite's order, by the bytes of the ids.
        while mine.as_ref().is_some_and(|(mine, _)| is_before(mine, &id)) {
            mine = here.next().transpose()?;
        }
        if mine
            .as_ref()
            .is_some_and(|mine| mine.0 == id && mine.1 != number)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Ids are text. Of anything else, which no server writes, the order is not told.
fn is_before(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Text(one), Value::Text(other)) => one.as_bytes() < other.as_bytes(),
        (Value::Text(_), _) => false,
        (_, Value::Text(_)) => true,
        _ => false,
    }
}

/// Moves the log into the database file and empties it. With a reader still
/// behind, a later checkpoint does it, so the answer does not matter.
fn truncate_log(conn: &Connection) -> rusqlite::Result<()> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
}

pub(crate) fn size(conn: &Connection) -> rusqlite::Result<DatabaseSize> {
    let pragma =
        |name: &str| conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0));
    let page = pragma("page_size")?;
    Ok(DatabaseSize {
        database_bytes: pragma("page_count")? * page,
        free_bytes: pragma("freelist_count")? * page,
        auto_vacuum: pragma("auto_vacuum")?,
    })
}

/// Fails only while the database is as it was.
pub(crate) fn rewrite(conn: &Connection, vacuum: &str) -> rusqlite::Result<()> {
    // `VACUUM` copies the whole database into temporary storage, which must not
    // be memory.
    conn.execute_batch("PRAGMA temp_store = FILE")?;
    conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL")?;
    let before = message_rows(conn)?;
    conn.execute_batch(vacuum)?;
    if let Err(error) = settle(conn, before) {
        tracing::error!(%error, "the database was rewritten, but what follows that failed");
    }
    Ok(())
}

/// What follows the rewrite: the search indexes if it renumbered messages, and
/// the files made as small as they can be.
fn settle(conn: &Connection, before: u64) -> rusqlite::Result<()> {
    // Filling the indexes again takes ten times as long as `VACUUM`, and SQLite
    // keeps the row numbers of a table that has an index.
    if message_rows(conn)? != before {
        conn.execute_batch(REBUILD_MESSAGE_SEARCH)?;
    }
    // The pages that this freed, one row each.
    let mut vacuum = conn.prepare("PRAGMA incremental_vacuum")?;
    let mut rows = vacuum.query([])?;
    while rows.next()?.is_some() {}
    truncate_log(conn)
}

/// Which row number each message has, which the search indexes are keyed by,
/// as one number. Reads only the index of the ids.
fn message_rows(conn: &Connection) -> rusqlite::Result<u64> {
    let mut statement = conn.prepare(MESSAGE_ROWS)?;
    let mut rows = statement.query([])?;
    let mut hasher = DefaultHasher::new();
    while let Some(row) = rows.next()? {
        row.get_ref(0)?.as_bytes_or_null()?.hash(&mut hasher);
        row.get::<_, i64>(1)?.hash(&mut hasher);
    }
    Ok(hasher.finish())
}

/// Whether an agent works: a turn goes on, or something it asked for is being
/// done (`isActiveRun`, and the effect outbox).
pub(crate) fn agents_work(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM orchestration_v2_projection_runs \
         WHERE status IN ('preparing', 'starting', 'running', 'waiting')) \
         OR EXISTS (SELECT 1 FROM orchestration_v2_effect_outbox WHERE status = 'running')",
        [],
        |row| row.get(0),
    )
}

fn check(conn: &Connection) -> Result<(), RewriteError> {
    let size = size(conn)?;
    if !size.needs_rewrite() {
        return Err(RewriteError::ShrinksByItself);
    }
    if agents_work(conn)? {
        return Err(RewriteError::AgentsWorking);
    }
    room_for(conn)
}

/// Whether the disks have room for a rewrite of this database.
pub(crate) fn room_for(conn: &Connection) -> Result<(), RewriteError> {
    let size = size(conn)?;
    let database = PathBuf::from(conn.path().unwrap_or_default());
    let live = u64::try_from(size.database_bytes - size.free_bytes).unwrap_or(0);
    room(&database, live)
}

/// A volume: its device number and how much is free on it.
#[derive(Debug, Clone, Copy)]
struct Volume {
    device: u64,
    free: u64,
}

fn volume(directory: &Path) -> Result<Volume, RewriteError> {
    let unknown = || RewriteError::SpaceUnknown(directory.to_owned());
    let device = std::fs::metadata(directory).map_err(|_| unknown())?.dev();
    let stats = rustix::fs::statvfs(directory).map_err(|_| unknown())?;
    Ok(Volume {
        device,
        free: stats.f_bavail.saturating_mul(stats.f_frsize),
    })
}

/// SQLite's search order for its temporary files (`unixTempFileDir`).
pub fn temporary_directory() -> PathBuf {
    let set = ["SQLITE_TMPDIR", "TMPDIR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from);
    let usual = ["/var/tmp", "/usr/tmp", "/tmp"].map(PathBuf::from);
    set.chain(usual)
        .find(|directory| {
            directory.is_dir()
                && rustix::fs::access(directory, Access::WRITE_OK | Access::EXEC_OK).is_ok()
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// What is too small for a rewrite: whether it is the temporary volume, how
/// much it needs and how much it has. `VACUUM` copies the live pages to a
/// temporary file, then writes them again to the log beside the database.
fn shortage(database: Volume, temporary: Volume, live: u64) -> Option<(bool, u64, u64)> {
    let copy = live.saturating_add(live.div_ceil(10));
    let same = database.device == temporary.device;
    let needed = if same { copy.saturating_mul(2) } else { copy };
    if database.free < needed {
        return Some((false, needed, database.free));
    }
    (!same && temporary.free < copy).then_some((true, copy, temporary.free))
}

fn room(database: &Path, live: u64) -> Result<(), RewriteError> {
    // SQLite keeps the log beside the file a link points at.
    let resolved = std::fs::canonicalize(database)
        .map_err(|_| RewriteError::SpaceUnknown(database.to_owned()))?;
    let beside = resolved.parent().unwrap_or(Path::new("."));
    let temporary = temporary_directory();
    match shortage(volume(beside)?, volume(&temporary)?, live) {
        None => Ok(()),
        Some((in_temporary, needed, free)) => Err(RewriteError::NoRoom {
            directory: if in_temporary {
                temporary
            } else {
                beside.to_owned()
            },
            needed,
            free,
        }),
    }
}

/// `indexedMessageCondition`: which messages the search indexes hold, as the
/// triggers have it.
macro_rules! indexed {
    () => {
        concat!(
            "messages.streaming = 0",
            " AND json_valid(messages.payload_json)",
            " AND (messages.role = 'assistant' OR (messages.role = 'user'",
            " AND COALESCE(json_extract(messages.payload_json, '$.createdBy'), 'user') = 'user'))",
            " AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_threads AS excluded",
            " WHERE excluded.thread_id = messages.thread_id AND (",
            "excluded.deleted_at IS NOT NULL OR excluded.archived_at IS NOT NULL",
            " OR (json_valid(excluded.payload_json) IS 1 AND (",
            "json_extract(excluded.payload_json, '$.lineage.relationshipToParent') IS 'subagent'",
            " OR json_extract(excluded.payload_json, '$.lineage.sideChat') IS 1",
            " OR json_extract(excluded.payload_json, '$.lineage.workflowStep') IS 1",
            " OR json_type(excluded.payload_json, '$.delegatedFrom') IS 'object'",
            " OR json_extract(excluded.payload_json, '$.handoff.state') IS 'departed'))))",
            // A message that only held attachments, whose text upstream wrote for it.
            " AND CASE WHEN NOT json_valid(messages.payload_json) THEN NULL",
            " WHEN substr(json_extract(messages.payload_json, '$.text'), 1, 11) = 'Ultrathink:'",
            " COLLATE NOCASE THEN ltrim(substr(json_extract(messages.payload_json, '$.text'), 12),",
            " '\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}",
            "\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}')",
            " ELSE json_extract(messages.payload_json, '$.text') END",
            " COLLATE BINARY <> '[User attached one or more files without additional text. ",
            "Respond using the conversation context and the attached files.]'",
        )
    };
}

/// The search indexes are keyed by the messages' row numbers. Should `VACUUM`
/// renumber them, the indexes are filled again in one transaction
/// (`rebuildMessageSearch` in `orchestration-v2/messageSearchIndex.ts`).
const REBUILD_MESSAGE_SEARCH: &str = concat!(
    "BEGIN IMMEDIATE;",
    "INSERT INTO orchestration_v2_message_search (orchestration_v2_message_search)",
    " VALUES ('delete-all');",
    "INSERT INTO orchestration_v2_message_search (rowid, text)",
    " SELECT messages.rowid, replace(replace(",
    "COALESCE(messages.search_text, json_extract(messages.payload_json, '$.text')),",
    " '’', ''''), '‘', '''')",
    " FROM orchestration_v2_projection_messages AS messages",
    " WHERE json_extract(messages.payload_json, '$.text') IS NOT NULL AND ",
    indexed!(),
    ";",
    "INSERT INTO orchestration_v2_message_cjk_search (orchestration_v2_message_cjk_search)",
    " VALUES ('delete-all');",
    "INSERT INTO orchestration_v2_message_cjk_search (rowid, text)",
    " SELECT messages.rowid, messages.cjk_bigrams",
    " FROM orchestration_v2_projection_messages AS messages",
    " WHERE messages.cjk_bigrams IS NOT NULL AND ",
    indexed!(),
    ";",
    "COMMIT;",
);

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(device: u64, free: u64) -> Volume {
        Volume { device, free }
    }

    #[test]
    fn a_rewrite_needs_room_for_two_copies_on_one_volume() {
        let here = |free| shortage(volume(1, free), volume(1, free), 1000);
        assert_eq!(here(2200), None);
        assert_eq!(here(2199), Some((false, 2200, 2199)));
        let apart = |database, temporary| shortage(volume(1, database), volume(2, temporary), 1000);
        assert_eq!(apart(1100, 1100), None);
        assert_eq!(apart(1099, 5000), Some((false, 1100, 1099)));
        assert_eq!(apart(5000, 1099), Some((true, 1100, 1099)));
    }

    #[test]
    fn sizes_are_written_as_upstream_writes_them() {
        assert_eq!(format_bytes(1), "1 KiB");
        assert_eq!(format_bytes(1_048_575), "1.0 MiB");
        assert_eq!(format_bytes(1_073_741_823), "1.00 GiB");
        assert_eq!(format_bytes(3_221_225_472), "3.00 GiB");
    }

    #[test]
    fn messages_that_both_have_are_compared_by_their_numbers() {
        let of = |rows: &str| {
            let conn = Connection::open_in_memory().unwrap();
            let made =
                "CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY)";
            conn.execute_batch(made).unwrap();
            let insert = format!(
                "INSERT INTO orchestration_v2_projection_messages (rowid, message_id) VALUES {rows}"
            );
            conn.execute_batch(&insert).unwrap();
            conn
        };
        let written = of("(1, 'a'), (5, 'c'), (7, 'd')");
        for (rows, kept) in [
            ("(1, 'a'), (5, 'c'), (7, 'd')", true),
            // Some came and went while it was written.
            ("(1, 'a'), (3, 'b'), (7, 'd'), (9, 'e')", true),
            ("(9, 'e')", true),
            ("(1, 'a'), (3, 'c'), (7, 'd')", false),
            ("(3, 'b'), (8, 'd')", false),
        ] {
            assert_eq!(
                keep_their_rows(&of(rows), &written).unwrap(),
                kept,
                "{rows}"
            );
        }
    }
}
