//! The room pages have in a conversation before they are drawn, so that nothing on the screen moves
//! when they are.
//!
//! How tall a page was is kept on this device. A thread that opens with a page near its place whose
//! height nobody knows yet stays blank, as while it loads, until that page is laid out, and never
//! for longer than [`LIMIT`]. The other pages of an open thread are laid out one after another
//! behind it, the nearest first, before the reader comes to them.

use std::collections::HashMap;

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

/// How pages stand in one spot.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lane {
    pub size: Size,
    pub screen: f32,
    pub look: Look,
    stamp: String,
}

impl Lane {
    pub(super) fn new(size: Size, screen: f32, look: Look) -> Self {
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
        }
    }

    fn is(&self, size: Size, screen: f32, look: &Look) -> bool {
        self.size == size && self.screen.to_bits() == screen.to_bits() && self.look == *look
    }
}

#[derive(Default)]
pub(super) struct Rooms {
    store: Option<Store>,
    exact: HashMap<(String, u32, String), f32>,
    /// In whichever look it was drawn last.
    latest: HashMap<(String, u32), f32>,
    lanes: HashMap<Spot, Lane>,
    fresh: Vec<Height>,
    /// When the fresh ones are written.
    due: Option<Millis>,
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
    fn take_in(&mut self, (page, width, stamp, height): Height) {
        self.latest.insert((page.clone(), width), height);
        self.exact.insert((page, width, stamp), height);
    }

    /// How tall the page is as this spot shows it, when that was seen before.
    fn exact(&self, spot: Spot, page: &str) -> Option<f32> {
        let lane = self.lanes.get(&spot)?;
        let of = (page.to_owned(), whole(lane.size.width), lane.stamp.clone());
        self.exact.get(&of).copied()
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
    pub(super) fn stand(&mut self, spot: Spot, size: Size, screen: f32, look: &Look) -> bool {
        let is_known = self
            .lanes
            .get(&spot)
            .is_some_and(|lane| lane.is(size, screen, look));
        if !is_known {
            let lane = Lane::new(size, screen, look.clone());
            self.lanes.insert(spot, lane);
        }
        !is_known
    }

    /// A page was laid out as nobody has touched it.
    pub(super) fn learn(&mut self, (spot, page): &Key, size: Size, height: f32) {
        let lane = self.lanes.get(spot).filter(|lane| lane.size == size);
        let Some(lane) = lane else { return };
        let of = (page.clone(), whole(size.width), lane.stamp.clone());
        if self.exact.get(&of) != Some(&height) {
            let new = (of.0, of.1, of.2, height);
            self.fresh.push(new.clone());
            self.take_in(new);
        }
    }
}

impl Main {
    /// Where this device keeps how tall pages are.
    pub fn load_page_heights(&mut self, store: Store) {
        let rooms = &mut self.html.own.rooms;
        for one in store.page_heights() {
            rooms.take_in(one);
        }
        rooms.store = Some(store);
    }

    /// Writes down the heights that are new.
    pub fn keep_page_heights(&mut self) {
        let rooms = &mut self.html.own.rooms;
        rooms.due = None;
        let fresh = std::mem::take(&mut rooms.fresh);
        if let Some(store) = rooms.store.as_ref().filter(|_| !fresh.is_empty()) {
            // Without the file each page is only laid out once more.
            let _ = store.keep_page_heights(&fresh);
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
        let own = &self.html.own;
        let spot = self.conversation_spot();
        let is_unknown = |page: &Page| {
            own.failed(&page.attachment).is_none()
                && own
                    .get(spot, &page.attachment)
                    .and_then(Shown::size)
                    .is_none()
                && !own.rooms.is_known(spot, &page.attachment)
        };
        if own.on && self.pages_of_thread().any(|(_, page)| is_unknown(page)) {
            self.navigate.opened.veil = Veil::Asked;
        }
    }

    /// Whether the thread is still blank for its pages' sake.
    #[must_use]
    pub fn is_veiled(&self) -> bool {
        self.navigate.opened.veil != Veil::Lifted
    }

    /// The conversation is laid out, and pages stand like this in it.
    pub fn own_lane(&mut self, size: Size, screen: f32, look: &Look) {
        let spot = self.conversation_spot();
        self.navigate.opened.laid_out = true;
        if self.html.own.rooms.stand(spot, size, screen, look) {
            self.navigate.opened.left = MOST_AHEAD;
            self.navigate.opened.is_whole = false;
            self.html.version += 1;
        }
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
                own.get(spot, name)
                    .is_none_or(|shown| shown.size().is_none())
                    && own.failed(name).is_none()
                    && (connected || own.has_text(name))
                    && own.rooms.exact(spot, name).is_none()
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
        self.lay_out_ahead();
        let rooms = &mut self.html.own.rooms;
        if !rooms.fresh.is_empty() {
            let due = *rooms.due.get_or_insert(now + WRITE);
            if due <= now {
                self.keep_page_heights();
            } else {
                soon(due);
            }
        }
        (changed, next)
    }

    /// Lays out the next page whose height is not known, before the reader comes to it.
    pub(super) fn lay_out_ahead(&mut self) {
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
            let waits = main.pages_of_thread().filter(|(_, page)| {
                let name = &page.attachment;
                own.failed(name).is_none()
                    && own.rooms.exact(spot, name).is_none()
                    && !own.get(spot, name).is_some_and(Shown::is_awaited)
            });
            let next = waits.min_by_key(|(at, _)| at.abs_diff(seen));
            let next = next.map(|(_, page)| page.attachment.clone());
            let lane = own.rooms.lanes.get(&spot).cloned();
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
