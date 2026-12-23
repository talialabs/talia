//! The store (`makeEventNdjsonLogStore`): records are made into lines where
//! they are written and wait in a batch that one task writes to the files.
//! Nothing waits for that task but [`Store::close`].

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use serde_json::Value;
use talia_prims::{Clock, DateTimeUtc};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::known::{Heard, Known, MARK};
use crate::record::{self, MAX_RECORD, Stream};
use crate::redact::{HIDDEN, Redactor, redact};
use crate::retention::{self, Rules};
use crate::sink::{Sink, create_folder};

const MEBIBYTE: usize = 1024 * 1024;
const FLUSH_BYTES: usize = MEBIBYTE;
const FLUSH_RECORDS: usize = 512;
/// Room for what arrives while a batch waits for the one being written.
const MAX_BYTES_WAITING: usize = 2 * FLUSH_BYTES;
const MAX_RECORDS_WAITING: usize = 2 * FLUSH_RECORDS;

/// How large the files may get and how long records wait; upstream's by
/// default.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_bytes: u64,
    pub max_files: u32,
    pub batch_window: Duration,
    pub max_total_bytes: u64,
    pub max_age: Duration,
    pub retention_every: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 10 * MEBIBYTE as u64,
            max_files: 10,
            batch_window: Duration::from_secs(1),
            max_total_bytes: 512 * MEBIBYTE as u64,
            max_age: Duration::from_secs(14 * 24 * 60 * 60),
            retention_every: Duration::from_secs(5 * 60),
        }
    }
}

struct Line {
    segment: String,
    text: String,
}

#[derive(Default)]
struct Waiting {
    lines: Vec<Line>,
    bytes: usize,
    dropped: u64,
    closed: bool,
}

struct Shared {
    waiting: Mutex<Waiting>,
    /// There is a line, or the store closes.
    arrived: Notify,
    /// The batch is large enough to go now, or the store closes.
    full: Notify,
    redactor: Redactor,
    /// Secrets seen so far.
    known: RwLock<Known>,
    /// That a record could not be cleaned was said.
    failed: AtomicBool,
    clock: Arc<dyn Clock>,
}

impl Shared {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The logs of one folder. Clones are the same store.
#[derive(Clone)]
pub struct Store {
    shared: Arc<Shared>,
    writer: Arc<tokio::sync::Mutex<Option<JoinHandle<()>>>>,
}

impl Store {
    /// The store of the log at `path` (`…/logs/provider/events.log`): makes its
    /// folder, clears out what is too old or too much, and starts the writer.
    ///
    /// # Errors
    ///
    /// The folder cannot be made.
    pub async fn open(path: &Path, limits: Limits, clock: Arc<dyn Clock>) -> io::Result<Self> {
        let folder = path.parent().unwrap_or(Path::new(".")).to_owned();
        let redactor = Redactor::new().map_err(io::Error::other)?;
        let mut writer = Writer {
            folder,
            prefix: record::prefix(path),
            limits,
            sinks: HashMap::new(),
            written: HashSet::new(),
            retained_at: clock.now_millis(),
        };
        let writer = tokio::task::spawn_blocking(move || {
            create_folder(&writer.folder)?;
            fs::set_permissions(&writer.folder, fs::Permissions::from_mode(0o700))?;
            writer.close_to_others()?;
            writer.retain(writer.retained_at);
            Ok::<_, io::Error>(writer)
        })
        .await
        .map_err(io::Error::other)??;
        let shared = Arc::new(Shared {
            waiting: Mutex::default(),
            arrived: Notify::new(),
            full: Notify::new(),
            redactor,
            known: RwLock::default(),
            failed: AtomicBool::new(false),
            clock,
        });
        let task = tokio::spawn(run(Arc::clone(&shared), writer));
        Ok(Self {
            shared,
            writer: Arc::new(tokio::sync::Mutex::new(Some(task))),
        })
    }

    /// Records `event` for `thread`, without waiting. What is secret by name
    /// ([`redact`]) or by its look is taken out first.
    pub fn write(&self, stream: Stream, thread: Option<&str>, event: &Value) {
        // A record that cannot be cleaned is not written, and whoever records
        // goes on.
        let taken = catch_unwind(AssertUnwindSafe(|| self.take(stream, thread, event)));
        if taken.is_err() && !self.shared.failed.swap(true, Ordering::Relaxed) {
            tracing::warn!("a provider event could not be redacted and was dropped");
        }
    }

    fn take(&self, stream: Stream, thread: Option<&str>, event: &Value) {
        // Also of a record that is not kept: what it named may come again.
        self.learn(event);
        if !record::should_persist(stream, event) {
            return;
        }
        // Not before the line is made: a store that is behind costs nothing.
        {
            let mut waiting = self.shared.waiting();
            if waiting.closed {
                return;
            }
            if waiting.lines.len() >= MAX_RECORDS_WAITING || waiting.bytes >= MAX_BYTES_WAITING {
                waiting.dropped += 1;
                return;
            }
        }
        let text = self.line(stream, event);
        let segment = record::thread_segment(thread);
        let mut waiting = self.shared.waiting();
        if waiting.closed {
            return;
        }
        if waiting.lines.len() >= MAX_RECORDS_WAITING
            || waiting.bytes + text.len() > MAX_BYTES_WAITING
        {
            waiting.dropped += 1;
            return;
        }
        waiting.bytes += text.len();
        waiting.lines.push(Line { segment, text });
        if waiting.lines.len() == 1 {
            self.shared.arrived.notify_one();
        }
        if waiting.lines.len() >= FLUSH_RECORDS || waiting.bytes >= FLUSH_BYTES {
            self.shared.full.notify_one();
        }
    }

    /// What `value` names as secret is taken out of every record from now on,
    /// also where nothing names it. For the environment and the settings: what
    /// is given here is not forgotten.
    pub fn hide(&self, value: &Value) {
        self.add(Heard::given(value));
    }

    fn learn(&self, record: &Value) {
        self.add(Heard::record(record));
        let answers = self.known().answered(record);
        if !answers.is_empty() {
            self.known_mut().keep(answers);
        }
    }

    fn add(&self, heard: Heard) {
        if !heard.is_empty() {
            self.known_mut().add(heard);
        }
    }

    /// All that was heard before there was a store.
    pub(crate) fn adopt(&self, known: Known) {
        self.known_mut().adopt(known);
    }

    fn known(&self) -> RwLockReadGuard<'_, Known> {
        let known = &self.shared.known;
        known.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn known_mut(&self) -> RwLockWriteGuard<'_, Known> {
        let known = &self.shared.known;
        known.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// `[<time>] <stream>: <record>`.
    fn line(&self, stream: Stream, event: &Value) -> String {
        // What is known goes first, so that no pattern takes a part of it and
        // leaves the rest, and again after, for what was taken apart.
        let written = |value: &Value| {
            let known = self.known();
            let mut value = value.clone();
            known.remove_answers(&mut value);
            let cleaned = self
                .shared
                .redactor
                .scrub(&redact(&known.remove(&value, MARK)));
            talia_json::stringify(&known.remove(&cleaned, HIDDEN)).replace(MARK, HIDDEN)
        };
        let mut payload = written(&record::bound(event));
        // Escaping can make a string longer than it was.
        if payload.len() > MAX_RECORD {
            payload = written(&record::summarize(event));
        }
        let now = DateTimeUtc::from_millis(self.shared.clock.now_millis());
        let now = now.map(DateTimeUtc::format_iso).unwrap_or_default();
        format!("[{now}] {}: {payload}\n", stream.label())
    }

    /// Writes what waits and takes no more. Calling it again does nothing.
    pub async fn close(&self) {
        self.shared.waiting().closed = true;
        self.shared.arrived.notify_one();
        self.shared.full.notify_one();
        if let Some(task) = self.writer.lock().await.take()
            && let Err(error) = task.await
        {
            tracing::warn!(%error, "the provider event log was not closed");
        }
    }
}

/// The files, which only the writer task touches.
struct Writer {
    folder: PathBuf,
    prefix: String,
    limits: Limits,
    sinks: HashMap<String, Sink>,
    /// The segments written since the last retention pass.
    written: HashSet<String>,
    retained_at: i64,
}

impl Writer {
    fn path(&self, segment: &str) -> PathBuf {
        self.folder.join(format!("{}{segment}.log", self.prefix))
    }

    fn drain(&mut self, lines: Vec<Line>, now: i64) {
        let mut segments: Vec<(String, Vec<String>)> = Vec::new();
        for line in lines {
            match segments.iter_mut().find(|(seen, _)| *seen == line.segment) {
                Some((_, texts)) => texts.push(line.text),
                None => segments.push((line.segment, vec![line.text])),
            }
        }
        for (segment, texts) in segments {
            let path = self.path(&segment);
            self.written.insert(segment.clone());
            if let Err(error) = self.append(&segment, &path, &texts) {
                self.sinks.remove(&segment);
                tracing::warn!(
                    file = %path.display(), %error,
                    "provider event log write failed"
                );
            }
        }
        let due = i64::try_from(self.limits.retention_every.as_millis()).unwrap_or(i64::MAX);
        if now.saturating_sub(self.retained_at) >= due {
            // One that was idle reads its size again, as its file may go.
            let written = &self.written;
            self.sinks.retain(|segment, _| written.contains(segment));
            self.retain(now);
            self.written.clear();
            self.retained_at = now;
        }
    }

    /// Appends `texts` in pieces of at most a file's size.
    fn append(&mut self, segment: &str, path: &Path, texts: &[String]) -> io::Result<()> {
        let limits = self.limits;
        let sink = match self.sinks.entry(segment.to_owned()) {
            std::collections::hash_map::Entry::Occupied(found) => found.into_mut(),
            std::collections::hash_map::Entry::Vacant(free) => free.insert(Sink::open(
                path.to_owned(),
                limits.max_bytes,
                limits.max_files,
            )?),
        };
        let mut piece = String::new();
        for text in texts {
            if !piece.is_empty() && (piece.len() + text.len()) as u64 > limits.max_bytes {
                sink.write(piece.as_bytes())?;
                piece.clear();
            }
            piece.push_str(text);
            if piece.len() as u64 >= limits.max_bytes {
                sink.write(piece.as_bytes())?;
                piece.clear();
            }
        }
        sink.write(piece.as_bytes())
    }

    /// Every file of the log that was there, older ones too. A link is left as
    /// it is.
    fn close_to_others(&self) -> io::Result<()> {
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let ours = name.to_string_lossy().starts_with(&self.prefix);
            if ours && entry.file_type()?.is_file() {
                fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o600))?;
            }
        }
        Ok(())
    }

    fn retain(&mut self, now: i64) {
        let active: HashSet<PathBuf> = self.written.iter().map(|it| self.path(it)).collect();
        let rules = Rules {
            folder: &self.folder,
            prefix: &self.prefix,
            max_total_bytes: self.limits.max_total_bytes,
            max_age: self.limits.max_age,
            active: &active,
        };
        for (path, error) in retention::enforce(&rules, now) {
            tracing::warn!(
                file = %path.display(), %error,
                "provider event log retention failed"
            );
        }
    }
}

/// Writes batch after batch until the store closes and nothing waits.
async fn run(shared: Arc<Shared>, mut writer: Writer) {
    loop {
        loop {
            {
                let waiting = shared.waiting();
                if waiting.closed || !waiting.lines.is_empty() {
                    break;
                }
            }
            shared.arrived.notified().await;
        }
        let closing = shared.waiting().closed;
        if !closing {
            tokio::select! {
                () = shared.clock.sleep(writer.limits.batch_window) => {}
                () = shared.full.notified() => {}
            }
        }
        let (lines, dropped, closed) = {
            let mut waiting = shared.waiting();
            waiting.bytes = 0;
            let dropped = std::mem::take(&mut waiting.dropped);
            (std::mem::take(&mut waiting.lines), dropped, waiting.closed)
        };
        let now = shared.clock.now_millis();
        let written = tokio::task::spawn_blocking(move || {
            writer.drain(lines, now);
            writer
        });
        writer = match written.await {
            Ok(writer) => writer,
            Err(error) => {
                tracing::warn!(%error, "the provider event log stopped");
                shared.waiting().closed = true;
                return;
            }
        };
        if dropped > 0 {
            tracing::warn!(dropped, "provider event log buffer full");
        }
        // Nothing is added once it is closed.
        if closed {
            return;
        }
    }
}
