//! Recording what a tab shows: its pictures, as they arrive, into a movie on this machine.
//!
//! A [`Tap`] stands in the socket's painter. It keeps the newest picture, so that a recording of a
//! page at rest starts with what is seen, and hands pictures to a thread that decodes and encodes
//! them while a recording runs.

pub mod input;

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use crate::time::Millis;
use crate::video_writer::{Movie, VideoError, Written};
use input::{Controller, Input, Mark, Options, Overlay};

/// Makes a picture of the file the server sends: its RGBA and size.
pub type Decode = Arc<dyn Fn(&[u8]) -> Option<(Vec<u8>, (u32, u32))> + Send + Sync>;

/// Paints marks on a picture in RGBA.
pub type Stamp = Arc<dyn Fn(&mut [u8], (u32, u32), &[Mark]) + Send + Sync>;

/// What is drawn over a page's pictures: the pointers, the presses and the keys.
pub struct Over {
    pub options: Options,
    pub stamp: Stamp,
}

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

enum Coming {
    Picture(Picture),
    Input(Input, u64),
}

struct Take {
    to: Sender<Coming>,
    /// Whether it draws over the pictures.
    over: bool,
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
    /// The page's size and who moves it, for a recording that begins.
    page: Option<(f64, f64)>,
    controller: Controller,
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

    /// Something happened on the page: a running recording draws it, where it draws anything.
    pub fn input(&self, input: Input) {
        let mut state = self.state();
        match &input {
            Input::Page(width, height) => state.page = Some((*width, *height)),
            Input::Control(controller) => state.controller = *controller,
            _ => {}
        }
        if let Some(take) = &mut state.take
            && take.over
        {
            take.happened(input);
        }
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
        self.start_over(path, decode, frame_rate, clock, None)
    }

    /// The same, with what happens on the page drawn over its pictures.
    ///
    /// # Errors
    /// When the file or the thread cannot be made.
    pub fn start_over(
        &self,
        path: &Path,
        decode: Decode,
        frame_rate: u32,
        clock: Clock,
        over: Option<Over>,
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
        let every = Millis::from(1000 / frame_rate.clamp(1, 60));
        let drawn = over.is_some();
        let worker = {
            let (waiting, end, path) = (waiting.clone(), end.clone(), path.to_owned());
            thread::Builder::new()
                .name("browser recording".to_owned())
                .spawn(move || {
                    let step = u64::try_from(every).unwrap_or(1);
                    let reel = Reel::new(file, step, over);
                    let written = write(reel, &pictures, &decode, &waiting, &end);
                    if written.is_err() {
                        let _ = fs::remove_file(&path);
                    }
                    written.map_err(|error| error.to_string())
                })?
        };
        let now = clock();
        let mut take = Take {
            clock,
            to,
            over: drawn,
            waiting,
            end,
            began: now,
            every,
            next: now + every,
            held: None,
            worker,
            path: path.to_owned(),
        };
        if drawn {
            if let Some((width, height)) = state.page {
                take.happened(Input::Page(width, height));
            }
            take.happened(Input::Control(state.controller));
        }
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

    /// Sends what happened, after the picture that is older than it.
    fn happened(&mut self, input: Input) {
        let now = (self.clock)();
        if self.waiting.load(Ordering::Acquire) < WAITING
            && let Some(held) = self.held.take()
        {
            self.next = now + self.every;
            self.send(held);
        }
        let at = u64::try_from(now - self.began).unwrap_or(0);
        let _ = self.to.send(Coming::Input(input, at));
    }

    fn send(&mut self, picture: Picture) {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        // A thread that has failed says so when the recording is ended.
        let _ = self.to.send(Coming::Picture(picture));
    }
}

/// The movie being written, and what is drawn over its pictures.
struct Reel {
    file: Option<File>,
    movie: Option<Movie<File>>,
    over: Option<(Overlay, Stamp)>,
    /// The picture that is seen, without what is drawn over it.
    seen: Option<(Vec<u8>, (u32, u32))>,
    /// When the movie's newest picture is, and whether something happened after it.
    at: u64,
    changed: bool,
    /// The time between two pictures.
    step: u64,
}

impl Reel {
    fn new(file: File, step: u64, over: Option<Over>) -> Self {
        Self {
            file: Some(file),
            movie: None,
            over: over.map(|over| (Overlay::new(over.options), over.stamp)),
            seen: None,
            at: 0,
            changed: false,
            step,
        }
    }

    /// Puts the picture that is seen at `at` into the movie, with what lies over it then.
    fn draw(&mut self, at: u64) -> Result<(), VideoError> {
        let Some((rgba, size)) = &self.seen else {
            return Ok(());
        };
        if self.movie.is_none()
            && let Some(file) = self.file.take()
        {
            self.movie = Some(Movie::new(file, size.0, size.1)?);
        }
        let Some(movie) = &mut self.movie else {
            return Ok(());
        };
        let marks = match &mut self.over {
            Some((overlay, _)) => {
                overlay.advance(at);
                overlay.marks(*size, at)
            }
            None => Vec::new(),
        };
        match &self.over {
            Some((_, stamp)) if !marks.is_empty() => {
                let mut drawn = rgba.clone();
                stamp(&mut drawn, *size, &marks);
                movie.push(&drawn, *size, at)?;
            }
            _ => movie.push(rgba, *size, at)?,
        }
        self.at = self.at.max(at);
        self.changed = false;
        Ok(())
    }

    /// The pictures that are due before `time`: what moves by itself, and what happened too soon
    /// after the last one to be a picture then.
    fn until(&mut self, time: u64) -> Result<(), VideoError> {
        while self.seen.is_some()
            && let Some((overlay, _)) = &self.over
        {
            let next = self.at + self.step;
            let due = if self.changed {
                next
            } else {
                match overlay.next_change(self.at, self.step) {
                    Some(change) => change.max(next),
                    None => break,
                }
            };
            if due >= time {
                break;
            }
            self.draw(due)?;
        }
        Ok(())
    }

    fn take_in(&mut self, coming: Coming, decode: &Decode) -> Result<(), VideoError> {
        match coming {
            Coming::Picture(picture) => {
                let picture_of = match picture.from {
                    Source::File(file) => decode(&file),
                    Source::Pixels(rgba, size) => Some((rgba, size)),
                };
                if let Some(picture_of) = picture_of {
                    self.until(picture.at)?;
                    self.seen = Some(picture_of);
                    self.draw(picture.at)?;
                }
            }
            Coming::Input(input, at) => {
                self.until(at)?;
                if let Some((overlay, _)) = &mut self.over {
                    overlay.apply(&input, at);
                    if at >= self.at + self.step {
                        self.draw(at)?;
                    } else {
                        self.changed = true;
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(mut self, end: u64) -> Result<Written, VideoError> {
        match self.until(end) {
            Ok(()) if self.changed => match self.draw(end) {
                Ok(()) | Err(VideoError::Full) => {}
                Err(error) => return Err(error),
            },
            Ok(()) | Err(VideoError::Full) => {}
            Err(error) => return Err(error),
        }
        let movie = self.movie.ok_or(VideoError::Empty)?;
        let (_, written) = movie.finish(end)?;
        Ok(written)
    }
}

fn write(
    mut reel: Reel,
    coming: &Receiver<Coming>,
    decode: &Decode,
    waiting: &AtomicUsize,
    end: &AtomicI64,
) -> Result<Written, VideoError> {
    for one in coming {
        if matches!(one, Coming::Picture(_)) {
            waiting.fetch_sub(1, Ordering::AcqRel);
        }
        match reel.take_in(one, decode) {
            // What is there is kept.
            Err(VideoError::Full) => break,
            taken => taken?,
        }
    }
    reel.finish(u64::try_from(end.load(Ordering::Acquire)).unwrap_or(0))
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

    #[test]
    fn what_happens_on_the_page_is_drawn_into_the_movie_as_it_fades() {
        let folder = tempfile::tempdir().unwrap();
        let tap = Tap::default();
        let now = Arc::new(AtomicI64::new(0));
        let drawn: Arc<Mutex<Vec<Vec<Mark>>>> = Arc::default();
        let stamp: Stamp = {
            let drawn = drawn.clone();
            Arc::new(move |_, _, marks| drawn.lock().unwrap().push(marks.to_vec()))
        };
        tap.seen(&[10]);
        tap.input(Input::Page(64.0, 48.0));
        let over = Over {
            options: Options {
                keys: true,
                mouse: true,
            },
            stamp,
        };
        let path = folder.path().join("over.mp4");
        tap.start_over(&path, decode(), 10, at(&now), Some(over))
            .unwrap();
        now.store(1_000, Ordering::SeqCst);
        tap.input(Input::Down(8.0, 8.0));
        now.store(1_020, Ordering::SeqCst);
        tap.input(Input::Up(8.0, 8.0));
        now.store(3_000, Ordering::SeqCst);
        let (_, written) = tap.stop().unwrap().take().unwrap();
        assert_eq!(written.milliseconds, 3_000);
        let drawn = drawn.lock().unwrap();
        let ring = |marks: &[Mark]| {
            marks.iter().find_map(|mark| match mark {
                Mark::Ring { opacity, .. } => Some(*opacity),
                _ => None,
            })
        };
        // The press, then a picture every tenth of a second while the ring fades: the page's
        // picture did not change.
        let rings: Vec<f64> = drawn.iter().filter_map(|marks| ring(marks)).collect();
        assert_eq!(rings.len(), 7, "{rings:?}");
        assert!(rings.windows(2).all(|two| two[0] >= two[1]), "{rings:?}");
        // The last is the pointer alone, where it stays.
        assert!(ring(drawn.last().unwrap()).is_none());
    }
}
