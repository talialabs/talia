//! An Android emulator's video (serve-emu): H.264 in Annex B, one access unit a message, decoded on
//! a thread of its own with `rusty_h264` (BSD-2-Clause, no C, no `unsafe` in the decoder). A stream
//! it cannot read, or a panic in it, ends the thread with why.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

use rusty_h264_common::YuvFrame;
use rusty_h264_decoder::Decoder;

/// A decoded picture, in planes.
pub(super) type Picture = YuvFrame;

/// The hub's header before an access unit: `SEMU`, a version, flags and a time.
const MAGIC: &[u8] = b"SEMU";
const VERSION: u8 = 1;
const HEADER: usize = 16;
const KEY_FRAME: u8 = 1;
/// With more access units than these waiting the decoder is behind, and goes on with the next key
/// frame.
const BEHIND: usize = 8;
/// So many units in a row that cannot be read, each a key frame or after one, and the stream is given
/// up.
const PATIENCE: u32 = 2;

/// What the decoding thread has to say.
pub(super) enum Told {
    /// A picture unlike the one before.
    Picture(Arc<YuvFrame>),
    /// A key frame is wanted, to go on from.
    KeyWanted,
    /// Nothing more will be decoded.
    Failed(&'static str),
}

struct Unit {
    key: bool,
    data: Vec<u8>,
}

/// The way to the decoding thread, which ends when this is dropped.
pub(super) struct Decoding {
    units: mpsc::Sender<Unit>,
    waiting: Arc<AtomicUsize>,
    /// Units are dropped until a key frame.
    skipping: AtomicBool,
}

/// Whether there is a parameter set or an IDR slice in Annex B bytes.
fn starts_afresh(data: &[u8]) -> bool {
    data.windows(4)
        .any(|four| four[..3] == [0, 0, 1] && matches!(four[3] & 0x1f, 5 | 7))
}

/// The access unit of a message, and whether it is a key frame.
fn unit(message: &[u8]) -> (bool, &[u8]) {
    if message.len() > HEADER && message.starts_with(MAGIC) && message[4] == VERSION {
        (message[5] & KEY_FRAME != 0, &message[HEADER..])
    } else {
        (starts_afresh(message), message)
    }
}

fn same(one: &YuvFrame, other: &YuvFrame) -> bool {
    one.width == other.width && one.y == other.y && one.u == other.u && one.v == other.v
}

impl Decoding {
    pub(super) fn start(tell: impl Fn(Told) + Send + 'static) -> std::io::Result<Self> {
        let mut decoder = Decoder::new();
        Self::with(
            move |unit| decoder.decode(unit).map_err(|error| error.to_string()),
            tell,
        )
    }

    fn with(
        mut decode: impl FnMut(&[u8]) -> Result<Option<YuvFrame>, String> + Send + 'static,
        tell: impl Fn(Told) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (units, inbox) = mpsc::channel::<Unit>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let taken = Arc::clone(&waiting);
        thread::Builder::new()
            .name("device video".to_owned())
            .spawn(move || {
                let mut last: Option<Arc<YuvFrame>> = None;
                let mut lost = true;
                let mut failures = 0;
                for unit in inbox {
                    taken.fetch_sub(1, Ordering::Relaxed);
                    if lost && !unit.key {
                        continue;
                    }
                    // A panic on the stream's bytes must not take the app with it.
                    match catch_unwind(AssertUnwindSafe(|| decode(&unit.data))) {
                        Ok(Ok(picture)) => {
                            lost = false;
                            let Some(picture) = picture else { continue };
                            failures = 0;
                            if last.as_ref().is_none_or(|last| !same(last, &picture)) {
                                let picture = Arc::new(picture);
                                last = Some(Arc::clone(&picture));
                                tell(Told::Picture(picture));
                            }
                        }
                        Ok(Err(_)) => {
                            failures += 1;
                            if failures >= PATIENCE {
                                return tell(Told::Failed("the video could not be read"));
                            }
                            lost = true;
                            tell(Told::KeyWanted);
                        }
                        Err(_) => return tell(Told::Failed("the video decoder failed")),
                    }
                }
            })?;
        Ok(Self {
            units,
            waiting,
            skipping: AtomicBool::new(false),
        })
    }

    /// Takes a message of the socket. False when the decoder is behind, this and what follows is
    /// dropped, and a key frame is to be asked for.
    pub(super) fn feed(&self, message: &[u8]) -> bool {
        let (key, data) = unit(message);
        self.feed_unit(key, data.to_vec())
    }

    /// The same for one access unit in Annex B.
    pub(super) fn feed_unit(&self, key: bool, data: Vec<u8>) -> bool {
        let behind = self.waiting.load(Ordering::Relaxed) >= BEHIND;
        if self.skipping.load(Ordering::Relaxed) {
            if !key || behind {
                return true;
            }
            self.skipping.store(false, Ordering::Relaxed);
        } else if behind {
            self.skipping.store(true, Ordering::Relaxed);
            return false;
        }
        self.waiting.fetch_add(1, Ordering::Relaxed);
        // A thread that gave up takes nothing.
        let _ = self.units.send(Unit { key, data });
        true
    }
}

/// The picture in RGBA, from BT.601 in its studio range, as Android's encoders write it. A 4:2:0
/// picture has even sides, and two pixels side by side share one sample of each colour.
pub(super) fn rgba(picture: &YuvFrame) -> (u32, u32, Vec<u8>) {
    let (width, height) = (picture.width, picture.height);
    let across = width.div_ceil(2);
    let mut out = vec![255; width * height * 4];
    let rows = picture.y.chunks_exact(width.max(1));
    for (row, (luma, line)) in rows.zip(out.chunks_exact_mut(width.max(1) * 4)).enumerate() {
        let at = row / 2 * across;
        let (u, v) = (
            picture.u.get(at..at + across),
            picture.v.get(at..at + across),
        );
        let (Some(u), Some(v)) = (u, v) else { break };
        let (pairs, _) = line.as_chunks_mut::<8>();
        let (lumas, _) = luma.as_chunks::<2>();
        for (((out, y), u), v) in pairs.iter_mut().zip(lumas).zip(u).zip(v) {
            let (d, e) = (i32::from(*u) - 128, i32::from(*v) - 128);
            let (red, green, blue) = (409 * e, -100 * d - 208 * e, 516 * d);
            let byte = |value: i32| u8::try_from((value >> 8).clamp(0, 255)).unwrap_or(u8::MAX);
            let left = 298 * (i32::from(y[0]) - 16) + 128;
            let right = 298 * (i32::from(y[1]) - 16) + 128;
            *out = [
                byte(left + red),
                byte(left + green),
                byte(left + blue),
                255,
                byte(right + red),
                byte(right + green),
                byte(right + blue),
                255,
            ];
        }
    }
    let side = |side: usize| u32::try_from(side).unwrap_or(0);
    (side(width), side(height), out)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use super::*;

    /// Five access units of a still screen, 96 by 200, blue above and yellow below. Made with
    /// `ffmpeg -f lavfi -i color=c=0x1e5ac8:size=96x200:rate=10 -vf
    /// drawbox=y=100:h=100:w=96:c=0xf0c828:t=fill -frames:v 5 -c:v libx264 -profile:v baseline
    /// -pix_fmt yuv420p -tune zerolatency -bsf:v h264_metadata=aud=insert -f h264 screen.h264`.
    const SCREEN: &[u8] = include_bytes!("../../../testing/src/screen.h264");

    /// Cut before each access unit delimiter.
    fn units(stream: &[u8]) -> Vec<&[u8]> {
        let mut starts: Vec<usize> = (0..stream.len().saturating_sub(5))
            .filter(|at| stream[*at..].starts_with(&[0, 0, 0, 1, 9]))
            .collect();
        starts.push(stream.len());
        starts
            .windows(2)
            .map(|two| &stream[two[0]..two[1]])
            .collect()
    }

    /// What is told until the thread ends or is quiet.
    fn told(inbox: &mpsc::Receiver<Told>) -> Vec<Told> {
        let mut all = Vec::new();
        loop {
            match inbox.recv_timeout(Duration::from_secs(5)) {
                Ok(one) => all.push(one),
                Err(RecvTimeoutError::Disconnected | RecvTimeoutError::Timeout) => return all,
            }
        }
    }

    #[test]
    fn a_stream_is_decoded_and_a_still_screen_is_told_only_while_it_changes() {
        let (tell, inbox) = mpsc::channel();
        let decoding = Decoding::start(move |one| drop(tell.send(one))).expect("a thread");
        for unit in units(SCREEN) {
            assert!(decoding.feed(unit));
        }
        drop(decoding);
        let all = told(&inbox);
        let pictures: Vec<&Arc<YuvFrame>> = (all.iter())
            .filter_map(|one| match one {
                Told::Picture(picture) => Some(picture),
                _ => None,
            })
            .collect();
        // Five units, of which ffmpeg too decodes three different pictures: the encoder sharpens
        // the still screen over the first two, and the last two are the third again.
        assert_eq!((pictures.len(), all.len()), (3, 3));
        let (width, height, rgba) = rgba(pictures[2]);
        assert_eq!((width, height), (96, 200));
        let near = |at: usize, colour: [u8; 3]| {
            let got = &rgba[at * 4..at * 4 + 3];
            assert!(
                got.iter().zip(colour).all(|(a, b)| a.abs_diff(b) < 8),
                "{got:?} is not {colour:?}"
            );
        };
        near(10 * 96 + 10, [30, 90, 200]);
        near(150 * 96 + 10, [240, 200, 40]);
    }

    #[test]
    fn damaged_bytes_give_up_with_why() {
        let (tell, inbox) = mpsc::channel();
        let decoding = Decoding::start(move |one| drop(tell.send(one))).expect("a thread");
        // The parameter sets, x264's note and the start of a slice, then noise, as key frames.
        let mut damaged = units(SCREEN)[0][..690].to_vec();
        damaged.extend((0..400u32).map(|at| (at * 97 % 251) as u8 | 1));
        for _ in 0..3 {
            decoding.feed(&damaged);
        }
        drop(decoding);
        let all = told(&inbox);
        assert!(
            all.iter()
                .any(|one| matches!(one, Told::Failed("the video could not be read"))),
            "{} told",
            all.len()
        );
    }

    #[test]
    fn a_panic_in_the_decoder_stays_in_its_thread() {
        let (tell, inbox) = mpsc::channel();
        let panics = |_: &[u8]| -> Result<Option<YuvFrame>, String> { panic!("on these bytes") };
        let decoding = Decoding::with(panics, move |one| drop(tell.send(one))).expect("a thread");
        decoding.feed(units(SCREEN)[0]);
        let all = told(&inbox);
        assert!(matches!(
            all.as_slice(),
            [Told::Failed("the video decoder failed")]
        ));
    }

    #[test]
    fn a_decoder_that_falls_behind_drops_until_a_key_frame() {
        let (release, held) = mpsc::channel::<()>();
        let (begins, begun) = mpsc::channel();
        let slow = move |_: &[u8]| {
            let _ = begins.send(());
            let _ = held.recv();
            Ok(None)
        };
        let decoding = Decoding::with(slow, |_| {}).expect("a thread");
        // Before a key frame the thread throws the others away without decoding them.
        assert!(decoding.feed(&[0, 0, 0, 1, 0x65, 1]));
        let begun = begun.recv_timeout(Duration::from_secs(5));
        begun.expect("the key frame has left the queue");
        let delta = [0, 0, 0, 1, 0x41, 1];
        let taken = (0..20).take_while(|_| decoding.feed(&delta)).count();
        assert_eq!(taken, BEHIND);
        assert!(decoding.feed(&delta), "asked once");
        drop(release);
    }

    #[test]
    fn the_header_of_the_hub_is_taken_off() {
        let mut message = b"SEMU\x01\x01".to_vec();
        message.resize(HEADER, 0);
        message.extend([9, 9]);
        assert_eq!(unit(&message), (true, &[9u8, 9][..]));
        assert_eq!(unit(&[0, 0, 1, 0x65, 0]), (true, &[0, 0, 1, 0x65, 0][..]));
        assert_eq!(unit(&[0, 0, 1, 0x41, 0]), (false, &[0, 0, 1, 0x41, 0][..]));
    }
}
