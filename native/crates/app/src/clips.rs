//! What plays the videos and sounds of a conversation: the system's own player (`AVFoundation` on a
//! Mac, on Linux the `GStreamer` that is installed, opened when it is first used), and for a small
//! sound the system does not read the decoder this app has anyway. Only the app itself is given a
//! machine; a picture or a test has a made-up one, or none and then cards.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use rune::{
    AudioClip, AudioClipPlayer, AudioOutputState, El, MediaSource, Player, PlayerState, SurfaceFit,
    Waker,
};
use talia_native_client::raw_audio::BARS;
use talia_native_client::time::Millis;

#[cfg(target_os = "linux")]
pub mod first;
#[cfg(target_os = "linux")]
mod parts;

thread_local! {
    static TURNS: Cell<u64> = const { Cell::new(0) };
    static READY: Cell<Millis> = const { Cell::new(0) };
    static SHOWS: Cell<bool> = const { Cell::new(true) };
    static NEVER: Cell<bool> = const { Cell::new(false) };
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
}

/// Rune gives the decoder of a player that stands still back after three seconds.
const GIVEN_BACK: Millis = 4_000;

/// When a video that nobody has started may get ready after the last that did, in every pane and of
/// every server: there is one decoder for them at a time.
#[must_use]
pub fn next_ready() -> Millis {
    READY.with(Cell::get)
}

/// One gets ready now.
pub fn gets_ready(now: Millis) {
    READY.with(|next| next.set(now + GIVEN_BACK));
}

/// Whether what draws the window can draw a video by now. On Linux without a graphics chip that gets
/// ready only when there is one.
pub fn can_show(yes: bool) {
    SHOWS.with(|shows| shows.set(yes));
    if yes {
        NEVER.with(|never| never.set(false));
    }
}

/// Whether a video that is started now is seen, or nothing would ever draw it: then it is at least
/// heard, at once.
#[cfg(target_os = "linux")]
fn shows() -> bool {
    SHOWS.with(Cell::get) || NEVER.with(Cell::get)
}

/// One has waited for that as long as any would.
#[cfg(target_os = "linux")]
fn never_shows() {
    NEVER.with(|never| never.set(true));
}

/// How many pixels of the screen one point of the views takes.
pub fn scale(pixels: f32) {
    SCALE.with(|scale| scale.set(pixels));
}

/// Something begins to be heard. Whatever began before it is to be silent: each asks
/// [`is_heard`] with the number it got here, in every pane and of every server.
pub fn begin() -> u64 {
    TURNS.with(|turns| {
        turns.set(turns.get() + 1);
        turns.get()
    })
}

/// Nothing began after what got this number.
#[must_use]
pub fn is_heard(turn: u64) -> bool {
    TURNS.with(Cell::get) == turn
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing is known of it yet.
    Loading,
    /// Stands still.
    Ready,
    Playing,
    /// Played to its end.
    Ended,
    /// It cannot be played: it is not there, or not in a form this player reads.
    Failed,
}

/// One video or sound. It starts still; dropping it silences it.
pub trait Clip {
    /// It may be started soon. True when that brings something to draw.
    fn nears(&self) -> bool {
        false
    }
    /// True once when it has something to draw that nothing else it says tells of.
    fn brings(&self) -> bool {
        false
    }
    /// Starts, or goes on; from the beginning after its end.
    fn play(&self);
    fn pause(&self);
    /// Its file is another one than when it was made, so it cannot go on: a new one is to be made.
    fn changed(&self) -> bool {
        false
    }
    /// Goes to this second. `roughly` while a finger is on the bar: a picture near it, at once.
    fn seek(&self, seconds: f64, roughly: bool);
    fn set_rate(&self, rate: f32);
    fn set_muted(&self, muted: bool);
    fn state(&self) -> State;
    /// The second it is at.
    fn time(&self) -> f64;
    /// Its seconds, once known.
    fn length(&self) -> Option<f64>;
    /// Of a video, once known.
    fn size(&self) -> Option<(u32, u32)>;
    /// Whether it has sound, once known.
    fn has_sound(&self) -> Option<bool>;
    /// Draws the picture it is at into `place`.
    fn draw(&self, place: El) -> El;
}

/// How a video is made.
#[derive(Clone, Copy, Debug)]
pub struct Shows {
    /// The most points it takes, across and down.
    pub most: (f32, f32),
    /// The system's player reads the address itself, which goes for a file that is being written too.
    pub plain: bool,
}

pub trait Clips {
    /// A video at an address.
    fn video(&self, address: &str, shows: Shows, waker: Option<Waker>) -> Rc<dyn Clip>;
    /// A sound at an address.
    fn sound(&self, address: &str, waker: Option<Waker>) -> Rc<dyn Clip>;
    /// A sound that was read by [`Clips::read`]. None where nothing can be heard.
    fn read_sound(&self, sound: AudioClip, waker: Option<Waker>) -> Option<Rc<dyn Clip>>;
    /// Reads a sound's file beside the thread that draws, and wakes the app when it has.
    fn read(&self, bytes: Arc<[u8]>, waker: Option<Waker>) -> Receiver<Decoded> {
        read(bytes, waker)
    }
}

/// This machine's.
#[must_use]
pub fn machine() -> Rc<dyn Clips> {
    Rc::new(Machine)
}

struct Machine;

/// So many pixels of the screen are at most in so many points.
#[cfg(target_os = "linux")]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a few thousand pixels, and none for nonsense"
)]
fn pixels(points: (f32, f32)) -> (u32, u32) {
    let scale = SCALE.with(Cell::get);
    let pixels = |points: f32| (points * scale).ceil() as u32;
    (pixels(points.0), pixels(points.1))
}

impl Clips for Machine {
    fn video(&self, address: &str, shows: Shows, waker: Option<Waker>) -> Rc<dyn Clip> {
        #[cfg(target_os = "linux")]
        if !shows.plain
            && let Some(film) = first::Film::at(address, pixels(shows.most), waker.clone())
        {
            return Rc::new(film);
        }
        #[cfg(not(target_os = "linux"))]
        let _whole = shows;
        Rc::new(System::video(MediaSource::Url(address.to_owned()), waker))
    }

    fn sound(&self, address: &str, waker: Option<Waker>) -> Rc<dyn Clip> {
        let player = Player::audio(MediaSource::Url(address.to_owned()));
        if let Some(waker) = waker {
            player.set_waker(waker);
        }
        player.preload();
        Rc::new(System(player))
    }

    fn read_sound(&self, sound: AudioClip, waker: Option<Waker>) -> Option<Rc<dyn Clip>> {
        let length = sound.duration().as_secs_f64();
        let player = AudioClipPlayer::open(sound).ok()?;
        if let Some(waker) = waker {
            player.set_waker(waker);
        }
        Some(Rc::new(Read { player, length }))
    }
}

struct System(Player);

impl System {
    fn video(source: MediaSource, waker: Option<Waker>) -> Self {
        let player = Player::new(source);
        // Rune's are silent at first. This one starts only by a press.
        player.set_muted(false);
        if let Some(waker) = waker {
            player.set_waker(waker);
        }
        Self(player)
    }
}

impl Clip for System {
    fn play(&self) {
        self.0.play();
    }

    fn pause(&self) {
        self.0.pause();
    }

    fn seek(&self, seconds: f64, roughly: bool) {
        if roughly {
            self.0.seek_fast(seconds);
        } else {
            self.0.seek(seconds);
        }
    }

    fn set_rate(&self, rate: f32) {
        self.0.set_rate(rate);
    }

    fn set_muted(&self, muted: bool) {
        self.0.set_muted(muted);
    }

    fn state(&self) -> State {
        match self.0.state() {
            PlayerState::Ready => State::Ready,
            PlayerState::Playing => State::Playing,
            PlayerState::Ended => State::Ended,
            PlayerState::Failed(_) => State::Failed,
            _ => State::Loading,
        }
    }

    fn time(&self) -> f64 {
        self.0.time()
    }

    fn length(&self) -> Option<f64> {
        self.0.duration()
    }

    fn size(&self) -> Option<(u32, u32)> {
        self.0.natural_size()
    }

    fn has_sound(&self) -> Option<bool> {
        self.0.has_sound()
    }

    fn draw(&self, place: El) -> El {
        place.video(&self.0, SurfaceFit::Fit)
    }
}

/// A sound that is in memory, decoded.
struct Read {
    player: AudioClipPlayer,
    length: f64,
}

impl Clip for Read {
    fn play(&self) {
        if self.player.state() == AudioOutputState::Ended {
            self.player.seek(Duration::ZERO);
        }
        self.player.play();
    }

    fn pause(&self) {
        self.player.pause();
    }

    fn seek(&self, seconds: f64, _: bool) {
        let at = Duration::try_from_secs_f64(seconds.clamp(0.0, self.length));
        self.player.seek(at.unwrap_or_default());
    }

    fn set_rate(&self, rate: f32) {
        self.player.set_rate(rate);
    }

    fn set_muted(&self, muted: bool) {
        self.player.set_volume(if muted { 0.0 } else { 1.0 });
    }

    fn state(&self) -> State {
        match self.player.state() {
            AudioOutputState::Playing | AudioOutputState::Draining => State::Playing,
            AudioOutputState::Ended => State::Ended,
            AudioOutputState::DeviceLost(_) => State::Failed,
            _ => State::Ready,
        }
    }

    fn time(&self) -> f64 {
        self.player.position().duration().as_secs_f64()
    }

    fn length(&self) -> Option<f64> {
        Some(self.length)
    }

    fn size(&self) -> Option<(u32, u32)> {
        None
    }

    fn has_sound(&self) -> Option<bool> {
        Some(true)
    }

    fn draw(&self, place: El) -> El {
        place
    }
}

/// A sound's samples and the heights of its waveform's bars.
pub type Decoded = Option<(AudioClip, Vec<f32>)>;

fn read(bytes: Arc<[u8]>, waker: Option<Waker>) -> Receiver<Decoded> {
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let sound = AudioClip::decode(bytes.to_vec()).ok();
        let read = sound.map(|sound| {
            let bars = bars(sound.samples());
            (sound, bars)
        });
        // Nobody listens when its thread was left.
        if tell.send(read).is_ok()
            && let Some(waker) = waker
        {
            waker();
        }
    });
    told
}

/// How loud each of the [`BARS`] stretches is, from 0 to 1 for the loudest; as `raw_audio::peaks`
/// has them of a recording.
fn bars(samples: &[f32]) -> Vec<f32> {
    let count = samples.len();
    #[expect(clippy::cast_precision_loss, reason = "lengths of stretches")]
    let loud: Vec<f32> = (0..BARS)
        .map(|bar| {
            let stretch = &samples[bar * count / BARS..(bar + 1) * count / BARS];
            let sum: f32 = stretch.iter().map(|sample| sample * sample).sum();
            (sum / stretch.len().max(1) as f32).sqrt()
        })
        .collect();
    let most = loud.iter().copied().fold(f32::EPSILON, f32::max);
    loud.iter().map(|one| one / most).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use talia_native_client::raw_audio::wav;

    #[test]
    fn the_last_that_began_is_the_one_that_is_heard() {
        let first = begin();
        assert!(is_heard(first));
        let second = begin();
        assert!(!is_heard(first) && is_heard(second));
    }

    #[test]
    fn a_sound_is_read_with_its_waveform_and_what_is_none_is_not() {
        // Silence, then a tone.
        let samples: Vec<f32> = (0..16_000)
            .map(|at| match at {
                0..8_000 => 0.0,
                at if at % 2 == 0 => 0.5,
                _ => -0.5,
            })
            .collect();
        let (sound, bars) = { read(wav(&samples).into(), None).recv() }
            .expect("an answer")
            .expect("a sound");
        assert!((sound.duration().as_secs_f64() - 1.0).abs() < 0.01);
        assert_eq!(bars.len(), BARS);
        assert!(bars[0] < 0.01 && bars[BARS - 1] > 0.95, "{bars:?}");
        let none = read(b"no sound at all".as_slice().into(), None);
        assert!(none.recv().expect("an answer").is_none());
    }
}
