//! The room pages have in a conversation before they are drawn, so that nothing on the screen moves
//! when they are.
//!
//! How tall a page was is kept on this device. A thread that opens with a page near its place whose
//! height nobody knows yet stays blank, as while it loads, until that page is laid out, and never
//! for longer than [`LIMIT`]. The other pages of an open thread are laid out one after another
//! behind it, the nearest first, before the reader comes to them.

use std::collections::{HashMap, HashSet};

use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_client::html::Page;
use talia_native_client::page_heights::{self, Height};
use talia_native_client::thread::Kind;
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;
use talia_native_page::{Look, Size};

use super::html::{Place, Spot};
use super::own_page::{Key, Shown};
use super::{Main, releases};

/// The longest that a thread waits for its pages. What is slower is drawn when it comes.
pub(super) const LIMIT: Millis = 300;
/// A thread that waits is looked at so often.
const FRAME: Millis = 16;
/// Heights are written together, this long after the first new one.
const WRITE: Millis = 2_000;
/// So many pages of a thread are laid out before the reader comes to them, each time it is opened.
const MOST_AHEAD: usize = 60;
/// A width that stays for so long is not one of a window that is being resized.
const REST: Millis = 500;

/// How pages stand in one spot.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lane {
    pub size: Size,
    pub screen: f32,
    pub look: Look,
    stamp: String,
    /// When it counts as one that stays.
    rests: Millis,
    /// The open pages that are not on the screen were told of it.
    is_told: bool,
}

impl Lane {
    fn new(size: Size, screen: f32, look: Look, rests: Millis) -> Self {
        // Another version of the app may lay the same page out in another way.
        let version = releases::built_as().unwrap_or_default();
        let of = format!(
            "{version} {} {} {screen} {}",
            look.dark, size.scale, look.variables
        );
        Self {
            size,
            screen,
            look,
            stamp: page_heights::stamp(&of),
            rests,
            is_told: false,
        }
    }

    fn is(&self, size: Size, screen: f32, look: &Look) -> bool {
        self.size == size && self.screen.to_bits() == screen.to_bits() && self.look == *look
    }
}

#[derive(Default)]
pub(super) struct Rooms {
    store: Option<Store>,
    exact: HashMap<(String, u32, String), (f32, String)>,
    /// Those of [`Rooms::exact`] that are not written, because the window only passed that width.
    passed: HashSet<(String, u32, String)>,
    /// In whichever look it was drawn last.
    latest: HashMap<(String, u32), f32>,
    lanes: HashMap<Spot, Lane>,
    fresh: Vec<Height>,
    /// When the fresh ones are written.
    due: Option<Millis>,
    /// The thread that writes them.
    writing: Option<std::thread::JoinHandle<()>>,
    /// The page that is laid out ahead of the reader.
    pub ahead: Option<Key>,
}

/// What a thread that was opened still waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Veil {
    #[default]
    Lifted,
    /// Its rows are not drawn yet.
    Asked,
    /// Until then at the most. `calm`: nothing was missing when the pages were as in this version.
    Until { end: Millis, calm: Option<u64> },
}

/// What a pane knows of the pages of its thread.
#[derive(Default)]
pub(super) struct Opened {
    pub veil: Veil,
    /// Its rows were laid out.
    pub laid_out: bool,
    /// How many pages may still be laid out ahead.
    left: usize,
    /// The heights of all pages it has are known, or cannot be.
    pub is_whole: bool,
}

impl Opened {
    pub(super) fn new() -> Self {
        Self {
            veil: Veil::Lifted,
            laid_out: false,
            left: MOST_AHEAD,
            is_whole: false,
        }
    }
}

/// A width in points as a part of a key.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a window's width"
)]
fn whole(width: f32) -> u32 {
    width.round().max(0.0) as u32
}

impl Rooms {
    fn take_in(&mut self, (page, width, stamp, height, lacks): Height) {
        self.latest.insert((page.clone(), width), height);
        self.exact.insert((page, width, stamp), (height, lacks));
    }

    /// How tall the page is as this spot shows it, when that was seen before.
    fn exact(&self, spot: Spot, page: &str) -> Option<f32> {
        let lane = self.lanes.get(&spot)?;
        let of = (page.to_owned(), whole(lane.size.width), lane.stamp.clone());
        self.exact.get(&of).map(|(height, _)| *height)
    }

    /// Whether nothing moves when this page is drawn. Before anything stood in the spot, one that was
    /// seen anywhere counts.
    fn is_known(&self, spot: Spot, page: &str) -> bool {
        match self.lanes.contains_key(&spot) {
            true => self.exact(spot, page).is_some(),
            false => self.latest.keys().any(|(one, _)| one == page),
        }
    }

    /// How tall it was when it was last as wide as it is in this spot, or in one of this width.
    pub(super) fn height(&self, spot: Spot, page: &str, width: f32) -> Option<f32> {
        let of = (page.to_owned(), whole(self.width(spot, width)));
        self.exact(spot, page)
            .or_else(|| self.latest.get(&of).copied())
    }

    /// How wide pages are in this spot, or `width` while none was there.
    pub(super) fn width(&self, spot: Spot, width: f32) -> f32 {
        self.lanes.get(&spot).map_or(width, |lane| lane.size.width)
    }

    /// Pages stand like this in the spot. Whether that is new.
    fn stand(&mut self, spot: Spot, size: Size, screen: f32, look: &Look, now: Millis) -> bool {
        let before = self.lanes.get(&spot);
        if before.is_some_and(|lane| lane.is(size, screen, look)) {
            return false;
        }
        // One that a window only passed through as it was resized is not worth keeping.
        if let Some(before) = before.filter(|before| before.rests > now) {
            let (width, stamp) = (whole(before.size.width), &before.stamp);
            let is_passed = |one: &mut Height| one.1 == width && one.2 == *stamp;
            let passed = self.fresh.extract_if(.., is_passed);
            self.passed.extend(passed.map(|one| (one.0, one.1, one.2)));
        }
        let rests = before.map_or(now, |_| now + REST);
        let lane = Lane::new(size, screen, look.clone(), rests);
        self.lanes.insert(spot, lane);
        true
    }

    /// A page was laid out as nobody has touched it.
    pub(super) fn learn(&mut self, (spot, page): &Key, size: Size, height: f32, lacks: &str) {
        let lane = self.lanes.get(spot).filter(|lane| lane.size == size);
        let Some(lane) = lane else { return };
        let of = (page.clone(), whole(size.width), lane.stamp.clone());
        let was_passed = self.passed.remove(&of);
        let known = self.exact.get(&of).filter(|_| !was_passed);
        if known.is_none_or(|(tall, why)| tall.to_bits() != height.to_bits() || why != lacks) {
            let new = (of.0, of.1, of.2, height, lacks.to_owned());
            self.fresh.push(new.clone());
            self.take_in(new);
        }
    }
}

impl Main {
    /// Where this device keeps how tall pages are.
    pub fn load_page_heights(&mut self, store: Store) {
        let own = &mut self.html.own;
        for one in store.page_heights() {
            if !one.4.is_empty() {
                own.knows_lacks(&one.0, &one.4);
            }
            own.rooms.take_in(one);
        }
        own.rooms.store = Some(store);
    }

    /// Writes down the heights that are new, beside the window's thread.
    fn write_page_heights(&mut self) {
        let rooms = &mut self.html.own.rooms;
        rooms.due = None;
        let fresh = std::mem::take(&mut rooms.fresh);
        if let Some(store) = rooms.store.clone().filter(|_| !fresh.is_empty()) {
            rooms.writing = Some(std::thread::spawn(move || {
                // Without the file each page is only laid out once more.
                let _ = store.keep_page_heights(&fresh);
            }));
        }
    }

    /// Writes down the heights that are new before the app closes.
    pub fn keep_page_heights(&mut self) {
        let is_writing = |main: &mut Self| main.html.own.rooms.writing.take();
        let before = is_writing(self);
        self.write_page_heights();
        for writing in before.into_iter().chain(is_writing(self)) {
            let _ = writing.join();
        }
    }

    /// Pages stand like this in the spot. Whether that is new: then those that are closed and not
    /// on the screen forget how tall they were in another way.
    pub(super) fn stand_pages(
        &mut self,
        spot: Spot,
        size: Size,
        screen: f32,
        look: &Look,
        now: Millis,
    ) -> bool {
        let own = &mut self.html.own;
        let is_new = own.rooms.stand(spot, size, screen, look, now);
        if is_new {
            own.forget_laid(spot);
            self.html.version += 1;
        }
        is_new
    }

    /// Whether how tall this page stands in the pane is not how tall it will be, or may not be.
    fn is_unsure(&self, spot: Spot, page: &str) -> bool {
        let own = &self.html.own;
        if own.failed(page).is_some() {
            return false;
        }
        let lane = own.rooms.lanes.get(&spot);
        match (own.get(spot, page).filter(|one| one.size().is_some()), lane) {
            (Some(shown), Some(lane)) => !shown.stands(lane),
            _ => !own.rooms.is_known(spot, page),
        }
    }

    fn conversation_spot(&self) -> Spot {
        Spot {
            pane: self.pane(),
            place: Place::Conversation,
        }
    }

    /// The pages of this pane's thread, and in which row each stands.
    fn pages_of_thread(&self) -> impl Iterator<Item = (usize, &Page)> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| match &entry.row {
                Row::Item(item) => match &item.kind {
                    Kind::Page(page) => Some((at, &**page)),
                    _ => None,
                },
                _ => None,
            })
    }

    /// The thread is opened now, with its rows: it stays blank while the room of its pages is not
    /// known.
    pub(super) fn veil_pages(&mut self) {
        let spot = self.conversation_spot();
        let is_unsure = |(_, page): (usize, &Page)| self.is_unsure(spot, &page.attachment);
        if self.html.own.on && self.pages_of_thread().any(is_unsure) {
            self.navigate.opened.veil = Veil::Asked;
        }
    }

    /// Whether the thread is still blank for its pages' sake.
    #[must_use]
    pub fn is_veiled(&self) -> bool {
        self.navigate.opened.veil != Veil::Lifted
    }

    /// The conversation is laid out, and pages stand like this in it. Whether that is new.
    pub fn own_lane(&mut self, size: Size, screen: f32, look: &Look, now: Millis) -> bool {
        let spot = self.conversation_spot();
        let was_laid_out = std::mem::replace(&mut self.navigate.opened.laid_out, true);
        let is_new = self.stand_pages(spot, size, screen, look, now);
        if is_new {
            self.navigate.opened.left = MOST_AHEAD;
            self.navigate.opened.is_whole = false;
        }
        is_new || !was_laid_out
    }

    /// Whether a page on the screen of this pane has no room of its own yet, and is on its way.
    fn misses_room(&self) -> bool {
        let spot = self.conversation_spot();
        let own = &self.html.own;
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let seen = &self.navigate.seen;
        { self.pages_of_thread() }
            .filter(|(at, _)| seen.contains(at))
            .any(|(_, page)| {
                let name = &page.attachment;
                (connected || own.has_text(name)) && self.is_unsure(spot, name)
            })
    }

    /// Whether the thread this page stands in is still blank, and waits for others than this one: a
    /// page next to the screen does not hold up those on it.
    pub(super) fn is_behind_others(&self, key: &Key) -> bool {
        let pane = self.pane_ref(key.0.pane);
        let Some(pane) = pane.filter(|_| key.0.place == Place::Conversation) else {
            return false;
        };
        let seen = pane.rows.get(pane.navigate.seen.clone());
        pane.navigate.opened.veil != Veil::Lifted
            && !seen.into_iter().flatten().any(|entry| match &entry.row {
                Row::Item(item) => {
                    matches!(&item.kind, Kind::Page(page) if page.attachment == key.1)
                }
                _ => false,
            })
    }

    /// One look at the pages of every pane: shows the threads that wait no longer, and goes on with
    /// what is laid out ahead. Whether something changed, and when to look again.
    pub(super) fn page_room_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let mut next: Option<Millis> = None;
        let mut changed = false;
        let mut soon = |at: Millis| next = Some(next.map_or(at, |next| next.min(at)));
        self.each_pane(|main| {
            let version = main.html.version;
            let (end, calm) = match main.navigate.opened.veil {
                Veil::Lifted => return,
                Veil::Asked => (now + LIMIT, None),
                Veil::Until { end, calm } => (end, calm),
            };
            let is_calm = main.navigate.opened.laid_out && !main.misses_room();
            // Twice: a page that is lower than was thought brings others onto the screen.
            if now >= end || is_calm && calm == Some(version) {
                main.navigate.opened.veil = Veil::Lifted;
                changed = true;
                // Those next to the screen waited for those on it.
                main.tend_own_pages();
                return;
            }
            let calm = is_calm.then_some(version);
            main.navigate.opened.veil = Veil::Until { end, calm };
            // Which rows are on the screen may be others by now.
            main.tend_own_pages();
            soon(end.min(now + FRAME));
        });
        self.each_pane(|main| {
            let spot = main.conversation_spot();
            let own = &mut main.html.own;
            let Some(lane) = own.rooms.lanes.get_mut(&spot).filter(|lane| !lane.is_told) else {
                return;
            };
            if lane.rests > now {
                soon(lane.rests);
                return;
            }
            lane.is_told = true;
            let lane = lane.clone();
            own.resize_unseen(spot, &lane);
        });
        self.lay_out_ahead(now);
        let rooms = &mut self.html.own.rooms;
        if !rooms.fresh.is_empty() {
            let due = *rooms.due.get_or_insert(now + WRITE);
            if due <= now {
                self.write_page_heights();
            } else {
                soon(due);
            }
        }
        (changed, next)
    }

    /// Lays out the next page whose height is not known, before the reader comes to it.
    pub(super) fn lay_out_ahead(&mut self, now: Millis) {
        if self.aside
            || !self.html.own.on
            || self.html.own.rooms.ahead.is_some()
            || !matches!(self.view.connection, Connection::Connected { .. })
        {
            return;
        }
        self.each_pane(|main| {
            let opened = &main.navigate.opened;
            if main.html.own.rooms.ahead.is_some()
                || opened.left == 0
                || opened.is_whole
                || !opened.laid_out
                || opened.veil != Veil::Lifted
            {
                return;
            }
            let spot = main.conversation_spot();
            let own = &main.html.own;
            let seen = main.navigate.seen.start;
            let lane = own.rooms.lanes.get(&spot).cloned();
            let waits = main.pages_of_thread().filter(|(_, page)| {
                let name = &page.attachment;
                // One that is open keeps what the person did in it, but in another look it is
                // opened anew anyway.
                let is_open = |one: &Shown| {
                    let is_alike = lane.as_ref().is_none_or(|lane| one.looks_as(lane));
                    one.is_awaited() || one.is_open() && is_alike
                };
                own.failed(name).is_none()
                    && own.rooms.exact(spot, name).is_none()
                    && !own.get(spot, name).is_some_and(is_open)
            });
            let next = waits.min_by_key(|(at, _)| at.abs_diff(seen));
            let next = next.map(|(_, page)| page.attachment.clone());
            if lane.as_ref().is_some_and(|lane| lane.rests > now) {
                return;
            }
            let lane_known = lane.is_some();
            let Some((page, lane)) = next.zip(lane) else {
                main.navigate.opened.is_whole = lane_known;
                return;
            };
            main.navigate.opened.left -= 1;
            main.own_page_ahead(&(spot, page), &lane);
        });
    }
}
