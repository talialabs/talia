//! The copy of the list and the last opened threads on this computer (upstream web's
//! `connection/storage.ts`), so that an app started while its server is away shows them.
//!
//! - It holds what the server sent, as it sent it, and is read by the folds that read the server.
//! - It belongs to one server and one sign-in, and goes when the session is removed.
//! - The list and a thread go on from their copy, as in the web app: the server is asked for what is
//!   different since. Where that is in doubt (`Keeper::list_goes_on`, `record::read`) the copy is only
//!   shown, and a whole snapshot is asked for, which replaces everything that came from the copy.
//! - It is written as seldom as the web app writes its own, on a thread of its own.

mod config;
pub mod details;
mod diagnosis;
mod disk;
pub(crate) use disk::digest;
mod found;
mod list;
mod record;

use std::sync::{Arc, mpsc};
use std::time::Duration;

use serde_json::Value;
use serde_json::value::RawValue;
use tokio::task::JoinHandle;
use tokio::time::Instant;

pub use diagnosis::{SIGN_IN, awaiting, countdown, headline, in_short, meanwhile};
pub use disk::{sweep, sweep_later};

use crate::routes::FoundWays;
use crate::shell::ShellFold;
use crate::store::{AfterEnd, DirectWays, Learned, PutAway, Session, Store};
use crate::thread::ThreadFold;
use crate::time::Millis;
use config::ConfigCopy;
use disk::{Job, Place, Writer};
use list::{KeptList, ListCopy, Whole};
pub(crate) use record::Kept;
use record::Record;

/// Changes that come together are written once.
const SETTLES: Duration = Duration::from_millis(500);
/// How old the last whole list may be for the copy to go on from it (upstream's
/// `CACHE_RESUME_MAX_AGE_MILLIS`): what is different is told by events, and a row can change without
/// one, so what is wrong grows with the age.
const GOES_ON_FOR: Millis = 12 * 60 * 60 * 1_000;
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
    config: ConfigCopy,
    list: ListCopy,
    list_pace: Pace,
    /// The threads that are followed.
    threads: Vec<Record>,
    /// See [`Keeper::reached`].
    server: Option<Arc<str>>,
}

/// What was kept of the addresses that the machine told itself.
#[derive(Default)]
pub(crate) struct KeptFound {
    pub(crate) told: Option<FoundWays>,
    /// The person lets those be used that are not encrypted. Not, where that cannot be read.
    pub(crate) allowed: bool,
    /// Those that this device was paired with directly.
    pub(crate) direct: DirectWays,
    /// Those that a server gave a session for which was paired by its address or is reached over SSH.
    pub(crate) learned: Vec<Learned>,
    pub(crate) put_away: PutAway,
}

/// What came of [`Keeper::keep_learned`].
pub(crate) enum KeptLearned {
    Written,
    /// The person took the address away, maybe in another running app.
    Removed,
    /// The way that it came over is another one by now, or none.
    Gone,
}

impl Keeper {
    pub(crate) fn new(store: Store, session: &Session) -> Self {
        let place = Place::new(store, session);
        Self {
            writer: Writer::start(place.clone()),
            place,
            config: ConfigCopy::default(),
            list: ListCopy::default(),
            list_pace: Pace::new(LIST_EVERY),
            threads: Vec::new(),
            server: None,
        }
    }

    /// The `new` sign-in takes the place of the `old` one. The copy is of the same server and the
    /// same person: if it has the old one's name, it goes on under that of the new one.
    pub(crate) fn goes_by(&mut self, old: &Session, new: &Session) {
        if let Some(place) = self.place.renamed(old, new) {
            self.place = place.clone();
            self.writer.send(Job::GoesBy(place));
        }
    }

    /// The list as it was kept. None when there is none that can be read.
    pub(crate) async fn read_list(&self) -> Option<KeptList> {
        let place = self.place.clone();
        tokio::task::spawn_blocking(move || list::read(&place))
            .await
            .ok()?
    }

    /// The list is as it was kept, and what comes now is written after it.
    pub(crate) fn go_on_with_list(&mut self, kept: KeptList) -> ShellFold {
        self.list = kept.copy;
        kept.fold
    }

    /// Who sends a list: the release of the server, and the way it is asked.
    fn list_by(&self) -> Option<String> {
        let server = self.server.as_deref()?;
        Some(format!("{server} {}", crate::client::list_subscription()))
    }

    /// Whether the server in use can go on from the list that was kept: it sent the last whole one,
    /// and not long ago.
    pub(crate) fn list_goes_on(&self, now: Millis) -> bool {
        self.list.whole().is_some_and(|whole| {
            let age = now.saturating_sub(whole.at);
            Some(&whole.by) == self.list_by().as_ref() && (0..GOES_ON_FOR).contains(&age)
        })
    }

    /// The address of the way that worked last.
    pub(crate) async fn read_way(&self) -> Option<String> {
        let place = self.place.clone();
        tokio::task::spawn_blocking(move || disk::read_way(&place))
            .await
            .ok()?
    }

    pub(crate) fn way(&self, way: Option<String>) {
        self.writer.send(Job::Way(way));
    }

    /// What was kept of the server's configuration, in the shape the server sends it.
    pub(crate) async fn read_config(&self) -> Option<Value> {
        let place = self.place.clone();
        tokio::task::spawn_blocking(move || config::read(&place))
            .await
            .ok()?
    }

    /// What is known of the addresses the machine told itself.
    pub(crate) async fn read_found(&self) -> KeptFound {
        let place = self.place.clone();
        let read = move || {
            let (told, is_ours) = found::read(&place).unzip();
            let kept = KeptFound {
                told,
                allowed: place.allows_unencrypted(),
                direct: place.direct_ways(),
                learned: place.learned_ways(),
                put_away: place.put_away(),
            };
            (kept, is_ours.unwrap_or(true))
        };
        let read = tokio::task::spawn_blocking(read).await;
        let (kept, is_ours) = read.unwrap_or((KeptFound::default(), true));
        // What is forgotten goes from the disk too.
        if let Some(told) = kept.told.as_ref().filter(|_| !is_ours) {
            self.keep_found(told);
        }
        kept
    }

    /// Writes down what this device was given at an address. False when the way that it came over
    /// is not saved any more. Not on the worker's thread, as [`Keeper::forget_direct`].
    pub(crate) fn keep_learned(
        &self,
    ) -> impl FnOnce(&Learned) -> std::io::Result<KeptLearned> + Send + 'static + use<> {
        let (place, row) = (self.place.clone(), self.writer.row());
        move |way| {
            // Before it may stand that the person takes the address away, or has it back.
            row();
            let kept = place.keep_learned(way)?;
            let is_removed = || place.put_away().removed.contains(&way.found.origin);
            Ok(match kept {
                true => KeptLearned::Written,
                false if is_removed() => KeptLearned::Removed,
                false => KeptLearned::Gone,
            })
        }
    }

    /// Whether a session may be asked for over this `pairing` at the way `own`
    /// ([`Store::may_learn`]). Not on the worker's thread either.
    pub(crate) fn may_learn(
        &self,
        own: String,
        pairing: String,
        now: Millis,
    ) -> impl FnOnce() -> std::io::Result<bool> + Send + 'static + use<> {
        let place = self.place.clone();
        move || place.may_learn(&own, &pairing, now)
    }

    /// None was made of the one that was asked for then.
    pub(crate) fn made_none(
        &self,
        then: Millis,
    ) -> impl FnOnce() -> std::io::Result<()> + Send + 'static + use<> {
        let place = self.place.clone();
        move || place.made_none(then)
    }

    /// The machine renewed this one.
    pub(crate) fn note_learned(&self, way: Learned) {
        let place = self.place.clone();
        tokio::task::spawn_blocking(move || place.note_learned(&way));
    }

    pub(crate) fn forget_learned(&self, way: Learned) {
        let place = self.place.clone();
        // One that stays is turned down or not looked at, and goes then.
        tokio::task::spawn_blocking(move || place.forget_learned(&way));
    }

    /// The person takes an address away that the machine told over SSH, or has it back. In the same row
    /// as [`Keeper::forget_direct`].
    pub(crate) fn put_learned_away(
        &self,
        origin: String,
        away: bool,
        said: impl FnOnce(std::io::Result<()>) + Send + 'static,
    ) {
        self.writer.send(Job::PutAway(origin, away, Box::new(said)));
    }

    /// A person ended this one at the machine ([`Store::put_ended_away`]). Not on the worker's thread, and
    /// in the same row.
    pub(crate) fn put_ended_away(
        &self,
    ) -> impl FnOnce(&Learned) -> std::io::Result<AfterEnd> + Send + 'static + use<> {
        let (place, row) = (self.place.clone(), self.writer.row());
        move |ended| {
            row();
            place.put_ended_away(ended)
        }
    }

    /// The machine knows that this session is over. In the same row: before it stands that the machine is
    /// to be told, there is nothing to take out, and it would stand there for good.
    pub(crate) fn has_ended_learned(&self, session: String) {
        self.writer.send(Job::HasEnded(session));
    }

    /// The person takes the pairing with this address away. Not on the worker's thread: another
    /// running app may hold the files. It is in the row of what an app that closes waits for
    /// ([`Keeper::keep_now`]), so that it is not back at the next start.
    pub(crate) fn forget_direct(
        &self,
        origin: String,
        said: impl FnOnce(std::io::Result<()>) + Send + 'static,
    ) {
        self.writer.send(Job::Unpair(origin, Box::new(said)));
    }

    /// The machine told these addresses over the account. Not on the worker's thread, as
    /// [`Keeper::forget_direct`].
    pub(crate) fn check_direct(
        &self,
        told: Vec<String>,
    ) -> impl FnOnce() -> std::io::Result<()> + Send + 'static + use<> {
        let place = self.place.clone();
        move || place.check_direct(&told)
    }

    pub(crate) fn keep_found(&self, told: &FoundWays) {
        self.writer.send(found::job(told));
    }

    /// An item of the stream of the server's configuration.
    pub(crate) fn config_item(&mut self, event: &Value) {
        if let Some(job) = self.config.hear(event) {
            self.writer.send(job);
        }
    }

    /// The client is connected to this release of the server, and asks it for threads in this way.
    /// Another one may tell more in a snapshot than was kept, so a copy of its is only shown.
    pub(crate) fn reached(&mut self, server: Option<String>) {
        self.server = server.map(Arc::from);
        for one in &mut self.threads {
            one.reached(self.server.clone());
        }
    }

    /// Whether the server in use can go on from a thread that was kept of `by`.
    pub(crate) fn is_by_this(&self, by: Option<&str>) -> bool {
        by.is_some() && by == self.server.as_deref()
    }

    /// The followed thread is as it was kept, and what comes now is written after it. Gives the thread
    /// and the server that sent it.
    pub(crate) fn go_on(&mut self, kept: Kept) -> (ThreadFold, Option<Arc<str>>) {
        let Kept { fold, by, record } = kept;
        let server = self.server.clone();
        if let Some(one) = { self.record(record.id()) }.filter(|one| one.is_empty()) {
            *one = record;
            one.reached(server);
        }
        (fold, by)
    }

    /// A thread as it was kept. It is read from now on, whether it is waited for or not.
    pub(crate) fn read_thread(&self, id: &str) -> JoinHandle<Option<Kept>> {
        let (place, id) = (self.place.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || record::read(&place, &id))
    }

    /// An item of the list's stream that the fold could read. Returns a followed thread that
    /// is to be asked for whole, to be kept again.
    pub(crate) fn list_item(&mut self, item: &RawValue, now: Millis) -> Option<String> {
        let heard = self.list.hear(item);
        if heard.whole.is_some() {
            let whole = self.list_by().map(|by| Whole { by, at: now });
            self.list.is_whole(whole);
        }
        if let Some(id) = heard.removed {
            let server = self.server.clone();
            if let Some(thread) = self.record(&id) {
                *thread = Record::new(&id);
                thread.reached(server);
                thread.gone = true;
            }
            self.writer.send(Job::Remove { id });
        }
        // An archived thread is said to be removed, and may be taken out of the archive again.
        let back = heard.listed.filter(|id| {
            let thread = self.record(id);
            thread.is_some_and(|thread| std::mem::take(&mut thread.gone))
        });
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

    /// A row came that this version cannot read. The numbers after it go past it, so that nobody would
    /// send it again: the next start asks for all.
    pub(crate) fn list_lacks_a_row(&mut self) {
        self.list.is_whole(None);
    }

    fn record(&mut self, thread: &str) -> Option<&mut Record> {
        self.threads.iter_mut().find(|one| one.id() == thread)
    }

    /// These are followed now. The others are written, as they were last.
    pub(crate) fn opened<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        let ids: Vec<&str> = ids.into_iter().collect();
        let left = |one: &mut Record| !ids.contains(&one.id());
        for mut one in self.threads.extract_if(.., left) {
            if let Some(job) = one.take() {
                self.writer.send(job);
            }
        }
        for id in ids {
            if self.record(id).is_none() {
                let mut one = Record::new(id);
                one.reached(self.server.clone());
                self.threads.push(one);
            }
        }
    }

    /// An item of a followed thread's stream that changed its fold.
    pub(crate) fn thread_item(&mut self, thread: &str, item: &RawValue) {
        if self.record(thread).is_some_and(|record| record.hear(item)) {
            let id = thread.to_owned();
            self.writer.send(Job::Remove { id });
        }
    }

    /// The run of the server that the thread's place in its log is of.
    pub(crate) fn thread_is_of(&mut self, thread: &str, log: &str) {
        if let Some(record) = self.record(thread) {
            record.is_of(log);
        }
    }

    /// After those of one message: `settled` when no turn of it runs, which is when the web app
    /// writes a thread.
    pub(crate) fn thread_changed(&mut self, thread: &str, settled: bool) {
        if let Some(record) = self.record(thread) {
            record.changed(settled, Instant::now());
        }
    }

    pub(crate) fn due(&self) -> Option<Instant> {
        let threads = self.threads.iter().filter_map(Record::due);
        threads.chain(self.list_pace.due()).min()
    }

    pub(crate) fn write_due(&mut self) {
        let now = Instant::now();
        if self.list_pace.due().is_some_and(|due| due <= now) {
            self.write_list();
        }
        self.write_threads(|one| one.due().is_some_and(|due| due <= now));
    }

    /// Everything that waits, now: the connection ended, or the app does.
    pub(crate) fn flush(&mut self) {
        self.write_list();
        self.write_threads(|_| true);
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

    fn write_threads(&mut self, which: impl Fn(&Record) -> bool) {
        for one in self.threads.iter_mut().filter(|one| which(one)) {
            if let Some(job) = one.take() {
                self.writer.send(job);
            }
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
