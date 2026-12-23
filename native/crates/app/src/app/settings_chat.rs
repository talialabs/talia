//! What a picture is made of before it is attached (`resizeImageAttachments`).

//! What a picture is made of before it is attached (`resizeImageAttachments`). Decoding one and
//! writing it smaller takes long, so a window does it on a thread of its own, one at a time and in
//! the order the pictures were given.

use serde_json::Value;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use rune::Waker;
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
    bytes: Vec<u8>,
    resize: bool,
    source: Option<Arc<Value>>,
}

struct Made {
    tag: u64,
    name: String,
    picture: Option<Picture>,
}

struct Worker {
    jobs: Sender<Job>,
    done: Receiver<Made>,
}

/// The pictures that are not ready yet.
#[derive(Default)]
pub(crate) struct Coming {
    /// Without one there is no window to keep drawing, and the work is done at once.
    waker: Option<Waker>,
    /// None in the app: nothing waits.
    gate: Option<Gate>,
    worker: Option<Worker>,
    /// Each one's number and the thread whose message it is for.
    waiting: Vec<(u64, String)>,
    tags: u64,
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
                    picture: std::panic::catch_unwind(|| {
                        ready(&job.name, job.bytes, job.resize, job.source)
                    })
                    .unwrap_or(None),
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
        waiting.filter(|(_, of)| of == thread).count()
    }

    /// The number of the last picture that was begun beside the window.
    pub(super) fn pictures_begun(&self) -> u64 {
        self.field.coming.tags
    }

    /// The thread's message is given up: what is still being made is not wanted.
    pub(super) fn forget_coming(&mut self, thread: &str) {
        self.field.coming.waiting.retain(|(_, of)| of != thread);
    }

    /// Puts a picture into the message of `thread`, at once or as soon as it is made ready.
    pub(crate) fn take_picture(
        &mut self,
        thread: &str,
        name: &str,
        bytes: Vec<u8>,
        source: Option<Arc<Value>>,
    ) -> bool {
        if !self.room_for(thread) {
            return false;
        }
        let resize = self.device().on("resizeImageAttachments");
        // One behind another that is still made waits too: the order stays.
        let behind = self.pictures_coming(thread) > 0;
        if (behind || takes_work(&bytes, resize))
            && let Some(waker) = self.field.coming.waker.clone()
        {
            let coming = &mut self.field.coming;
            coming.tags += 1;
            let tag = coming.tags;
            coming.waiting.push((tag, thread.to_owned()));
            let gate = coming.gate.clone();
            let worker = (coming.worker).get_or_insert_with(|| Worker::start(waker, gate));
            let name = name.to_owned();
            // The thread ends only with the screen.
            let _ = worker.jobs.send(Job {
                tag,
                name,
                bytes,
                resize,
                source,
            });
            return true;
        }
        match ready(name, bytes, resize, source) {
            Some(picture) => {
                // Added while a message waits: the person has not seen it go.
                self.take_back_held(thread, ADDED_LATE);
                self.put_picture(thread, picture);
                true
            }
            None => {
                self.notice = Some(cannot(name));
                false
            }
        }
    }

    /// Takes the pictures that have been made ready. True when there was one.
    pub(super) fn hear_pictures(&mut self) -> bool {
        let mut heard = false;
        while let Some(made) =
            { self.field.coming.worker.as_ref() }.and_then(|worker| worker.done.try_recv().ok())
        {
            let waiting = &mut self.field.coming.waiting;
            let Some(at) = waiting.iter().position(|(tag, _)| *tag == made.tag) else {
                continue;
            };
            let (_, thread) = waiting.remove(at);
            heard = true;
            match made.picture {
                Some(picture) => {
                    // A message that waits for it goes with it, if the person had added it when
                    // they pressed. A snapshot is never taken along: they have not seen it.
                    if picture.source.is_some() {
                        self.take_back_held(&thread, SNAPSHOT_NOT_READY);
                    } else if self.added_since_sent(&thread, made.tag) {
                        self.take_back_held(&thread, ADDED_LATE);
                    } else {
                        self.held_gets(&thread, &picture);
                    }
                    self.put_picture(&thread, picture);
                }
                None => {
                    // And does not go without it.
                    self.cancel_held(&thread);
                    self.notify(Notice::error(cannot(&made.name)));
                }
            }
        }
        heard
    }
}

/// Why a message that waited was taken back.
const ADDED_LATE: &str = "A picture was added after you pressed send. Look at it, then send again.";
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
