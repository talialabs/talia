//! The files of the copy, all that writes or removes one. Folders only their owner can look into,
//! files only their owner can read, each written beside and renamed over the old one.
//!
//! `<the app's folder>/servers/<server>/copy-<sign-in>/list.json`, `…/config.json`, `…/way.json`,
//! `…/found.json` and `…/threads/<thread>.json`.
//! Other parts of the app keep their own folders beside `copy-…`; only that is removed here, and
//! the server's folder once nothing is left in it.

use std::collections::HashSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::list::Whole;
use crate::store::{AfterEnd, DirectWays, Learned, PutAway, Session, Store};
use crate::time::Millis;

pub(super) const VERSION: u32 = 1;
/// The web app keeps every thread it ever showed, within what the browser gives it. Here the
/// longest unwritten go beyond this many.
const THREADS: usize = 200;
const COPY: &str = "copy-";
/// A file that is still being written after this long is not being written.
const ABANDONED: Duration = Duration::from_secs(60);

/// Held while a file of a copy is written or removed, so that no write comes after the removal of
/// its session.
pub(super) static DISK: Mutex<()> = Mutex::new(());

/// Where the copy of one server and one sign-in is.
#[derive(Clone)]
pub(super) struct Place {
    store: Store,
    server_id: String,
    server: PathBuf,
    copy: PathBuf,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn digest(text: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    hex(&digest.as_ref()[..16])
}

/// The name of a server's folder. An id that is no safe file name is named by its FNV-1a, as the
/// app's other folders per server are.
fn server_name(id: &str) -> String {
    let safe = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if safe {
        return id.to_owned();
    }
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn servers(store: &Store) -> PathBuf {
    store.folder().join("servers")
}

impl Place {
    pub(super) fn new(store: Store, session: &Session) -> Self {
        let server = servers(&store).join(server_name(&session.environment_id));
        let copy = server.join(format!("{COPY}{}", session.token.digest()));
        // The Keychain did not give the token that names the copy: it is the one that is there.
        let kept = session.token.is_empty().then(|| {
            let copies = files(&server).filter(|folder| name(folder).starts_with(COPY));
            copies.min_by_key(|folder| age(folder).unwrap_or(Duration::MAX))
        });
        let copy = kept.flatten().unwrap_or(copy);
        Self {
            server_id: session.environment_id.clone(),
            store,
            server,
            copy,
        }
    }

    /// Where the copy of the `old` sign-in is once the `new` one has its place. None when this is
    /// not that copy.
    pub(super) fn renamed(&self, old: &Session, new: &Session) -> Option<Self> {
        let of = |session| Self::new(self.store.clone(), session);
        (new.environment_id == self.server_id && of(old).copy == self.copy).then(|| of(new))
    }

    /// Takes the copy to its new place. One that is there already is of that sign-in, and stays.
    fn move_to(&self, place: &Self) {
        let _held = DISK.lock().unwrap_or_else(PoisonError::into_inner);
        if !place.copy.exists() {
            // Where there is none yet, nothing is moved.
            let _ = std::fs::rename(&self.copy, &place.copy);
        }
    }

    pub(super) fn list(&self) -> PathBuf {
        self.copy.join("list.json")
    }

    pub(super) fn config(&self) -> PathBuf {
        self.copy.join("config.json")
    }

    pub(super) fn way(&self) -> PathBuf {
        self.copy.join("way.json")
    }

    pub(super) fn found(&self) -> PathBuf {
        self.copy.join("found.json")
    }

    fn threads(&self) -> PathBuf {
        self.copy.join("threads")
    }

    /// The file of a thread: by its own name, or behind the names of those it belongs to when it is
    /// one that the list leaves out, so that the list alone says which files are of threads that are
    /// there.
    pub(super) fn thread(&self, id: &str) -> Option<PathBuf> {
        let own = digest(id);
        let plain = self.threads().join(format!("{own}.json"));
        if plain.exists() {
            return Some(plain);
        }
        let tail = format!("-{own}.json");
        { files(&self.threads()) }.find(|file| name(file).ends_with(&tail))
    }

    fn new_thread(&self, id: &str, of: &[String]) -> PathBuf {
        let names = { of.iter().map(|id| digest(id)) }.chain([digest(id)]);
        let name = names.collect::<Vec<_>>().join("-");
        self.threads().join(format!("{name}.json"))
    }

    /// Whether the person lets what is not encrypted be used for this server.
    pub(super) fn allows_unencrypted(&self) -> bool {
        self.store.allows_unencrypted(&self.server_id)
    }

    pub(super) fn direct_ways(&self) -> DirectWays {
        self.store.direct_ways(&self.server_id)
    }

    pub(super) fn check_direct(&self, told: &[String]) -> io::Result<()> {
        self.store.check_direct(&self.server_id, told)
    }

    pub(super) fn forget_direct(&self, origin: &str) -> io::Result<()> {
        self.store.forget_direct(&self.server_id, origin, None)
    }

    pub(super) fn learned_ways(&self) -> Vec<Learned> {
        self.store.learned_ways(&self.server_id)
    }

    pub(super) fn put_away(&self) -> PutAway {
        self.store.put_away(&self.server_id)
    }

    pub(super) fn put_learned_away(&self, origin: &str, away: bool) -> io::Result<()> {
        self.store.put_learned_away(&self.server_id, origin, away)
    }

    pub(super) fn put_ended_away(&self, ended: &Learned) -> io::Result<AfterEnd> {
        self.store.put_ended_away(&self.server_id, ended)
    }

    pub(super) fn has_ended_learned(&self, session: &str) -> io::Result<()> {
        self.store.has_ended_learned(&self.server_id, session)
    }

    pub(super) fn keep_learned(&self, way: &Learned) -> io::Result<bool> {
        self.store.keep_learned(&self.server_id, way)
    }

    pub(super) fn may_learn(&self, own: &str, pairing: &str, now: Millis) -> io::Result<bool> {
        self.store.may_learn(&self.server_id, own, pairing, now)
    }

    pub(super) fn made_none(&self, then: Millis) -> io::Result<()> {
        self.store.made_none(&self.server_id, then)
    }

    pub(super) fn note_learned(&self, way: &Learned) -> io::Result<()> {
        self.store.note_learned(&self.server_id, way)
    }

    pub(super) fn forget_learned(&self, way: &Learned) -> io::Result<()> {
        self.store.forget_learned(&self.server_id, way)
    }

    /// Whether the session this copy is of is still there.
    fn is_saved(&self) -> bool {
        let mut machines = self.store.machines().into_iter();
        machines.any(|machine| machine.environment_id == self.server_id)
    }

    fn make_folders(&self) -> io::Result<()> {
        self.store.make_folder()?;
        for folder in [
            servers(&self.store),
            self.server.clone(),
            self.copy.clone(),
            self.threads(),
        ] {
            make_folder(&folder)?;
        }
        Ok(())
    }

    /// Before the first write: the folders, and nothing of earlier sign-ins. A copy whose folder
    /// is gone later, because another sign-in took its place or its server was removed, is not made
    /// again. False while the session is not saved yet.
    pub(super) fn prepare(&self) -> bool {
        let _held = DISK.lock().unwrap_or_else(PoisonError::into_inner);
        let saved = self.is_saved();
        // A folder that cannot be made keeps nothing, which is all there is to lose.
        if saved {
            let _ = self.make_folders();
        }
        self.drop_others();
        saved
    }

    /// [`Place::prepare`] for a session that was saved after its client started, as a new
    /// pairing's is. It gives way to the copy of another sign-in, which is then the newer one.
    pub(super) fn prepare_late(&self) -> bool {
        let _held = DISK.lock().unwrap_or_else(PoisonError::into_inner);
        let newer = files(&self.server)
            .any(|folder| name(&folder).starts_with(COPY) && folder != self.copy);
        !newer && self.is_saved() && self.make_folders().is_ok()
    }

    /// What earlier sign-ins left of this server, and what a write that was cut off left.
    fn drop_others(&self) {
        for folder in files(&self.server) {
            if name(&folder).starts_with(COPY) && folder != self.copy {
                let _ = std::fs::remove_dir_all(folder);
            }
        }
        for folder in [self.copy.clone(), self.threads()] {
            for file in files(&folder) {
                // A young one may be another app's, which is writing it now.
                if name(&file).contains(".new-") && age(&file).is_some_and(|age| age >= ABANDONED) {
                    let _ = std::fs::remove_file(file);
                }
            }
        }
    }
}

/// Removes the copies of servers whose session is not there any more. A copy is only a copy: what
/// cannot be told to be a saved server's goes.
pub fn sweep(store: &Store) {
    let _held = DISK.lock().unwrap_or_else(PoisonError::into_inner);
    let machines = store.machines();
    let saved: HashSet<String> = { machines.iter() }
        .map(|machine| server_name(&machine.environment_id))
        .collect();
    for server in files(&servers(store)) {
        if saved.contains(&name(&server)) {
            continue;
        }
        for folder in files(&server) {
            if name(&folder).starts_with(COPY) {
                let _ = std::fs::remove_dir_all(folder);
            }
        }
        // Only when nothing else keeps something there.
        let _ = std::fs::remove_dir(server);
    }
}

/// [`sweep`] on a thread of its own, for the thread that draws.
pub fn sweep_later(store: &Store) {
    let store = store.clone();
    // A copy that stays goes at the next start.
    let _ = std::thread::Builder::new()
        .name("talia-offline".to_owned())
        .spawn(move || sweep(&store));
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// How long ago the file was written.
fn age(file: &Path) -> Option<Duration> {
    file.metadata().ok()?.modified().ok()?.elapsed().ok()
}

fn files(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
}

fn make_folder(folder: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)?;
    #[cfg(unix)]
    std::fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

/// Written beside, then renamed over: a reader finds the old file or the new one.
fn replace(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut beside = file.as_os_str().to_owned();
    beside.push(format!(".new-{}", std::process::id()));
    let beside = PathBuf::from(beside);
    let _ = std::fs::remove_file(&beside);
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&beside).and_then(|mut open| {
        open.write_all(bytes)?;
        open.sync_all()?;
        std::fs::rename(&beside, file)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

pub(super) enum Job {
    List {
        sequence: i64,
        /// The run of the server that `sequence` is of.
        log: Option<String>,
        /// Who sent the whole list that it began with, and when.
        whole: Option<Whole>,
        projects: Vec<Arc<RawValue>>,
        threads: Vec<Arc<RawValue>>,
    },
    /// What is kept of the server's configuration.
    Config(Value),
    /// The address of the way that worked last. None: it is forgotten.
    Way(Option<String>),
    /// The file with the addresses that the machine told itself.
    Found(Value),
    Thread {
        id: String,
        /// The listed threads that it belongs to, when it is not listed itself.
        of: Vec<String>,
        /// The server that sent it, if nothing is left out of what came after the snapshot.
        whole_by: Option<Arc<str>>,
        /// The run of the server that the last of them is of.
        log: Option<Arc<str>>,
        /// The snapshot and the events after it, as the stream brought them.
        items: Vec<Arc<RawValue>>,
    },
    /// The server said that the thread is gone.
    Remove { id: String },
    /// A whole list arrived: only these threads are still there.
    Prune { keep: HashSet<String> },
    /// The person took the pairing with this address away. It is not of the copy, and goes also where
    /// there is none. The other end hears how that went.
    Unpair(String, Box<dyn FnOnce(io::Result<()>) + Send>),
    /// The same of an address that the server told over SSH. False: they have it back.
    PutAway(String, bool, Box<dyn FnOnce(io::Result<()>) + Send>),
    /// The server knows that this session is over, which it gave over SSH.
    HasEnded(String),
    /// The copy is here from now on.
    GoesBy(Place),
    /// Told once every job before this one is done.
    Written(mpsc::Sender<()>),
}

// These pass on what the server wrote, unchanged, which is as `JSON.stringify` wrote it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListFile<'a> {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    whole_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    whole_at: Option<Millis>,
    list: ListBody<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListBody<'a> {
    snapshot_sequence: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_log_id: Option<String>,
    projects: Vec<&'a RawValue>,
    threads: Vec<&'a RawValue>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ThreadFile<'a> {
    version: u32,
    thread: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    whole_by: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_log_id: Option<&'a str>,
    items: Vec<&'a RawValue>,
}

pub(super) fn perform(place: &Place, job: Job) -> io::Result<()> {
    if let Job::Written(done) = job {
        // Nobody waits any more.
        let _ = done.send(());
        return Ok(());
    }
    if let Job::Unpair(origin, said) = job {
        // Another running app may hold the files.
        said(place.forget_direct(&origin));
        return Ok(());
    }
    if let Job::PutAway(origin, away, said) = job {
        said(place.put_learned_away(&origin, away));
        return Ok(());
    }
    if let Job::HasEnded(session) = job {
        // At worst the machine is told once more.
        return place.has_ended_learned(&session);
    }
    let _held = DISK.lock().unwrap_or_else(PoisonError::into_inner);
    if !place.is_saved() || !place.copy.is_dir() {
        return Ok(());
    }
    match job {
        Job::List {
            sequence,
            log,
            whole,
            projects,
            threads,
        } => {
            let file = ListFile {
                version: VERSION,
                whole_at: whole.as_ref().map(|whole| whole.at),
                whole_by: whole.map(|whole| whole.by),
                list: ListBody {
                    snapshot_sequence: sequence,
                    event_log_id: log,
                    projects: projects.iter().map(|it| &**it).collect(),
                    threads: threads.iter().map(|it| &**it).collect(),
                },
            };
            replace(&place.list(), &serde_json::to_vec(&file)?)
        }
        Job::Config(config) => {
            let file = json!({"version": VERSION, "config": config});
            replace(&place.config(), &serde_json::to_vec(&file)?)
        }
        Job::Way(Some(way)) => {
            let file = json!({"version": VERSION, "way": way});
            replace(&place.way(), &serde_json::to_vec(&file)?)
        }
        Job::Way(None) => match std::fs::remove_file(place.way()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
        Job::Found(file) => replace(&place.found(), &serde_json::to_vec(&file)?),
        Job::Thread {
            id,
            of,
            whole_by,
            log,
            items,
        } => {
            let file = place.new_thread(&id, &of);
            // Under its other name, if the thread had one.
            if let Some(old) = place.thread(&id).filter(|old| *old != file) {
                let _ = std::fs::remove_file(old);
            }
            let text = ThreadFile {
                version: VERSION,
                thread: &id,
                whole_by: whole_by.as_deref(),
                event_log_id: log.as_deref(),
                items: items.iter().map(|it| &**it).collect(),
            };
            replace(&file, &serde_json::to_vec(&text)?)?;
            trim(&place.threads());
            Ok(())
        }
        Job::Remove { id } => match place.thread(&id) {
            Some(file) => std::fs::remove_file(file),
            None => Ok(()),
        },
        Job::Prune { keep } => {
            let keep: HashSet<String> = keep.iter().map(|id| digest(id)).collect();
            for file in files(&place.threads()) {
                let name = name(&file);
                // Its own name, or its parent's before it.
                let kept =
                    { name.trim_end_matches(".json").split('-') }.any(|part| keep.contains(part));
                if !kept {
                    let _ = std::fs::remove_file(file);
                }
            }
            Ok(())
        }
        // Answered above, and by the thread.
        Job::Written(_)
        | Job::Unpair(..)
        | Job::PutAway(..)
        | Job::HasEnded(_)
        | Job::GoesBy(_) => Ok(()),
    }
}

/// The address of the way that worked last, as it was kept.
pub(super) fn read_way(place: &Place) -> Option<String> {
    let text = std::fs::read(place.way()).ok()?;
    let file: Value = serde_json::from_slice(&text).ok()?;
    let way = file["way"].as_str().map(str::to_owned);
    way.filter(|_| file["version"] == VERSION)
}

/// Removes the longest unwritten threads beyond [`THREADS`].
fn trim(folder: &Path) {
    let mut kept: Vec<_> = files(folder)
        .filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file)))
        .collect();
    if kept.len() <= THREADS {
        return;
    }
    kept.sort_unstable();
    let over = kept.len() - THREADS;
    for (_, file) in kept.into_iter().take(over) {
        let _ = std::fs::remove_file(file);
    }
}

/// The job waits until there is a folder. Each kind writes a whole file, so the newest one is enough.
pub(super) fn wait_for_it(waits: &mut Vec<Job>, job: Job) {
    let kind = std::mem::discriminant(&job);
    waits.retain(|one| std::mem::discriminant(one) != kind);
    waits.push(job);
}

/// The thread that writes, one job after another.
pub(super) struct Writer {
    jobs: mpsc::Sender<Job>,
}

impl Writer {
    pub(super) fn start(mut place: Place) -> Self {
        let (jobs, inbox) = mpsc::channel();
        // Without the thread nothing is kept, which is all there is to lose.
        let _ = std::thread::Builder::new()
            .name("talia-offline".to_owned())
            .spawn(move || {
                let mut made = place.prepare();
                // The configuration is said once, with the machine's addresses, and the way that
                // works is known once. They may come before the session is saved, for which the
                // system may ask first. The list is written again by itself.
                let mut waits = Vec::new();
                for job in inbox {
                    if let Job::GoesBy(to) = job {
                        place.move_to(&to);
                        place = to;
                        made = place.prepare();
                        continue;
                    }
                    made = made || place.prepare_late();
                    if !made && matches!(job, Job::Config(_) | Job::Found(_) | Job::Way(_)) {
                        wait_for_it(&mut waits, job);
                        continue;
                    }
                    if made {
                        for said in waits.drain(..) {
                            let _ = perform(&place, said);
                        }
                    }
                    // A copy that cannot be written is one start older.
                    let _ = perform(&place, job);
                }
            });
        Self { jobs }
    }

    pub(super) fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Waits until all that was sent before the call is done.
    pub(super) fn row(&self) -> impl FnOnce() + Send + 'static + use<> {
        let jobs = self.jobs.clone();
        move || {
            let (done, written) = mpsc::channel();
            let _ = jobs.send(Job::Written(done));
            let _ = written.recv();
        }
    }
}
