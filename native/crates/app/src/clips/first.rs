//! A video on Linux that nobody has started: its first picture, drawn as any other picture is.
//!
//! The system's player was made for it before. Where the processor draws the window that brought
//! Rune's renderer for a graphics chip with it, a second or two the first time. A picture needs
//! neither. The player follows ([`Clip::nears`]) once the app has been quiet for a moment, or when the
//! pointer or the keyboard comes to the video, and lies over the picture. Until that renderer is there
//! the processor goes on drawing the window, without what the player shows.
//!
//! The player has the file from where the picture had it ([`Parts`]): what was read is there, and of a
//! recording with its index at the end it does not read all, as it does from an address.
//!
//! Only for a file behind the address on this machine (`media_relay.rs`), which gives any part of it.
//! A video of the web, and one whose picture cannot be had so, has the player at once, as before.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rune::media::{FirstPicture, MediaStream, first_picture, gets_ready};
use rune::{El, MediaSource, NativeSurface, SurfaceFit, Waker, el};

use super::parts::{self, Parts, Wish};
use super::{Clip, State, System};

/// What the relay's addresses begin with.
const HERE: &str = "http://127.0.0.1:";

/// A picture that needs more of its file than this is left to the player.
const MOST: u64 = 64 * 1024 * 1024;

/// A video that was started waits this long for what draws it. Where nothing can, it is at least heard.
const LONGEST: Duration = Duration::from_secs(10);

/// When nothing of the file has come for so long and there is no picture either, the player is to
/// say what is wrong with it.
const STUCK: Duration = Duration::from_secs(15);

/// How often that is looked at.
const LOOKS: Duration = Duration::from_secs(1);

/// So many seconds a video begins.
const BEGINS: f64 = 5.0;

/// What was found of a video, and whether it is still wanted.
struct Look {
    wish: Arc<Wish>,
    /// None inside where there is no picture without a player.
    found: OnceLock<Option<Found>>,
}

/// How long nothing has come.
struct Silence {
    since: Instant,
    came: u64,
}

impl Silence {
    /// Whether that is too long by `now`, when `came` bytes have come in all.
    fn is_over(&mut self, now: Instant, came: u64) -> bool {
        if came != self.came {
            *self = Self { since: now, came };
        }
        now.saturating_duration_since(self.since) >= STUCK
    }
}

struct Found {
    picture: FirstPicture,
    parts: Arc<Parts>,
    /// The same, as the player reads it.
    stream: MediaStream,
}

pub(super) struct Film {
    address: String,
    waker: Option<Waker>,
    look: Arc<Look>,
    player: RefCell<Option<Rc<System>>>,
    /// Lies under the picture as long as there is no player, and never shows anything. What draws a
    /// video gets ready for it, beside the thread that draws: that takes longer than the player.
    glass: NativeSurface,
    /// Somebody has started it or gone to a place in it.
    started: Cell<bool>,
    /// When it was started before its picture was there or anything could draw it. It begins as soon
    /// as both are.
    begins: Cell<Option<Instant>>,
    /// Its player broke before that: the next is made only when it is started.
    waits: Cell<bool>,
    /// There is no picture, and its player was not drawn yet.
    steps_in: Cell<bool>,
    muted: Cell<bool>,
    rate: Cell<f32>,
}

impl Drop for Film {
    fn drop(&mut self) {
        self.look.wish.wanted.store(false, Ordering::Relaxed);
    }
}

impl Film {
    /// None for an address that is not the relay's.
    /// It is shown in at most so many pixels, across and down.
    pub(super) fn at(address: &str, most: (u32, u32), waker: Option<Waker>) -> Option<Self> {
        Self::decoded(address, most, waker, gets_ready)
    }

    /// `loads` gets the decoder for a file with this ending into memory. The first video of a start
    /// waits for that longer than for the picture itself, so it is done while the file is still on
    /// its way, beside it: not with the start, and never where there is no video.
    fn decoded(
        address: &str,
        most: (u32, u32),
        waker: Option<Waker>,
        loads: impl FnOnce(&str) + Send + 'static,
    ) -> Option<Self> {
        let (host, path) = address.strip_prefix("http://")?.split_once('/')?;
        if !address.starts_with(HERE) {
            return None;
        }
        let film = Self::new(address, waker.clone());
        let (host, path) = (host.to_owned(), format!("/{path}"));
        let wish = Arc::clone(&film.look.wish);
        let reads = move || {
            let ending = parts::ending(&path).to_owned();
            // Where it cannot begin, the picture loads it, as what it does not know.
            let _beside = std::thread::Builder::new()
                .name("video-decoder".into())
                .spawn(move || loads(&ending));
            let parts = Parts::open(host, path, Arc::clone(&wish)).ok()?;
            let parts = Arc::new(parts);
            let stream = MediaStream::new(Arc::<Parts>::clone(&parts));
            let goes_on = || {
                let is_wanted = wish.wanted.load(Ordering::Relaxed);
                is_wanted && !parts.broke() && parts.read_so_far() <= MOST
            };
            let source = MediaSource::Stream(stream.clone());
            let picture = first_picture(&source, most, &goes_on).ok()?;
            Some(Found {
                picture,
                parts,
                stream,
            })
        };
        film.look_for(reads, waker, LOOKS, Instant::now);
        Some(film)
    }

    /// Without a picture the player says what is wrong with the file: also when the decoder never
    /// comes back, for which another thread waits, as nothing ends one that hangs.
    fn look_for(
        &self,
        reads: impl FnOnce() -> Option<Found> + Send + 'static,
        waker: Option<Waker>,
        every: Duration,
        clock: impl Fn() -> Instant + Send + 'static,
    ) {
        let look = Arc::clone(&self.look);
        let (tell, told) = channel();
        let waits = move || {
            let begun = std::thread::Builder::new()
                .name("first-picture".into())
                .spawn(move || {
                    // Nobody listens once it has taken too long.
                    let _late = tell.send(reads());
                });
            let mut silence = Silence {
                since: clock(),
                came: 0,
            };
            let found = loop {
                match told.recv_timeout(every) {
                    Ok(found) => break found,
                    Err(RecvTimeoutError::Disconnected) => break None,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if !look.wish.wanted.load(Ordering::Relaxed) {
                    return;
                }
                let came = look.wish.came.load(Ordering::Relaxed);
                if silence.is_over(clock(), came) {
                    look.wish.wanted.store(false, Ordering::Relaxed);
                    break None;
                }
            };
            drop(begun);
            let _first = look.found.set(found);
            // Of a film that was dropped meanwhile, this is the last that holds it.
            if Arc::strong_count(&look) > 1
                && let Some(waker) = waker
            {
                waker();
            }
        };
        let begun = std::thread::Builder::new()
            .name("video-picture".into())
            .spawn(waits);
        if begun.is_err() {
            let _first = self.look.found.set(None);
        }
    }

    fn new(address: &str, waker: Option<Waker>) -> Self {
        Self {
            address: address.to_owned(),
            waker,
            look: Arc::new(Look {
                wish: Arc::default(),
                found: OnceLock::new(),
            }),
            player: RefCell::default(),
            glass: NativeSurface::new(),
            started: Cell::new(false),
            begins: Cell::new(None),
            waits: Cell::new(false),
            steps_in: Cell::new(false),
            muted: Cell::new(false),
            rate: Cell::new(1.0),
        }
    }

    fn found(&self) -> Option<&Found> {
        self.look.found.get()?.as_ref()
    }

    /// Its file was written anew since its picture was read, and somebody wants to see it. Until
    /// then the picture is as good as any that was there when the conversation was opened.
    fn is_another(&self) -> bool {
        self.started.get() && self.found().is_some_and(|found| found.parts.changed())
    }

    /// Asks beside this thread whether the file is still the one that is here. It plays meanwhile.
    fn look_again(&self) {
        let Some(found) = self.found() else { return };
        let (parts, waker) = (Arc::clone(&found.parts), self.waker.clone());
        let looks = move || {
            parts.look_again();
            if parts.changed()
                && let Some(waker) = waker
            {
                waker();
            }
        };
        // Without it a file that has another size or state is still seen when it is read on.
        drop(
            std::thread::Builder::new()
                .name("same-video".into())
                .spawn(looks),
        );
    }

    fn picture(&self) -> Option<&FirstPicture> {
        Some(&self.found()?.picture)
    }

    fn there(&self) -> Option<Rc<System>> {
        self.player.borrow().clone()
    }

    fn player(&self) -> Rc<System> {
        if let Some(player) = self.there() {
            return player;
        }
        let source = match self.found() {
            Some(found) => {
                found.parts.mend();
                MediaSource::Stream(found.stream.clone())
            }
            None => MediaSource::Url(self.address.clone()),
        };
        let player = Rc::new(System::video(source, self.waker.clone()));
        player.set_muted(self.muted.get());
        player.set_rate(self.rate.get());
        *self.player.borrow_mut() = Some(Rc::clone(&player));
        player
    }

    /// Whether one that was started so long ago is to play now: it would be heard before it is seen.
    fn may_begin(&self, waited: Duration) -> bool {
        self.look.found.get().is_some() && (super::shows() || waited >= LONGEST)
    }

    /// The player, where there is one or nothing goes without.
    fn made(&self) -> Option<Rc<System>> {
        if let Some(since) = self.begins.get()
            && self.may_begin(since.elapsed())
        {
            if !super::shows() {
                super::never_shows();
            }
            self.begins.set(None);
            self.player().play();
        }
        if matches!(self.look.found.get(), Some(None)) && self.there().is_none() {
            self.player();
            self.steps_in.set(true);
        }
        self.there()
    }

    /// What the player says, and that a part of the file did not come, which it does not say.
    fn said(&self, player: &System) -> State {
        match self.found() {
            Some(found) if found.parts.broke() => State::Failed,
            _ => player.state(),
        }
    }
}

impl Clip for Film {
    fn nears(&self) -> bool {
        let comes = self.picture().is_some() && !self.waits.get() && self.there().is_none();
        if comes {
            self.player().0.preload();
        }
        comes
    }

    fn brings(&self) -> bool {
        self.steps_in.take()
    }

    fn play(&self) {
        self.started.set(true);
        self.look.wish.started.store(true, Ordering::Relaxed);
        self.look_again();
        // Its picture is on its way, and comes sooner than a player that reads the file again.
        let comes = self.look.found.get().is_none() && self.there().is_none();
        if comes || !self.may_begin(Duration::ZERO) {
            self.begins.set(Some(Instant::now()));
            if !comes {
                self.player().0.preload();
            }
            return;
        }
        self.player().play();
    }

    fn pause(&self) {
        self.begins.set(None);
        if let Some(player) = self.there() {
            player.pause();
        }
    }

    fn seek(&self, seconds: f64, roughly: bool) {
        self.started.set(true);
        self.player().seek(seconds, roughly);
    }

    fn set_rate(&self, rate: f32) {
        self.rate.set(rate);
        if let Some(player) = self.there() {
            player.set_rate(rate);
        }
    }

    fn set_muted(&self, muted: bool) {
        self.muted.set(muted);
        if let Some(player) = self.there() {
            player.set_muted(muted);
        }
    }

    fn changed(&self) -> bool {
        self.is_another()
    }

    fn state(&self) -> State {
        if self.is_another() {
            return State::Loading;
        }
        match self.made().map(|player| self.said(&player)) {
            // Nobody has asked for more than the picture, and that is here.
            Some(State::Failed) if self.picture().is_some() && !self.started.get() => {
                self.waits.set(true);
                *self.player.borrow_mut() = None;
                State::Ready
            }
            Some(State::Failed) => State::Failed,
            // Started, and nothing of it is to be seen yet.
            _ if self.begins.get().is_some() => State::Loading,
            Some(state) => state,
            None if self.picture().is_some() => State::Ready,
            None => State::Loading,
        }
    }

    fn time(&self) -> f64 {
        self.there().map_or(0.0, |player| player.time())
    }

    fn length(&self) -> Option<f64> {
        let known = self.there().and_then(|player| player.length());
        known.or_else(|| self.picture()?.duration)
    }

    fn size(&self) -> Option<(u32, u32)> {
        let known = self.there().and_then(|player| player.size());
        known.or_else(|| Some(self.picture()?.size))
    }

    fn has_sound(&self) -> Option<bool> {
        let known = self.there().and_then(|player| player.has_sound());
        known.or_else(|| Some(self.picture()?.has_sound))
    }

    fn draw(&self, place: El) -> El {
        let whole = |key| el().key(key).absolute(0.0, 0.0).w_full().h_full();
        let made = self.made();
        self.steps_in.set(false);
        // It stays under the player while that begins: what draws a video may be ready later than the
        // video, and nothing is to be black until then. Later a video one can see through is alone.
        let first = made
            .as_ref()
            .and_then(|player| player.0.presented_time())
            .is_none_or(|at| at < BEGINS);
        let still = { self.picture() }
            .filter(|_| first)
            .map(|found| whole("first").pixels_fit(&found.pixels, SurfaceFit::Fit));
        let glass = (still.is_some() && made.is_none())
            .then(|| whole("glass").native_surface(&self.glass, SurfaceFit::Fit));
        place
            .children(glass)
            .children(still)
            .children(made.map(|player| player.draw(whole("video"))))
    }
}

/// The whole command line of the process that has `GStreamer` look through its plugins.
pub const LOOKS_FOR_PLAYERS: &str = "--player-worker";

/// That process. What was found is kept on the disk for every program of this user. It gives way to
/// whatever else wants the processor.
pub fn look_for_players() -> ExitCode {
    let _as_before = rustix::process::nice(19);
    if rune::media::has_players() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Where no program of this user has had `GStreamer` look through its plugins yet, that is done
/// once the start is over, or the first video waits for it. In a process of its own: who never opens
/// a video has nothing of it in memory. Once for each version of the app, also when it fails, and
/// when the app ends meanwhile it goes on alone.
pub(crate) fn prepare() {
    let looks = || {
        std::thread::sleep(Duration::from_secs(5));
        let is_told = std::env::var_os("GST_REGISTRY").is_some();
        let cache = std::env::var_os("XDG_CACHE_HOME").filter(|folder| !folder.is_empty());
        let cache = cache.map_or_else(|| crate::home().join(".cache"), Into::into);
        let version = crate::app::releases::built_as().unwrap_or("source");
        if is_told || is_listed(&cache) || !is_first(&cache, version) {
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

/// Whether this version has not done it yet. From now on it has.
fn is_first(cache: &Path, version: &str) -> bool {
    let folder = cache.join("talia-desktop");
    let told = folder.join("players");
    let done = std::fs::read_to_string(&told).is_ok_and(|by| by == version);
    // Where that cannot be written it would be done at every start.
    !done
        && std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(&told, version))
            .is_ok()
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

    /// A video whose picture is here. Nobody answers at its address.
    fn with_picture() -> Film {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        let parts = Arc::new(Parts::of_nothing());
        let found = Found {
            picture: FirstPicture {
                pixels: Pixels::from_rgba(2, 1, vec![255; 8]),
                size: (1280, 720),
                duration: Some(42.0),
                has_sound: false,
            },
            stream: MediaStream::new(Arc::<Parts>::clone(&parts)),
            parts,
        };
        assert!(film.look.found.set(Some(found)).is_ok());
        film
    }

    #[test]
    fn a_video_with_its_picture_is_ready_and_has_no_player_until_somebody_comes() {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        assert_eq!(film.state(), State::Loading);
        // Nothing is known yet: the picture goes first.
        assert!(!film.nears());
        film.set_muted(true);
        assert!(film.there().is_none());
        let film = with_picture();
        assert_eq!(film.state(), State::Ready);
        assert_eq!(film.length(), Some(42.0));
        assert_eq!(film.size(), Some((1280, 720)));
        assert_eq!(film.has_sound(), Some(false));
        film.pause();
        assert!(film.there().is_none());
        assert!(film.nears());
        assert!(film.there().is_some());
        assert!(!film.nears(), "one is enough");
        assert_eq!(film.length(), Some(42.0));
    }

    #[test]
    fn a_player_that_breaks_before_anybody_started_it_leaves_the_picture() {
        let film = with_picture();
        let breaks = || {
            let found = film.found().expect("a picture");
            let _gone = found.stream.read_at(0, &mut [0]);
        };
        assert!(film.nears());
        breaks();
        assert_eq!(film.state(), State::Ready);
        assert!(film.there().is_none());
        assert!(!film.nears(), "it is not tried on and on");
        film.play();
        assert!(film.there().is_some());
        breaks();
        assert_eq!(film.state(), State::Failed);
    }

    #[test]
    fn a_decoder_that_brings_nothing_is_given_up_after_a_while() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut silence = Silence {
            since: start,
            came: 0,
        };
        assert!(!silence.is_over(after(14), 0));
        // On a slow line something comes now and then.
        assert!(!silence.is_over(after(16), 4_096));
        assert!(!silence.is_over(after(30), 4_096));
        assert!(silence.is_over(after(31), 4_096));
    }

    #[test]
    fn a_decoder_that_ends_without_a_word_leaves_the_video_to_the_player() {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        let (woken, wakes) = channel();
        let waker: Waker = Arc::new(move || woken.send(()).expect("somebody waits"));
        let decodes = || panic!("as a decoder may");
        film.look_for(decodes, Some(waker), LOOKS, Instant::now);
        wakes.recv().expect("it is told");
        assert!(matches!(film.look.found.get(), Some(None)));
        let _said = film.state();
        assert!(film.there().is_some());
    }

    #[test]
    fn a_decoder_that_never_comes_back_leaves_the_video_to_the_player() {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        let (woken, wakes) = channel();
        let waker: Waker = Arc::new(move || woken.send(()).expect("somebody waits"));
        let (ends, hangs) = channel::<()>();
        let decodes = move || {
            let _until_the_test_is_over = hangs.recv();
            None
        };
        // Ten seconds pass between two looks.
        let looks = std::sync::atomic::AtomicU32::new(0);
        let start = Instant::now();
        let clock = move || start + looks.fetch_add(1, Ordering::Relaxed) * 10 * LOOKS;
        film.look_for(decodes, Some(waker), Duration::ZERO, clock);
        wakes.recv().expect("it is told");
        assert!(matches!(film.look.found.get(), Some(None)));
        assert!(!film.look.wish.wanted.load(Ordering::Relaxed));
        let _said = film.state();
        assert!(film.there().is_some());
        drop(ends);
    }

    #[test]
    fn a_video_whose_file_was_written_anew_says_so_once_somebody_starts_it() {
        let film = with_picture();
        film.found().expect("a picture").parts.is_another();
        assert!(!film.changed());
        assert_eq!(film.state(), State::Ready);
        film.play();
        assert!(film.changed());
        assert_eq!(film.state(), State::Loading);
    }

    #[test]
    fn where_nothing_can_draw_a_video_only_the_first_waits_for_it() {
        super::super::can_show(false);
        let film = with_picture();
        film.play();
        assert!(film.begins.get().is_some());
        film.begins.set(Instant::now().checked_sub(LONGEST));
        assert!(film.begins.get().is_some());
        let _said = film.state();
        assert!(film.begins.get().is_none(), "it is heard");
        film.pause();
        film.play();
        assert!(film.begins.get().is_none(), "at once");
        // Something can by now, and if that goes again it is waited for again.
        super::super::can_show(true);
        super::super::can_show(false);
        assert!(!with_picture().may_begin(Duration::ZERO));
        super::super::can_show(true);
    }

    #[test]
    fn started_before_its_picture_is_there_it_waits_for_that() {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        film.play();
        assert!(film.there().is_none());
        assert_eq!(film.state(), State::Loading);
        assert!(film.look.found.set(None).is_ok());
        let _said = film.state();
        assert!(film.there().is_some());
        assert!(film.begins.get().is_none());
        // Stopped again meanwhile, it does not begin.
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        film.play();
        film.pause();
        assert!(film.begins.get().is_none());
    }

    #[test]
    fn started_before_anything_can_draw_it_it_waits_and_says_so() {
        super::super::can_show(false);
        let film = with_picture();
        film.play();
        assert!(film.begins.get().is_some());
        assert!(film.there().is_some(), "its player gets ready meanwhile");
        assert_eq!(film.state(), State::Loading);
        assert!(!film.may_begin(Duration::from_secs(9)));
        assert!(film.may_begin(LONGEST), "where nothing can, it is heard");
        super::super::can_show(true);
        let _said = film.state();
        assert!(film.begins.get().is_none());
    }

    #[test]
    fn without_a_picture_the_player_is_there_at_once() {
        let film = Film::new("http://127.0.0.1:1/secret/file.mp4", None);
        assert!(!film.brings());
        assert!(film.look.found.set(None).is_ok());
        let _said = film.state();
        assert!(film.there().is_some());
        // A player reads nothing until it is drawn, and one that has said nothing yet changes nothing.
        assert!(film.brings(), "it is to be drawn");
        let _said = film.state();
        assert!(!film.brings(), "once");
        assert!(!with_picture().brings());
    }

    #[test]
    fn a_video_of_the_web_is_not_asked_for_in_parts() {
        assert!(Film::at("https://example.com/run.mp4", (480, 360), None).is_none());
        assert!(Film::at("http://example.com/run.mp4", (480, 360), None).is_none());
    }

    /// The server takes its time: nothing of the file is here when the decoder is loaded.
    #[test]
    fn the_decoder_is_loaded_while_the_file_is_on_its_way() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = server.local_addr().expect("its address").port();
        let (tell, told) = channel();
        let address = format!("http://127.0.0.1:{port}/secret/run.mp4");
        let loads = move |ending: &str| tell.send(ending.to_owned()).expect("somebody listens");
        let film = Film::decoded(&address, (480, 360), None, loads).expect("a film");
        let ending = told.recv_timeout(Duration::from_secs(20));
        assert_eq!(ending.as_deref(), Ok("mp4"));
        assert!(film.look.found.get().is_none());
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

    #[test]
    fn a_version_looks_for_plugins_once() {
        let cache = tempfile::tempdir().expect("a folder");
        assert!(is_first(cache.path(), "1"));
        assert!(!is_first(cache.path(), "1"));
        assert!(is_first(cache.path(), "2"));
        assert!(!is_first(&cache.path().join("talia-desktop/players"), "2"));
    }
}
