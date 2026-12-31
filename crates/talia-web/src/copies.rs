//! Pictures with fewer pixels, for an app on another machine that shows them small: made when one is
//! first fetched ([`crate::shrink`]), and kept.
//!
//! - It is asked for only after it was looked whether the file may be read, at every fetch, also when
//!   the copy is here already ([`crate::serve`]).
//! - Two are made at a time, on threads for such work. Who waits for a place holds no thread, and gets
//!   the whole file when none is free soon.
//! - A copy is of one state of a file. It says of which, is sent for no other, and goes when the file
//!   has changed or gone ([`sweep`]).

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufReader, Read as _, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest as _, Sha256};
use talia_app::ServerOptions;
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
/// The whole file of a screenshot takes about as long on a slow line.
const WAIT: Duration = Duration::from_secs(1);
/// What all copies may take of the disk.
const MOST: u64 = 64 * 1024 * 1024;
/// One that nobody looked at for so long goes.
const UNSEEN: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Told apart from those that another version made otherwise.
const VERSION: &str = "1";
/// The words of [`revision`].
const REVISION: usize = 32;
const LONGEST_PATH: u32 = 64 * 1024;

pub(crate) struct Making(Arc<Semaphore>);

impl Default for Making {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(AT_ONCE)))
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

/// The copy of the picture at `path`, whose state `info` is. `None` when the whole file is to be sent.
pub(crate) async fn small(web: &Web, path: &Path, info: &Metadata, fit: Fit) -> Option<Vec<u8>> {
    if !(SMALL..=LARGE).contains(&info.len()) {
        return None;
    }
    let folder = folder(web.options.get());
    let named = [
        VERSION.as_bytes(),
        format!("{}x{}", fit.width, fit.height).as_bytes(),
        path.as_os_str().as_bytes(),
    ]
    .join(&0);
    let digest = Sha256::digest(&named);
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let env = web.env.get();
    let job = Job {
        path: path.to_owned(),
        revision: revision(info),
        whole: info.len(),
        fit,
        kept: folder.join(name),
        half: folder.join(format!(".{}", env.uuids.v4())),
        now: at(env.clock.now_millis()),
    };
    let (job, kept) = on_a_thread(move || {
        let kept = job.kept();
        (job, kept)
    })
    .await?;
    if let Some(kept) = kept {
        return Some(kept).filter(|copy| !copy.is_empty());
    }
    let place = web.copies.0.clone().acquire_owned();
    let place = timeout(&*env.clock, WAIT, place).await?.ok()?;
    // Goes on when the client has left: the next one has it then.
    let made = on_a_thread(move || {
        let copy = job.kept().unwrap_or_else(|| job.make());
        drop(place);
        copy
    });
    made.await.filter(|copy| !copy.is_empty())
}

async fn on_a_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.inspect_err(|error| tracing::error!(%error, "could not make a small picture"))
        .ok()
}

fn at(millis: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

struct Job {
    path: PathBuf,
    revision: String,
    whole: u64,
    fit: Fit,
    kept: PathBuf,
    /// Where it is written first.
    half: PathBuf,
    now: SystemTime,
}

impl Job {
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
        // The file that was looked at, and not another that has its name by now.
        let is_same = |file: &File| {
            file.metadata()
                .is_ok_and(|now| revision(&now) == self.revision)
        };
        let Some(file) = File::open(&self.path).ok().filter(is_same) else {
            return Vec::new();
        };
        let copy = shrink(BufReader::new(&file), self.fit);
        // It may have been written meanwhile.
        if !is_same(&file) {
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
        let folder = self.kept.parent().unwrap_or(Path::new("/"));
        // What is in a private file is in its copy too.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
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
        tidy(folder, self.now);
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

/// Lets go of the copies whose files have changed or gone, of those nobody looks at, and of the oldest
/// above [`MOST`].
pub(crate) async fn sweep(options: &ServerOptions, now: i64) {
    let folder = folder(options);
    on_a_thread(move || tidy(&folder, at(now))).await;
}

fn tidy(folder: &Path, now: SystemTime) {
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
        // One that is being written.
        if entry.file_name().as_bytes().starts_with(b".") {
            if unseen {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        let of = File::open(&path).and_then(|mut file| read(&mut file, false));
        let holds = of.is_ok_and(|kept| {
            fs::metadata(&kept.of).is_ok_and(|info| revision(&info) == kept.revision)
        });
        if holds && !unseen {
            kept.push((seen, info.len(), path));
        } else {
            let _ = fs::remove_file(&path);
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

#[cfg(test)]
#[path = "copies_tests.rs"]
mod tests;
