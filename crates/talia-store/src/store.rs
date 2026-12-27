//! The open database: one thread that writes, a few that read, and one that
//! checkpoints. `rusqlite` blocks, so no connection is ever used on an async
//! worker.

use std::any::Any;
use std::future::Future;
use std::num::NonZeroUsize;
use std::ops::Deref;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use tokio::sync::oneshot;

use crate::backup::{self, By};
use crate::checkpoint::{CheckpointPolicy, Checkpointer, Clock};
use crate::connection;
use crate::error::{Error, Result};
use crate::files::{self, StateDir};
use crate::migrations::{self, Applied, MigrationProgress};
use crate::ownership::{OwnerLock, OwnerWatch};

/// How often a server should call [`Store::reclaim_free_pages`].
pub const RECLAIM_INTERVAL: Duration = Duration::from_secs(60);

/// One pass returns about a minute of churn.
const RECLAIM_PAGES_PER_PASS: i64 = 1024;
const RECLAIM_BATCH: i64 = 4;

type WriteJob = Box<dyn FnOnce(&Connection) + Send>;
type ReadJob = Box<dyn FnOnce(&Connection) + Send>;
type Hook = Box<dyn FnOnce()>;
/// Hears, in words, what happens to the copy made before migrating.
type BackupNotice = Box<dyn FnMut(&str) + Send>;

/// How to open a [`Store`].
pub struct Options {
    pub state: StateDir,
    /// Read connections; upstream has 4.
    pub readers: NonZeroUsize,
    pub checkpoint: CheckpointPolicy,
    /// The machine's name, to record which machine owns a shared home.
    pub hostname: Option<String>,
    /// Stops the migrations after this id. Only tests set it.
    pub migrate_through: u32,
    /// Hears about each pending migration before it runs.
    pub progress: Box<dyn FnMut(MigrationProgress) + Send>,
    /// With this, a database that exists and has migrations pending is copied
    /// beside itself first, and this hears what happens. A server sets it.
    pub backup: Option<BackupNotice>,
    pub clock: Clock,
}

impl Options {
    pub fn new(state: StateDir) -> Self {
        Options {
            state,
            readers: NonZeroUsize::new(4).unwrap_or(NonZeroUsize::MIN),
            checkpoint: CheckpointPolicy::default(),
            hostname: None,
            migrate_through: migrations::HEAD,
            progress: Box::new(|_| {}),
            backup: None,
            clock: Arc::new(Instant::now),
        }
    }
}

/// The write transaction a closure runs in.
pub struct WriteTx<'conn> {
    conn: &'conn Connection,
    hooks: Vec<Hook>,
    savepoints: u32,
}

impl Deref for WriteTx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl WriteTx<'_> {
    /// Runs `hook` on the writer thread once the transaction has committed,
    /// before the writer takes its next job: hooks see commit order. A rolled
    /// back transaction or savepoint drops them.
    pub fn after_commit(&mut self, hook: impl FnOnce() + 'static) {
        self.hooks.push(Box::new(hook));
    }

    /// Runs `work` so that its error undoes only what it did.
    pub fn savepoint<T, E: From<Error>>(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        let name = format!("talia_{}", self.savepoints);
        let savepoint = format!("SAVEPOINT {name}");
        self.conn.execute_batch(&savepoint).map_err(Error::from)?;
        self.savepoints += 1;
        let hooks = self.hooks.len();
        let result = work(self);
        self.savepoints -= 1;
        if result.is_ok() {
            let release = format!("RELEASE {name}");
            self.conn.execute_batch(&release).map_err(Error::from)?;
        } else {
            self.hooks.truncate(hooks);
            let undo = format!("ROLLBACK TO {name}; RELEASE {name}");
            // SQLite may have rolled the whole transaction back by itself;
            // the closure's own error says why.
            if let Err(error) = self.conn.execute_batch(&undo) {
                tracing::warn!(%error, "could not roll back to a savepoint");
            }
        }
        result
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".to_owned())
}

/// Ends a transaction that is still open.
fn roll_back(conn: &Connection) {
    if !conn.is_autocommit()
        && let Err(error) = conn.execute_batch("ROLLBACK")
    {
        tracing::error!(%error, "rollback failed");
    }
}

fn transaction<T, E: From<Error>>(
    conn: &Connection,
    commits: &AtomicU64,
    work: impl FnOnce(&mut WriteTx<'_>) -> Result<T, E>,
) -> Result<T, E> {
    roll_back(conn);
    conn.execute_batch("BEGIN IMMEDIATE").map_err(Error::from)?;
    let mut tx = WriteTx {
        conn,
        hooks: Vec::new(),
        savepoints: 0,
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| work(&mut tx)));
    let value = match outcome {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => {
            roll_back(conn);
            return Err(error);
        }
        Err(panic) => {
            roll_back(conn);
            return Err(Error::Panicked(panic_message(panic.as_ref())).into());
        }
    };
    if conn.is_autocommit() {
        return Err(Error::TransactionEnded.into());
    }
    if let Err(error) = conn.execute_batch("COMMIT") {
        roll_back(conn);
        return Err(Error::from(error).into());
    }
    // Before the hooks, so that what they tell of is already counted.
    commits.fetch_add(1, Ordering::SeqCst);
    for hook in tx.hooks {
        if catch_unwind(AssertUnwindSafe(hook)).is_err() {
            tracing::error!("an after-commit hook panicked");
        }
    }
    Ok(value)
}

/// Runs a read in one snapshot of the database.
fn snapshot<T, E: From<Error>>(
    conn: &Connection,
    work: impl FnOnce(&Connection) -> Result<T, E>,
) -> Result<T, E> {
    roll_back(conn);
    conn.execute_batch("BEGIN").map_err(Error::from)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| work(conn)));
    roll_back(conn);
    outcome.unwrap_or_else(|panic| Err(Error::Panicked(panic_message(panic.as_ref())).into()))
}

struct Readers {
    jobs: Sender<ReadJob>,
    threads: Vec<JoinHandle<()>>,
}

struct Writer {
    jobs: Sender<WriteJob>,
    thread: JoinHandle<()>,
}

struct Inner {
    // `None` once closed, or for readers when the database is not in WAL mode.
    readers: Mutex<Option<Readers>>,
    writer: Mutex<Option<Writer>>,
    wal: bool,
    closing: Mutex<()>,
    owner: Option<OwnerWatch>,
    applied: Vec<Applied>,
    commits: Arc<AtomicU64>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing panics while holding these, and their values stay usable.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn join(thread: JoinHandle<()>) {
    // A hook can drop the last store on the writer thread itself.
    if thread.thread().id() != std::thread::current().id() && thread.join().is_err() {
        tracing::error!("a database thread panicked");
    }
}

impl Inner {
    fn shut_down(&self) {
        let _one_at_a_time = locked(&self.closing);
        // Readers go first: the writer's connection closes last, and so
        // checkpoints and removes the write-ahead log.
        let readers = locked(&self.readers).take();
        if let Some(Readers { jobs, threads }) = readers {
            drop(jobs);
            threads.into_iter().for_each(join);
        }
        let writer = locked(&self.writer).take();
        if let Some(Writer { jobs, thread }) = writer {
            drop(jobs);
            join(thread);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// The result of work submitted to a database thread. The work was submitted
/// when this was made and runs whether or not this is awaited.
#[must_use = "errors are lost unless the result is awaited"]
pub struct Pending<T, E>(oneshot::Receiver<Result<T, E>>);

impl<T, E: From<Error>> Future for Pending<T, E> {
    type Output = Result<T, E>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0)
            .poll(context)
            // The job was dropped, so the store is closed.
            .map(|result| result.unwrap_or_else(|_| Err(Error::Closed.into())))
    }
}

/// A handle to the open database. Clones share it; it closes with
/// [`Store::close`] or with the last clone, whose drop blocks until the queued
/// work is done.
#[derive(Clone)]
pub struct Store(Arc<Inner>);

/// What the writer thread reports once the database is open.
struct Started {
    readers: Option<Readers>,
    wal: bool,
    owner: Option<OwnerWatch>,
    applied: Vec<Applied>,
}

/// The connections and the lock, owned by the writer thread.
struct Opened {
    conn: Connection,
    checkpoint: Option<(SyncSender<()>, JoinHandle<()>)>,
    // Declared last, so it is released after the database is closed. None
    // beside another process's store.
    _lock: Option<OwnerLock>,
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(talia_prims::stack::THREAD_STACK)
        .spawn(work)
        .map_err(Error::io(format!("Could not start the {name} thread")))
}

fn open(mut options: Options) -> Result<(Opened, Started)> {
    let state = &options.state;
    state.create()?;
    let mut lock = OwnerLock::acquire(state)?;
    if let Some(hostname) = &options.hostname {
        lock.claim_machine(hostname);
    }
    files::import_legacy_database(state)?;
    let path = state.database();
    let writer = connection::open_writer(
        &path,
        options.migrate_through,
        &mut options.progress,
        options.backup.as_deref_mut(),
    )?;
    let conn = writer.conn;

    let checkpoint = match start_checkpoints(&path, options.checkpoint, options.clock) {
        Ok(started) => {
            conn.pragma_update(
                None,
                "wal_autocheckpoint",
                options.checkpoint.writer_backstop_frames,
            )?;
            Some(started)
        }
        Err(error) => {
            tracing::warn!(%error, "no checkpoint thread; the writer checkpoints its own log");
            None
        }
    };
    let readers = if writer.wal {
        Some(start_readers(&path, options.readers)?)
    } else {
        tracing::warn!("the database is not in WAL mode; reads wait for the writer");
        None
    };
    let started = Started {
        readers,
        wal: writer.wal,
        owner: Some(lock.watch()),
        applied: writer.applied,
    };
    let opened = Opened {
        conn,
        checkpoint,
        _lock: Some(lock),
    };
    Ok((opened, started))
}

/// A connection to a database that another process owns: nothing is created,
/// locked or migrated. Every read runs on the one connection.
fn open_beside(state: &StateDir) -> Result<(Opened, Started)> {
    let path = state.database();
    let conn = connection::open_existing(&path)?;
    let started = Started {
        readers: None,
        wal: false,
        owner: None,
        applied: Vec::new(),
    };
    let opened = Opened {
        conn,
        checkpoint: None,
        _lock: None,
    };
    Ok((opened, started))
}

fn start_checkpoints(
    path: &std::path::Path,
    policy: CheckpointPolicy,
    clock: Clock,
) -> Result<(SyncSender<()>, JoinHandle<()>)> {
    let conn = connection::open(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let checkpointer = Checkpointer::new(conn, policy)?;
    let (notify, notices) = sync_channel(1);
    let thread = spawn("talia-db-checkpoint", move || {
        checkpointer.run(notices, clock)
    })?;
    Ok((notify, thread))
}

fn start_readers(path: &std::path::Path, count: NonZeroUsize) -> Result<Readers> {
    let (jobs, queue) = channel::<ReadJob>();
    let queue = Arc::new(Mutex::new(queue));
    let mut threads = Vec::with_capacity(count.get());
    for _ in 0..count.get() {
        let conn = connection::open(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let queue = Arc::clone(&queue);
        threads.push(spawn("talia-db-reader", move || {
            loop {
                let job = locked(&queue).recv();
                let Ok(job) = job else { return };
                job(&conn);
            }
        })?);
    }
    Ok(Readers { jobs, threads })
}

fn serve(opened: Opened, jobs: Receiver<WriteJob>) {
    while let Ok(job) = jobs.recv() {
        job(&opened.conn);
        roll_back(&opened.conn);
        if let Some((notify, _)) = &opened.checkpoint {
            // A full channel already holds a notice.
            let _ = notify.try_send(());
        }
    }
    let Opened {
        conn,
        checkpoint,
        _lock,
    } = opened;
    // Before the writer closes, so that closing can checkpoint.
    if let Some((notify, thread)) = checkpoint {
        drop(notify);
        join(thread);
    }
    if let Err((_, error)) = conn.close() {
        tracing::error!(%error, "closing the database failed");
    }
}

impl Store {
    /// Takes ownership of the state directory, imports a V1 database if that
    /// is all there is, migrates and starts the threads.
    pub async fn open(options: Options) -> Result<Store> {
        Self::start(move || open(options)).await
    }

    /// The database of a server that may be running, for the few rows another
    /// program of its user adds (the sessions of `talia`'s commands, as
    /// upstream's commands add them). Fails unless the database is one this
    /// build would not have to migrate.
    pub async fn beside(state: StateDir) -> Result<Store> {
        Self::start(move || open_beside(&state)).await
    }

    async fn start(
        open: impl FnOnce() -> Result<(Opened, Started)> + Send + 'static,
    ) -> Result<Store> {
        let (ready, readiness) = oneshot::channel();
        let (jobs, queue) = channel::<WriteJob>();
        let thread = spawn("talia-db-writer", move || match open() {
            Ok((opened, started)) => {
                if ready.send(Ok(started)).is_ok() {
                    serve(opened, queue);
                }
            }
            Err(error) => {
                let _ = ready.send(Err(error));
            }
        })?;
        let started = readiness.await.map_err(|_| Error::Closed)??;
        Ok(Store(Arc::new(Inner {
            readers: Mutex::new(started.readers),
            writer: Mutex::new(Some(Writer { jobs, thread })),
            wal: started.wal,
            closing: Mutex::new(()),
            owner: started.owner,
            applied: started.applied,
            commits: Arc::default(),
        })))
    }

    /// The migrations that opening applied.
    pub fn applied_migrations(&self) -> &[Applied] {
        &self.0.applied
    }

    /// Whether the ownership lock file is still the one that was locked. A
    /// server asks every [`crate::OWNER_WATCH_INTERVAL`] and stops when not.
    pub fn owns_database(&self) -> bool {
        self.0.owner.as_ref().is_some_and(OwnerWatch::is_current)
    }

    /// Moves with every write this handle and its clones have made, so that
    /// what was read before can be told to still hold. `None` beside another
    /// process's store, whose writes are not seen.
    pub fn commits(&self) -> Option<u64> {
        self.0.owner.as_ref()?;
        Some(self.0.commits.load(Ordering::SeqCst))
    }

    fn submit<T, E>(
        &self,
        job: impl FnOnce(&Connection) -> Result<T, E> + Send + 'static,
    ) -> Pending<T, E>
    where
        T: Send + 'static,
        E: From<Error> + Send + 'static,
    {
        let (done, result) = oneshot::channel();
        if let Some(writer) = locked(&self.0.writer).as_ref() {
            // A failed send drops `done`, which the wait below reports.
            let _ = writer.jobs.send(Box::new(move |conn| {
                let _ = done.send(job(conn));
            }));
        }
        Pending(result)
    }

    /// Runs `work` in one write transaction on the writer thread. It commits
    /// when `work` returns `Ok` and rolls back on an error or a panic.
    ///
    /// Transactions run in the order of these calls, not of the awaits, and
    /// one that was submitted runs even if its future is dropped.
    pub fn write<T, E>(
        &self,
        work: impl FnOnce(&mut WriteTx<'_>) -> Result<T, E> + Send + 'static,
    ) -> Pending<T, E>
    where
        T: Send + 'static,
        E: From<Error> + Send + 'static,
    {
        let commits = self.0.commits.clone();
        self.submit(move |conn| transaction(conn, &commits, work))
    }

    /// Runs `work` on the writer's connection outside a transaction, in turn
    /// with the writes: for the few statements that cannot run inside one.
    pub fn exclusive<T, E>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, E> + Send + 'static,
    ) -> Pending<T, E>
    where
        T: Send + 'static,
        E: From<Error> + Send + 'static,
    {
        let commits = self.0.commits.clone();
        self.submit(move |conn| {
            let result = catch_unwind(AssertUnwindSafe(|| work(conn)))
                .unwrap_or_else(|panic| Err(Error::Panicked(panic_message(panic.as_ref())).into()));
            commits.fetch_add(1, Ordering::SeqCst);
            result
        })
    }

    /// Runs `work` against one snapshot of the database, beside the writer.
    /// It sees every write whose future has resolved.
    pub fn read<T, E>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, E> + Send + 'static,
    ) -> Pending<T, E>
    where
        T: Send + 'static,
        E: From<Error> + Send + 'static,
    {
        let (done, result) = oneshot::channel();
        let job = move |conn: &Connection| {
            let _ = done.send(snapshot(conn, work));
        };
        if self.0.wal {
            if let Some(readers) = locked(&self.0.readers).as_ref() {
                let _ = readers.jobs.send(Box::new(job));
            }
        } else if let Some(writer) = locked(&self.0.writer).as_ref() {
            let _ = writer.jobs.send(Box::new(job));
        }
        Pending(result)
    }

    /// Copies the database as it is now to `<database>.before-import-<stamp>`
    /// beside it, while the server goes on writing. `state` is the folder this
    /// was opened on. The two newest of these copies stay, and `keep`. Where the
    /// file system can, the copy shares the blocks of the database.
    pub async fn copy_before_import(
        &self,
        state: &StateDir,
        stamp: &str,
        keep: Vec<PathBuf>,
    ) -> Result<PathBuf> {
        // A reader that is behind keeps the log from being emptied for a moment.
        const TRIES: usize = 3;
        let job = |by: By| {
            let (state, stamp, keep) = (state.clone(), stamp.to_owned(), keep.clone());
            move |conn: &Connection| backup::before_import(conn, &state, &stamp, &keep, by)
        };
        for _ in 0..TRIES {
            if let Some(made) = self.exclusive(job(By::Sharing)).await? {
                return Ok(made);
            }
        }
        let made = self.read(job(By::Copying)).await?;
        made.ok_or_else(|| Error::Backup("The database could not be copied.".to_owned()))
    }

    /// Returns free pages to the file system on a database with incremental
    /// auto-vacuum, a few at a time so that writes are not held up. Returns
    /// how many it freed.
    pub async fn reclaim_free_pages(&self) -> Result<i64> {
        let free: i64 = self
            .exclusive(|conn| -> Result<i64> {
                let mode: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
                if mode != 2 {
                    return Ok(0);
                }
                Ok(conn.query_row("PRAGMA freelist_count", [], |row| row.get(0))?)
            })
            .await?;
        let limit = free.min(RECLAIM_PAGES_PER_PASS);
        let mut reclaimed = 0;
        while reclaimed < limit {
            // Rejoining the writer's queue at once would delay other writes.
            if reclaimed > 0 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let batch = RECLAIM_BATCH.min(limit - reclaimed);
            let freed = self
                .exclusive(move |conn| -> Result<i64> {
                    // Each row is one page; the pragma stops unless all are read.
                    let mut statement =
                        conn.prepare(&format!("PRAGMA incremental_vacuum({batch})"))?;
                    let mut rows = statement.query([])?;
                    let mut freed = 0;
                    while rows.next()?.is_some() {
                        freed += 1;
                    }
                    Ok(freed)
                })
                .await?;
            reclaimed += freed;
            if freed < batch {
                break;
            }
        }
        Ok(reclaimed)
    }

    /// Copies the log into the database when it is longer than this many bytes,
    /// so that the next write begins it anew, and answers whether it is so now.
    /// For many large writes in a row: the thread that does it otherwise is always
    /// a little behind them, and the log would come to hold all of them. Waits up
    /// to a second for that thread, or a reader, and holds up no other write.
    pub async fn keep_log_short(&self, bytes: u64) -> Result<bool> {
        const TRIES: usize = 50;
        for nth in 0..TRIES {
            if nth > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let copied = self.exclusive(move |conn| -> Result<bool> {
                let log = { conn.path() }.map(|path| files::wal_path(std::path::Path::new(path)));
                let length = log.and_then(|log| std::fs::metadata(log).ok());
                if length.is_none_or(|found| found.len() <= bytes) {
                    return Ok(true);
                }
                let copied = "PRAGMA wal_checkpoint(PASSIVE)";
                Ok(conn.query_row(copied, [], |row| {
                    let of = |at| row.get::<_, i64>(at);
                    Ok(of(0)? == 0 && of(1)? == of(2)?)
                })?)
            });
            if copied.await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Finishes what was submitted, closes the connections and releases the
    /// ownership lock. Later calls fail with [`Error::Closed`].
    pub async fn close(&self) {
        let inner = Arc::clone(&self.0);
        if tokio::task::spawn_blocking(move || inner.shut_down())
            .await
            .is_err()
        {
            tracing::error!("closing the database did not finish");
        }
    }
}
