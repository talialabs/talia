//! The pages an agent showed, drawn on this computer (`crate::page`): which are open, what of them is
//! painted, and what a person does to them.
//!
//! One worker draws all pages of a server. A page that brought it down twice is not opened again
//! until the person asks for that. No browser is started for one, here or on the server.
//!
//! A page is a column of strips ([`STRIP`] of the screen's rows each). Only those on the screen and
//! next to it are painted, and the strips of the last few pages are kept when they leave it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rune::{KeyEvent, Pixels, WakeKey, Waker};
use talia_native_client::NOT_REACHED;
use talia_native_client::attached::{self, Source};
use talia_native_client::browser;
use talia_native_client::connection::State as Connection;
use talia_native_client::file_tools;
use talia_native_client::file_tools::epub::Book;
use talia_native_client::time::Millis;
use talia_native_page::{
    BESIDE, Beside, Bytes, Chapter, Held, Input, Keys, Look, Mouse, Scroller, Size, Told,
};

use super::browser::{Pressed, page_key};
use super::html::{Place, Spot};
use super::live_html::PRESSED;
use super::page_room::{Lane, Rooms};
use super::{App, Main};
use crate::page::host::{Lost, PATIENCE, Worker};
use crate::page::wire::{Ask, STRIP, Said};
use crate::pdf::host::{self, Stamp};

pub(crate) const WAKE: WakeKey = WakeKey::new(142);
/// So many strips are painted of a page before any of it was on the screen.
const FIRST: u32 = 2;
/// The strips of pages that are not on the screen may take so many bytes, those seen last first.
/// A page that comes back without them is painted anew in some milliseconds.
const KEPT: usize = 16 * 1024 * 1024;
/// So many strips are kept above and below those a page on the screen asks for.
const NEAR: u32 = 1;
/// So many pages stay open that are not on the screen, with what the person did in them.
const MOST_OPEN: usize = 24;
/// So many of them nobody did anything in: each takes the worker some megabytes.
const MOST_IDLE: usize = 3;
/// After so long without a page on the screen the worker is let go, and its memory with it.
const REST: Millis = 30_000;
/// The same while a page is open that the person did something in, which is lost then.
const LONG_REST: Millis = 120_000;
/// A page that is not here by then says that it is coming.
const PATIENT: Millis = 400;
/// How long the mouse rests on something with a `title` before the page's words are shown.
const HINT: Millis = 400;
/// While the wheel keeps turning, what it started to scroll goes on scrolling.
const TURNING: Millis = 150;
/// A page that brought the worker down so often is not opened again.
const STRIKES: u32 = 2;
/// After so many workers in a row that ended with nothing to do, none is started any more.
const LOSSES: u32 = 3;
/// Longer than any page the server takes.
const LONGEST: usize = 32 * 1024 * 1024;
/// How many files beside a page it gets, how large they may be together, and how often it may ask
/// for more: a style sheet names others, a script loads the next.
const MOST_BESIDE: usize = 300;
const LARGEST_BESIDE: usize = 32 * 1024 * 1024;
const ROUNDS: u32 = 6;
/// How many of them are got at once.
const AT_ONCE: usize = 6;

/// A page as one spot shows it.
pub type Key = (Spot, String);

/// Why a page is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// There is nothing in it, the worker did not live through it, or there is no worker.
    Undrawn,
    /// Its text could not be had.
    Unread,
}

pub struct Strip {
    pub pixels: Pixels,
    /// In the screen's pixels.
    pub size: (u32, u32),
}

/// What a page's words under the mouse are, and since when it is there.
struct Hint {
    words: String,
    due: Millis,
    /// Where the mouse was when they were shown, in the page's CSS pixels: they stay there.
    shown: Option<(f32, f32)>,
}

/// One page in one spot.
pub struct Shown {
    /// The worker's name for it, while it is open there.
    number: Option<u64>,
    look: Option<Look>,
    size: Option<Size>,
    /// How many of the screen's pixels make one of the window's points.
    screen: f32,
    /// The whole page's size in the screen's pixels.
    laid: Option<(u32, u32)>,
    pub strips: BTreeMap<u32, Strip>,
    scrollers: Vec<Scroller>,
    /// The strips on the screen.
    visible: HashSet<u32>,
    /// What the worker was last asked to paint.
    held: Range<u32>,
    pub cursor: String,
    typing: bool,
    /// Which keys it has a use for elsewhere too.
    pub takes_keys: Keys,
    hint: Option<Hint>,
    /// The mouse in the page's CSS pixels, and the buttons that are down.
    mouse: Mouse,
    /// When the person last pressed something in it.
    pressed: Option<Millis>,
    /// When it was first wanted, until it is there.
    wanted: Option<Millis>,
    pub is_slow: bool,
    used: u64,
    /// It was opened or got another size, and is not laid out since.
    is_new: bool,
    /// The person did something in it since it was opened: it may be taller for that.
    is_touched: bool,
    /// The worker said of it that something is missing, since it was opened.
    is_lacking: bool,
    /// It was let go for want of room. It is painted when it is on the screen again, not when it is
    /// only near: two such pages would take each other's room at each step of a scroll.
    is_let_go: bool,
}

impl Shown {
    fn new(now: Millis) -> Self {
        Self {
            number: None,
            look: None,
            size: None,
            screen: 1.0,
            laid: None,
            strips: BTreeMap::new(),
            scrollers: Vec::new(),
            visible: HashSet::new(),
            held: 0..0,
            cursor: String::new(),
            typing: false,
            takes_keys: Keys::None,
            hint: None,
            mouse: Mouse::default(),
            pressed: None,
            wanted: Some(now),
            is_slow: false,
            used: 0,
            is_new: false,
            is_touched: false,
            is_lacking: false,
            is_let_go: false,
        }
    }

    /// How wide the page is laid out, in CSS pixels.
    #[must_use]
    pub fn width(&self) -> Option<f32> {
        self.size.map(|size| size.width)
    }

    /// The whole page's width and height in points, once they are known.
    #[must_use]
    pub fn size(&self) -> Option<(f32, f32)> {
        self.laid.map(|size| self.points(size))
    }

    /// Whether it is laid out as it was last asked for.
    #[must_use]
    pub fn is_laid(&self) -> bool {
        self.number.is_some() && self.laid.is_some() && !self.is_new
    }

    /// Whether the worker has it, with what the person did in it.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.number.is_some()
    }

    /// Whether it was laid out as pages stand there now.
    pub(super) fn stands(&self, lane: &Lane) -> bool {
        self.laid.is_some() && !self.is_new && self.size == Some(lane.size) && self.looks_as(lane)
    }

    pub(super) fn looks_as(&self, lane: &Lane) -> bool {
        self.look.as_ref() == Some(&lane.look)
    }

    /// Whether its place is on the screen, or was laid out for it and waits for its first picture.
    #[must_use]
    pub fn is_awaited(&self) -> bool {
        self.size.is_some() && (self.wanted.is_some() || !self.visible.is_empty())
    }

    /// How many strips the page has.
    #[must_use]
    pub fn count(&self) -> u32 {
        self.laid.map_or(0, |(_, tall)| tall.div_ceil(STRIP))
    }

    /// A size of the screen's pixels in points.
    #[expect(clippy::cast_precision_loss, reason = "a page's width and height")]
    #[must_use]
    pub fn points(&self, (wide, tall): (u32, u32)) -> (f32, f32) {
        (wide as f32 / self.screen, tall as f32 / self.screen)
    }

    /// How tall a strip is in points.
    #[must_use]
    pub fn strip_height(&self, strip: u32) -> f32 {
        let tall = self.laid.map_or(0, |(_, tall)| tall);
        let rows = tall.saturating_sub(strip * STRIP).min(STRIP);
        self.points((0, rows)).1
    }

    /// The words under the mouse, and where it is in points.
    #[must_use]
    pub fn hint(&self) -> Option<(&str, (f32, f32))> {
        let hint = self.hint.as_ref()?;
        let (x, y) = hint.shown?;
        let at = 1.0 / self.css_per_point();
        Some((&hint.words, (x * at, y * at)))
    }

    fn css_per_point(&self) -> f32 {
        let scale = self.size.map_or(self.screen, |size| size.scale);
        self.screen / scale.max(0.01)
    }

    /// How much memory what is painted of it takes.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let pixels = |strip: &Strip| strip.size.0 as usize * strip.size.1 as usize * 4;
        self.strips.values().map(pixels).sum()
    }

    /// The strips it should have now. None of a page off the screen: it stands still there.
    fn wanted(&self) -> Range<u32> {
        let seen = self.visible.iter().min().zip(self.visible.iter().max());
        match seen {
            Some((first, last)) => first.saturating_sub(1)..last + 3,
            None if self.strips.is_empty() && !self.is_let_go => 0..FIRST,
            None => 0..0,
        }
    }

    /// Whether the wheel, turned by this much here, moves a part of the page.
    fn scrolls(&self, (right, down): (f32, f32)) -> bool {
        let along = right.abs() > down.abs();
        self.scrollers.iter().any(|one| {
            let [x, y, w, h] = one.place;
            let is_here = (x..x + w).contains(&self.mouse.x) && (y..y + h).contains(&self.mouse.y);
            let room = match along {
                true if right > 0.0 => one.room[1],
                true => one.room[0],
                false if down > 0.0 => one.room[3],
                false => one.room[2],
            };
            is_here && room > 0.5
        })
    }

    /// Whether the person has just pressed something, which a page needs to be allowed what it
    /// does outside of itself. It counts once.
    fn take_press(&mut self, now: Millis) -> bool {
        let pressed = self.pressed.take();
        pressed.is_some_and(|at| now - at <= PRESSED)
    }
}

/// The folder of a page that is a file.
#[derive(Default)]
struct Folder {
    /// The book the page is a chapter of: its files are in there, and none is got elsewhere.
    book: Option<Arc<Book>>,
    /// Where the server has the page, for a short while.
    address: String,
    beside: Beside,
    /// The files that are to be got, and how many are on their way.
    queue: VecDeque<(String, String)>,
    asking: usize,
    /// One of them could not be got for want of a connection.
    is_lost: bool,
    rounds: u32,
    /// How many bytes were unpacked of the book for it.
    unpacked: usize,
    /// Which reading of the page it is: a file that comes for another one is dropped.
    turn: u64,
}

impl Folder {
    fn waits(&self) -> bool {
        self.asking > 0 || !self.queue.is_empty()
    }

    /// The page asked for these.
    fn wants(&mut self, files: Vec<String>) {
        self.rounds += 1;
        let is_many = self.beside.files.len() + files.len() > MOST_BESIDE;
        if (is_many && self.book.is_none()) || self.rounds > ROUNDS {
            self.beside.is_all = true;
            return;
        }
        if let Some(book) = self.book.clone() {
            self.reads(&book, files);
            return;
        }
        for file in files {
            // The worker runs a page nobody vouches for: it gets nothing outside the folder.
            if let Some(address) = file_tools::beside(&self.address, &file) {
                self.queue.push_back((file, address));
            } else {
                self.beside.files.insert(file, None);
            }
        }
        // Rather a picture too few than a page without its styles.
        let is_code = |file: &str| file.ends_with(".css") || file.ends_with(".js");
        let queue = self.queue.make_contiguous();
        queue.sort_by_key(|(file, _)| !is_code(file));
    }

    /// Takes them out of the book, the styles first, for as long as there is room for more.
    fn reads(&mut self, book: &Book, mut files: Vec<String>) {
        files.sort_by_key(|file| !file.ends_with(".css"));
        for file in files {
            if self.beside.files.len() >= MOST_BESIDE {
                self.beside.is_all = true;
                return;
            }
            self.asking += 1;
            // Also a file of which nothing comes was unpacked.
            self.unpacked = self.unpacked.saturating_add(book.cost(&file));
            let is_much = self.unpacked > LARGEST_BESIDE;
            self.beside.is_all |= is_much;
            let bytes = if is_much {
                None
            } else {
                book.file(&file).map(Bytes::from)
            };
            self.came(file, bytes);
            if self.beside.is_all {
                return;
            }
        }
    }

    /// One of them came, or cannot be had: then it is missing, as in a browser. So is what is too
    /// much, and all after it.
    fn came(&mut self, file: String, bytes: Option<Bytes>) {
        self.asking -= 1;
        let here: usize = self.beside.files.values().flatten().map(Bytes::len).sum();
        let is_much = bytes
            .as_ref()
            .is_some_and(|bytes| here + bytes.len() > LARGEST_BESIDE);
        if is_much {
            self.beside.is_all = true;
            self.queue.clear();
        }
        self.beside.files.insert(file, bytes.filter(|_| !is_much));
    }
}

pub struct State {
    /// Whether pages are drawn here. Off where nothing may start a process.
    pub on: bool,
    /// The program that is the worker; None: this one.
    program: Option<PathBuf>,
    patience: Duration,
    waker: Option<Waker>,
    /// This program's file when the app began.
    began: Stamp,
    worker: Option<Worker>,
    pages: HashMap<Key, Shown>,
    /// What the pages say, as the server has them, and those that were asked for.
    texts: HashMap<String, Arc<str>>,
    asking: HashSet<String>,
    /// The folders of those that are files.
    folders: HashMap<String, Folder>,
    failed: HashMap<String, Failed>,
    /// No worker can be started, or none lives.
    is_broken: bool,
    /// What the worker said of pages that it does not show as a browser does.
    lacks: HashMap<String, String>,
    /// How often the worker was lost over a page.
    strikes: HashMap<String, u32>,
    /// How often it was lost over none since one last painted something.
    losses: u32,
    /// How tall pages are, for those that are not open.
    pub(super) rooms: Rooms,
    /// The page that wants the clipboard's text.
    pasting: Option<Key>,
    number: u64,
    clock: u64,
    /// When the wheel last scrolled the conversation from over a page.
    passed: Millis,
    /// Since when no page is on the screen.
    unseen: Option<Millis>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            on: false,
            program: None,
            patience: PATIENCE,
            waker: None,
            began: host::own_stamp(),
            worker: None,
            pages: HashMap::new(),
            texts: HashMap::new(),
            asking: HashSet::new(),
            folders: HashMap::new(),
            failed: HashMap::new(),
            is_broken: false,
            lacks: HashMap::new(),
            strikes: HashMap::new(),
            losses: 0,
            rooms: Rooms::default(),
            pasting: None,
            number: 0,
            clock: 0,
            passed: 0,
            unseen: None,
        }
    }
}

impl State {
    /// Why this page is not shown.
    #[must_use]
    pub fn failed(&self, attachment: &str) -> Option<Failed> {
        let is_broken = self.is_broken.then_some(Failed::Undrawn);
        self.failed.get(attachment).copied().or(is_broken)
    }

    /// What of this page is not shown as in a browser.
    #[must_use]
    pub fn lacks(&self, attachment: &str) -> Option<&str> {
        self.lacks.get(attachment).map(String::as_str)
    }

    #[must_use]
    pub fn get(&self, spot: Spot, attachment: &str) -> Option<&Shown> {
        self.pages.get(&(spot, attachment.to_owned()))
    }

    /// How wide pages are in this spot, or `column` while none was there, and how tall this one was
    /// when it was last that wide.
    #[must_use]
    pub fn room(&self, spot: Spot, attachment: &str, column: f32) -> (f32, Option<f32>) {
        let height = self.rooms.height(spot, attachment, column);
        (self.rooms.width(spot, column), height)
    }

    /// Whether what a page says is here.
    pub(super) fn has_text(&self, attachment: &str) -> bool {
        self.texts.contains_key(attachment)
    }

    /// What of a page was not shown when it was last drawn, before this app was started.
    pub(super) fn knows_lacks(&mut self, attachment: &str, why: &str) {
        self.lacks.insert(attachment.to_owned(), why.to_owned());
    }

    /// Pages stand in another way in this spot: how tall those are that are closed is not known.
    pub(super) fn forget_laid(&mut self, spot: Spot) {
        let pages = self.pages.iter_mut().filter(|(key, _)| key.0 == spot);
        for (_, one) in pages.filter(|(_, one)| one.number.is_none() && one.visible.is_empty()) {
            one.laid = None;
            one.strips.clear();
        }
    }

    /// Tells the open pages that are not on the screen how wide they are now, so that they have
    /// their height when the reader comes back to them.
    pub(super) fn resize_unseen(&mut self, spot: Spot, lane: &Lane) {
        let mut asks = Vec::new();
        for (key, one) in &mut self.pages {
            if let Some(page) = one.number
                && key.0 == spot
                && one.visible.is_empty()
                && one.size != Some(lane.size)
                && one.looks_as(lane)
            {
                one.size = Some(lane.size);
                one.screen = lane.screen;
                one.is_new = true;
                let size = lane.size;
                asks.push(Ask::Resize { page, size });
            }
        }
        asks.into_iter().for_each(|ask| self.ask(ask));
    }

    /// The page is laid out ahead of the reader, who has not come to it.
    fn is_ahead(&self, key: &Key) -> bool {
        self.rooms.ahead.as_ref() == Some(key)
    }

    /// The reader came to a page that may be laid out ahead just now: it goes on as any other.
    fn come_to(&mut self, key: &Key, now: Millis) {
        // One that was let go is not painted yet: only its height is still wanted.
        let is_let_go = |one: &Shown| one.is_let_go;
        if self.is_ahead(key) && !self.pages.get(key).is_some_and(is_let_go) {
            self.rooms.ahead = None;
            if let Some(one) = self.pages.get_mut(key) {
                one.wanted = Some(now);
            }
        }
    }

    fn ask(&self, ask: Ask) {
        if let Some(worker) = &self.worker {
            worker.ask(ask);
        }
    }

    fn numbered(&self, number: u64) -> Option<Key> {
        let mut pages = self.pages.iter();
        let found = pages.find(|(_, one)| one.number == Some(number));
        found.map(|(key, _)| key.clone())
    }

    /// Forgets that a page could not be shown.
    pub(super) fn try_again(&mut self, attachment: &str) {
        self.failed.remove(attachment);
        self.strikes.remove(attachment);
        self.is_broken = false;
        self.losses = 0;
    }

    /// Closes a page in the worker. What was painted of it stays.
    fn close(&mut self, key: &Key) {
        let Some(one) = self.pages.get_mut(key) else {
            return;
        };
        one.held = 0..0;
        one.scrollers.clear();
        one.hint = None;
        one.typing = false;
        one.takes_keys = Keys::None;
        if let Some(page) = one.number.take() {
            self.ask(Ask::Close { page });
        }
    }

    /// Lets go of what was longest off the screen. Whether any of it was painted.
    fn evict(&mut self) -> bool {
        let unseen = self.pages.iter().filter(|(key, one)| {
            let is_kept = one.number.is_some() || !one.strips.is_empty();
            one.visible.is_empty() && (is_kept || self.texts.contains_key(&key.1))
        });
        let mut unseen: Vec<(u64, Key)> =
            unseen.map(|(key, one)| (one.used, key.clone())).collect();
        unseen.sort_unstable_by_key(|(used, _)| std::cmp::Reverse(*used));
        let mut let_go = false;
        let mut idle = 0;
        let mut bytes = 0;
        for (at, (_, key)) in unseen.iter().enumerate() {
            // A page that is open but was never seen keeps the little that was painted of it.
            let is_new = |one: &Shown| one.number.is_some() && one.held == (0..FIRST);
            let is_new = self.pages.get(key).is_some_and(is_new);
            // One that is still on its way would be opened anew without end.
            let is_idle =
                |one: &Shown| one.number.is_some() && !one.is_touched && one.wanted.is_none();
            if !self.is_ahead(key) && self.pages.get(key).is_some_and(is_idle) {
                idle += 1;
                if idle > MOST_IDLE {
                    self.close(key);
                    if let Some(one) = self.pages.get_mut(key) {
                        one.is_let_go = true;
                    }
                }
            }
            if at >= MOST_OPEN {
                self.close(key);
                self.forget_text(&key.1);
                // Not until it is on the screen: it would be asked for and let go without end.
                if let Some(one) = self.pages.get_mut(key) {
                    one.wanted = None;
                }
            }
            let Some(one) = self.pages.get_mut(key) else {
                continue;
            };
            let more = one.bytes();
            if bytes + more <= KEPT || is_new || more == 0 {
                bytes += more;
                continue;
            }
            one.strips.clear();
            one.is_let_go = true;
            let_go = true;
            // The worker paints them anew only when it was told that they are not here any more.
            one.held = 0..0;
            if let Some(page) = one.number {
                let strips = 0..0;
                self.ask(Ask::Hold { page, strips });
            }
        }
        let_go
    }

    fn is_of_book(&self, name: &str) -> bool {
        let folder = self.folders.get(name);
        folder.is_some_and(|folder| folder.book.is_some())
    }

    /// Drops what a page says, unless a spot still has use for it. It is asked for again.
    fn forget_text(&mut self, attachment: &str) {
        let mut pages = self.pages.iter();
        let is_used = pages.any(|((_, name), one)| {
            name == attachment && (one.number.is_some() || !one.visible.is_empty())
        });
        // The text of a file is not asked for here ([`Main::show_page_of_file`]).
        if !is_used && !self.folders.contains_key(attachment) {
            self.texts.remove(attachment);
        }
    }

    /// Lets the worker go, and all that runs in it. What was painted stays.
    fn stop(&mut self) {
        self.worker = None;
        self.rooms.ahead = None;
        for one in self.pages.values_mut() {
            one.number = None;
            one.held = 0..0;
            one.scrollers.clear();
            one.hint = None;
            one.typing = false;
            one.takes_keys = Keys::None;
        }
    }
}

impl App {
    /// Whether pages agents show are drawn on this computer: only the real app and its pictures
    /// start a process for them, a test gives a program of its own.
    pub(crate) fn draws_pages(&self) -> bool {
        self.pages_here
    }
}

impl Main {
    /// Draws pages with this program from now on.
    pub(crate) fn draw_pages_here(&mut self) {
        self.html.own.on = true;
        self.html.version += 1;
        // Those that are laid out already say nothing more by themselves.
        self.tend_own_pages();
    }

    pub(crate) fn set_page_waker(&mut self, waker: Option<Waker>) {
        self.html.own.waker = waker;
    }

    /// Draws pages with this program, which may take so long over one, for tests.
    pub fn set_page_program(&mut self, program: PathBuf, patience: Duration) {
        self.html.own.program = Some(program);
        self.html.own.patience = patience;
        self.draw_pages_here();
    }

    /// The process that draws the pages, for a test.
    #[must_use]
    pub fn page_worker(&self) -> Option<u32> {
        self.html.own.worker.as_ref().map(Worker::id)
    }

    /// A page stands in a spot: this wide, on a screen this sharp, in this look.
    pub fn own_page_sized(&mut self, key: &Key, size: Size, screen: f32, look: &Look, now: Millis) {
        let own = &mut self.html.own;
        own.clock += 1;
        let used = own.clock;
        let one = own
            .pages
            .entry(key.clone())
            .or_insert_with(|| Shown::new(now));
        one.used = used;
        one.screen = screen;
        let before = one.size.replace(size);
        if before != Some(size) {
            one.is_new = true;
            // It is not known how tall it is this wide, and nothing of it is shown.
            if one.number.is_none() && one.strips.is_empty() && one.laid.take().is_some() {
                self.html.version += 1;
            }
        }
        if one.look.as_ref() != Some(look) {
            one.look = Some(look.clone());
            // What was painted stays until it is painted anew.
            own.close(key);
        } else if before != Some(size)
            && let Some(page) = one.number
        {
            own.ask(Ask::Resize { page, size });
        }
        own.come_to(key, now);
        // The conversation says itself how pages stand in it ([`Main::own_lane`]).
        if key.0.place == Place::Side {
            self.stand_pages(key.0, size, screen, look, now);
        }
        self.tend_own_page(key);
    }

    /// Lays out a page that the reader has not come to, for its height.
    pub(super) fn own_page_ahead(&mut self, key: &Key, lane: &Lane) {
        let own = &mut self.html.own;
        own.clock += 1;
        let used = own.clock;
        let one = own
            .pages
            .entry(key.clone())
            .or_insert_with(|| Shown::new(0));
        one.used = used;
        one.wanted = None;
        one.screen = lane.screen;
        one.size = Some(lane.size);
        one.look = Some(lane.look.clone());
        // One that is open has another look or size.
        own.close(key);
        own.rooms.ahead = Some(key.clone());
        self.tend_own_page(key);
    }

    /// A strip of a page came onto the screen or left it.
    pub fn own_page_seen(&mut self, key: &Key, strip: u32, on: bool, now: Millis) {
        let own = &mut self.html.own;
        // One that was let go says last that it has left the screen: it does not come back for that.
        if !on && !own.pages.contains_key(key) {
            return;
        }
        own.clock += 1;
        let used = own.clock;
        let one = own
            .pages
            .entry(key.clone())
            .or_insert_with(|| Shown::new(now));
        one.used = used;
        if on {
            one.visible.insert(strip);
            one.is_let_go = false;
            if one.laid.is_none() {
                one.wanted.get_or_insert(now);
            }
        } else {
            one.visible.remove(&strip);
        }
        if on {
            own.come_to(key, now);
        }
        self.tend_own_page(key);
    }

    /// The large view is closed: nothing of the page in it is kept.
    pub(super) fn drop_own_page(&mut self, spot: Spot, attachment: &str) {
        let key = (spot, attachment.to_owned());
        self.html.own.close(&key);
        self.html.own.pages.remove(&key);
        self.html.own.rooms.ahead.take_if(|ahead| *ahead == key);
    }

    /// Draws a file as the page it is, in the spot that has this name. `address` is where the
    /// server has it. What was painted of it before stays until it is painted anew.
    pub(super) fn show_page_of_file(&mut self, name: &str, text: String, address: String) {
        let folder = Folder {
            address,
            ..Folder::default()
        };
        self.show_page_in(name, text, folder);
    }

    /// Draws a chapter of a book in the same way.
    pub(super) fn show_page_of_book(
        &mut self,
        name: &str,
        text: String,
        chapter: Chapter,
        book: Arc<Book>,
    ) {
        let folder = Folder {
            book: Some(book),
            beside: Beside {
                chapter: Some(chapter),
                ..Beside::default()
            },
            ..Folder::default()
        };
        self.show_page_in(name, text, folder);
    }

    fn show_page_in(&mut self, name: &str, text: String, mut folder: Folder) {
        let own = &mut self.html.own;
        own.try_again(name);
        own.lacks.remove(name);
        own.clock += 1;
        folder.turn = own.clock;
        own.folders.insert(name.to_owned(), folder);
        self.own_text(name, Some(text));
        self.html.version += 1;
    }

    /// A file is not shown as a page any more: nothing of it runs or is kept.
    pub(super) fn drop_page_of_file(&mut self, name: &str) {
        let named = |key: &&Key| key.1 == name;
        let keys: Vec<Key> = { self.html.own.pages.keys() }
            .filter(named)
            .cloned()
            .collect();
        for key in keys {
            self.drop_own_page(key.0, &key.1);
        }
        let own = &mut self.html.own;
        own.try_again(name);
        own.lacks.remove(name);
        own.folders.remove(name);
        own.texts.remove(name);
        self.html.version += 1;
    }

    /// Whether something of a page that is a file did not come for want of a connection.
    pub(super) fn page_of_file_is_lost(&self, name: &str) -> bool {
        let folder = self.html.own.folders.get(name);
        folder.is_some_and(|folder| folder.is_lost)
    }

    /// Gets what a page that is a file asked for, and opens it anew with that.
    fn get_beside(&mut self, key: &Key, files: Vec<String>) {
        let own = &mut self.html.own;
        let folder = own.folders.get_mut(&key.1);
        let Some(folder) = folder.filter(|folder| !folder.beside.is_all) else {
            // It was told that there is no more.
            self.refuse_own_page(&key.1, Failed::Undrawn);
            return;
        };
        folder.wants(files);
        if let Some(one) = own.pages.get_mut(key) {
            // The worker did not open it.
            one.number = None;
            one.held = 0..0;
        }
        self.get_next_beside(key);
    }

    fn get_next_beside(&mut self, key: &Key) {
        while let Some(folder) = self.html.own.folders.get_mut(&key.1) {
            if !folder.waits() {
                self.tend_own_page(key);
                return;
            }
            if folder.asking >= AT_ONCE {
                return;
            }
            let Some((file, address)) = folder.queue.pop_front() else {
                return;
            };
            folder.asking += 1;
            let (turn, key) = (folder.turn, key.clone());
            self.get_file(
                Source::Path(address),
                |_| None,
                move |main, got| {
                    let folder = main.html.own.folders.get_mut(&key.1);
                    let Some(folder) = folder.filter(|folder| folder.turn == turn) else {
                        return;
                    };
                    folder.is_lost |= matches!(&got, Err(refusal) if refusal.tag == NOT_REACHED);
                    let bytes = got.ok().map(|got| Bytes::copy_from_slice(&got.bytes));
                    folder.came(file, bytes);
                    main.get_next_beside(&key);
                },
            );
        }
    }

    /// Closes the pages of panes that are gone: a pane that closes says nothing of what was in it.
    fn drop_loose_own_pages(&mut self) {
        let pages = self.html.own.pages.keys();
        let gone = pages.filter(|(spot, _)| self.pane_ref(spot.pane).is_none());
        let gone: Vec<Key> = gone.cloned().collect();
        for key in gone {
            // A book may be in another pane too, and is let go with its file.
            if key.0.place == Place::File && !self.html.own.is_of_book(&key.1) {
                self.drop_page_of_file(&key.1);
                continue;
            }
            self.drop_own_page(key.0, &key.1);
            self.html.own.forget_text(&key.1);
        }
    }

    /// Nothing runs on a server that is put aside or left. What was painted is there when it is
    /// taken up again.
    pub(super) fn stop_own_pages(&mut self) {
        let own = &mut self.html.own;
        own.stop();
        own.pasting = None;
        for one in own.pages.values_mut() {
            one.visible.clear();
        }
    }

    /// Takes a page one step on: its text, then the worker, then the strips.
    fn tend_own_page(&mut self, key: &Key) {
        let is_behind = self.is_behind_others(key);
        let own = &mut self.html.own;
        if self.aside || !own.on || own.failed(&key.1).is_some() {
            return;
        }
        let text = own.texts.get(&key.1).cloned();
        let is_ahead = own.is_ahead(key);
        let Some(one) = own.pages.get_mut(key) else {
            return;
        };
        let (Some(size), Some(look)) = (one.size, one.look.clone()) else {
            return;
        };
        let Some(text) = text else {
            self.ask_own_text(key);
            // It is ready by the time the text is here.
            self.start_page_worker();
            return;
        };
        let folder = own.folders.get(&key.1);
        if is_behind || folder.is_some_and(Folder::waits) {
            return;
        }
        let beside = folder.map(|folder| folder.beside.clone());
        // Only how tall it is is asked for.
        let wanted = if is_ahead { 0..0 } else { one.wanted() };
        if one.number.is_none() && wanted.is_empty() && !is_ahead {
            return;
        }
        if one.number.is_none() {
            own.number += 1;
            let page = own.number;
            one.number = Some(page);
            one.held = 0..0;
            one.is_new = true;
            one.is_touched = false;
            one.is_lacking = false;
            if !self.start_page_worker() {
                return;
            }
            let html = text.to_string();
            self.html.own.ask(Ask::Open {
                page,
                html,
                look,
                size,
                beside,
            });
        }
        let own = &mut self.html.own;
        let Some(one) = own.pages.get_mut(key) else {
            return;
        };
        if let Some(page) = one.number
            && one.held != wanted
        {
            one.held = wanted.clone();
            // What is far from the screen in a page that is on it.
            if !one.visible.is_empty() {
                let near = wanted.start.saturating_sub(NEAR)..wanted.end + NEAR;
                one.strips.retain(|strip, _| near.contains(strip));
            }
            own.ask(Ask::Hold {
                page,
                strips: wanted,
            });
        }
        let let_go = own.evict();
        self.html.version += u64::from(let_go);
    }

    /// Whether there is a worker now.
    fn start_page_worker(&mut self) -> bool {
        let own = &mut self.html.own;
        // A page needs it now, though none may be on the screen yet: its rest begins anew.
        own.unseen = None;
        if own.worker.is_some() {
            return true;
        }
        let program = own.program.clone();
        let program = program.or_else(|| host::this_program(own.began).ok());
        let started = program
            .and_then(|program| Worker::start(&program, own.patience, own.waker.clone()).ok());
        own.worker = started;
        if own.worker.is_none() {
            own.stop();
            own.is_broken = true;
            self.html.version += 1;
        }
        self.html.own.worker.is_some()
    }

    fn ask_own_text(&mut self, key: &Key) {
        // It waits: tending goes on once there is a connection. A file is read by its tab.
        if key.0.place == Place::File
            || !matches!(self.view.connection, Connection::Connected { .. })
        {
            return;
        }
        if !self.html.own.asking.insert(key.1.clone()) {
            return;
        }
        let name = key.1.clone();
        // Not answered: the page is asked for again with the next news or connection. The file comes
        // by itself, so that may fail while there is a connection, and is said.
        self.call(attached::ask(&key.1), move |main, answer| {
            if matches!(&answer, Err(refusal) if refusal.tag == NOT_REACHED) {
                main.html.own.asking.remove(&name);
                return;
            }
            let answer = answer.ok();
            let address = answer.as_ref().and_then(attached::address);
            let Some(address) = address.map(str::to_owned) else {
                main.own_text(&name, None);
                return;
            };
            main.get_file(
                Source::Path(address),
                |_| None,
                move |main, file| {
                    let bytes = file.ok().map(|file| file.bytes);
                    let text = bytes
                        .filter(|bytes| bytes.len() <= LONGEST)
                        .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok());
                    main.own_text(&name, text);
                },
            );
        });
    }

    /// What a page says, or None when it could not be had.
    pub fn own_text(&mut self, attachment: &str, text: Option<String>) {
        let own = &mut self.html.own;
        own.asking.remove(attachment);
        let Some(text) = text else {
            self.refuse_own_page(attachment, Failed::Unread);
            return;
        };
        own.texts.insert(attachment.to_owned(), text.into());
        let spots = own.pages.iter().filter(|(key, _)| key.1 == attachment);
        let mut spots: Vec<(u64, Key)> = spots.map(|(key, one)| (one.used, key.clone())).collect();
        spots.sort_unstable_by_key(|(used, _)| std::cmp::Reverse(*used));
        for (_, key) in spots {
            // Dropped again already: too many pages were opened since any spot had it.
            if !self.html.own.texts.contains_key(attachment) {
                break;
            }
            // One that is open with other words.
            self.html.own.close(&key);
            self.tend_own_page(&key);
        }
    }

    /// Whether something of a page on the screen is still to come, for tests and pictures.
    #[must_use]
    pub fn own_pages_wait(&self) -> bool {
        let own = &self.html.own;
        own.on
            && own.pages.values().any(|one| {
                let missing = |strip: &u32| !one.strips.contains_key(strip);
                one.visible.iter().any(missing)
            })
    }

    /// This page is not shown until the person asks for it again.
    fn refuse_own_page(&mut self, attachment: &str, why: Failed) {
        let own = &mut self.html.own;
        own.failed.insert(attachment.to_owned(), why);
        own.texts.remove(attachment);
        let same = |key: &&Key| key.1 == attachment;
        let keys: Vec<Key> = own.pages.keys().filter(same).cloned().collect();
        for key in keys {
            own.close(&key);
            own.pages.remove(&key);
            own.rooms.ahead.take_if(|ahead| *ahead == key);
        }
        self.html.version += 1;
    }

    /// There is a connection again: what could not be loaded is asked for once more.
    pub(super) fn own_pages_reconnected(&mut self) {
        let own = &mut self.html.own;
        let before = own.failed.len();
        own.failed.retain(|_, why| *why != Failed::Unread);
        self.html.version += u64::from(own.failed.len() != before);
    }

    /// Goes on with the pages that waited: for a connection, for another worker, or for this
    /// computer to draw at all.
    pub(super) fn tend_own_pages(&mut self) {
        let own = &self.html.own;
        let waits = |key: &Key, one: &Shown| {
            one.wanted.is_some() || !one.visible.is_empty() || own.is_ahead(key)
        };
        let waiting = own.pages.iter().filter(|(key, one)| waits(key, one));
        let keys: Vec<Key> = waiting.map(|(key, _)| key.clone()).collect();
        for key in keys {
            self.tend_own_page(&key);
        }
    }

    /// Takes what the worker said. Whether something is to be shown anew.
    pub(crate) fn hear_pages(&mut self, now: Millis) -> bool {
        let Some((said, lost)) = self.html.own.worker.as_ref().map(Worker::take) else {
            return false;
        };
        let before = self.html.version;
        for said in said {
            self.own_page_said(said, now);
        }
        if let Some(lost) = lost {
            self.lose_page_worker(lost);
        }
        self.html.version != before
    }

    fn own_page_said(&mut self, said: Said, now: Millis) {
        let number = match &said {
            Said::Done | Said::At { .. } | Said::Rest => return,
            Said::Laid { page, .. }
            | Said::Drawn { page, .. }
            | Said::Told { page, .. }
            | Said::Lacks { page, .. }
            | Said::Wants { page, .. }
            | Said::Refused { page, .. } => *page,
        };
        // One that was closed in the meantime.
        let Some(key) = self.html.own.numbered(number) else {
            return;
        };
        let own = &mut self.html.own;
        let Some(one) = own.pages.get_mut(&key) else {
            return;
        };
        match said {
            Said::Done | Said::At { .. } | Said::Rest => {}
            Said::Laid {
                size, scrollers, ..
            } => {
                one.scrollers = scrollers;
                let (_, tall) = one.points(size);
                // The answer to an earlier width may still have been on its way.
                let of = one.size.filter(|of| of.pixels() == size.0);
                let is_laid_anew = one.is_new && of.is_some();
                if let Some(of) = of.filter(|_| one.is_new) {
                    one.is_new = false;
                    // It lacked something in a version before this one.
                    if !one.is_lacking && own.lacks.remove(&key.1).is_some() {
                        self.html.version += 1;
                    }
                    if !one.is_touched {
                        let lacks = own.lacks.get(&key.1).map_or("", String::as_str);
                        own.rooms.learn(&key, of, tall, lacks);
                    }
                }
                if one.laid != Some(size) {
                    one.laid = Some(size);
                    let count = one.count();
                    one.visible.retain(|strip| *strip < count);
                    one.strips.retain(|strip, _| *strip < count);
                    self.html.version += 1;
                }
                if own.is_ahead(&key) {
                    own.rooms.ahead = None;
                    own.close(&key);
                    self.lay_out_ahead(now);
                    return;
                }
                if is_laid_anew && own.is_of_book(&key.1) {
                    self.chapter_laid(&key, tall);
                }
                self.tend_own_page(&key);
            }
            Said::Drawn {
                strip, size, rgba, ..
            } => {
                one.wanted = None;
                one.is_slow = false;
                own.losses = 0;
                if let Some(here) = one.strips.get_mut(&strip)
                    && here.size == size
                {
                    here.pixels.set(size.0, size.1, rgba);
                    return;
                }
                let pixels = Pixels::from_rgba(size.0, size.1, rgba);
                one.strips.insert(strip, Strip { pixels, size });
                self.html.version += 1;
                self.tend_own_page(&key);
            }
            Said::Told { told, .. } => self.own_page_told(&key, told, now),
            Said::Lacks { why, .. } => {
                one.is_lacking = true;
                own.lacks.insert(key.1, why);
                self.html.version += 1;
            }
            Said::Wants { files, .. } => self.get_beside(&key, files),
            Said::Refused { .. } => self.refuse_own_page(&key.1, Failed::Undrawn),
        }
    }

    fn own_page_told(&mut self, key: &Key, told: Told, now: Millis) {
        let Some(one) = self.html.own.pages.get_mut(key) else {
            return;
        };
        match told {
            Told::Cursor(cursor) => {
                if one.cursor != cursor {
                    one.cursor = cursor;
                    self.html.version += 1;
                }
            }
            Told::Typing(typing) => one.typing = typing,
            Told::Keys(takes) => one.takes_keys = takes,
            Told::Hint(words) => {
                let was_shown = one.hint.as_ref().is_some_and(|hint| hint.shown.is_some());
                let at = (one.mouse.x, one.mouse.y);
                one.hint = words.map(|words| Hint {
                    words,
                    due: now + HINT,
                    // From one to the next they follow at once.
                    shown: was_shown.then_some(at),
                });
                self.html.version += u64::from(was_shown);
            }
            // What a page does outside of itself has to be what the person just pressed.
            Told::Link(url) => {
                if one.take_press(now) {
                    match url.strip_prefix(BESIDE) {
                        Some(file) if self.html.own.is_of_book(&key.1) => {
                            self.follow_book_link(key, file);
                        }
                        Some(file) => self.open_linked_file(key.0.pane, file),
                        None => self.html.live.open_link(key.0, url),
                    }
                }
            }
            #[expect(clippy::cast_precision_loss, reason = "far below what f32 holds")]
            Told::Found(top) => {
                let css = one.css_per_point();
                let down = top.map(|top| top as f32 / css);
                self.chapter_found(key, down);
            }
            Told::Copy(text) => {
                if one.take_press(now) {
                    self.html.live.copy(text);
                }
            }
            Told::Paste => {
                if one.take_press(now) {
                    self.html.own.pasting = Some(key.clone());
                }
            }
        }
    }

    /// The worker is gone. Whatever it was busy with is tried once more, and then not again.
    fn lose_page_worker(&mut self, lost: Lost) {
        let own = &mut self.html.own;
        let struck: HashSet<String> = match lost.over {
            // One that was closed in the meantime is nobody's any more.
            Some(number) => own
                .numbered(number)
                .map(|(_, name)| name)
                .into_iter()
                .collect(),
            None => {
                own.losses += 1;
                let open = own.pages.iter().filter(|(_, one)| one.number.is_some());
                open.map(|((_, name), _)| name.clone()).collect()
            }
        };
        own.stop();
        self.html.version += 1;
        if own.losses >= LOSSES {
            own.is_broken = true;
            return;
        }
        let mut given_up = Vec::new();
        for name in struck {
            let strikes = own.strikes.entry(name.clone()).or_default();
            *strikes += 1;
            if *strikes >= STRIKES {
                given_up.push(name);
            }
        }
        for name in given_up {
            self.refuse_own_page(&name, Failed::Undrawn);
        }
        self.tend_own_pages();
    }

    /// Does what time brings: words under a resting mouse, words for a page that takes long, and
    /// the end of a worker nobody needs. Whether something changed, and when to look again.
    pub(super) fn own_page_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        self.drop_loose_own_pages();
        let closed = self.threads.closed;
        let own = &mut self.html.own;
        let is_seen = !closed && own.pages.values().any(|one| !one.visible.is_empty());
        own.unseen = (!is_seen).then(|| own.unseen.unwrap_or(now));
        let mut next: Option<Millis> = None;
        let mut soon = |at: Millis| next = Some(next.map_or(at, |next| next.min(at)));
        let mut changed = false;
        for one in own.pages.values_mut() {
            let at = (one.mouse.x, one.mouse.y);
            if let Some(hint) = one.hint.as_mut().filter(|hint| hint.shown.is_none()) {
                if hint.due <= now {
                    hint.shown = Some(at);
                    changed = true;
                } else {
                    soon(hint.due);
                }
            }
            if let Some(since) = one.wanted.filter(|_| !one.is_slow) {
                if since + PATIENT <= now {
                    one.is_slow = true;
                    changed = true;
                } else {
                    soon(since + PATIENT);
                }
            }
        }
        if let Some(since) = own.unseen.filter(|_| own.worker.is_some()) {
            let is_used = |one: &Shown| one.number.is_some() && one.is_touched;
            let is_used = own.pages.values().any(is_used);
            let end = since + if is_used { LONG_REST } else { REST };
            if end <= now {
                own.stop();
            } else {
                soon(end);
            }
        }
        self.html.version += u64::from(changed);
        (changed, next)
    }

    pub(super) fn tell_own_page(&mut self, key: &Key, input: Input) {
        let own = &self.html.own;
        if let Some(page) = own.pages.get(key).and_then(|one| one.number) {
            own.ask(Ask::Act { page, input });
        }
    }

    /// Notes where the mouse is, in points of the page's element, and gives it back as the page
    /// knows it.
    fn own_mouse(&mut self, key: &Key, at: (f32, f32), held: Held) -> Option<Mouse> {
        let one = self.html.own.pages.get_mut(key)?;
        let css = one.css_per_point();
        one.mouse.x = at.0 * css;
        one.mouse.y = at.1 * css;
        one.mouse.held = held;
        Some(one.mouse)
    }

    /// The mouse moved over a page.
    pub fn own_page_move(&mut self, key: &Key, at: (f32, f32), held: Held) {
        if let Some(mouse) = self.own_mouse(key, at, held) {
            self.tell_own_page(key, Input::Move(mouse));
        }
    }

    /// The mouse left a page.
    pub fn own_page_left(&mut self, key: &Key) {
        let Some(one) = self.html.own.pages.get_mut(key) else {
            return;
        };
        let hint = one.hint.take();
        let mouse = one.mouse;
        self.html.version += u64::from(hint.is_some_and(|hint| hint.shown.is_some()));
        self.tell_own_page(key, Input::Leave(mouse));
    }

    /// A mouse button went down or up: 0 is the left one, 1 the middle one, 2 the right one.
    pub fn own_page_button(
        &mut self,
        key: &Key,
        button: u8,
        down: bool,
        at: (f32, f32),
        held: Held,
        now: Millis,
    ) {
        if self.own_mouse(key, at, held).is_none() {
            return;
        }
        let Some(one) = self.html.own.pages.get_mut(key) else {
            return;
        };
        // `MouseEvent.buttons` counts the right button before the middle one.
        let bit = match button {
            1 => 4,
            2 => 2,
            _ => 1,
        };
        if down {
            one.mouse.buttons |= bit;
        } else {
            one.mouse.buttons &= !bit;
        }
        one.pressed = Some(now);
        one.is_touched = true;
        let hint = one.hint.take();
        let mouse = one.mouse;
        self.html.version += u64::from(hint.is_some_and(|hint| hint.shown.is_some()));
        let input = if down {
            Input::Down(mouse, button)
        } else {
            Input::Up(mouse, button)
        };
        self.tell_own_page(key, input);
    }

    /// The wheel turned over a page, by this many points to the right and down. False when nothing
    /// in the page scrolls that way: then it is the conversation's.
    pub fn own_page_wheel(
        &mut self,
        key: &Key,
        at: (f32, f32),
        by: (f32, f32),
        held: Held,
        now: Millis,
    ) -> bool {
        let Some(mouse) = self.own_mouse(key, at, held) else {
            return false;
        };
        let own = &mut self.html.own;
        let Some(one) = own.pages.get_mut(key) else {
            return false;
        };
        let is_turning = now - own.passed < TURNING;
        if is_turning || !one.scrolls(by) {
            own.passed = now;
            return false;
        }
        one.is_touched = true;
        let css = one.css_per_point();
        let by = (f64::from(by.0 * css), f64::from(by.1 * css));
        self.tell_own_page(key, Input::Wheel(mouse, by.0, by.1));
        true
    }

    /// A key while a page has the keyboard. What a page has no use for is the app's: only in a
    /// field for text it gets everything, what is no shortcut when it listens for keys, and for a
    /// slider those that move it.
    pub fn own_page_key(
        &mut self,
        key: &Key,
        down: bool,
        event: &KeyEvent,
        now: Millis,
    ) -> Pressed {
        let Some(one) = self.html.own.pages.get_mut(key) else {
            return Pressed::No;
        };
        let mods = event.mods;
        let is_plain = !mods.cmd && !mods.ctrl && !mods.alt && !mods.logo;
        let is_heard = one.takes_keys == Keys::All && is_plain;
        let is_for_page = match &event.key {
            rune::Key::Escape => {
                let typing = one.typing;
                return match typing && down {
                    true => Pressed::Leave,
                    false => Pressed::No,
                };
            }
            rune::Key::Enter => true,
            rune::Key::Text(text) => text == " " && !mods.cmd || is_heard || one.typing,
            rune::Key::Command(letter) => {
                matches!(letter.to_ascii_lowercase(), 'c' | 'a') && !mods.shift && !mods.alt
                    || one.typing
            }
            // From one part of the app to the next.
            rune::Key::Tab => one.typing,
            rune::Key::Left
            | rune::Key::Right
            | rune::Key::Up
            | rune::Key::Down
            | rune::Key::Home
            | rune::Key::End
            | rune::Key::PageUp
            | rune::Key::PageDown => one.typing || one.takes_keys != Keys::None && is_plain,
            _ => one.typing || is_heard,
        };
        if !is_for_page {
            return Pressed::No;
        }
        let (input, _) = match page_key(down, event) {
            Ok(sent) => sent,
            Err(pressed) => return pressed,
        };
        let browser::Input::Key {
            down,
            key: name,
            code,
            text,
            ..
        } = input
        else {
            return Pressed::No;
        };
        one.pressed = Some(now);
        one.is_touched = true;
        let input = Input::Key {
            down,
            key: name,
            code,
            text,
            again: false,
            held: Held {
                shift: mods.shift,
                control: mods.ctrl,
                alt: mods.alt,
                meta: mods.logo,
            },
        };
        self.tell_own_page(key, input);
        Pressed::Done
    }

    /// The clipboard's text, for the page that wants it.
    pub fn own_page_paste(&mut self, key: &Key, text: String) {
        if !text.is_empty() {
            self.tell_own_page(key, Input::Paste(text));
        }
    }

    /// The page that asked for the clipboard's text.
    pub(super) fn take_page_paste(&mut self) -> Option<Key> {
        self.html.own.pasting.take()
    }

    /// Whether a page has the keyboard.
    pub fn own_page_focus(&mut self, key: &Key, focused: bool) {
        self.tell_own_page(key, Input::Focus(focused));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_gets_no_more_files_than_there_is_room_for() {
        let mut folder = Folder {
            book: None,
            address: "/api/assets/a.b/index.html".to_owned(),
            beside: Beside::default(),
            queue: VecDeque::new(),
            asking: 0,
            is_lost: false,
            rounds: 0,
            unpacked: 0,
            turn: 0,
        };
        folder.wants(
            ["a.png", "b.png", "../d.png", "c.css"]
                .map(str::to_owned)
                .into(),
        );
        assert_eq!(folder.queue.len(), 3);
        assert_eq!(folder.beside.files.get("../d.png"), Some(&None));
        let half = Bytes::from(vec![0; LARGEST_BESIDE / 2 + 1]);
        for _ in 0..2 {
            let (file, _) = folder.queue.pop_front().unwrap();
            folder.asking += 1;
            folder.came(file, Some(half.clone()));
        }
        assert!(folder.beside.is_all && !folder.waits());
        assert_eq!(folder.beside.files["c.css"], Some(half));
        assert_eq!(folder.beside.files["a.png"], None);
        assert!(!folder.beside.files.contains_key("b.png"));
    }
}
