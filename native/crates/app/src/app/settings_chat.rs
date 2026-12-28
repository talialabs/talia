//! What a picture is made of before it is attached (`resizeImageAttachments`). Decoding one and
//! writing it smaller takes long, so a window does it on a thread of its own, one at a time and in
//! the order the pictures were given.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use rune::Waker;
use talia_native_client::places::files::Kind;
use talia_native_client::send::{LARGEST_PICTURE, Picture};

use super::Main;
use super::notices::Notice;
use crate::draw;

/// Called before a picture is made beside the window, on the thread that makes it. A test holds
/// the making there for as long as it looks at what is shown meanwhile.
pub type Gate = Arc<dyn Fn() + Send + Sync>;

struct Job {
    tag: u64,
    name: String,
    from: Given,
    resize: bool,
    source: Option<Arc<Value>>,
}

/// Where what is attached comes from.
enum Given {
    Picture(Vec<u8>),
    /// A file of this computer that is not read yet. One on another machine's disk or in a cloud
    /// can take long.
    Path(PathBuf, Kind),
}

struct Made {
    tag: u64,
    name: String,
    what: What,
}

enum What {
    Picture(Picture),
    File(Vec<u8>),
    /// A picture that cannot be brought to what the server takes.
    Refused,
    Unread,
}

struct Worker {
    jobs: Sender<Job>,
    done: Receiver<Made>,
}

/// The pictures that are not ready yet, and the files that are not read.
#[derive(Default)]
pub(crate) struct Coming {
    /// Without one there is no window to keep drawing, and the work is done at once.
    waker: Option<Waker>,
    /// None in the app: nothing waits.
    gate: Option<Gate>,
    worker: Option<Worker>,
    waiting: Vec<Waiting>,
    tags: u64,
}

struct Waiting {
    tag: u64,
    /// The thread whose message it is for.
    thread: String,
    /// Behind which words of it its chip is to stand. None for a picture without one.
    place: Option<String>,
}

impl Coming {
    /// A chip was put behind these words: what waits for the same place comes behind it.
    pub(super) fn moved(&mut self, thread: &str, from: &str, to: &str) {
        for one in &mut self.waiting {
            if one.thread == thread && one.place.as_deref() == Some(from) {
                one.place = Some(to.to_owned());
            }
        }
    }
}

impl Worker {
    fn start(waker: Waker, gate: Option<Gate>) -> Self {
        let (jobs, asked) = mpsc::channel::<Job>();
        let (answer, done) = mpsc::channel();
        std::thread::spawn(move || {
            for job in asked {
                if let Some(gate) = &gate {
                    gate();
                }
                let made = Made {
                    tag: job.tag,
                    // A decoder that gives up must not leave a message waiting for ever.
                    what: std::panic::catch_unwind(|| {
                        make(&job.name, job.from, job.resize, job.source)
                    })
                    .unwrap_or(What::Refused),
                    name: job.name,
                };
                if answer.send(made).is_err() {
                    return;
                }
                waker();
            }
        });
        Self { jobs, done }
    }
}

fn make(name: &str, from: Given, resize: bool, source: Option<Arc<Value>>) -> What {
    let (bytes, kind) = match from {
        Given::Picture(bytes) => (bytes, Kind::Picture),
        Given::Path(path, kind) => match std::fs::read(path) {
            Ok(bytes) if !bytes.is_empty() => (bytes, kind),
            _ => return What::Unread,
        },
    };
    if kind == Kind::File {
        return What::File(bytes);
    }
    ready(name, bytes, resize, source).map_or(What::Refused, What::Picture)
}

/// The picture to attach. None where it cannot be brought to what the server takes.
fn ready(name: &str, bytes: Vec<u8>, resize: bool, source: Option<Arc<Value>>) -> Option<Picture> {
    let mut source = source;
    let picture = match fit(&bytes, resize)? {
        Fit::Changed(smaller) => {
            // The frames of a snapshot's elements are of the picture as it goes.
            let resized = source.as_deref().and_then(|source| {
                let size = talia_native_client::snapshot::png_size(&smaller)
                    .or_else(|| picture_size(&smaller))?;
                talia_native_client::snapshot::app_text::resize_source(source, size)
            });
            if let Some(resized) = resized {
                source = Some(Arc::new(resized));
            }
            Picture::new(name, smaller)
        }
        Fit::Same => Picture::new(name, bytes),
    };
    picture.map(|picture| Picture { source, ..picture })
}

/// Whether the picture has to be read and written again.
fn takes_work(bytes: &[u8], resize: bool) -> bool {
    bytes.len() > LARGEST_PICTURE || resize && is_scaled(bytes)
}

fn picture_size(file: &[u8]) -> Option<(u32, u32)> {
    let limits = rune::image::ImageLimits::default();
    let info = rune::image::probe_raster(file, limits).ok()?;
    let [width, height] = info.upright_size.unwrap_or(info.encoded_size);
    Some((width, height))
}

/// The longer side of the picture as it stands.
fn longest_side(file: &[u8]) -> u32 {
    picture_size(file).map_or(0, |(width, height)| width.max(height))
}

/// A PNG or JPEG larger than a picture is sent: other kinds keep their size.
fn is_scaled(file: &[u8]) -> bool {
    matches!(file, [0x89, b'P', b'N', b'G', ..] | [0xFF, 0xD8, 0xFF, ..])
        && longest_side(file) > EDGE
}

/// What is said of a file that is not there, is empty or is not for this person to read.
pub(super) fn unread(name: &str) -> String {
    format!("'{name}' is empty or could not be read.")
}

fn cannot(name: &str) -> String {
    format!(
        "'{name}' could not be attached: it cannot be read, or is too large even after compression."
    )
}

impl Main {
    /// A window: from now on pictures are made ready beside it.
    pub fn set_picture_waker(&mut self, waker: Option<Waker>) {
        self.field.coming.waker = waker;
    }

    /// What the thread that makes pictures asks before each. Set before the first one.
    pub fn set_picture_gate(&mut self, gate: Gate) {
        self.field.coming.gate = Some(gate);
    }

    /// How many pictures of the thread's message are not ready.
    #[must_use]
    pub fn pictures_coming(&self, thread: &str) -> usize {
        let waiting = self.field.coming.waiting.iter();
        waiting.filter(|one| one.thread == thread).count()
    }

    /// Whose messages wait for a picture or a file.
    pub(super) fn coming_for(&self) -> impl Iterator<Item = String> {
        let waiting = self.field.coming.waiting.iter();
        waiting.map(|one| one.thread.clone())
    }

    /// The number of the last picture that was begun beside the window.
    pub(super) fn pictures_begun(&self) -> u64 {
        self.field.coming.tags
    }

    /// The thread's message is given up: what is still being made is not wanted.
    pub(super) fn forget_coming(&mut self, thread: &str) {
        let waiting = &mut self.field.coming.waiting;
        waiting.retain(|one| one.thread != thread);
    }

    /// What is still being made for `from` goes to `to` instead.
    pub(super) fn move_coming(&mut self, from: &str, to: &str) {
        let waiting = self.field.coming.waiting.iter_mut();
        for one in waiting.filter(|one| one.thread == from) {
            to.clone_into(&mut one.thread);
        }
    }

    fn make_ready(
        &mut self,
        thread: &str,
        name: &str,
        from: Given,
        source: Option<Arc<Value>>,
        waker: Waker,
    ) {
        let resize = self.device().on("resizeImageAttachments");
        let place = match &from {
            Given::Path(_, Kind::File) => Some(self.words_at_caret(thread).1),
            _ => self.picture_place(thread),
        };
        let coming = &mut self.field.coming;
        coming.tags += 1;
        let tag = coming.tags;
        coming.waiting.push(Waiting {
            tag,
            thread: thread.to_owned(),
            place,
        });
        let gate = coming.gate.clone();
        let worker = (coming.worker).get_or_insert_with(|| Worker::start(waker, gate));
        let name = name.to_owned();
        // The thread ends only with the screen.
        let _ = worker.jobs.send(Job {
            tag,
            name,
            from,
            resize,
            source,
        });
    }

    /// Reads a file of this computer beside the window and puts it into the message of `thread`
    /// then. False where there is no window: the caller reads it.
    pub(super) fn read_beside(
        &mut self,
        thread: &str,
        name: &str,
        path: &Path,
        kind: Kind,
    ) -> bool {
        let Some(waker) = self.field.coming.waker.clone() else {
            return false;
        };
        // Where it goes is settled now: an edit may open or close while the disk is read.
        let into = self.attaching_to(thread);
        if self.room_for(&into) {
            let from = Given::Path(path.to_owned(), kind);
            self.make_ready(&into, name, from, None, waker);
        }
        true
    }

    /// Puts a picture into the message of `thread`, at once or as soon as it is made ready.
    pub(crate) fn take_picture(
        &mut self,
        thread: &str,
        name: &str,
        bytes: Vec<u8>,
        source: Option<Arc<Value>>,
    ) -> bool {
        let thread = self.attaching_to(thread);
        let thread = thread.as_str();
        if !self.room_for(thread) {
            return false;
        }
        let resize = self.device().on("resizeImageAttachments");
        // One behind another that is still made waits too: the order stays.
        let behind = self.pictures_coming(thread) > 0;
        if (behind || takes_work(&bytes, resize))
            && let Some(waker) = self.field.coming.waker.clone()
        {
            self.make_ready(thread, name, Given::Picture(bytes), source, waker);
            return true;
        }
        match ready(name, bytes, resize, source) {
            Some(picture) => {
                // Added while a message waits: the person has not seen it go.
                self.take_back_held(thread, ADDED_LATE);
                let place = self.picture_place(thread);
                self.put_picture(thread, picture, place.as_deref());
                true
            }
            None => {
                self.notice = Some(cannot(name));
                false
            }
        }
    }

    /// Takes the pictures that have been made ready and the files that have been read. True when
    /// there was one.
    pub(super) fn hear_pictures(&mut self) -> bool {
        let mut heard = false;
        while let Some(made) =
            { self.field.coming.worker.as_ref() }.and_then(|worker| worker.done.try_recv().ok())
        {
            let waiting = &mut self.field.coming.waiting;
            let Some(at) = waiting.iter().position(|one| one.tag == made.tag) else {
                continue;
            };
            let Waiting { thread, place, .. } = waiting.remove(at);
            heard = true;
            match made.what {
                What::Picture(picture) => {
                    let picture = self.name_picture(picture);
                    // A message that waits for it goes with it, if the person had added it when
                    // they pressed. A snapshot is never taken along: they have not seen it.
                    if picture.source.is_some() {
                        self.take_back_held(&thread, SNAPSHOT_NOT_READY);
                    } else if self.added_since_sent(&thread, made.tag) {
                        self.take_back_held(&thread, ADDED_LATE);
                    } else {
                        self.held_gets(&thread, &picture);
                    }
                    self.put_picture(&thread, picture, place.as_deref());
                }
                What::File(bytes) => {
                    let late = self.added_since_sent(&thread, made.tag);
                    if late {
                        self.take_back_held(&thread, FILE_ADDED_LATE);
                    }
                    let place = place.as_deref();
                    let tag = self.attach_behind(&thread, &made.name, bytes, None, place);
                    match tag {
                        Some(tag) => self.held_gets_file(&thread, tag),
                        // There was no room for it: the message does not go without it.
                        None => self.cancel_held(&thread),
                    }
                }
                What::Refused | What::Unread => {
                    // And does not go without it.
                    self.cancel_held(&thread);
                    let why = match made.what {
                        What::Unread => unread(&made.name),
                        _ => cannot(&made.name),
                    };
                    self.notify(Notice::error(why));
                }
            }
        }
        heard
    }
}

/// Why a message that waited was taken back.
const ADDED_LATE: &str = "A picture was added after you pressed send. Look at it, then send again.";
const FILE_ADDED_LATE: &str =
    "A file was added after you pressed send. Look at it, then send again.";
const SNAPSHOT_NOT_READY: &str =
    "A snapshot was not ready when you pressed send. Look at it, then send again.";

/// The longest edge of an attached picture that is resized (`IMAGE_ATTACHMENT_MAX_EDGE`).
const EDGE: u32 = 2000;
/// The largest picture that is read at all (`MAX_COMPRESSIBLE_SOURCE_BYTES`).
pub const LARGEST_SOURCE: u64 = 50 * 1024 * 1024;
const QUALITY: [u8; 4] = [92, 85, 78, 68];
const SCALES: [f64; 3] = [1.0, 0.75, 0.55];

pub enum Fit {
    /// It goes as it is.
    Same,
    Changed(Vec<u8>),
}

/// The picture as it can be attached (`compressImageToByteLimit`): with `resize`, a PNG or JPEG is
/// no larger than 2000px on a side; whatever is larger than the server takes is written again,
/// smaller. None when that cannot be done.
#[must_use]
pub fn fit(file: &[u8], resize: bool) -> Option<Fit> {
    let longest = longest_side(file);
    let scaled = resize && is_scaled(file);
    let mut from = file.to_vec();
    let mut changed = false;
    if scaled && let Some(bytes) = written(file, EDGE, None) {
        from = bytes;
        changed = true;
    }
    if from.len() <= LARGEST_PICTURE {
        return Some(if changed {
            Fit::Changed(from)
        } else {
            Fit::Same
        });
    }
    let base = if resize { longest.min(EDGE) } else { longest };
    for scale in SCALES {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a side"
        )]
        let edge = (f64::from(base) * scale).round().max(1.0) as u32;
        for quality in QUALITY {
            let bytes = written(file, edge, Some(quality))?;
            if bytes.len() <= LARGEST_PICTURE {
                return Some(Fit::Changed(bytes));
            }
        }
    }
    None
}

/// The picture at no more than `edge` a side, in its own format, or as a JPEG of `quality` on
/// white.
fn written(file: &[u8], edge: u32, quality: Option<u8>) -> Option<Vec<u8>> {
    let limits = rune::image::ImageLimits::default();
    let (width, height, rgba) = rune::image::raster_rgba_contain(file, edge, edge, limits).ok()?;
    match quality {
        None => draw::encode(file, width, height, &rgba),
        Some(quality) => {
            let rgb: Vec<u8> = (rgba.as_chunks::<4>().0.iter())
                .flat_map(|&[r, g, b, a]| {
                    let white = |one: u8| {
                        let one = u32::from(one) * u32::from(a) + 255 * u32::from(255 - a);
                        u8::try_from(one / 255).unwrap_or(u8::MAX)
                    };
                    [white(r), white(g), white(b)]
                })
                .collect();
            rune::image::encode_jpeg_rgb8(width, height, &rgb, quality).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Vec<u8> {
        let rgba = vec![200; (width * height * 4) as usize];
        rune::image::encode_png_rgba8(width, height, &rgba).expect("a PNG")
    }

    #[test]
    fn a_wide_picture_is_brought_to_2000_and_a_small_one_is_left() {
        let Some(Fit::Changed(bytes)) = fit(&picture(3000, 1500), true) else {
            panic!("not resized");
        };
        let info = rune::image::probe_raster(&bytes, rune::image::ImageLimits::default());
        assert_eq!(info.expect("a PNG").encoded_size, [2000, 1000]);
        assert!(matches!(fit(&picture(3000, 1500), false), Some(Fit::Same)));
        assert!(matches!(fit(&picture(1200, 900), true), Some(Fit::Same)));
        assert!(Picture::new("a.png", bytes).is_some());
    }

    /// A JPEG that says it is to be turned a quarter to the right (EXIF orientation 6), as a
    /// phone held upright writes it: stored 3000 wide and 1500 high, red left and blue right.
    fn turned() -> Vec<u8> {
        let (width, height) = (3000_u32, 1500_u32);
        let mut rgb = Vec::new();
        for _ in 0..height {
            for x in 0..width {
                let colour = if x < width / 2 {
                    [220, 0, 0]
                } else {
                    [0, 0, 220]
                };
                rgb.extend_from_slice(&colour);
            }
        }
        let jpeg = rune::image::encode_jpeg_rgb8(width, height, &rgb, 90).expect("a JPEG");
        // APP1: "Exif", a little-endian TIFF header and one entry, 0x0112 = 6.
        let exif: &[u8] =
            b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let length = u16::try_from(exif.len() + 2).expect("short");
        let mut with = jpeg[..2].to_vec();
        with.extend_from_slice(&[0xFF, 0xE1]);
        with.extend_from_slice(&length.to_be_bytes());
        with.extend_from_slice(exif);
        with.extend_from_slice(&jpeg[2..]);
        with
    }

    #[test]
    fn a_turned_photograph_is_still_upright_once_resized() {
        let photograph = turned();
        assert_eq!(longest_side(&photograph), 3000);
        let Some(Fit::Changed(bytes)) = fit(&photograph, true) else {
            panic!("not resized");
        };
        let limits = rune::image::ImageLimits::default();
        let info = rune::image::probe_raster(&bytes, limits).expect("a JPEG");
        assert_eq!(info.upright_size, Some([1000, 2000]));
        // The stored left half is now on top, with or without a turn left in the file.
        let (width, height, rgba) =
            rune::image::raster_rgba_contain(&bytes, EDGE, EDGE, limits).expect("pixels");
        assert_eq!([width, height], [1000, 2000]);
        let at = |x: u32, y: u32| {
            let start = ((y * width + x) * 4) as usize;
            [rgba[start] > 150, rgba[start + 2] > 150]
        };
        assert_eq!(at(500, 100), [true, false], "red on top");
        assert_eq!(at(500, 1900), [false, true], "blue below");
    }
}
