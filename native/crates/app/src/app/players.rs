//! The players of the videos and sounds a message or an answer has, where they stand
//! (`MediaVideoPlayer.tsx`, `AudioPreview.tsx`): what each is doing, and what is done with it.
//!
//! - None starts by itself, and one is heard at a time ([`crate::clips::begin`]), in all panes, with
//!   the voice messages and what is read aloud.
//! - A player belongs to its pane's thread and goes with it. One under the settings or another page
//!   is paused, and a video also while the window is not seen.
//! - Rows are drawn again when what a player shows has changed ([`Shelf::version`]). One that stands
//!   still changes nothing, and a video whose controls are hidden draws its pictures alone.
//! - The system's player is given an address on this machine and asks there for the parts it wants
//!   (`media_relay.rs`), which keeps them. Of one that was started it gets the rest ahead, until the
//!   player is gone. A small sound it cannot read is read whole by this app.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use rune::{WakeKey, Waker};
use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::media_relay::Played;
use talia_native_client::pictures::Media;
use talia_native_client::time::Millis;
use talia_native_client::{Action, Call, Refusal};

use super::right::Surface;
use super::tab_player::is_of_tab;
use super::viewer::{is_attached, kept};
use super::{Main, PaneId};
use crate::clips::{self, Clip, Clips, Decoded, Shows, State};
use crate::player_view;

pub(super) const WAKE: WakeKey = WakeKey::new(231);
/// How often the place of one that plays is read.
const EVERY: Millis = 100;
/// And of a video with nothing over it: it wakes the app itself when it ends.
const HIDDEN: Millis = 500;
/// How long the controls stay over a playing video once the pointer rests.
const REST: Millis = 2_500;
/// A sound up to this size is read whole for its waveform once it is seen.
const DRAWN: u64 = 2 * 1024 * 1024;
/// And up to this size when the system's player cannot read it.
const READ: u64 = 8 * 1024 * 1024;
/// One that breaks off is opened again at its place, but not sooner than this after it was opened:
/// its address may have run out or the server may have been away, or else the file is broken.
const AGAIN: Millis = 60_000;
/// The player of a video nobody has started gets ready once nothing has moved for this long.
const QUIET: Millis = 1_000;
/// What the button for the speed goes through.
const SPEEDS: [f32; 5] = [1.0, 1.25, 1.5, 2.0, 0.75];

/// Where a file is.
#[derive(Clone)]
enum Place {
    Web(String),
    /// The server's path for it.
    Path(String),
}

/// Why there is no player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// It could not be got.
    Gone,
    /// It is in no form that is played here.
    Unplayable,
}

/// What is drawn of a player.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    /// The play button has been pressed, and it is not at its end.
    pub playing: bool,
    /// Pressed, and nothing is known of it yet.
    pub loading: bool,
    /// The second it is at.
    pub at: f64,
    pub length: Option<f64>,
    /// Of its picture, once it is known.
    pub size: Option<(u32, u32)>,
    /// The shape of the room a video has where it stands, if it was known when that was first drawn.
    /// It stays that, whatever becomes known later: nothing under it moves.
    pub room: Option<(u32, u32)>,
    /// It has sound, as far as is known.
    pub sound: bool,
    pub muted: bool,
    pub rate: f32,
    /// A video's controls are to be seen.
    pub controls: bool,
    /// It has not been started yet.
    pub fresh: bool,
    /// It fills the window, and its place in the conversation is empty.
    pub full: bool,
    pub lost: Option<Lost>,
}

struct Held {
    media: Media,
    /// As in [`Face`].
    room: Option<(u32, u32)>,
    place: Option<Place>,
    clip: Option<Rc<dyn Clip>>,
    size: Option<u64>,
    /// Where the system's player gets a file of the server's.
    address: Option<String>,
    /// While this is there, the rest of a file that was started is got ahead.
    open: Arc<()>,
    /// When its clip was made, from the first look at it.
    opened: Option<Millis>,
    /// When its clip first stood there, ready to be started.
    stands: Option<Millis>,
    /// Its clip was told that it may be started soon.
    nears: bool,
    /// What it got from [`clips::begin`] when it was last started.
    turn: u64,
    /// Its file was another one once it was started, and it was opened again for that.
    anew: bool,
    /// And that was another one again: somebody is writing it.
    plain: bool,
    /// The person wants it to play.
    wanted: bool,
    fresh: bool,
    rate: f32,
    muted: bool,
    /// Where a finger holds the bar.
    dragged: Option<f64>,
    /// Where it was last, and where it goes on once it is open again.
    from: f64,
    /// Its length, from when it was first known.
    seconds: Option<f64>,
    full: bool,
    hovered: bool,
    focused: bool,
    moved: Millis,
    bars: Rc<Vec<f32>>,
    reading: Option<Receiver<Decoded>>,
    /// The system's player could not read it.
    by_hand: bool,
    lost: Option<Lost>,
    drawn: Face,
}

impl Held {
    fn new(media: Media, room: Option<(u32, u32)>) -> Self {
        Self {
            media,
            room,
            place: None,
            clip: None,
            size: None,
            address: None,
            open: Arc::default(),
            opened: None,
            stands: None,
            nears: false,
            turn: 0,
            anew: false,
            plain: false,
            wanted: false,
            fresh: true,
            rate: 1.0,
            muted: false,
            dragged: None,
            from: 0.0,
            seconds: None,
            full: false,
            hovered: false,
            focused: false,
            moved: 0,
            bars: Rc::default(),
            reading: None,
            by_hand: false,
            lost: None,
            drawn: Face::default(),
        }
    }

    /// A clip takes its place: at the same second, as loud and as fast, and playing if it did.
    fn put(&mut self, clip: Rc<dyn Clip>) {
        clip.set_muted(self.muted);
        clip.set_rate(self.rate);
        if self.from > 0.0 {
            clip.seek(self.from, false);
        }
        if self.wanted {
            clip.play();
        }
        self.clip = Some(clip);
        self.stands = None;
        self.nears = false;
        self.lost = None;
    }

    /// One that nobody has started may be soon. True when that brings something to draw.
    fn comes_near(&mut self) -> bool {
        let clip = self.clip.as_ref().filter(|_| self.fresh);
        let clip = clip.filter(|clip| clip.state() != State::Loading);
        self.nears |= clip.is_some();
        clip.is_some_and(|clip| clip.nears())
    }

    fn pause(&mut self) {
        self.wanted = false;
        if let Some(clip) = &self.clip {
            clip.pause();
        }
    }

    fn state(&self) -> State {
        (self.clip.as_ref()).map_or(State::Loading, |clip| clip.state())
    }

    /// Keeps what the clip says of itself: one that fails or is opened anew says nothing.
    fn note(&mut self) {
        let Some(clip) = &self.clip else { return };
        if !matches!(clip.state(), State::Loading | State::Failed) {
            self.from = clip.time();
            let length = clip.length();
            self.seconds = length
                .filter(|length| length.is_finite() && *length > 0.0)
                .or(self.seconds);
        }
    }

    fn at(&self) -> f64 {
        let most = self.seconds.unwrap_or(f64::MAX);
        self.dragged.unwrap_or(self.from).clamp(0.0, most)
    }

    /// As exact as is seen on the bar: a long one is not drawn ten times a second.
    fn shown_at(&self) -> f64 {
        if self.dragged.is_some() {
            return self.at();
        }
        let step = match self.seconds {
            Some(..30.0) => 0.1,
            Some(..75.0) => 0.25,
            Some(..150.0) => 0.5,
            _ => 1.0,
        };
        (self.at() / step).floor() * step
    }

    fn face(&self, now: Millis) -> Face {
        let state = self.state();
        let playing = self.wanted && state != State::Ended;
        let rests = now.saturating_sub(self.moved) >= REST;
        let looked = (self.hovered || self.focused) && !rests;
        // One that was never touched shows its picture, its length and the button to start it.
        let untouched = self.fresh && !self.full && self.shown_at() <= 0.0;
        let controls = (!playing && !untouched) || looked || self.dragged.is_some();
        let sound = self.clip.as_ref().and_then(|clip| clip.has_sound());
        Face {
            playing,
            loading: self.wanted && state == State::Loading,
            // Unseen, it is no reason to draw anything.
            at: if self.media == Media::Audio || controls {
                self.shown_at()
            } else {
                0.0
            },
            length: self.seconds,
            size: self.clip.as_ref().and_then(|clip| clip.size()),
            room: self.room,
            sound: sound != Some(false),
            muted: self.muted,
            rate: self.rate,
            controls,
            fresh: self.fresh,
            full: self.full,
            lost: self.lost,
        }
    }
}

/// The players of a pane, by what `seen` keeps their addresses under.
#[derive(Default)]
pub struct Shelf {
    held: HashMap<String, Held>,
    /// How the server is asked for each again.
    asks: HashMap<String, Call>,
    /// What the server said of the state of each file when it was asked for last.
    revisions: HashMap<String, String>,
    /// The rows that were on the screen when it was last looked for a video to get ready.
    rows: Range<usize>,
    /// Another number whenever something of a player is to be drawn anew.
    pub(crate) version: u64,
}

/// What a view has of one player.
#[derive(Clone)]
pub struct Shown {
    pub face: Face,
    /// The heights of a sound's waveform, from 0 to 1; none until it was read, or for a long one.
    pub bars: Rc<Vec<f32>>,
    clip: Option<Rc<dyn Clip>>,
}

impl Shown {
    /// Draws the picture it is at.
    #[must_use]
    pub fn draw(&self, place: rune::El) -> rune::El {
        match &self.clip {
            Some(clip) => clip.draw(place),
            None => place,
        }
    }
}

impl Shelf {
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Shown> {
        let held = self.held.get(key)?;
        Some(Shown {
            face: held.drawn.clone(),
            bars: Rc::clone(&held.bars),
            clip: held.clip.clone(),
        })
    }

    /// It could not be had or not be played: only its button and a new connection ask again.
    pub(super) fn is_lost(&self, key: &str) -> bool {
        self.held.get(key).is_some_and(|held| held.lost.is_some())
    }

    /// How the server is asked for its file.
    pub(super) fn asked(&self, key: &str) -> Option<&Call> {
        self.asks.get(key)
    }

    pub(super) fn revision(&self, key: &str) -> Option<&str> {
        self.revisions.get(key).map(String::as_str)
    }

    pub(super) fn keep_revision(&mut self, key: &str, answer: &Value) {
        match answer["fileRevision"].as_str() {
            Some(revision) => {
                (self.revisions).insert(key.to_owned(), revision.to_owned());
            }
            None => {
                self.revisions.remove(key);
            }
        }
    }

    pub(super) fn forget(&mut self, key: &str) {
        self.asks.remove(key);
        self.revisions.remove(key);
        if self.held.remove(key).is_some() {
            self.version += 1;
        }
    }

    pub(super) fn clear(&mut self) {
        if !self.held.is_empty() || !self.asks.is_empty() {
            self.held.clear();
            self.asks.clear();
            self.revisions.clear();
            self.version += 1;
        }
    }
}

/// What the players of a server share.
#[derive(Default)]
pub(super) struct Machine {
    clips: Option<Rc<dyn Clips>>,
    waker: Option<Waker>,
    /// The video that fills the window: its pane, its key and its name.
    full: Option<(PaneId, String, String)>,
    now: Millis,
    /// When something last moved: a conversation was scrolled, or a thread opened.
    moved: Millis,
    /// A page lay over the panes when it was last looked.
    covered: bool,
}

impl Main {
    /// With `None` a video and a sound are cards that open another program.
    pub fn set_clips(&mut self, clips: Option<Rc<dyn Clips>>, waker: Option<Waker>) {
        self.players.clips = clips;
        self.players.waker = waker;
    }

    /// Moves when a player of this pane has something new to show.
    #[must_use]
    pub(crate) fn players_version(&self) -> u64 {
        self.seen.players.version
    }

    #[must_use]
    pub fn plays_media(&self) -> bool {
        self.players.clips.is_some()
    }

    /// What a view has of a player, and also of one whose file is asked for only once its row was laid
    /// out: its room is there from the first picture. None where nothing plays.
    #[must_use]
    pub(crate) fn player(&self, key: &str, media: Media) -> Option<Shown> {
        let coming = || {
            self.plays_media().then(|| Shown {
                face: Held::new(media, self.shape_of(key)).face(0),
                bars: Rc::default(),
                clip: None,
            })
        };
        self.seen.players.get(key).or_else(coming)
    }

    /// The file's address is asked for with `call`, now and once it has run out.
    pub(super) fn player_asked(&mut self, key: &str, media: Media, call: &Call) {
        if self.plays_media() {
            let room = self.shape_of(key);
            let shelf = &mut self.seen.players;
            shelf.asks.insert(key.to_owned(), call.clone());
            let held = shelf.held.entry(key.to_owned());
            let held = held.or_insert_with(|| Held::new(media, room));
            held.lost = None;
            self.players_changed();
        }
    }

    /// It is known where the file is: its player is opened.
    pub(super) fn player_at_path(&mut self, key: &str, path: &str) {
        if self.seen.players.held.contains_key(key) {
            self.place_player(key, Place::Path(path.to_owned()));
        }
    }

    pub(super) fn player_at_address(&mut self, key: &str, media: Media, address: &str) {
        if self.plays_media() {
            let room = self.shape_of(key);
            let held = self.seen.players.held.entry(key.to_owned());
            held.or_insert_with(|| Held::new(media, room));
            self.place_player(key, Place::Web(address.to_owned()));
        }
    }

    fn place_player(&mut self, key: &str, place: Place) {
        let Some(held) = self.seen.players.held.get_mut(key) else {
            return;
        };
        held.place = Some(place.clone());
        held.lost = None;
        match place {
            Place::Web(address) => self.open_player(key, &address),
            Place::Path(path) => {
                let key = key.to_owned();
                let of = self.shelf_of();
                let asked = self.seen.players.asks.get(&key);
                let resource = asked.map(|call| call.payload["resource"].clone());
                self.get_file(
                    Source::Played {
                        path,
                        of: resource.unwrap_or_default(),
                    },
                    |_| None,
                    move |main, file| {
                        // Another thread is open now, which may name a file of its own so.
                        if main.shelf_of() != of {
                            return;
                        }
                        let played = file.ok().and_then(|file| Played::read(&file.bytes));
                        let Some(played) = played else {
                            return main.lose_player(&key, Lost::Gone);
                        };
                        if let Some(held) = main.seen.players.held.get_mut(&key) {
                            held.size = played.size;
                            held.address = Some(played.address.clone());
                        }
                        main.open_player(&key, &played.address);
                        main.want_bars(&key);
                    },
                );
            }
        }
        self.players_changed();
    }

    fn open_player(&mut self, key: &str, address: &str) {
        let waker = self.players.waker.clone();
        let Some(clips) = self.players.clips.clone() else {
            return;
        };
        let Some(held) = self.seen.players.held.get_mut(key) else {
            return;
        };
        held.opened = None;
        held.put(match held.media {
            Media::Audio => clips.sound(address, waker),
            _ => {
                let in_tab = is_of_tab(key);
                let shows = Shows {
                    most: if in_tab {
                        player_view::TAB
                    } else {
                        player_view::VIDEO
                    },
                    plain: held.plain,
                };
                clips.video(address, shows, waker)
            }
        });
        self.players_changed();
        self.play_on(key);
    }

    /// The server gives no address for it. Said also where nothing plays: there a card stands for
    /// it that would open another program.
    pub(super) fn refuse_player(&mut self, key: &str, media: Media, call: Call) {
        let room = self.shape_of(key);
        let shelf = &mut self.seen.players;
        shelf.asks.insert(key.to_owned(), call);
        let held = shelf.held.entry(key.to_owned());
        held.or_insert_with(|| Held::new(media, room));
        self.lose_player(key, Lost::Gone);
    }

    /// The server is there again: those it could not be asked for are.
    pub(super) fn players_reconnected(&mut self) {
        let held = self.seen.players.held.iter();
        let gone = held.filter(|(_, held)| held.lost == Some(Lost::Gone));
        let gone: Vec<String> = gone.map(|(key, _)| key.clone()).collect();
        for key in gone {
            self.reopen_player(&key);
        }
    }

    /// The file could not be had, or not be read.
    pub(crate) fn lose_player(&mut self, key: &str, lost: Lost) {
        let Some(held) = self.seen.players.held.get_mut(key) else {
            return;
        };
        held.wanted = false;
        // Nor is the rest of it got.
        held.open = Arc::default();
        held.clip = None;
        held.lost = Some(lost);
        self.players_changed();
    }

    /// "Retry" on the card of a lost one, or by itself after it broke off.
    pub fn reopen_player(&mut self, key: &str) {
        let plays = self.plays_media();
        let shelf = &mut self.seen.players;
        let Some(held) = shelf.held.get_mut(key) else {
            return;
        };
        held.clip = None;
        held.lost = None;
        held.by_hand = false;
        let place = held.place.clone();
        if let Some(call) = shelf.asks.get(key).cloned() {
            let media = held.media;
            if !plays {
                shelf.held.remove(key);
            }
            self.play_from(key.to_owned(), media, call);
        } else if let Some(place) = place {
            self.place_player(key, place);
        }
        self.players_changed();
    }

    /// A small sound is got whole, for its waveform.
    fn want_bars(&mut self, key: &str) {
        let Some(held) = self.seen.players.held.get(key) else {
            return;
        };
        let small = held.size.is_some_and(|size| size <= DRAWN);
        if held.media == Media::Audio && small && held.bars.is_empty() {
            self.read_player(key);
        }
    }

    fn read_player(&mut self, key: &str) {
        let held = self.seen.players.held.get(key);
        let Some(Place::Path(path)) = held.and_then(|held| held.place.clone()) else {
            return;
        };
        let key = key.to_owned();
        let of = self.shelf_of();
        self.get_file(
            Source::Path(path),
            |_| None,
            move |main, file| {
                if main.shelf_of() != of {
                    return;
                }
                let waker = main.players.waker.clone();
                let clips = main.players.clips.clone();
                let Some(held) = main.seen.players.held.get_mut(&key) else {
                    return;
                };
                match file {
                    Ok(file) => held.reading = clips.map(|clips| clips.read(file.bytes, waker)),
                    Err(Refusal { .. }) if held.by_hand => main.lose_player(&key, Lost::Gone),
                    Err(_) => {}
                }
            },
        );
    }

    fn players_changed(&mut self) {
        let now = self.players.now;
        let shelf = &mut self.seen.players;
        let mut sizes = Vec::new();
        for (key, held) in &mut shelf.held {
            held.note();
            let face = held.face(now);
            sizes.extend(face.size.map(|size| (key.clone(), size)));
            held.drawn = face;
        }
        shelf.version += 1;
        for (key, size) in sizes {
            self.learn_shape(&key, size);
        }
        if let Some(waker) = &self.players.waker {
            waker();
        }
    }

    fn with_player(&mut self, key: &str, act: impl FnOnce(&mut Held)) {
        if let Some(held) = self.seen.players.held.get_mut(key) {
            act(held);
            self.players_changed();
        }
    }

    /// The second it is at, also where nobody sees it.
    pub(super) fn player_at(&self, key: &str) -> f64 {
        self.seen.players.held.get(key).map_or(0.0, Held::at)
    }

    /// Play and pause.
    pub fn press_player(&mut self, key: &str) {
        self.with_player(key, |held| {
            if held.drawn.playing {
                return held.pause();
            }
            held.wanted = true;
            held.fresh = false;
            held.turn = clips::begin();
            held.anew = false;
            held.plain = false;
            if let Some(clip) = &held.clip {
                clip.play();
            }
        });
        self.play_on(key);
    }

    /// Has the rest of one that was started got ahead, as long as it is there.
    fn play_on(&mut self, key: &str) {
        let held = self.seen.players.held.get(key);
        if let Some(held) = held.filter(|held| held.wanted)
            && let Some(address) = held.address.clone()
        {
            let open = Arc::downgrade(&held.open);
            self.act(Action::PlayOn { address, open });
        }
    }

    pub(super) fn pause_player(&mut self, key: &str) {
        self.with_player(key, Held::pause);
    }

    /// The bar was pressed: `roughly` while it is held.
    pub fn drag_player(&mut self, key: &str, seconds: f64, held_down: bool) {
        self.with_player(key, |held| {
            // At its end it stands still, and does so where it is moved to.
            if held.state() == State::Ended {
                held.wanted = false;
            }
            held.dragged = held_down.then_some(seconds);
            held.from = seconds;
            if let Some(clip) = &held.clip {
                clip.seek(seconds, held_down);
            }
        });
    }

    pub fn move_player(&mut self, key: &str, by: f64) {
        if let Some(held) = self.seen.players.held.get(key) {
            let to = (held.at() + by).clamp(0.0, held.seconds.unwrap_or(f64::MAX));
            self.drag_player(key, to, false);
        }
    }

    pub fn mute_player(&mut self, key: &str) {
        self.with_player(key, |held| {
            held.muted = !held.muted;
            if let Some(clip) = &held.clip {
                clip.set_muted(held.muted);
            }
        });
    }

    pub fn change_player_speed(&mut self, key: &str) {
        self.with_player(key, |held| {
            let at = SPEEDS.iter().position(|speed| *speed == held.rate);
            held.rate = SPEEDS[at.map_or(0, |at| (at + 1) % SPEEDS.len())];
            if let Some(clip) = &held.clip {
                clip.set_rate(held.rate);
            }
        });
    }

    /// The pointer is over a video or moved over it, or a key was pressed there (`over` none).
    /// True when there is something to draw for it, as when its controls come.
    pub(crate) fn stir_player(&mut self, key: &str, over: Option<bool>, now: Millis) -> bool {
        self.players.now = now;
        let Some(held) = self.seen.players.held.get_mut(key) else {
            return false;
        };
        let brings = over != Some(false) && held.comes_near();
        held.hovered = over.unwrap_or(held.hovered);
        held.moved = now;
        let comes = brings || held.face(now).controls != held.drawn.controls;
        if comes {
            self.players_changed();
        }
        comes
    }

    /// The keyboard came to one of its controls, or left them.
    pub(crate) fn focus_player(&mut self, key: &str, on: bool, now: Millis) {
        if let Some(held) = self.seen.players.held.get_mut(key) {
            held.focused = on;
        }
        // The button to start it is gone once it was pressed: that is no reason for the others to come.
        if on {
            self.stir_player(key, None, now);
        }
    }

    /// The video that fills the window, and its name.
    #[must_use]
    pub fn full_player(&self) -> Option<(PaneId, &str, &str)> {
        let (pane, key, name) = self.players.full.as_ref()?;
        Some((*pane, key, name))
    }

    /// "Full window", and back.
    pub fn fill_with_player(&mut self, key: &str, name: &str) {
        let fills = self.players.full.is_none();
        self.close_full_player();
        if fills {
            self.players.full = Some((self.pane(), key.to_owned(), name.to_owned()));
            self.with_player(key, |held| held.full = true);
        }
    }

    pub fn close_full_player(&mut self) {
        if let Some((pane, key, _)) = self.players.full.take() {
            self.in_pane(pane, |main| {
                main.with_player(&key, |held| held.full = false)
            });
        }
    }

    /// The server is put aside, or something lies over its panes.
    pub(crate) fn pause_players(&mut self, videos_only: bool) {
        self.every_pane(|main| {
            let mut paused = false;
            for held in main.seen.players.held.values_mut() {
                if held.wanted && (!videos_only || held.media == Media::Video) {
                    held.pause();
                    paused = true;
                }
            }
            if paused {
                main.players_changed();
            }
        });
    }

    /// Reads what the players of this pane have come to. True when something is to be drawn, and
    /// when it is to be looked at again.
    pub(super) fn tick_players(&mut self, now: Millis) -> (bool, Option<Millis>) {
        self.players.now = now;
        if self.seen.players.held.is_empty() {
            return (false, None);
        }
        let left = self.own_thread().is_none();
        // A side chat has the players of its own words, the tab of a video or a sound has the one of
        // that, and the changes in place of the conversation have none.
        let aside = match self.surface() {
            None => None,
            Some(Surface::Side(side)) => Some(Some(kept(Some(side), ""))),
            Some(_) => Some(None),
        };
        let own_tab = self.tab_player();
        let own_tab = own_tab.filter(|key| !self.tree_hides_player(key));
        let gone = |key: &str| match &aside {
            _ if is_of_tab(key) => own_tab.as_deref() != Some(key),
            None => left,
            Some(None) => true,
            Some(Some(own)) => left || !(key.starts_with(own) || is_attached(key)),
        };
        let clips = self.players.clips.clone();
        let waker = self.players.waker.clone();
        let mut failed = Vec::new();
        let mut others = Vec::new();
        let mut sizes = Vec::new();
        let mut changed = false;
        let mut due = None;
        for (key, held) in &mut self.seen.players.held {
            match held.reading.as_ref().map(Receiver::try_recv) {
                None | Some(Err(TryRecvError::Empty)) => {}
                Some(read) => {
                    held.reading = None;
                    changed = true;
                    let mut sound = None;
                    if let Ok(Some((read, bars))) = read {
                        held.bars = Rc::new(bars);
                        sound = Some(read);
                    }
                    if held.by_hand {
                        let clips = clips.as_ref();
                        let clip = sound.and_then(|sound| clips?.read_sound(sound, waker.clone()));
                        match clip {
                            Some(clip) => held.put(clip),
                            None => failed.push((key.clone(), false)),
                        }
                    }
                }
            }
            // Another thread was opened, and is not here yet.
            if held.wanted && (gone(key) || !clips::is_heard(held.turn)) {
                held.pause();
            }
            held.note();
            changed |= held.clip.as_ref().is_some_and(|clip| clip.brings());
            let opened = *held.opened.get_or_insert(now);
            let old = now >= opened + AGAIN;
            if held.clip.as_ref().is_some_and(|clip| clip.changed()) {
                others.push(key.clone());
            } else if held.state() == State::Failed {
                failed.push((key.clone(), old));
            }
            if held.stands.is_none() && held.state() == State::Ready {
                held.stands = Some(now);
            }
            let face = held.face(now);
            if face.playing {
                let unseen = held.media == Media::Video && !face.controls && !face.loading;
                let next = now + if unseen { HIDDEN } else { EVERY };
                due = Some(due.map_or(next, |due: Millis| due.min(next)));
            }
            if held.drawn != face {
                sizes.extend(face.size.map(|size| (key.clone(), size)));
                held.drawn = face;
                changed = true;
            }
        }
        for (key, size) in sizes {
            self.learn_shape(&key, size);
        }
        for (key, old) in failed {
            self.player_failed(&key, old);
            changed = true;
        }
        for key in others {
            self.player_is_another(&key);
            changed = true;
        }
        if changed {
            self.seen.players.version += 1;
        }
        (changed, due)
    }

    /// A conversation moves under somebody's hand.
    pub(crate) fn players_wait(&mut self, now: Millis) {
        self.players.moved = now;
    }

    /// Has the player of one video in sight get ready, in all panes, once nothing has moved for a
    /// moment: a press on play is to find it there. Only one, and none while something plays. True
    /// when something is to be drawn, and when it is to be looked at again.
    pub(super) fn tick_next_player(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let mut next: Option<(PaneId, String, Millis)> = None;
        let covered = self.settings_page().is_some() || self.covers_panes();
        let uncovers = std::mem::replace(&mut self.players.covered, covered) && !covered;
        let mut taken = covered;
        let mut moved = if uncovers { now } else { self.players.moved };
        self.every_pane(|main| {
            let rows = main.navigate.seen.clone();
            if main.is_veiled() || main.seen.players.rows != rows {
                moved = now;
            }
            main.seen.players.rows = rows;
            for (key, held) in &main.seen.players.held {
                taken |= held.wanted;
                if held.media != Media::Video || !held.fresh || !main.seen.sees(key) {
                    continue;
                }
                taken |= held.nears;
                if let Some(stands) = held.stands
                    && next.as_ref().is_none_or(|(_, other, _)| key < other)
                {
                    next = Some((main.pane(), key.clone(), stands));
                }
            }
        });
        self.players.moved = moved;
        let Some((pane, key, stands)) = next.filter(|_| !taken) else {
            return (false, None);
        };
        let due = (moved.max(stands) + QUIET).max(clips::next_ready());
        if now < due {
            return (false, Some(due));
        }
        clips::gets_ready(now);
        let mut brings = false;
        self.in_pane(pane, |main| {
            let shelf = &mut main.seen.players;
            if let Some(held) = shelf.held.get_mut(&key) {
                brings = held.comes_near();
            }
            shelf.version += u64::from(brings);
        });
        (brings, None)
    }

    /// The file was written anew since the picture of a video was read, and somebody started that: it
    /// begins with the new one. Where that is another one again, somebody is writing it, and the
    /// player reads what is there.
    fn player_is_another(&mut self, key: &str) {
        if let Some(held) = self.seen.players.held.get_mut(key) {
            held.plain = std::mem::replace(&mut held.anew, true);
            held.from = 0.0;
            held.seconds = None;
            self.reopen_player(key);
        }
    }

    fn player_failed(&mut self, key: &str, old: bool) {
        let asked = self.seen.players.asks.contains_key(key);
        let Some(held) = self.seen.players.held.get_mut(key) else {
            return;
        };
        let small = held.size.is_some_and(|size| size <= READ);
        let served = matches!(held.place, Some(Place::Path(_)));
        // It could be read before: its address ran out, or the server was away.
        if held.seconds.is_some() && asked && !held.by_hand && old {
            self.reopen_player(key);
        } else if held.media == Media::Audio && served && small && !held.by_hand {
            held.clip = None;
            held.by_hand = true;
            self.read_player(key);
        } else {
            self.lose_player(key, Lost::Unplayable);
        }
    }

    /// The full window goes when its video is gone or something else is opened over the panes.
    pub(super) fn tick_full_player(&mut self) -> bool {
        let covered = self.settings_page().is_some() || self.covers_panes();
        if covered {
            self.pause_players(false);
        }
        let Some((pane, key, _)) = &self.players.full else {
            return false;
        };
        let there = self.with_pane(*pane, |main| {
            let held = main.seen.players.held.get(key);
            held.is_some_and(|held| held.lost.is_none())
        });
        let goes = covered || there != Some(true);
        if goes {
            self.close_full_player();
        }
        goes
    }
}
