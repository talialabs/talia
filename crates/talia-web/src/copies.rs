//! Pictures with fewer pixels, for an app on another machine that shows them small: made when one is
//! first fetched ([`crate::shrink`]), and kept.
//!
//! - It is asked for only after it was looked whether the file may be read, at every fetch, also when
//!   the copy is here already ([`crate::serve`]).
//! - Two are made at a time, on threads for such work. Who waits for one holds no thread, and gets the
//!   whole file when it is not there soon. What was begun is finished: the next one has it. After one
//!   that took too long nobody waits, until one is made in time again.
//! - It is read from the file that was opened to be sent, never from what has its name by now.
//! - A copy is of one state of a file. It says of which, is sent for no other, and goes when the file
//!   has changed or gone ([`sweep`]).

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, FileExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest as _, Sha256};
use talia_app::ServerOptions;
use talia_prims::Clock;
use talia_prims::clock::timeout;
use tokio::sync::Semaphore;

use crate::Web;
use crate::serve::revision;
use crate::shrink::{Fit, shrink};

/// A smaller file is sent as it is.
const SMALL: u64 = 100_000;
/// And a larger one: reading it takes too long.
const LARGE: u64 = 64 * 1024 * 1024;
const AT_ONCE: usize = 2;
/// For its turn and the making. A screenshot is made in a fraction of it, and at 20 Mbit/s its file
/// takes about as long.
const WAIT: Duration = Duration::from_millis(400);
/// What all copies may take of the disk.
const MOST: u64 = 64 * 1024 * 1024;
/// It is looked whether they take more once so much was added.
const LOOK_AFTER: u64 = 8 * 1024 * 1024;
/// One that nobody looked at for so long goes.
const UNSEEN: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Told apart from those that another version made otherwise.
const VERSION: &str = "1";
/// The words of [`revision`].
const REVISION: usize = 32;
const LONGEST_PATH: u32 = 64 * 1024;

pub(crate) struct Making(Arc<State>);

struct State {
    places: Arc<Semaphore>,
    /// The last one took longer than anybody waits: this machine is slow, or busy.
    slow: AtomicBool,
    /// How many bytes were kept since it was looked whether that is too much.
    added: AtomicU64,
    /// Held by who looks at the files the copies are of: one is enough, and it can take for ever.
    looking: Mutex<()>,
}

impl Default for Making {
    fn default() -> Self {
        Self(Arc::new(State {
            places: Arc::new(Semaphore::new(AT_ONCE)),
            slow: AtomicBool::new(false),
            added: AtomicU64::new(0),
            looking: Mutex::new(()),
        }))
    }
}

impl Making {
    /// Lets go of the copies whose files have changed or gone, of those nobody looks at, and of the
    /// oldest above [`MOST`]. Nobody waits for it: a file can be on a disk that does not answer.
    pub(crate) fn sweep(&self, options: &ServerOptions, now: i64) {
        clear(&self.0, folder(options), at(now), true);
    }

    /// The copy, empty when there is none, unless that takes too long.
    async fn make(&self, clock: &Arc<dyn Clock>, job: Job) -> Option<Vec<u8>> {
        let state = Arc::clone(&self.0);
        let its_clock = Arc::clone(clock);
        let made = async move {
            let place = Arc::clone(&state.places);
            let slow = state.slow.load(Ordering::Relaxed);
            let place = if slow {
                place.try_acquire_owned().ok()?
            } else {
                place.acquire_owned().await.ok()?
            };
            // Goes on when nobody waits any more: the next one has it then.
            let made = on_a_thread(move || {
                let begun = its_clock.monotonic();
                let copy = job.kept().unwrap_or_else(|| job.make());
                let took = its_clock.monotonic().saturating_sub(begun);
                state.slow.store(took > WAIT, Ordering::Relaxed);
                drop(place);
                let long = u64::try_from(copy.len()).unwrap_or(0);
                if state.added.fetch_add(long, Ordering::Relaxed) + long > LOOK_AFTER {
                    state.added.store(0, Ordering::Relaxed);
                    clear(&state, job.folder, job.now, false);
                }
                copy
            });
            if slow { None } else { made.await }
        };
        let made = timeout(&**clock, WAIT, made).await;
        if made.is_none() {
            // Also when both places are held by files on a disk that does not answer. One that is made
            // in time takes it back.
            self.0.slow.store(true, Ordering::Relaxed);
        }
        made?
    }
}

/// On a thread that nothing waits for, the end of the server neither.
fn clear(state: &Arc<State>, folder: PathBuf, now: SystemTime, files_too: bool) {
    let state = Arc::clone(state);
    let clears = std::thread::Builder::new().name("small-pictures".to_owned());
    let begun = clears.spawn(move || tidy(&state, &folder, now, files_too));
    if let Err(error) = begun {
        tracing::warn!(%error, "could not look through the small pictures");
    }
}

/// What is kept of a picture.
struct Kept {
    revision: String,
    of: PathBuf,
    /// Empty when the whole file is the better one.
    copy: Vec<u8>,
}

fn folder(options: &ServerOptions) -> PathBuf {
    options.base_dir.join("caches").join("small-pictures")
}

/// The copy of the picture in `file`, which was opened at `path`. `None` when the whole file is to be
/// sent.
pub(crate) async fn small(web: &Web, path: &Path, file: File, fit: Fit) -> Option<Vec<u8>> {
    let env = web.env.get();
    let folder = folder(web.options.get());
    let half = folder.join(format!(".{}", env.uuids.v4()));
    let now = at(env.clock.now_millis());
    let path = path.to_owned();
    let (job, kept) = on_a_thread(move || {
        let job = Job::new(path, file, fit, folder, half, now)?;
        let kept = job.kept();
        Some((job, kept))
    })
    .await??;
    if let Some(kept) = kept {
        return Some(kept).filter(|copy| !copy.is_empty());
    }
    let copy = web.copies.make(&env.clock, job).await?;
    Some(copy).filter(|copy| !copy.is_empty())
}

/// Begins at once, and goes on when nobody waits for it.
fn on_a_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let done = tokio::task::spawn_blocking(work);
    async {
        let done = done.await;
        done.inspect_err(|error| tracing::error!(%error, "could not make a small picture"))
            .ok()
    }
}

fn at(millis: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// Reads a file from its start, whatever else reads it: the place in it is not the file's own.
struct Apart<'a> {
    file: &'a File,
    at: u64,
}

impl Read for Apart<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read_at(into, self.at)?;
        self.at += u64::try_from(read).map_err(io::Error::other)?;
        Ok(read)
    }
}

impl Seek for Apart<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.file.metadata()?.len().checked_add_signed(by),
        };
        self.at = to.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

struct Job {
    path: PathBuf,
    file: File,
    revision: String,
    whole: u64,
    fit: Fit,
    folder: PathBuf,
    kept: PathBuf,
    /// Where it is written first.
    half: PathBuf,
    now: SystemTime,
}

impl Job {
    /// `None` for what is sent as it is.
    fn new(
        path: PathBuf,
        file: File,
        fit: Fit,
        folder: PathBuf,
        half: PathBuf,
        now: SystemTime,
    ) -> Option<Self> {
        let info = file.metadata().ok().filter(Metadata::is_file)?;
        if !(SMALL..=LARGE).contains(&info.len()) {
            return None;
        }
        let named = [
            VERSION.as_bytes(),
            format!("{}x{}", fit.width, fit.height).as_bytes(),
            path.as_os_str().as_bytes(),
        ]
        .join(&0);
        let digest = Sha256::digest(&named);
        let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Some(Self {
            path,
            file,
            revision: revision(&info),
            whole: info.len(),
            fit,
            kept: folder.join(name),
            folder,
            half,
            now,
        })
    }

    /// What is here for this state of the file, which was looked at now.
    fn kept(&self) -> Option<Vec<u8>> {
        let mut file = File::open(&self.kept).ok()?;
        let kept = read(&mut file, true).ok()?;
        if kept.revision != self.revision {
            return None;
        }
        // Without it the copy only goes earlier.
        let _ = file.set_modified(self.now);
        Some(kept.copy)
    }

    /// Makes it and keeps it, also that there is none.
    fn make(&self) -> Vec<u8> {
        let from = Apart {
            file: &self.file,
            at: 0,
        };
        let copy = shrink(BufReader::new(from), self.fit);
        // It may have been written meanwhile.
        let now = self.file.metadata();
        if !now.is_ok_and(|now| revision(&now) == self.revision) {
            return Vec::new();
        }
        let smaller = |copy: &Vec<u8>| u64::try_from(copy.len()).is_ok_and(|len| len < self.whole);
        let copy = copy.filter(smaller).unwrap_or_default();
        if let Err(error) = self.keep(&copy) {
            tracing::warn!(%error, "could not keep a small picture");
            let _ = fs::remove_file(&self.half);
        }
        copy
    }

    fn keep(&self, copy: &[u8]) -> io::Result<()> {
        // What is in a private file is in its copy too.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.half)?;
        let of = self.path.as_os_str().as_bytes();
        let long = u32::try_from(of.len()).map_err(io::Error::other)?;
        file.write_all(self.revision.as_bytes())?;
        file.write_all(&long.to_le_bytes())?;
        file.write_all(of)?;
        file.write_all(copy)?;
        file.set_modified(self.now)?;
        fs::rename(&self.half, &self.kept)?;
        Ok(())
    }
}

fn read(file: &mut File, with_copy: bool) -> io::Result<Kept> {
    let mut revision = [0; REVISION];
    file.read_exact(&mut revision)?;
    let mut long = [0; 4];
    file.read_exact(&mut long)?;
    let long = u32::from_le_bytes(long);
    if long > LONGEST_PATH {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut of = vec![0; usize::try_from(long).map_err(io::Error::other)?];
    file.read_exact(&mut of)?;
    let mut copy = Vec::new();
    if with_copy {
        file.take(LARGE).read_to_end(&mut copy)?;
    }
    Ok(Kept {
        revision: String::from_utf8_lossy(&revision).into_owned(),
        of: std::ffi::OsString::from_vec(of).into(),
        copy,
    })
}

/// [`Making::sweep`]. With `files_too` it is looked what became of the files. That comes last and holds
/// nothing else up: the copies stay under [`MOST`] also while one of the files does not answer.
fn tidy(state: &State, folder: &Path, now: SystemTime, files_too: bool) {
    trim(folder, now);
    if files_too && let Ok(_alone) = state.looking.try_lock() {
        forget_changed(folder);
    }
}

fn trim(folder: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut kept = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(info) = entry.metadata() else {
            continue;
        };
        let seen = info.modified().unwrap_or(UNIX_EPOCH);
        let unseen = now.duration_since(seen).is_ok_and(|long| long > UNSEEN);
        if unseen {
            let _ = fs::remove_file(&path);
        } else if !is_half(&entry) {
            kept.push((seen, info.len(), path));
        }
    }
    kept.sort_unstable();
    let mut bytes: u64 = kept.iter().map(|(_, len, _)| len).sum();
    for (_, len, path) in kept {
        if bytes <= MOST {
            return;
        }
        bytes -= len;
        let _ = fs::remove_file(&path);
    }
}

/// Lets go of the copies whose files are others now, or gone.
fn forget_changed(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten().filter(|entry| !is_half(entry)) {
        let path = entry.path();
        let of = File::open(&path).and_then(|mut file| read(&mut file, false));
        // Another may be written under the name while its file is looked at. That one is made again.
        let holds = of.is_ok_and(|kept| {
            fs::metadata(&kept.of).is_ok_and(|info| revision(&info) == kept.revision)
        });
        if !holds {
            let _ = fs::remove_file(&path);
        }
    }
}

/// One that is being written.
fn is_half(entry: &fs::DirEntry) -> bool {
    entry.file_name().as_bytes().starts_with(b".")
}

#[cfg(test)]
#[path = "copies_tests.rs"]
mod tests;
