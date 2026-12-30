//! A video on Linux that nobody has started: its first picture, drawn as any other picture is.
//!
//! The system's player was made for it before. Where the processor draws the window that brought
//! Rune's renderer for a graphics chip with it, a second or two the first time, and of a small
//! recording with its index at the end the player reads the whole file. A picture needs neither. The
//! player is made when the pointer or the keyboard comes to the video, or it is started
//! ([`Clip::nears`]); a Mac makes its player at the press, too.
//!
//! Only for a file behind the address on this machine (`media_relay.rs`), which gives any part of it.
//! A video of the web, and one whose picture cannot be had so, has the player at once, as before.

use std::cell::{Cell, OnceCell};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rune::media::{FirstPicture, MediaStream, first_picture};
use rune::{El, MediaSource, SurfaceFit, Waker, el};

use super::parts::Parts;
use super::{Clip, State, System};

/// What the relay's addresses begin with.
const HERE: &str = "http://127.0.0.1:";

/// What was found of a video, and whether it is still wanted.
struct Look {
    wanted: Arc<AtomicBool>,
    /// None inside where there is no picture without a player.
    found: OnceLock<Option<FirstPicture>>,
}

pub(super) struct Film {
    address: String,
    waker: Option<Waker>,
    look: Arc<Look>,
    player: OnceCell<System>,
    muted: Cell<bool>,
    rate: Cell<f32>,
}

impl Drop for Film {
    fn drop(&mut self) {
        self.look.wanted.store(false, Ordering::Relaxed);
    }
}

impl Film {
    /// None for an address that is not the relay's.
    pub(super) fn at(address: &str, waker: Option<Waker>) -> Option<Self> {
        let (host, path) = address.strip_prefix("http://")?.split_once('/')?;
        if !address.starts_with(HERE) {
            return None;
        }
        let film = Self::new(address, waker.clone());
        let (host, path) = (host.to_owned(), format!("/{path}"));
        let look = Arc::clone(&film.look);
        let looks = move || {
            let wanted = || look.wanted.load(Ordering::Relaxed);
            let found = Parts::open(host, path, Arc::clone(&look.wanted))
                .map_err(|error| error.to_string())
                .and_then(|parts| {
                    let stream = MediaStream::new(Arc::new(parts));
                    first_picture(&MediaSource::Stream(stream), &wanted)
                });
            // Without one the player says what is wrong with the file.
            let _first = look.found.set(found.ok());
            if wanted()
                && let Some(waker) = waker
            {
                waker();
            }
        };
        let begun = std::thread::Builder::new()
            .name("first-picture".into())
            .spawn(looks);
        if begun.is_err() {
            let _first = film.look.found.set(None);
        }
        Some(film)
    }

    fn new(address: &str, waker: Option<Waker>) -> Self {
        Self {
            address: address.to_owned(),
            waker,
            look: Arc::new(Look {
                wanted: Arc::new(AtomicBool::new(true)),
                found: OnceLock::new(),
            }),
            player: OnceCell::new(),
            muted: Cell::new(false),
            rate: Cell::new(1.0),
        }
    }

    fn picture(&self) -> Option<&FirstPicture> {
        self.look.found.get()?.as_ref()
    }

    fn player(&self) -> &System {
        self.player.get_or_init(|| {
            let player = System::video(&self.address, self.waker.clone());
            player.set_muted(self.muted.get());
            player.set_rate(self.rate.get());
            player
        })
    }

    /// The player, where there is one or nothing goes without.
    fn made(&self) -> Option<&System> {
        if matches!(self.look.found.get(), Some(None)) {
            return Some(self.player());
        }
        self.player.get()
    }
}

impl Clip for Film {
    fn nears(&self) {
        if self.picture().is_some() && self.player.get().is_none() {
            self.player().0.preload();
        }
    }

    fn play(&self) {
        self.player().play();
    }

    fn pause(&self) {
        if let Some(player) = self.player.get() {
            player.pause();
        }
    }

    fn seek(&self, seconds: f64, roughly: bool) {
        self.player().seek(seconds, roughly);
    }

    fn set_rate(&self, rate: f32) {
        self.rate.set(rate);
        if let Some(player) = self.player.get() {
            player.set_rate(rate);
        }
    }

    fn set_muted(&self, muted: bool) {
        self.muted.set(muted);
        if let Some(player) = self.player.get() {
            player.set_muted(muted);
        }
    }

    fn state(&self) -> State {
        match self.made() {
            Some(player) => player.state(),
            None if self.picture().is_some() => State::Ready,
            None => State::Loading,
        }
    }

    fn time(&self) -> f64 {
        self.player.get().map_or(0.0, Clip::time)
    }

    fn length(&self) -> Option<f64> {
        let known = self.player.get().and_then(Clip::length);
        known.or_else(|| self.picture()?.duration)
    }

    fn size(&self) -> Option<(u32, u32)> {
        let known = self.player.get().and_then(Clip::size);
        known.or_else(|| Some(self.picture()?.size))
    }

    fn has_sound(&self) -> Option<bool> {
        let known = self.player.get().and_then(Clip::has_sound);
        known.or_else(|| Some(self.picture()?.has_sound))
    }

    fn draw(&self, place: El) -> El {
        let whole = |key| el().key(key).absolute(0.0, 0.0).w_full().h_full();
        let made = self.made();
        // It stays under the player until that has moved on from its own first picture.
        let first = made
            .and_then(|player| player.0.presented_time())
            .is_none_or(|at| at <= 0.0);
        let still = { self.picture() }
            .filter(|_| first)
            .map(|found| whole("first").pixels_fit(&found.pixels, SurfaceFit::Fit));
        place
            .children(still)
            .children(made.map(|player| player.draw(whole("video"))))
    }
}

/// The whole command line of the process that has `GStreamer` look through its plugins.
pub const LOOKS_FOR_PLAYERS: &str = "--player-worker";

/// That process. What was found is kept on the disk for every program of this user.
#[must_use]
pub fn look_for_players() -> ExitCode {
    if rune::media::has_players() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Where no program of this user has had `GStreamer` look through its plugins yet, that is done
/// once the start is over, or the first video waits for it. In a process of its own: who never opens
/// a video has nothing of it in memory.
pub(crate) fn prepare() {
    let looks = || {
        std::thread::sleep(Duration::from_secs(5));
        let is_told = std::env::var_os("GST_REGISTRY").is_some();
        let cache = std::env::var_os("XDG_CACHE_HOME").filter(|folder| !folder.is_empty());
        let cache = cache.map_or_else(|| crate::home().join(".cache"), Into::into);
        if is_told || is_listed(&cache) {
            return;
        }
        if let Ok(program) = std::env::current_exe() {
            // Without it the first video does it.
            let _ended = Command::new(program)
                .arg(LOOKS_FOR_PLAYERS)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    };
    let name = "players".to_owned();
    drop(std::thread::Builder::new().name(name).spawn(looks));
}

/// Whether `GStreamer` has its list of plugins there (`registry.x86_64.bin`).
fn is_listed(cache: &Path) -> bool {
    let files = std::fs::read_dir(cache.join("gstreamer-1.0"));
    files.is_ok_and(|mut files| {
        files.any(|file| {
            file.is_ok_and(|file| {
                let name = file.file_name();
                let name = name.to_string_lossy();
                name.starts_with("registry.") && name.ends_with(".bin")
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use rune::Pixels;

    use super::*;

    #[test]
    fn a_video_with_its_picture_is_ready_and_has_no_player_until_somebody_comes() {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        assert_eq!(film.state(), State::Loading);
        // Nothing is known yet: the picture goes first.
        film.nears();
        film.set_muted(true);
        assert!(film.player.get().is_none());
        let found = FirstPicture {
            pixels: Pixels::from_rgba(2, 1, vec![255; 8]),
            size: (1280, 720),
            duration: Some(42.0),
            has_sound: false,
        };
        assert!(film.look.found.set(Some(found)).is_ok());
        assert_eq!(film.state(), State::Ready);
        assert_eq!(film.length(), Some(42.0));
        assert_eq!(film.size(), Some((1280, 720)));
        assert_eq!(film.has_sound(), Some(false));
        film.pause();
        assert!(film.player.get().is_none());
        film.nears();
        assert!(film.player.get().is_some());
        assert_eq!(film.length(), Some(42.0));
    }

    #[test]
    fn without_a_picture_the_player_is_there_at_once() {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        assert!(film.look.found.set(None).is_ok());
        let _said = film.state();
        assert!(film.player.get().is_some());
    }

    #[test]
    fn a_video_of_the_web_is_not_asked_for_in_parts() {
        assert!(Film::at("https://example.com/run.mp4", None).is_none());
        assert!(Film::at("http://example.com/run.mp4", None).is_none());
    }

    #[test]
    fn a_list_of_plugins_is_known_by_its_name() {
        let cache = tempfile::tempdir().expect("a folder");
        assert!(!is_listed(cache.path()));
        let folder = cache.path().join("gstreamer-1.0");
        std::fs::create_dir(&folder).expect("a folder");
        assert!(!is_listed(cache.path()));
        std::fs::write(folder.join("registry.x86_64.bin"), "").expect("a file");
        assert!(is_listed(cache.path()));
    }
}
