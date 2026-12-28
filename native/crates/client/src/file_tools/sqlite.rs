//! A SQLite database of the File tab (`binaryPreview.worker.ts`): its tables and fifty rows of
//! one of them. The bytes are a copy in memory that is only read, so SQLite never sees the file
//! itself: nothing is created beside it and nothing locks it.

use std::io::Read as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::functions::FunctionFlags;
use rusqlite::limits::Limit;
use rusqlite::types::{Null, ValueRef};
use rusqlite::{Connection, ErrorCode, MAIN_DB, PrepFlags, Statement};

/// The largest database that is opened unasked (`BINARY_PREVIEW_MAX_BYTES`).
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
/// The largest of this computer's, or of one that a person asks for all the same. The web app has
/// no limit then; this one leaves room under the cap of SQLite's memory.
pub const LARGE_BYTES: usize = 256 * 1024 * 1024;
/// A database with more tables is not opened.
pub const MAX_TABLES: usize = 100;
/// The rows of a page (`SQLITE_PAGE_SIZE`).
pub const PAGE: u64 = 50;
/// The columns that are shown, and the letters of a cell.
pub const MAX_COLUMNS: usize = 50;
pub const CELL: usize = 1024;
/// Stands for the value of a column that the file says how to make (`VIRTUAL`).
pub const GENERATED: &str = "[generated]";
/// Stands for the value of a column whose name is not proper text, which no statement can say.
pub const UNNAMED: &str = "[not read]";
/// All that SQLite may hold, for every database that is open together. The copies are in it.
const HEAP: u64 = 512 * 1024 * 1024;
/// The functions of SQLite that the reader's statements call; `like`, and every other one, is not
/// there.
const CALLED: [&str; 4] = ["count", "length", "substr", "typeof"];
/// How long a value may be while the schema is loaded, and how long a program of SQLite.
const LOAD_LENGTH: i32 = 200_000;
const LOAD_OPS: i32 = 5_000;
/// After how many steps of SQLite the time is looked at, as the schema is loaded and afterwards.
const LOAD_LOOKS: i32 = 10;
const LOOKS: i32 = 1_000;
const HEADER: &[u8] = b"SQLite format 3\0";

/// How long the steps may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The largest file that is opened.
    pub largest: usize,
    /// Opening it and listing its tables.
    pub open: Duration,
    /// Reading one page.
    pub page: Duration,
    /// Counting the rows of one table, and of all of them together.
    pub count: Duration,
    pub counting: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            largest: MAX_BYTES,
            open: Duration::from_secs(30),
            page: Duration::from_secs(15),
            count: Duration::from_secs(5),
            counting: Duration::from_secs(30),
        }
    }
}

/// Why nothing, or no page, is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("This database is too large to preview.")]
    TooLarge,
    #[error("This file is not a SQLite database.")]
    NotSqlite,
    #[error("The database is damaged or cannot be read.")]
    Damaged,
    #[error("This database has more than 100 tables.")]
    TooManyTables,
    #[error("This file took too long to preview. Close it and try again.")]
    TooSlow,
    #[error("This database needs too much memory to preview.")]
    TooMuch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    /// None until its rows are counted, and where counting them took too long.
    pub count: Option<u64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// More rows follow these.
    pub more: bool,
}

/// What there is to show.
#[derive(Clone, Debug, Default)]
pub struct View {
    /// The bytes of the file.
    pub size: u64,
    /// The file says that it has a log beside it, whose changes are not in what is read.
    pub wal: bool,
    /// None while it is opened.
    pub tables: Option<Result<Arc<Vec<Table>>, Refused>>,
    /// The table and the page of it that were asked for.
    pub shown: (usize, u64),
    /// None while that page is read.
    pub page: Option<Result<Arc<Page>, Refused>>,
}

#[derive(Default)]
struct Inner {
    view: View,
    wanted: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
    /// Goes up with every new wish: what runs for an older one is stopped.
    wish: AtomicU64,
    /// Goes up with every change of what there is to show.
    version: AtomicU64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks for a page. The number goes up under the lock, so that it is read with what it is of.
    fn ask(&self, table: usize, page: u64) {
        let mut inner = self.lock();
        inner.view.shown = (table, page);
        inner.view.page = None;
        inner.wanted = true;
        self.wish.fetch_add(1, Ordering::Release);
        self.version.fetch_add(1, Ordering::Release);
        self.wake.notify_all();
    }
}

/// The wish that runs and until when it may.
struct Watch {
    wish: AtomicU64,
    until: Mutex<Instant>,
}

type Waker = Box<dyn Fn() + Send>;

struct Reader {
    shared: Arc<Shared>,
    watch: Arc<Watch>,
    limits: Limits,
    /// The bytes until they are opened.
    bytes: Option<Arc<[u8]>>,
    connection: Option<Connection>,
    /// The table and page to show once it is open, where that table is still there.
    place: Option<(String, u64)>,
    /// The first table that is not counted, and what counting has taken.
    uncounted: usize,
    counted: Duration,
    waker: Option<Waker>,
}

fn refused(error: &rusqlite::Error) -> Refused {
    match error {
        rusqlite::Error::SqliteFailure(failure, _) => match failure.code {
            ErrorCode::OperationInterrupted => Refused::TooSlow,
            ErrorCode::OutOfMemory | ErrorCode::TooBig => Refused::TooMuch,
            ErrorCode::NotADatabase => Refused::NotSqlite,
            _ => Refused::Damaged,
        },
        _ => Refused::Damaged,
    }
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn words(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => "NULL".to_owned(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
    }
}

/// The words of a cell. SQLite counts a letter with all the bytes that trail it as one, so what
/// is not proper text is cut by its bytes too.
fn cell(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Text(bytes) => {
            let bytes = &bytes[..bytes.len().min(CELL * 4)];
            String::from_utf8_lossy(bytes).chars().take(CELL).collect()
        }
        other => words(other),
    }
}

/// Puts a function that does nothing in the place of each that the reader does not call. What a
/// file says may name one, and one call over long values can outlast every check of the time.
fn silence(connection: &Connection) -> Result<(), rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT DISTINCT name FROM pragma_function_list WHERE builtin = 1 AND type = 's'",
    )?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    for name in names.iter().filter(|name| !CALLED.contains(&name.as_str())) {
        connection.create_scalar_function(name.as_str(), -1, flags, |_| Ok(Null))?;
    }
    Ok(())
}

/// Loads the schema. As it does, SQLite reads `sqlite_stat1` and `sqlite_stat4`, and works out
/// whatever such a table says its columns are made of: under limits that keep that short.
fn load(connection: &Connection) -> Result<(), rusqlite::Error> {
    let length = connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, LOAD_LENGTH)?;
    let ops = connection.set_limit(Limit::SQLITE_LIMIT_VDBE_OP, LOAD_OPS)?;
    connection.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
    connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, length)?;
    connection.set_limit(Limit::SQLITE_LIMIT_VDBE_OP, ops)?;
    Ok(())
}

/// Stops what runs when its time is up, or something else is wished for.
fn watching(
    connection: &mut Connection,
    every: i32,
    watch: &Arc<Watch>,
    shared: &Arc<Shared>,
) -> Result<(), rusqlite::Error> {
    let (watch, shared) = (Arc::clone(watch), Arc::clone(shared));
    connection.progress_handler(
        every,
        Some(move || {
            let until = *watch.until.lock().unwrap_or_else(PoisonError::into_inner);
            Instant::now() >= until
                || shared.wish.load(Ordering::Acquire) != watch.wish.load(Ordering::Acquire)
        }),
    )
}

/// A connection to a copy of `bytes` that can do nothing but read it, and trusts nothing in it.
/// `bytes` are those of [`prepared`].
fn connect(
    bytes: &[u8],
    watch: &Arc<Watch>,
    shared: &Arc<Shared>,
) -> Result<Connection, rusqlite::Error> {
    let mut connection = Connection::open_in_memory()?;
    // First: the load of the schema already needs the cap. It answers with a row.
    let heap = format!("PRAGMA hard_heap_limit={HEAP}");
    connection.query_row(&heap, [], |_| Ok(()))?;
    watching(&mut connection, LOAD_LOOKS, watch, shared)?;
    connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, 50 * 1024 * 1024)?;
    connection.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, 100_000)?;
    connection.set_limit(Limit::SQLITE_LIMIT_EXPR_DEPTH, 100)?;
    connection.set_limit(Limit::SQLITE_LIMIT_TRIGGER_DEPTH, 0)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
    // A name that is no column is an error, not a text.
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
    silence(&connection)?;
    // A copy in memory has no log beside it, so the header of ours says that it keeps none.
    let mut header = [0; 100];
    header.copy_from_slice(&bytes[..100]);
    if header[18] == 2 || header[19] == 2 {
        header[18] = 1;
        header[19] = 1;
    }
    let copy = header.as_slice().chain(&bytes[100..]);
    connection.deserialize_read_exact(MAIN_DB, copy, bytes.len(), true)?;
    // Not before: reading the copy in attaches it.
    connection.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    // Before any statement that would load it without them.
    load(&connection)?;
    watching(&mut connection, LOOKS, watch, shared)?;
    connection.execute_batch("PRAGMA cell_size_check=ON; PRAGMA query_only=ON;")?;
    Ok(connection)
}

/// Checks that `bytes` can be opened. True when the file says that it keeps a log.
fn prepared(bytes: &[u8], largest: usize) -> Result<bool, Refused> {
    if bytes.len() > largest {
        return Err(Refused::TooLarge);
    }
    if bytes.len() < 100 || !bytes.starts_with(HEADER) {
        return Err(Refused::NotSqlite);
    }
    Ok(bytes[18] == 2 || bytes[19] == 2)
}

/// A statement that names what the file holds. It finds no virtual table: the code of one runs
/// further statements, over whatever the file names. Views are off for the connection. A schema
/// can be made so that a "table" of the list is either.
fn of_file<'c>(connection: &'c Connection, sql: &str) -> Result<Statement<'c>, rusqlite::Error> {
    connection.prepare_with_flags(sql, PrepFlags::SQLITE_PREPARE_NO_VTAB)
}

/// A name as it stands in the file, so that a statement that says it means nothing else.
fn exact(value: ValueRef<'_>) -> Option<String> {
    match value {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok().map(str::to_owned),
        _ => None,
    }
}

fn list(connection: &Connection) -> Result<Vec<Table>, Refused> {
    let mut statement = of_file(
        connection,
        "SELECT name FROM sqlite_schema WHERE type='table' AND substr(name, 1, 7) != \
         'sqlite_' AND substr(sql, 1, 20) != 'CREATE VIRTUAL TABLE' COLLATE NOCASE \
         ORDER BY name LIMIT 101",
    )
    .map_err(|error| refused(&error))?;
    let names = statement
        .query_map([], |row| Ok(exact(row.get_ref(0)?)))
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| refused(&error))?;
    if names.len() > MAX_TABLES {
        return Err(Refused::TooManyTables);
    }
    let table = |name| Table { name, count: None };
    Ok(names.into_iter().flatten().map(table).collect())
}

/// A column, and what stands for its values where they are not read.
type Column = (String, Option<&'static str>);

fn columns(connection: &Connection, table: &str) -> Result<Vec<Column>, rusqlite::Error> {
    let sql = format!("PRAGMA table_xinfo({})", quoted(table));
    let mut statement = of_file(connection, &sql)?;
    let mut rows = statement.query([])?;
    let mut names = Vec::new();
    while let Some(row) = rows.next()? {
        // 1 is a hidden column of a virtual table, 2 one that is made as it is read.
        let kind = row.get::<_, i64>(6)?;
        if kind != 1 && names.len() < MAX_COLUMNS {
            let name = row.get_ref(1)?;
            let stand_in = if kind == 2 {
                // What the file says how to make can take for ever, or more stack than there is.
                Some(GENERATED)
            } else {
                exact(name).is_none().then_some(UNNAMED)
            };
            names.push((words(name), stand_in));
        }
    }
    Ok(names)
}

fn read(connection: &Connection, table: &str, page: u64) -> Result<Page, rusqlite::Error> {
    let columns = columns(connection, table)?;
    if columns.is_empty() {
        return Ok(Page::default());
    }
    let fields: Vec<String> = { columns.iter() }
        .map(|(name, stand_in)| {
            if let Some(stand_in) = stand_in {
                return format!("'{stand_in}'");
            }
            let field = quoted(name);
            format!(
                "CASE WHEN typeof({field}) = 'blob' THEN '[blob: ' || length({field}) || CASE \
                 length({field}) WHEN 1 THEN ' byte]' ELSE ' bytes]' END ELSE \
                 substr(CAST({field} AS TEXT), 1, {CELL}) END"
            )
        })
        .collect();
    let sql = format!(
        "SELECT {} FROM {} LIMIT {} OFFSET {}",
        fields.join(","),
        quoted(table),
        PAGE + 1,
        page.saturating_mul(PAGE),
    );
    let mut statement = of_file(connection, &sql)?;
    let mut found = statement.query([])?;
    let mut rows = Vec::new();
    let mut more = false;
    while let Some(row) = found.next()? {
        if rows.len() as u64 == PAGE {
            more = true;
            break;
        }
        let cells = (0..columns.len()).map(|at| row.get_ref(at).map(cell));
        rows.push(cells.collect::<Result<Vec<_>, _>>()?);
    }
    Ok(Page {
        columns: columns.into_iter().map(|(name, _)| name).collect(),
        rows,
        more,
    })
}

impl Reader {
    /// Lets what comes next run for `time`, until something else than `wish` is wished for.
    fn allow(&self, wish: u64, time: Duration) {
        self.watch.wish.store(wish, Ordering::Release);
        let mut until = self
            .watch
            .until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *until = Instant::now() + time;
    }

    fn changed(&self) {
        self.shared.version.fetch_add(1, Ordering::Release);
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    fn open(&mut self, bytes: Arc<[u8]>, wish: u64) {
        self.allow(wish, self.limits.open);
        self.shared.lock().view.size = bytes.len() as u64;
        let opened = prepared(&bytes, self.limits.largest).and_then(|wal| {
            self.shared.lock().view.wal = wal;
            let connection =
                connect(&bytes, &self.watch, &self.shared).map_err(|error| refused(&error))?;
            let tables = list(&connection)?;
            self.connection = Some(connection);
            Ok(Arc::new(tables))
        });
        // The connection has a copy of its own.
        drop(bytes);
        let place = self.place.take();
        let mut inner = self.shared.lock();
        inner.wanted = matches!(&opened, Ok(tables) if !tables.is_empty());
        if let (Ok(tables), Some((name, page))) = (&opened, place)
            && let Some(at) = tables.iter().position(|table| table.name == name)
        {
            inner.view.shown = (at, page);
        }
        inner.view.tables = Some(opened);
        drop(inner);
        self.changed();
    }

    /// The name of the table at `at`.
    fn name(&self, at: usize) -> Option<String> {
        match &self.shared.lock().view.tables {
            Some(Ok(tables)) => tables.get(at).map(|table| table.name.clone()),
            _ => None,
        }
    }

    fn page(&mut self, (table, page): (usize, u64), wish: u64) {
        let (Some(name), Some(connection)) = (self.name(table), self.connection.as_ref()) else {
            return;
        };
        self.allow(wish, self.limits.page);
        let read = read(connection, &name, page);
        let mut inner = self.shared.lock();
        // Something else was asked for meanwhile: this answers nobody.
        if self.shared.wish.load(Ordering::Acquire) != wish {
            return;
        }
        // A page from before a new read, past what the table has now: the first one.
        if page > 0 && matches!(&read, Ok(read) if read.rows.is_empty()) {
            inner.view.shown = (table, 0);
            inner.wanted = true;
            return;
        }
        inner.view.page = Some(read.map(Arc::new).map_err(|error| refused(&error)));
        drop(inner);
        self.changed();
    }

    /// Counts the rows of the next table. False when there is none left to count.
    fn count(&mut self, wish: u64) -> bool {
        if self.counted >= self.limits.counting {
            return false;
        }
        let at = self.uncounted;
        let (Some(name), Some(connection)) = (self.name(at), self.connection.as_ref()) else {
            return false;
        };
        self.allow(
            wish,
            self.limits.count.min(self.limits.counting - self.counted),
        );
        let started = Instant::now();
        // With a condition the rows are walked one by one, which can be stopped.
        let sql = format!("SELECT count(*) FROM {} WHERE +1", quoted(&name));
        let count = of_file(connection, &sql)
            .and_then(|mut statement| statement.query_row([], |row| row.get::<_, i64>(0)));
        self.counted += started.elapsed();
        // Stopped for a new wish: counted again after it.
        if count.is_err() && self.shared.wish.load(Ordering::Acquire) != wish {
            return true;
        }
        self.uncounted += 1;
        let Some(count) = count.ok().and_then(|count| u64::try_from(count).ok()) else {
            return true;
        };
        let mut inner = self.shared.lock();
        if let Some(Ok(tables)) = &mut inner.view.tables
            && let Some(table) = Arc::make_mut(tables).get_mut(at)
        {
            table.count = Some(count);
        }
        drop(inner);
        self.changed();
        true
    }

    /// What is wished for now: its number, and the page that was asked for. None once closed.
    fn take(&mut self) -> Option<(u64, Option<(usize, u64)>)> {
        let mut inner = self.shared.lock();
        if inner.closed {
            return None;
        }
        let wanted = std::mem::take(&mut inner.wanted).then_some(inner.view.shown);
        Some((self.shared.wish.load(Ordering::Acquire), wanted))
    }

    /// Does what [`Reader::take`] gave. False when there was nothing to do.
    fn act(&mut self, wish: u64, wanted: Option<(usize, u64)>) -> bool {
        if let Some(wanted) = wanted {
            self.page(wanted, wish);
            return true;
        }
        self.count(wish)
    }

    /// Does one thing that is to be done. False when there is nothing, or it was closed.
    fn step(&mut self) -> bool {
        let Some((wish, wanted)) = self.take() else {
            return false;
        };
        if let Some(bytes) = self.bytes.take() {
            self.open(bytes, wish);
            return true;
        }
        self.act(wish, wanted)
    }

    fn run(mut self) {
        loop {
            while self.step() {}
            let mut inner = self.shared.lock();
            while !inner.wanted && !inner.closed {
                inner = { self.shared.wake.wait(inner) }.unwrap_or_else(PoisonError::into_inner);
            }
            if inner.closed {
                return;
            }
        }
    }
}

/// A database that is open in a tab. Dropping it stops what runs and frees what it holds.
pub struct Database {
    shared: Arc<Shared>,
    /// Read where it is asked, when nothing can wake the window.
    here: Option<Mutex<Reader>>,
}

impl Database {
    /// Reads `bytes` beside the caller's thread and calls `waker` as things arrive; without one
    /// all is read before this returns.
    #[must_use]
    pub fn open(
        bytes: impl Into<Arc<[u8]>>,
        limits: Limits,
        waker: Option<Waker>,
        place: Option<(String, u64)>,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let aside = waker.is_some();
        let reader = Reader {
            shared: Arc::clone(&shared),
            watch: Arc::new(Watch {
                wish: AtomicU64::new(0),
                until: Mutex::new(Instant::now() + limits.open),
            }),
            limits,
            bytes: Some(bytes.into()),
            connection: None,
            place,
            uncounted: 0,
            counted: Duration::ZERO,
            waker,
        };
        let here = if aside {
            std::thread::spawn(move || reader.run());
            None
        } else {
            let mut reader = reader;
            while reader.step() {}
            Some(Mutex::new(reader))
        };
        Self { shared, here }
    }

    /// Asks for the page `page` of the table at `table`.
    pub fn show(&self, table: usize, page: u64) {
        self.shared.ask(table, page);
        if let Some(reader) = &self.here {
            let mut reader = reader.lock().unwrap_or_else(PoisonError::into_inner);
            while reader.step() {}
        }
    }

    #[must_use]
    pub fn view(&self) -> View {
        self.shared.lock().view.clone()
    }

    /// The name of the table that is shown, and the page: what to show again after a new read.
    #[must_use]
    pub fn place(&self) -> Option<(String, u64)> {
        let inner = self.shared.lock();
        let (at, page) = inner.view.shown;
        match &inner.view.tables {
            Some(Ok(tables)) => tables.get(at).map(|table| (table.name.clone(), page)),
            _ => None,
        }
    }

    /// Changes when [`Database::view`] does.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Acquire)
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let mut inner = self.shared.lock();
        inner.closed = true;
        self.shared.wish.fetch_add(1, Ordering::Release);
        drop(inner);
        self.shared.wake.notify_all();
    }
}

#[must_use]
pub fn is_sqlite(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ending)| {
        ["db", "sqlite", "sqlite3"]
            .iter()
            .any(|one| ending.eq_ignore_ascii_case(one))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// The bytes of a database that `sql` makes.
    fn made(sql: &str) -> Vec<u8> {
        let mut connection = Connection::open_in_memory().expect("a database");
        connection.execute_batch(sql).expect("its statements");
        connection.serialize(MAIN_DB).expect("its bytes").to_vec()
    }

    /// A table `t` of this many numbers.
    fn numbers(count: u32) -> Vec<u8> {
        made(&format!(
            "CREATE TABLE t(a INTEGER, b TEXT); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL \
             SELECT i+1 FROM n WHERE i < {count}) INSERT INTO t SELECT i, hex(zeroblob(20)) \
             FROM n;"
        ))
    }

    fn opened(bytes: Vec<u8>, limits: Limits) -> Database {
        Database::open(bytes, limits, None, None)
    }

    fn tables(database: &Database) -> Vec<(String, Option<u64>)> {
        let tables = database.view().tables.expect("opened").expect("tables");
        { tables.iter() }
            .map(|table| (table.name.clone(), table.count))
            .collect()
    }

    fn page(database: &Database) -> Arc<Page> {
        database.view().page.expect("asked").expect("rows")
    }

    fn refusal(bytes: Vec<u8>) -> Refused {
        let view = opened(bytes, Limits::default()).view();
        view.tables.expect("opened").expect_err("refused")
    }

    #[test]
    fn a_database_shows_its_tables_and_pages_of_their_rows() {
        let database = opened(numbers(120), Limits::default());
        assert_eq!(tables(&database), [("t".to_owned(), Some(120))]);
        let first = page(&database);
        assert_eq!(first.columns, ["a", "b"]);
        assert_eq!((first.rows.len(), first.more), (50, true));
        assert_eq!(first.rows[0][0], "1");
        database.show(0, 2);
        let last = page(&database);
        assert_eq!((last.rows.len(), last.more), (20, false));
        assert_eq!(last.rows[0][0], "101");
        assert!(!database.view().wal);
    }

    #[test]
    fn a_cell_is_cut_and_bytes_and_nothing_are_named() {
        let many: Vec<String> = (0..60).map(|at| format!("c{at}")).collect();
        let bytes = made(&format!(
            "CREATE TABLE \"we\"\"ird name\"(x, y, z, w); INSERT INTO \"we\"\"ird name\" VALUES \
             (NULL, x'00ff', x'01', printf('%.*c', 5000, 'k')); CREATE TABLE wide({});",
            many.join(",")
        ));
        let database = opened(bytes, Limits::default());
        let row = &page(&database).rows[0];
        assert_eq!(row[..3], ["NULL", "[blob: 2 bytes]", "[blob: 1 byte]"]);
        assert_eq!(row[3].len(), CELL);
        database.show(1, 0);
        assert_eq!(page(&database).columns.len(), MAX_COLUMNS);
    }

    #[test]
    fn a_page_from_before_that_the_table_has_no_more_gives_the_first_one() {
        let place = Some(("t".to_owned(), 2));
        let database = Database::open(numbers(60), Limits::default(), None, place);
        assert_eq!(database.view().shown, (0, 0));
        assert_eq!(page(&database).rows.len(), 50);
        // A page that the table still has is kept.
        let place = Some(("t".to_owned(), 1));
        let database = Database::open(numbers(60), Limits::default(), None, place);
        assert_eq!(database.view().shown, (0, 1));
        assert_eq!(page(&database).rows.len(), 10);
    }

    #[test]
    fn the_time_is_looked_at_while_a_small_schema_is_loaded() {
        let limits = Limits {
            open: Duration::ZERO,
            ..Limits::default()
        };
        let view = opened(numbers(1), limits).view();
        assert_eq!(view.tables, Some(Err(Refused::TooSlow)));
    }

    #[test]
    fn a_file_over_the_limit_is_opened_under_a_higher_one() {
        let bytes = numbers(1);
        let size = bytes.len();
        let under = |largest| Limits {
            largest,
            ..Limits::default()
        };
        let view = opened(bytes.clone(), under(size - 1)).view();
        assert_eq!(view.tables, Some(Err(Refused::TooLarge)));
        let database = opened(bytes, under(size));
        assert_eq!(tables(&database), [("t".to_owned(), Some(1))]);
        assert_eq!(database.view().size, size as u64);
    }

    #[test]
    fn views_triggers_and_virtual_tables_are_not_listed() {
        let database = opened(
            made(
                "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; CREATE TRIGGER g AFTER \
                 INSERT ON t BEGIN SELECT 1; END; CREATE VIRTUAL TABLE f USING fts5(body);",
            ),
            Limits::default(),
        );
        let names: Vec<String> = { tables(&database).into_iter() }
            .map(|(name, _)| name)
            .filter(|name| !name.starts_with("f_"))
            .collect();
        assert_eq!(names, ["t"]);
    }

    #[test]
    fn a_log_beside_the_file_is_said_and_its_changes_are_not_shown() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("w.db");
        let writer = Connection::open(&path).expect("a database");
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE t(a); INSERT INTO t VALUES ('in the \
                 file'); PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO t VALUES ('in the log');",
            )
            .expect("its statements");
        let bytes = std::fs::read(&path).expect("the file");
        assert_eq!(bytes[18..20], [2, 2]);
        let database = opened(bytes, Limits::default());
        assert!(database.view().wal);
        assert_eq!(page(&database).rows, [["in the file"]]);
        drop(writer);
    }

    #[test]
    fn what_is_no_database_or_more_than_is_shown_is_refused() {
        assert_eq!(refusal(b"hello".to_vec()), Refused::NotSqlite);
        assert_eq!(refusal(vec![0; MAX_BYTES + 1]), Refused::TooLarge);
        let many: String = (0..101)
            .map(|at| format!("CREATE TABLE t{at}(a);"))
            .collect();
        assert_eq!(refusal(made(&many)), Refused::TooManyTables);
    }

    #[test]
    fn a_file_that_is_cut_off_is_damaged() {
        let mut torn = numbers(500);
        torn.truncate(8192);
        assert_eq!(refusal(torn), Refused::Damaged);
    }

    #[test]
    fn a_table_that_counts_too_long_is_read_without_a_number() {
        let limits = Limits {
            count: Duration::ZERO,
            ..Limits::default()
        };
        let database = opened(numbers(5_000), limits);
        assert_eq!(tables(&database), [("t".to_owned(), None)]);
        assert_eq!(page(&database).rows.len(), 50);
    }

    #[test]
    fn a_page_that_reads_too_long_is_stopped() {
        let limits = Limits {
            page: Duration::ZERO,
            ..Limits::default()
        };
        let database = opened(numbers(5_000), limits);
        database.show(0, 90);
        assert_eq!(database.view().page, Some(Err(Refused::TooSlow)));
    }

    #[test]
    fn a_column_that_the_file_says_how_to_make_is_not_made() {
        // Added after the row, so that making the file does not make the value.
        let database = opened(
            made(
                "CREATE TABLE t(a); INSERT INTO t VALUES (1); ALTER TABLE t ADD COLUMN b \
                 GENERATED ALWAYS AS (zeroblob(2000000000)) VIRTUAL;",
            ),
            Limits::default(),
        );
        assert_eq!(page(&database).rows, [["1", GENERATED]]);
    }

    /// Each column is made of the one before it: SQLite goes as deep as the chain is long.
    #[test]
    fn a_long_chain_of_made_columns_does_not_take_the_stack() {
        let chain: String = (1..400)
            .map(|at| format!(",c{at} AS (c{}{})", at - 1, "+1".repeat(40)))
            .collect();
        let sql = format!("CREATE TABLE t(c0{chain}); INSERT INTO t(c0) VALUES (1);");
        let maker = std::thread::Builder::new().stack_size(64 * 1024 * 1024);
        let bytes = maker.spawn(move || made(&sql)).expect("a thread");
        let bytes = bytes.join().expect("its bytes");
        let database = opened(bytes, Limits::default());
        let row = &page(&database).rows[0];
        assert_eq!(row[..2], ["1", GENERATED]);
    }

    #[test]
    fn a_cell_of_bytes_that_only_trail_is_cut_by_bytes() {
        let database = opened(
            made(
                "CREATE TABLE t(a); INSERT INTO t VALUES (CAST(x'C0' || \
                 CAST(replace(hex(zeroblob(50000)), '00', x'80') AS BLOB) AS TEXT));",
            ),
            Limits::default(),
        );
        let cell = &page(&database).rows[0][0];
        assert_eq!(cell.chars().count(), CELL);
    }

    /// Nothing comes of the listed "table" `name`: no row, and no count.
    fn nothing_comes_of(sql: &str, name: &str) {
        let database = opened(made(sql), Limits::default());
        let tables = tables(&database);
        let at = tables.iter().position(|(one, _)| one == name);
        let at = at.unwrap_or_else(|| panic!("{name} is not listed: {tables:?}"));
        assert_eq!(tables[at].1, None, "{name} was counted");
        database.show(at, 0);
        let page = database.view().page.expect("asked");
        let rows = page.map(|page| page.rows.clone()).unwrap_or_default();
        assert!(rows.is_empty(), "{name} was read: {rows:?}");
    }

    #[test]
    fn a_view_that_is_listed_as_a_table_is_not_run() {
        // A row of type table with no statement, over an index that has the view's name.
        nothing_comes_of(
            "CREATE TABLE t(a); CREATE VIEW v AS SELECT 'ran' AS a; CREATE INDEX i ON t(a); \
             PRAGMA writable_schema=ON; \
             UPDATE sqlite_schema SET name='v', sql='CREATE INDEX v ON t(a)' WHERE name='i'; \
             INSERT INTO sqlite_schema SELECT 'table','v','t',rootpage,'' FROM sqlite_schema \
             WHERE name='v' AND type='index';",
            "v",
        );
        // A second table of its name that SQLite passes over.
        nothing_comes_of(
            "CREATE VIEW v AS SELECT 'ran' AS a; PRAGMA writable_schema=ON; \
             INSERT INTO sqlite_schema VALUES('table','v','v',0,\
             'CREATE TABLE IF NOT EXISTS v(a)');",
            "v",
        );
    }

    #[test]
    fn a_virtual_table_that_is_listed_as_a_table_is_not_read() {
        // A built-in one, which would check what the file says.
        nothing_comes_of(
            "CREATE TABLE t(a); CREATE INDEX pragma_integrity_check ON t(a); \
             PRAGMA writable_schema=ON; \
             INSERT INTO sqlite_schema SELECT 'table','pragma_integrity_check','t',rootpage,'' \
             FROM sqlite_schema WHERE type='index';",
            "pragma_integrity_check",
        );
        // One that is written so that the list does not know it.
        nothing_comes_of(
            "CREATE VIEW v AS SELECT 1 AS rowid, 'ran' AS body; \
             CREATE VIRTUAL TABLE f USING fts5(body, content='v'); PRAGMA writable_schema=ON; \
             UPDATE sqlite_schema SET sql=replace(sql,'CREATE VIRTUAL','CREATE  VIRTUAL') \
             WHERE name='f';",
            "f",
        );
    }

    #[test]
    fn a_name_that_is_no_proper_text_is_not_said_in_a_statement() {
        // With the replacement letter in place of its bytes, each name is that of something else.
        let mut bytes = made(
            "CREATE TABLE t(cq, \"c\u{FFFD}\" AS ('ran')); INSERT INTO t(cq) VALUES ('kept'); \
             CREATE TABLE wq(a); CREATE VIEW \"w\u{FFFD}\" AS SELECT 'ran';",
        );
        for (from, to) in [(b"cq", [b'c', 0xff]), (b"wq", [b'w', 0xff])] {
            let found: Vec<usize> = { bytes.windows(2).enumerate() }
                .filter(|(_, two)| two == from)
                .map(|(at, _)| at)
                .collect();
            assert!(!found.is_empty());
            for at in found {
                bytes[at..at + 2].copy_from_slice(&to);
            }
        }
        let database = opened(bytes, Limits::default());
        assert_eq!(tables(&database), [("t".to_owned(), Some(1))]);
        assert_eq!(page(&database).rows, [[UNNAMED, GENERATED]]);
    }

    #[test]
    fn what_a_file_says_finds_no_function_of_sqlite() {
        let watch = Arc::new(Watch {
            wish: AtomicU64::new(0),
            until: Mutex::new(Instant::now() + Duration::from_secs(3600)),
        });
        let shared = Arc::new(Shared::default());
        let connection = connect(&numbers(1), &watch, &shared).expect("opened");
        let none: bool = connection
            .query_row(
                "SELECT instr('ab', 'b') IS NULL AND upper('a') IS NULL AND ('a' LIKE 'a') IS NULL \
                 AND zeroblob(9) IS NULL",
                [],
                |row| row.get(0),
            )
            .expect("asked");
        assert!(none);
    }

    /// SQLite reads these tables of its own while it loads the schema, columns and all.
    #[test]
    fn what_sqlite_reads_of_its_own_accord_is_kept_short() {
        for table in [
            "sqlite_stat1(tbl,idx,stat AS (c14))",
            "sqlite_stat4(tbl,idx,neq,nlt,ndlt,sample AS (c14))",
        ] {
            // Each column is twice the one before it: a program without end.
            let chain: String = (1..=14)
                .map(|at| format!(",c{at} AS (c{0}||c{0})", at - 1))
                .collect();
            let (name, columns) = table.split_once('(').expect("its columns");
            let sql = format!(
                "CREATE TABLE t(a); CREATE TABLE s(c0{chain}, {columns}; \
                 INSERT INTO s(c0, tbl, idx) VALUES ('', 't', NULL); \
                 PRAGMA writable_schema=ON; \
                 UPDATE sqlite_schema SET name='{name}', tbl_name='{name}', \
                 sql=replace(sql, 'TABLE s(', 'TABLE {name}(') WHERE name='s';"
            );
            assert_eq!(refusal(made(&sql)), Refused::TooMuch, "{name}");
        }
    }

    /// Where the first page of the table `t` starts.
    fn root(bytes: &[u8]) -> (u32, usize) {
        let mut copy = Connection::open_in_memory().expect("a database");
        copy.deserialize_read_exact(MAIN_DB, bytes, bytes.len(), true)
            .expect("its bytes");
        let page: u32 = copy
            .query_row("SELECT rootpage FROM sqlite_schema", [], |row| row.get(0))
            .expect("a table");
        let size = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
        (page, (page as usize - 1) * size)
    }

    #[test]
    fn a_page_tree_that_leads_back_to_itself_ends_as_damage() {
        let mut bytes = numbers(5_000);
        let (page_number, at) = root(&bytes);
        // An inner page, whose last child is now itself.
        assert_eq!(bytes[at], 5);
        bytes[at + 8..at + 12].copy_from_slice(&page_number.to_be_bytes());
        let database = opened(bytes, Limits::default());
        // SQLite goes no deeper than twenty pages, so this one loop brings the rows round that
        // often. A tree of many loops is stopped by the time instead.
        // A page of them is shown meanwhile, and neither the count nor a far page runs on.
        assert_eq!(tables(&database), [("t".to_owned(), None)]);
        assert_eq!(page(&database).rows.len(), 50);
        database.show(0, 1_000_000);
        assert_eq!(database.view().page, Some(Err(Refused::Damaged)));
    }

    #[test]
    fn a_cell_that_claims_more_than_the_file_holds_is_refused() {
        let mut bytes = made("CREATE TABLE t(a); INSERT INTO t VALUES (printf('%.*c', 100, 'k'));");
        let (_, at) = root(&bytes);
        assert_eq!(bytes[at], 13);
        let cell = at + usize::from(u16::from_be_bytes([bytes[at + 8], bytes[at + 9]]));
        // The length of the first cell.
        bytes[cell..cell + 5].copy_from_slice(&[0xff, 0xff, 0xff, 0xff, 0x7f]);
        let database = opened(bytes, Limits::default());
        assert!(matches!(database.view().page, Some(Err(_))));
    }

    #[test]
    fn what_runs_for_an_older_wish_is_stopped() {
        let watch = Arc::new(Watch {
            wish: AtomicU64::new(0),
            until: Mutex::new(Instant::now() + Duration::from_secs(3600)),
        });
        let shared = Arc::new(Shared::default());
        let connection = connect(&numbers(5_000), &watch, &shared).expect("opened");
        let count = || {
            let sql = "SELECT count(*) FROM t WHERE +1";
            connection.query_row(sql, [], |row| row.get::<_, i64>(0))
        };
        assert_eq!(count().expect("counted"), 5_000);
        // Another table is chosen.
        shared.wish.fetch_add(1, Ordering::Release);
        assert_eq!(refused(&count().expect_err("stopped")), Refused::TooSlow);
    }

    #[test]
    fn what_was_read_for_an_older_wish_is_not_kept() {
        let shared = Arc::new(Shared::default());
        let mut reader = Reader {
            shared: Arc::clone(&shared),
            watch: Arc::new(Watch {
                wish: AtomicU64::new(0),
                until: Mutex::new(Instant::now()),
            }),
            limits: Limits::default(),
            bytes: Some(numbers(5_000).into()),
            connection: None,
            place: None,
            uncounted: 0,
            counted: Duration::ZERO,
            waker: None,
        };
        assert!(reader.step());
        let (wish, wanted) = reader.take().expect("open");
        // The same page is asked for again while the first read runs.
        shared.ask(0, 0);
        assert!(reader.act(wish, wanted));
        assert_eq!(shared.lock().view.page, None);
        assert!(reader.step());
        assert!(matches!(shared.lock().view.page, Some(Ok(_))));
    }

    #[test]
    fn a_new_read_shows_the_table_and_page_of_before() {
        let sql = "CREATE TABLE b(x); CREATE TABLE d(x); INSERT INTO d VALUES (7);";
        let first = opened(made(sql), Limits::default());
        first.show(1, 0);
        let place = first.place();
        assert_eq!(place, Some(("d".to_owned(), 0)));
        // A table came before it meanwhile.
        let bytes = made(&format!("CREATE TABLE a(x); {sql}"));
        let again = Database::open(bytes, Limits::default(), None, place);
        assert_eq!(again.view().shown, (2, 0));
        assert_eq!(page(&again).rows, [["7"]]);
    }

    #[test]
    fn closing_it_stops_what_runs() {
        let database = opened(numbers(60), Limits::default());
        let shared = Arc::clone(&database.shared);
        drop(database);
        assert!(shared.lock().closed);
        assert_eq!(shared.wish.load(Ordering::Acquire), 1);
    }

    #[test]
    fn it_is_read_beside_the_window_which_is_woken() {
        let (woke, woken) = mpsc::channel();
        let waker: Waker = Box::new(move || {
            let _ = woke.send(());
        });
        let database = Database::open(numbers(60), Limits::default(), Some(waker), None);
        let ready = |database: &Database| {
            let view = database.view();
            let counted = matches!(&view.tables, Some(Ok(tables)) if tables[0].count == Some(60));
            counted && view.page.is_some()
        };
        while !ready(&database) {
            woken.recv().expect("it goes on");
        }
        database.show(0, 1);
        while database.view().page.is_none() {
            woken.recv().expect("it goes on");
        }
        assert_eq!(page(&database).rows.len(), 10);
        drop(database);
        // The thread ends and lets go of the waker.
        while woken.recv().is_ok() {}
    }

    #[test]
    fn databases_are_told_by_their_ending() {
        assert!(is_sqlite("a/b.db"));
        assert!(is_sqlite("B.SQLite3"));
        assert!(!is_sqlite("db"));
        assert!(!is_sqlite("a.db.txt"));
    }
}
