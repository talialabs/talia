//! Recording what a tab shows: its pictures, as they arrive, into a movie on this machine.
//!
//! A [`Tap`] stands in the socket's painter. It keeps the newest picture, so that a recording of a
//! page at rest starts with what is seen, and hands pictures to a thread that decodes and encodes
//! them while a recording runs.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use crate::time::Millis;
use crate::video_writer::{Movie, VideoError, Written};

/// Makes a picture of the file the server sends: its RGBA and size.
pub type Decode = Arc<dyn Fn(&[u8]) -> Option<(Vec<u8>, (u32, u32))> + Send + Sync>;

/// Pictures that may wait for the encoder; what arrives beyond them is left out.
const WAITING: usize = 4;

/// What time it is, for the pictures' places in the movie.
pub type Clock = Arc<dyn Fn() -> Millis + Send + Sync>;

/// A picture as it comes: the file a server sends, or pixels that are decoded already.
#[derive(Clone)]
enum Source {
    File(Vec<u8>),
    Pixels(Vec<u8>, (u32, u32)),
}

struct Picture {
    from: Source,
    at: u64,
}

struct Take {
    to: Sender<Picture>,
    waiting: Arc<AtomicUsize>,
    /// When the recording ends, once it does.
    end: Arc<AtomicI64>,
    clock: Clock,
    began: Millis,
    /// The least time between two pictures.
    every: Millis,
    next: Millis,
    /// The newest picture that came too soon after the one before.
    held: Option<Picture>,
    worker: JoinHandle<Result<Written, String>>,
    path: PathBuf,
}

#[derive(Default)]
struct State {
    last: Option<Source>,
    take: Option<Take>,
}

#[derive(Clone, Default)]
pub struct Tap(Arc<Mutex<State>>);

/// A movie whose last pictures are being written.
pub struct Finishing {
    worker: JoinHandle<Result<Written, String>>,
    pub path: PathBuf,
}

impl Finishing {
    #[must_use]
    pub fn done(&self) -> bool {
        self.worker.is_finished()
    }

    /// Waits for the file.
    ///
    /// # Errors
    /// What went wrong, in words; no file is left then.
    pub fn take(self) -> Result<(PathBuf, Written), String> {
        match self.worker.join() {
            Ok(written) => Ok((self.path, written?)),
            Err(_) => Err("The recording could not be written.".into()),
        }
    }
}

impl Tap {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A picture arrived. Never waits for the encoder: what it cannot take is left out.
    pub fn seen(&self, file: &[u8]) {
        let mut state = self.state();
        state.last = Some(Source::File(file.to_vec()));
        if let Some(take) = &mut state.take {
            take.take_in(|| Source::File(file.to_vec()));
        }
    }

    /// The same for a picture that is decoded already, in RGBA. It costs nothing while nothing
    /// is recorded; [`Tap::keep`] says what a recording starts with.
    pub fn seen_pixels(&self, rgba: &[u8], size: (u32, u32)) {
        if let Some(take) = &mut self.state().take {
            take.take_in(|| Source::Pixels(rgba.to_vec(), size));
        }
    }

    /// What is seen now, for a recording that begins.
    pub fn keep(&self, rgba: Vec<u8>, size: (u32, u32)) {
        self.state().last = Some(Source::Pixels(rgba, size));
    }

    /// Begins a recording into `path`, at most `frame_rate` pictures a second.
    ///
    /// # Errors
    /// When the file or the thread cannot be made.
    pub fn start(
        &self,
        path: &Path,
        decode: Decode,
        frame_rate: u32,
        clock: Clock,
    ) -> io::Result<()> {
        let mut state = self.state();
        if state.take.is_some() {
            return Ok(());
        }
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let file = File::create_new(path)?;
        let (to, pictures) = mpsc::channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let end = Arc::new(AtomicI64::new(0));
        let worker = {
            let (waiting, end, path) = (waiting.clone(), end.clone(), path.to_owned());
            thread::Builder::new()
                .name("browser recording".to_owned())
                .spawn(move || {
                    let written = write(file, &pictures, &decode, &waiting, &end);
                    if written.is_err() {
                        let _ = fs::remove_file(&path);
                    }
                    written.map_err(|error| error.to_string())
                })?
        };
        let every = Millis::from(1000 / frame_rate.clamp(1, 60));
        let now = clock();
        let mut take = Take {
            clock,
            to,
            waiting,
            end,
            began: now,
            every,
            next: now + every,
            held: None,
            worker,
            path: path.to_owned(),
        };
        if let Some(from) = state.last.clone() {
            take.send(Picture { from, at: 0 });
        }
        state.take = Some(take);
        Ok(())
    }

    /// When the running recording began.
    #[must_use]
    pub fn since(&self) -> Option<Millis> {
        self.state().take.as_ref().map(|take| take.began)
    }

    /// Ends the running recording.
    pub fn stop(&self) -> Option<Finishing> {
        let mut take = self.state().take.take()?;
        let now = (take.clock)();
        take.end.store(now - take.began, Ordering::Release);
        if let Some(last) = take.held.take() {
            take.send(last);
        }
        // With the sender gone the thread ends the file.
        Some(Finishing {
            worker: take.worker,
            path: take.path,
        })
    }
}

impl Take {
    /// Sends a picture, or holds it as the newest where it came too soon.
    fn take_in(&mut self, from: impl FnOnce() -> Source) {
        let now = (self.clock)();
        let at = u64::try_from(now - self.began).unwrap_or(0);
        let picture = Picture { from: from(), at };
        if now < self.next || self.waiting.load(Ordering::Acquire) >= WAITING {
            self.held = Some(picture);
            return;
        }
        self.next = now + self.every;
        self.held = None;
        self.send(picture);
    }

    fn send(&mut self, picture: Picture) {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        // A thread that has failed says so when the recording is ended.
        let _ = self.to.send(picture);
    }
}

fn write(
    file: File,
    pictures: &Receiver<Picture>,
    decode: &Decode,
    waiting: &AtomicUsize,
    end: &AtomicI64,
) -> Result<Written, VideoError> {
    let mut file = Some(file);
    let mut movie = None;
    for picture in pictures {
        waiting.fetch_sub(1, Ordering::AcqRel);
        let picture_of = match picture.from {
            Source::File(file) => decode(&file),
            Source::Pixels(rgba, size) => Some((rgba, size)),
        };
        let Some((rgba, size)) = picture_of else {
            continue;
        };
        if movie.is_none()
            && let Some(file) = file.take()
        {
            movie = Some(Movie::new(file, size.0, size.1)?);
        }
        let Some(movie) = &mut movie else { continue };
        match movie.push(&rgba, size, picture.at) {
            // What is there is kept.
            Err(VideoError::Full) => break,
            pushed => pushed?,
        }
    }
    let movie = movie.ok_or(VideoError::Empty)?;
    let end = u64::try_from(end.load(Ordering::Acquire)).unwrap_or(0);
    let (_, written) = movie.finish(end)?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A "file" of one byte is a picture of that shade.
    fn decode() -> Decode {
        Arc::new(|file| {
            let &[shade] = file else { return None };
            Some(([shade, shade, shade, 255].repeat(64 * 48), (64, 48)))
        })
    }

    fn at(now: &Arc<AtomicI64>) -> Clock {
        let now = now.clone();
        Arc::new(move || now.load(Ordering::SeqCst))
    }

    #[test]
    fn a_recording_starts_with_what_is_seen_and_ends_with_the_newest_picture() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("one.mp4");
        let tap = Tap::default();
        let now = Arc::new(AtomicI64::new(500));
        tap.seen(&[10]);
        now.store(1_000, Ordering::SeqCst);
        tap.start(&path, decode(), 10, at(&now)).unwrap();
        assert_eq!(tap.since(), Some(1_000));
        now.store(1_200, Ordering::SeqCst);
        tap.seen(&[60]);
        // Too soon for ten a second, and the last there is: it is kept.
        now.store(1_250, Ordering::SeqCst);
        tap.seen(&[90]);
        now.store(3_000, Ordering::SeqCst);
        let done = tap.stop().unwrap();
        let (path, written) = done.take().unwrap();
        assert_eq!(written.milliseconds, 2_000);
        assert_eq!(fs::metadata(path).unwrap().len(), written.bytes);
        assert_eq!(tap.since(), None);
    }

    #[test]
    fn a_recording_without_a_picture_leaves_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("none.mp4");
        let tap = Tap::default();
        let now = Arc::new(AtomicI64::new(0));
        tap.start(&path, decode(), 30, at(&now)).unwrap();
        now.store(100, Ordering::SeqCst);
        assert!(tap.stop().unwrap().take().is_err());
        assert!(!path.exists());
    }
}
