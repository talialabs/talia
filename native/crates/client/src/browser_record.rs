//! Recording what a tab shows: its pictures, as they arrive, into a movie on this machine.
//!
//! A [`Tap`] stands in the socket's painter. It keeps the newest picture, so that a recording of a
//! page at rest starts with what is seen, and hands pictures to a thread that decodes and encodes
//! them while a recording runs.

pub mod input;

use std::borrow::Cow;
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

/// How large a movie may be: its file, and its pictures, which are made smaller.
#[derive(Clone, Copy, Debug)]
pub struct Most {
    pub bytes: u64,
    pub pixels: u32,
}

/// The size of a picture of `size` that has at most so many pixels.
#[must_use]
pub fn within((width, height): (u32, u32), pixels: u32) -> (u32, u32) {
    let by = (f64::from(pixels) / (f64::from(width) * f64::from(height))).sqrt();
    if by >= 1.0 {
        return (width, height);
    }
    let side = |side: u32| ((f64::from(side) * by) as u32).max(2);
    (side(width), side(height))
}

/// The whole picture as large as it goes in one of the size `to`, in its middle, on black.
fn fitted(rgba: &[u8], size: (u32, u32), to: (u32, u32)) -> Vec<u8> {
    let mut out = [0, 0, 0, 255].repeat(to.0 as usize * to.1 as usize);
    let (across, down) = (
        f64::from(to.0) / f64::from(size.0.max(1)),
        f64::from(to.1) / f64::from(size.1.max(1)),
    );
    let by = across.min(down);
    let side = |side: u32, most: u32| ((f64::from(side) * by).round() as u32).clamp(1, most);
    let (wide, high) = (side(size.0, to.0), side(size.1, to.1));
    let (left, top) = ((to.0 - wide) / 2, (to.1 - high) / 2);
    // For each pixel the two of the picture between which it lies, and how near the second is.
    let between = |own: u32, many: u32| -> Vec<(usize, usize, u32)> {
        let last = f64::from(own.max(1) - 1);
        (0..many)
            .map(|at| {
                let from = (f64::from(at) + 0.5) * f64::from(own) / f64::from(many) - 0.5;
                let from = from.clamp(0.0, last);
                let first = from.floor();
                let share = ((from - first) * 256.0) as u32;
                let next = (first + 1.0).min(last);
                (first as usize, next as usize, share)
            })
            .collect()
    };
    let (columns, rows) = (between(size.0, wide), between(size.1, high));
    let (pixels, _) = rgba.as_chunks::<4>();
    if pixels.len() < size.0 as usize * size.1 as usize {
        return out;
    }
    let row_of = |at: usize| &pixels[at * size.0 as usize..][..size.0 as usize];
    let (all, _) = out.as_chunks_mut::<4>();
    let lines = all.chunks_mut(to.0 as usize).skip(top as usize);
    for (line, &(above, below, down)) in lines.zip(&rows) {
        let (above, below) = (row_of(above), row_of(below));
        let line = line.iter_mut().skip(left as usize);
        for (pixel, &(first, next, across)) in line.zip(&columns) {
            for part in 0..3 {
                let mix = |row: &[[u8; 4]]| {
                    u32::from(row[first][part]) * (256 - across)
                        + u32::from(row[next][part]) * across
                };
                pixel[part] = ((mix(above) * (256 - down) + mix(below) * down) >> 16) as u8;
            }
        }
    }
    out
}

/// Pictures that may wait for the encoder; what arrives beyond them is left out.
const WAITING: usize = 4;

/// What time it is, for the pictures' places in the movie.
pub type Clock = Arc<dyn Fn() -> Millis + Send + Sync>;

/// A picture's RGBA, which is large, so nobody copies it.
pub type Pixels = Arc<Vec<u8>>;

/// A picture as it comes: the file a server sends, or pixels that are decoded already.
#[derive(Clone)]
enum Source {
    File(Vec<u8>),
    Pixels(Pixels, (u32, u32)),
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
            take.take_in(|| Source::Pixels(Arc::new(rgba.to_vec()), size));
        }
    }

    /// The same for one that is not needed elsewhere, or not to be written to.
    pub fn seen_shared(&self, rgba: &Pixels, size: (u32, u32)) {
        if let Some(take) = &mut self.state().take {
            take.take_in(|| Source::Pixels(rgba.clone(), size));
        }
    }

    /// Whether another picture would be written now: not while two wait for the encoder, nor once the
    /// movie takes no more.
    #[must_use]
    pub fn has_room(&self) -> bool {
        let state = self.state();
        let take = state.take.as_ref();
        take.is_some_and(|take| {
            !take.worker.is_finished() && take.waiting.load(Ordering::Acquire) < WAITING / 2
        })
    }

    /// What is seen now, for a recording that begins.
    pub fn keep(&self, rgba: Vec<u8>, size: (u32, u32)) {
        self.state().last = Some(Source::Pixels(Arc::new(rgba), size));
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
        self.start_over(path, decode, frame_rate, clock, None, None)
    }

    /// The same, with what happens on the page drawn over its pictures, and no larger than `most`.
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
        most: Option<Most>,
    ) -> io::Result<()> {
        let mut state = self.state();
        if state.take.is_some() {
            return Ok(());
        }
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut options = File::options();
        options.write(true).create_new(true);
        // An agent's is no file of the person's.
        #[cfg(unix)]
        if most.is_some() {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        let file = options.open(path)?;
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
                    let reel = Reel::new(file, step, over, most);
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
    seen: Option<(Pixels, (u32, u32))>,
    /// When the movie's newest picture is, and whether something happened after it.
    at: u64,
    changed: bool,
    /// The time between two pictures.
    step: u64,
    most: Option<Most>,
    /// The size of its pictures, once there is one.
    size: (u32, u32),
    /// It takes no more, and ends with its last picture.
    is_full: bool,
}

impl Reel {
    fn new(file: File, step: u64, over: Option<Over>, most: Option<Most>) -> Self {
        Self {
            file: Some(file),
            movie: None,
            over: over.map(|over| (Overlay::new(over.options), over.stamp)),
            seen: None,
            at: 0,
            changed: false,
            step,
            most,
            size: (0, 0),
            is_full: false,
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
            self.size = { self.most }.map_or(*size, |most| within(*size, most.pixels));
            let movie = Movie::new(file, self.size.0, self.size.1)?;
            self.movie = Some(match self.most {
                Some(most) => movie.at_most(most.bytes),
                None => movie,
            });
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
        let mut drawn = Cow::Borrowed(&**rgba);
        if let Some((_, stamp)) = &self.over
            && !marks.is_empty()
        {
            stamp(drawn.to_mut(), *size, &marks);
        }
        if *size != self.size {
            drawn = Cow::Owned(fitted(&drawn, *size, self.size));
        }
        let pushed = movie.push(&drawn, self.size, at);
        self.is_full |= matches!(pushed, Err(VideoError::Full));
        pushed?;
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
                    Source::File(file) => decode(&file).map(|(rgba, size)| (Arc::new(rgba), size)),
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
        if self.is_full {
            let movie = self.movie.ok_or(VideoError::Empty)?;
            return Ok(movie.finish(self.at)?.1);
        }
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
    fn a_picture_of_another_size_is_shown_whole_in_the_middle() {
        assert_eq!(within((1280, 800), 1920 * 1080), (1280, 800));
        let (wide, high) = within((2560, 1600), 1920 * 1080);
        assert!(wide * high <= 1920 * 1080 && wide > 1800, "{wide}x{high}");

        // Half white, half black, twice as wide as high, into a square.
        let row = [[255_u8; 4].repeat(20), [0, 0, 0, 255].repeat(20)].concat();
        let square = fitted(&row.repeat(20), (40, 20), (20, 20));
        let at = |x: usize, y: usize| square[(y * 20 + x) * 4];
        assert_eq!((at(2, 2), at(2, 17)), (0, 0));
        assert_eq!((at(2, 10), at(17, 10)), (255, 0));
        assert_eq!(square.len(), 1600);
    }

    #[test]
    fn a_recording_that_is_full_ends_with_its_last_picture() {
        let folder = tempfile::tempdir().unwrap();
        let file = File::create_new(folder.path().join("full.mp4")).unwrap();
        let most = Most {
            bytes: 4_000,
            pixels: 1_000,
        };
        let mut reel = Reel::new(file, 16, None, Some(most));
        let ended = (0..500_u64).find(|n| {
            let shade = (n * 37 % 256) as u8;
            let picture = Picture {
                from: Source::Pixels(
                    Arc::new([shade, shade, shade, 255].repeat(64 * 48)),
                    (64, 48),
                ),
                at: n * 20,
            };
            let taken = reel.take_in(Coming::Picture(picture), &decode());
            matches!(taken, Err(VideoError::Full))
        });
        let last = ended.expect("it is full") - 1;
        let written = reel.finish(60_000).unwrap();
        assert!(written.bytes <= 4_000, "{written:?}");
        assert_eq!(written.milliseconds, last * 20 + 33);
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
                stays: false,
            },
            stamp,
        };
        let path = folder.path().join("over.mp4");
        tap.start_over(&path, decode(), 10, at(&now), Some(over), None)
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
