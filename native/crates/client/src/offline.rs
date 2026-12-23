//! The copy of the list and the last opened threads on this computer (upstream web's
//! `connection/storage.ts`), so that an app started while its server is away shows them.
//!
//! - It holds what the server sent, as it sent it, and is read by the folds that read the server.
//! - It belongs to one server and one sign-in, and goes when the session is removed.
//! - It is only shown. No stream goes on from it: the first subscription after a start asks for a
//!   whole snapshot, which replaces everything that came from the copy, so that no row of it can
//!   outlive what the server says. (The web app goes on from a copy that is young enough and of
//!   the same server build.)
//! - It is written as seldom as the web app writes its own, on a thread of its own.

mod diagnosis;
mod disk;
mod list;
mod record;

use std::sync::mpsc;
use std::time::Duration;

use serde_json::value::RawValue;
use tokio::time::Instant;

pub use diagnosis::{SIGN_IN, countdown, headline};
pub use disk::{sweep, sweep_later};

use crate::shell::ShellFold;
use crate::store::{Session, Store};
use crate::thread::ThreadFold;
use disk::{Job, Place, Writer};
use list::ListCopy;
use record::Record;

/// Changes that come together are written once.
const SETTLES: Duration = Duration::from_millis(500);
/// How often the list is written at most.
const LIST_EVERY: Duration = Duration::from_secs(10);
/// How often an open thread is written at most; leaving it writes it at once.
const THREAD_EVERY: Duration = Duration::from_secs(120);

/// When something that changed is to be written.
#[derive(Debug)]
struct Pace {
    every: Duration,
    since: Option<Instant>,
    last: Option<Instant>,
}

impl Pace {
    fn new(every: Duration) -> Self {
        Self {
            every,
            since: None,
            last: None,
        }
    }

    fn changed(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    fn due(&self) -> Option<Instant> {
        let settled = self.since? + SETTLES;
        Some(
            self.last
                .map_or(settled, |last| settled.max(last + self.every)),
        )
    }

    /// Whether something waits to be written; it then counts as written now.
    fn take(&mut self, now: Instant) -> bool {
        let waits = self.since.take().is_some();
        if waits {
            self.last = Some(now);
        }
        waits
    }
}

/// What a client keeps of one server for one sign-in.
pub(crate) struct Keeper {
    place: Place,
    writer: Writer,
    list: ListCopy,
    list_pace: Pace,
    /// The open thread, once it is followed.
    thread: Option<Record>,
}

impl Keeper {
    pub(crate) fn new(store: Store, session: &Session) -> Self {
        let place = Place::new(store, session);
        Self {
            writer: Writer::start(place.clone()),
            place,
            list: ListCopy::default(),
            list_pace: Pace::new(LIST_EVERY),
            thread: None,
        }
    }

    /// The list as it was kept. None when there is none that can be read.
    pub(crate) async fn read_list(&self) -> Option<ShellFold> {
        let place = self.place.clone();
        tokio::task::spawn_blocking(move || list::read(&place))
            .await
            .ok()?
    }

    /// A thread as it was kept.
    pub(crate) async fn read_thread(&self, id: &str) -> Option<ThreadFold> {
        let (place, id) = (self.place.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || record::read(&place, &id))
            .await
            .ok()?
    }

    /// An item of the list's stream that the fold could read. True when the open thread is to be
    /// asked for whole, to be kept again.
    pub(crate) fn list_item(&mut self, item: &RawValue) -> bool {
        let heard = self.list.hear(item);
        if let Some(id) = heard.removed {
            if let Some(thread) = &mut self.thread
                && thread.id() == id
            {
                *thread = Record::new(&id);
                thread.gone = true;
            }
            self.writer.send(Job::Remove { id });
        }
        // An archived thread is said to be removed, and may be taken out of the archive again.
        let mut back = false;
        if let Some(thread) = &mut self.thread
            && heard.listed.as_deref() == Some(thread.id())
        {
            back = std::mem::take(&mut thread.gone);
        }
        if let Some(keep) = heard.whole {
            self.writer.send(Job::Prune { keep });
        }
        if heard.changed {
            self.list_pace.changed(Instant::now());
        }
        back
    }

    /// The list has a hole, which a new snapshot mends; until then nothing is written of it.
    pub(crate) fn list_unread(&mut self) {
        self.list.unread();
    }

    /// Another thread is open now, or none.
    pub(crate) fn opened(&mut self, id: Option<&str>) {
        if self.thread.as_ref().map(Record::id) == id {
            return;
        }
        self.write_thread();
        self.thread = id.map(Record::new);
    }

    /// An item of the open thread's stream that changed its fold.
    pub(crate) fn thread_item(&mut self, item: &RawValue) {
        if let Some(record) = &mut self.thread
            && record.hear(item)
        {
            let id = record.id().to_owned();
            self.writer.send(Job::Remove { id });
        }
    }

    /// After those of one message: `settled` when no turn of it runs, which is when the web app
    /// writes a thread.
    pub(crate) fn thread_changed(&mut self, settled: bool) {
        if let Some(record) = &mut self.thread {
            record.changed(settled, Instant::now());
        }
    }

    pub(crate) fn due(&self) -> Option<Instant> {
        let thread = self.thread.as_ref().and_then(Record::due);
        [self.list_pace.due(), thread].into_iter().flatten().min()
    }

    pub(crate) fn write_due(&mut self) {
        let now = Instant::now();
        if self.list_pace.due().is_some_and(|due| due <= now) {
            self.write_list();
        }
        let due = self.thread.as_ref().and_then(Record::due);
        if due.is_some_and(|due| due <= now) {
            self.write_thread();
        }
    }

    /// Everything that waits, now: the connection ended, or the app does.
    pub(crate) fn flush(&mut self) {
        self.write_list();
        self.write_thread();
    }

    /// Writes all that waits; `done` is told when it is on the disk.
    pub(crate) fn keep_now(&mut self, done: mpsc::Sender<()>) {
        self.flush();
        self.writer.send(Job::Written(done));
    }

    fn write_list(&mut self) {
        if self.list_pace.take(Instant::now())
            && let Some(job) = self.list.job()
        {
            self.writer.send(job);
        }
    }

    fn write_thread(&mut self) {
        if let Some(job) = self.thread.as_mut().and_then(Record::take) {
            self.writer.send(job);
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests;
