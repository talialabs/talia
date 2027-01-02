//! Getting around in a long thread: what of it is in sight, the way to its end, from one message
//! of the user to the next, and find in the thread. One [`State`] is for one view of a thread: each
//! pane with a conversation has one, and so has each side chat. What is for both takes `side`, which
//! is the side chat, or none for the open thread. Of a side chat only what its keys do is kept: what
//! is in sight, the turns, find and where to go.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use rune::{ScrollAnchor, ScrollPos, TextEdit, WakeKey};
use talia_native_client::Follow;
use talia_native_client::earlier::{Earlier, Place};
use talia_native_client::linked;
use talia_native_client::navigate::{self, Found, Hit, Start};
use talia_native_client::requests::Reply;
use talia_native_client::thread::{Item, Kind, Older};
use talia_native_client::time::Millis;

use super::forks::Chat;
use super::linked::Read;
use super::pill::About;
use super::right::Surface;
use super::*;
use crate::group_box::{Top, top_of};
use crate::line_stays::{Along, Ground, Had, Spot};
use crate::linked_view::timeline as linked_timeline;
use crate::pill_view::{self, ROOM};

/// The wake of the find field's wait.
pub(crate) const WAKE: WakeKey = WakeKey::new(31);

#[derive(Default)]
pub struct State {
    /// The thread that `find` and `hover` are about.
    pub(super) thread: Option<String>,
    /// The end of the conversation is out of sight.
    pub away: bool,
    /// The rows in sight, but for one of which only the last points still show.
    pub seen: Range<usize>,
    /// The pointer is over the overview.
    pub over: bool,
    /// The width and height of the conversation.
    pub size: (f32, f32),
    /// Where the conversation stood when it was last told of.
    rested: Option<Rested>,
    earlier: Earlier,
    /// The first row is in sight, as its list said at this time of these rows.
    top: Option<(Millis, Top)>,
    /// The rows of the user's messages.
    pub turns: Arc<[usize]>,
    /// The approvals of this thread that wait, and those of its subagents.
    pub approvals: (usize, usize),
    /// The message of the overview under the pointer or the keys.
    pub hover: Option<usize>,
    pub find: Option<Find>,
    /// Where to scroll to, once.
    scroll: Option<Scroll>,
    /// The thread has just been opened and its rows have not been seen.
    opening: bool,
    /// The pages of the thread, and whether it waits for them.
    pub(super) opened: super::page_room::Opened,
    /// It was there already as it was opened, say loaded ahead: no news of it will bring the
    /// conversation from where the thread before it stood to this one's end.
    was_there: bool,
    /// Where the reader left this thread, until its rows are there: older pages may have to be
    /// loaded first.
    place: Option<Vec<ScrollAnchor>>,
    /// How many pages were asked for on the way to it.
    sought: usize,
    /// Its pane shows something else, and the conversation will be drawn anew.
    behind: bool,
    /// The room at the end for the pill.
    pub(super) end: EndRoom,
    /// Of a side chat, in place of `away` and `seen`: what each pane shows of it, by its place.
    sights: Vec<(String, Sight)>,
}

/// The room at the end of the conversation, which the pill stands over.
#[derive(Default)]
pub(super) struct EndRoom {
    /// How much it was at the last look, and in which thread.
    was: Option<(String, f32)>,
    /// How much of it the pill needed then.
    need: f32,
    /// It has at least so much, whatever the pill needs: as long as the line is cut, and after that
    /// while the reader stands in it. Taken away, it would pull down what they read.
    kept: f32,
    /// The line was cut at the last look.
    cut: bool,
    /// How much there was when the line was cut.
    before_cut: f32,
    /// The thread was opened with the notice there: it opens at the end of all the room, also of
    /// what is measured only then.
    opens: bool,
    /// The notice of a lost connection took more room under the end, and the reader who was there
    /// has not moved: with this much room it was the end. To `away` it still is.
    lent: Option<f32>,
    /// How high the conversation was without the room, and how much of that lay under what shows.
    words: Option<[f32; 2]>,
    /// How high the pill is.
    high: Option<High>,
}

/// How high the pill was laid out while it was about this: all of it, and its line.
struct High {
    about: About,
    whole: f32,
    line: f32,
}

/// Where the conversation stands.
struct Rested {
    /// How far its end is below what shows, and how much of that is room that was lent.
    gap: f32,
    lent: f32,
    offset: f32,
    viewport: [f32; 2],
}

/// What one pane shows of a side chat, which can stand in two.
#[derive(Default)]
struct Sight {
    away: bool,
    seen: Range<usize>,
}

impl EndRoom {
    /// Room that the notice of a lost connection has left, now that the line is back.
    fn is_left(&self) -> bool {
        !self.cut && self.kept > self.need
    }

    fn keeps_only_needed(&mut self) {
        self.kept = if self.cut { self.need } else { 0.0 };
        if let Some((_, was)) = &mut self.was {
            *was = self.need;
        }
    }

    /// How much room came under the end at which the reader is.
    fn lent_more(&self) -> f32 {
        let all = self.was.as_ref().map_or(0.0, |(_, room)| *room);
        self.lent.map_or(0.0, |before| all - before)
    }
}

/// So many pages are loaded to find where the reader was, and no more: a rewind may have taken it.
const SOUGHT: usize = 40;

/// This near to the end, the reader is at it (`TIMELINE_FOLLOW_REARM_THRESHOLD_PX`).
const NEAR_END: f32 = 40.0;

pub(crate) fn near_end(at: &ScrollPos) -> bool {
    at.max[1] - at.offset[1] <= NEAR_END
}

/// Where the conversation is to be scrolled to.
#[derive(Clone, Debug, PartialEq)]
pub enum Scroll {
    /// Where the reader left the thread.
    Place(ScrollAnchor),
    /// This row just under the top.
    Top(String),
    /// The hit marked in this row, or the row, into sight.
    Hit(String),
    End,
}

/// Find in the thread, while its bar is open.
pub struct Find {
    pub query: TextEdit,
    /// The keyboard is in the bar, or went from there to something that is not written in.
    pub(crate) in_bar: bool,
    /// What is searched: the field's words.
    pub words: String,
    /// Where the search starts, and how many hits from there.
    start: Option<Start>,
    offset: i64,
    /// When the field's words are to be sent.
    due: Option<Millis>,
    /// Another one whenever the user asks for something; an answer to an older one is dropped.
    number: u64,
    pub searching: bool,
    pub failed: bool,
    /// The answer for `words`.
    pub found: Option<Found>,
    /// The hit that is shown, and its place among all.
    pub index: u64,
    pub hit: Option<Hit>,
    /// The row of the shown hit.
    pub row: Option<String>,
    /// The hit is still to be brought into sight: older turns may have to be loaded first.
    reveal: bool,
    /// The thread's items that the answer was for.
    items: Option<Arc<[Arc<Item>]>>,
    /// The thread has changed since: ask again, without moving.
    stale: bool,
    /// The request under way only counts anew.
    quiet: bool,
    /// The hit is there, and how many there are is not known yet.
    counting: bool,
    /// How far "next" and "previous" were pressed meanwhile.
    pending: i64,
    /// The stream that answers, to be given up when nobody waits for it any more.
    follow: Option<u64>,
}

impl Find {
    fn new() -> Self {
        Self {
            query: TextEdit::new(""),
            in_bar: false,
            words: String::new(),
            start: None,
            offset: 0,
            due: None,
            number: 0,
            searching: false,
            failed: false,
            found: None,
            index: 0,
            hit: None,
            row: None,
            reveal: false,
            items: None,
            stale: false,
            quiet: false,
            counting: false,
            pending: 0,
            follow: None,
        }
    }

    /// What stands beside the field.
    #[must_use]
    pub fn label(&self) -> String {
        if self.words.is_empty() {
            String::new()
        } else if self.failed {
            "Search failed".to_owned()
        } else if self.counting {
            "Counting…".to_owned()
        } else if let Some(found) = &self.found {
            navigate::count_label(self.index, found.total_matches)
        } else {
            "Searching…".to_owned()
        }
    }

    /// There is a hit to step from.
    #[must_use]
    pub fn steps(&self) -> bool {
        !self.failed
            && self
                .found
                .as_ref()
                .is_some_and(|found| found.total_matches > 0)
    }

    /// There are words in the field: long plans show whole, as the web app's find expands them.
    #[must_use]
    pub fn typed(&self) -> bool {
        !self.words.is_empty()
    }

    /// The words to mark in the conversation: only while something was found for them.
    #[must_use]
    pub fn marked(&self) -> Option<&str> {
        self.steps().then_some(&*self.words)
    }
}

/// The id find knows a row's message, plan or card by.
fn entry_of(item: &Item) -> Option<&str> {
    match item.kind {
        Kind::User { .. } | Kind::Assistant { .. } => item.message.as_deref(),
        Kind::Plan { .. } | Kind::Question(_) => Some(&item.id),
        _ => None,
    }
}

/// The rows with the user's messages.
fn turns_of<'a>(rows: impl Iterator<Item = &'a Row>) -> Arc<[usize]> {
    let is_turn =
        |row: &Row| matches!(row, Row::Item(item) if matches!(item.kind, Kind::User { .. }));
    { rows.enumerate() }
        .filter(|(_, row)| is_turn(row))
        .map(|(index, _)| index)
        .collect()
}

impl Main {
    /// The rows have changed, or the thread that is shown.
    pub(super) fn navigate_refold(&mut self) {
        let thread = self.thread_id().map(str::to_owned);
        if self.navigate.thread != thread {
            self.navigate.thread = thread;
            self.find_give_up(None);
            self.navigate.find = None;
            self.navigate.hover = None;
            self.navigate.scroll = None;
            self.navigate.place = None;
            self.navigate.sought = 0;
            self.navigate.opening = true;
            self.navigate.opened = super::page_room::Opened::new();
            self.navigate.was_there = self.thread().is_some();
            self.navigate.rested = None;
            self.navigate.earlier = Earlier::default();
            self.navigate.top = None;
        } else if let Some(seen) = self.rows_on_screen() {
            // The same rows have other places when some came before them. The list says so only
            // after this view, which would be made again for it.
            self.navigate.seen = seen;
        }
        match self.thread().map(|thread| thread.older) {
            Some(Older::Loading) => self.navigate.earlier.loading(),
            Some(Older::Failed) => self.navigate.earlier.forget_ask(),
            _ => {}
        }
        let turns = turns_of(self.rows_read(None));
        let approvals = self.thread().map_or((0, 0), |thread| {
            let own = (thread.items.iter())
                .filter(|item| {
                    matches!(&item.kind, Kind::Approval(approval)
                        if approval.waiting.pending && approval.waiting.reply != Reply::Lost)
                })
                .count();
            let below = self.approvals_below(thread);
            // The pill says so of all that it shows.
            match self.has_pill() {
                true => (0, below * usize::from(self.child_approvals().is_empty())),
                false => (own, below),
            }
        });
        self.navigate.turns = turns;
        self.navigate.opened.is_whole = false;
        self.navigate.approvals = approvals;
        let opens = self.open_in_place();
        self.find_place();
        let State {
            scroll,
            place,
            behind,
            ..
        } = &self.navigate;
        if opens && !behind && scroll.is_none() && place.is_none() {
            self.get_pictures_at_end();
        }
        self.find_refold(None);
        self.earlier_goes_on();
    }

    /// The rows of the side chat `thread` have changed.
    pub(super) fn navigate_side(&mut self, thread: &str) {
        let side = Some(thread);
        if self.side_is_gone(thread) {
            self.close_find_of(side);
            return;
        }
        let turns = turns_of(self.rows_read(side));
        if let Some(way) = self.way_mut(side) {
            way.turns = turns;
        }
        self.find_refold(side);
    }

    /// The side chat `thread` is no longer shown: its find ends, and it comes back at its end.
    pub(super) fn navigate_side_left(&mut self, thread: &str) {
        self.find_give_up(Some(thread));
        if let Some(way) = self.way_mut(Some(thread)) {
            *way = State::default();
        }
    }

    /// What is known of getting around in this conversation.
    fn way(&self, side: Option<&str>) -> Option<&State> {
        match side {
            Some(side) => Some(&self.side_chat(side)?.navigate),
            None => Some(&self.navigate),
        }
    }

    fn way_mut(&mut self, side: Option<&str>) -> Option<&mut State> {
        match side {
            Some(side) => self.side_navigate(side),
            None => Some(&mut self.navigate),
        }
    }

    /// The rows in sight of this conversation in this pane, and whether its end is not.
    fn sight(&self, side: Option<&str>) -> Option<(&Range<usize>, bool)> {
        let way = self.way(side)?;
        if side.is_none() {
            return Some((&way.seen, way.away));
        }
        let here = way.sights.iter().find(|(place, _)| *place == self.place());
        // Asked for from beside it.
        let (_, sight) = here.or(way.sights.last())?;
        Some((&sight.seen, sight.away))
    }

    /// The side chat `thread` shows something else in this pane.
    pub(crate) fn side_sees(
        &mut self,
        thread: &str,
        seen: Option<Range<usize>>,
        away: Option<bool>,
    ) {
        let place = self.place().to_owned();
        let Some(way) = self.side_navigate(thread) else {
            return;
        };
        let at = way.sights.iter().position(|(one, _)| *one == place);
        let at = at.unwrap_or_else(|| {
            way.sights.push((place, Sight::default()));
            way.sights.len() - 1
        });
        let sight = &mut way.sights[at].1;
        sight.seen = seen.unwrap_or_else(|| sight.seen.clone());
        sight.away = away.unwrap_or(sight.away);
    }

    /// Whether the end of this side chat is out of sight in this pane.
    #[must_use]
    pub fn side_away(&self, thread: &str) -> bool {
        let place = self.place();
        let sights = self
            .way(Some(thread))
            .into_iter()
            .flat_map(|way| &way.sights);
        { sights }.any(|(of, sight)| of == place && sight.away)
    }

    /// The side chat `thread` has left the pane at `place` for another one. The row of its shown
    /// hit, if that was in sight there, and whether its end was not.
    pub(crate) fn side_sight_left(&mut self, thread: &str, place: &str) -> Option<(String, bool)> {
        let way = self.side_navigate(thread)?;
        let at = way.sights.iter().position(|(one, _)| one == place)?;
        let (_, sight) = way.sights.remove(at);
        let row = way.find.as_ref().filter(|find| find.hit.is_some())?;
        let row = row.row.clone()?;
        let mut rows = self.rows_read(Some(thread));
        let at = rows.position(|one| one.key() == row)?;
        sight.seen.contains(&at).then_some((row, sight.away))
    }

    /// Find in this conversation, while its bar is open.
    #[must_use]
    pub fn find_of(&self, side: Option<&str>) -> Option<&Find> {
        self.way(side)?.find.as_ref()
    }

    pub(crate) fn find_mut(&mut self, side: Option<&str>) -> Option<&mut Find> {
        self.way_mut(side)?.find.as_mut()
    }

    /// What find marks in the row `key`: its words, whether any are typed, and which hit of the row
    /// is the shown one.
    pub(crate) fn find_marks(
        &self,
        side: Option<&str>,
        key: &str,
    ) -> (Option<String>, bool, Option<u64>) {
        let Some(find) = self.find_of(side) else {
            return (None, false, None);
        };
        let hit = find.hit.as_ref();
        let hit = hit.filter(|_| find.row.as_deref() == Some(key));
        let words = find.marked().map(str::to_owned);
        (words, find.typed(), hit.map(|hit| hit.occurrence))
    }

    /// The thread that is read there, once its messages are.
    fn conversation_of(&self, side: Option<&str>) -> Option<&ThreadView> {
        match side {
            Some(side) => { self.side_chat(side)?.view() }
                .filter(|view| view.loaded && !self.side_is_gone(side)),
            None => self.thread(),
        }
    }

    /// The rows of this conversation.
    pub(crate) fn rows_read(&self, side: Option<&str>) -> impl Iterator<Item = &Row> {
        let own = side.is_none().then_some(&self.rows).into_iter().flatten();
        let beside = side.and_then(|side| self.side_chat(side));
        let beside = beside.into_iter().flat_map(|chat| &chat.rows);
        own.map(|entry| &entry.row).chain(beside)
    }

    /// Find follows what has changed in the thread.
    fn find_refold(&mut self, side: Option<&str>) {
        let items = self
            .conversation_of(side)
            .map(|thread| Arc::clone(&thread.items));
        if let Some(find) = self.find_mut(side)
            && !find.words.is_empty()
            && let (Some(before), Some(now)) = (&find.items, &items)
            && !Arc::ptr_eq(before, now)
        {
            find.stale = true;
        }
        self.find_reveal(side);
    }

    /// The conversation has moved, or its size has changed. True when it was at its end and has
    /// lost it to what opened beside or under it: it goes there again
    /// (`keepEndOnViewportResize`).
    pub(crate) fn lost_end(&mut self, at: &ScrollPos, by_hand: bool) -> bool {
        let now = Rested {
            gap: at.max[1] - at.offset[1],
            lent: self.navigate.end.lent_more(),
            offset: at.offset[1],
            viewport: at.viewport,
        };
        // Room that was lent lies under the end.
        let gap = now.gap - now.lent;
        let before = self.navigate.rested.replace(now);
        let before = before.map(|was| (was.gap - was.lent, was.viewport));
        let Some((was, [width, height])) = before.filter(|(was, _)| !by_hand && *was <= NEAR_END)
        else {
            return false;
        };
        let other_width = (at.viewport[0] - width).abs() > 0.5;
        let lower = height - at.viewport[1] > 0.5;
        // By a line of the message field the rows glide.
        // What glides to its end gets there in a lower window too.
        let lower = lower && !self.glides_to_end();
        let lost = (other_width && gap > 1.0 && gap > was) || (lower && gap > NEAR_END);
        if lost {
            self.follows_end();
        }
        lost
    }

    /// How much room the conversation leaves at its end.
    pub(crate) fn end_room(&self, now: Millis) -> f32 {
        self.pill_room(now).max(self.navigate.end.kept)
    }

    /// How much of it the pill needs. While the line is cut that is as much as it is high, opened
    /// too. Else it is as high as its line, which wraps for a notice in a narrow pane: what is
    /// opened then is closed with a press, and an answer that is written goes on over the line.
    pub(crate) fn pill_room(&self, now: Millis) -> f32 {
        if !self.needs_pill_room(now) {
            return 0.0;
        }
        let end = &self.navigate.end;
        let about = self.pill_face(now).map(|face| face.about);
        let high = { end.high.as_ref() }.filter(|high| Some(high.about) == about);
        high.map_or(ROOM, |high| {
            let high = if end.cut { high.whole } else { high.line };
            pill_view::room_for(high)
        })
    }

    /// The pill, or its `line`, was laid out so high. True where that changes the room for it.
    pub(crate) fn pill_is_high(
        &mut self,
        about: About,
        line: bool,
        high: f32,
        now: Millis,
        tx: &mut Tx,
    ) -> bool {
        // One that goes is still laid out.
        if self.pill_face(now).is_none_or(|face| face.about != about) {
            return false;
        }
        let end = &mut self.navigate.end;
        let kept = end.high.take_if(|kept| kept.about == about);
        let mut kept = kept.unwrap_or(High {
            about,
            whole: 0.0,
            line: 0.0,
        });
        let part = if line {
            &mut kept.line
        } else {
            &mut kept.whole
        };
        *part = high;
        end.high = Some(kept);
        let before = end.was.as_ref().map(|(_, room)| *room);
        self.lend_pill_room(now, tx);
        self.navigate.end.opens &= line;
        before != self.navigate.end.was.as_ref().map(|(_, room)| *room)
    }

    /// The room at the end follows the pill. What the notice of a lost connection needs comes under
    /// what is read, which stays where it is, and goes in the same way: who has scrolled into it
    /// keeps it.
    pub(super) fn lend_pill_room(&mut self, now: Millis, tx: &mut Tx) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            let high = self.navigate.end.high.take();
            self.navigate.end = EndRoom {
                high,
                ..EndRoom::default()
            };
            return;
        };
        let cut = !self.is_connected();
        let was_cut = std::mem::replace(&mut self.navigate.end.cut, cut);
        let need = self.pill_room(now);
        let before = { self.navigate.end.was.take() }.filter(|(of, _)| *of == thread);
        let Some((_, had)) = before else {
            let high = self.navigate.end.high.take();
            self.navigate.end = EndRoom {
                was: Some((thread, need)),
                need,
                kept: if cut { need } else { 0.0 },
                cut,
                opens: cut && need > 0.0,
                high,
                ..EndRoom::default()
            };
            return;
        };
        let timeline = self.scroll_key();
        let less = had - need;
        let at = self.navigate.rested.as_ref();
        let in_it = at.is_some_and(|at| at.offset > 0.5 && at.gap < less - 0.5);
        let at_its_end = at.is_some_and(|at| (at.gap - less).abs() <= 1.0);
        // What glides there goes on to the end of the room.
        let at_end = !self.navigate.away && !self.goes_somewhere() && !self.glides_to_end();
        // Something else than their hand can have brought them into the room since it was lent.
        let more = self.navigate.end.lent.map_or(0.0, |lent| had - lent);
        let went_in = at.is_some_and(|at| at.offset > 0.5 && at.gap < more - 1.0);
        let end = &mut self.navigate.end;
        end.need = need;
        if cut {
            if !was_cut {
                end.before_cut = had;
            }
            if less < -0.5 {
                if at_end && end.lent.is_none() && !end.opens {
                    // Further down they have gone themselves, and it is no longer all of it.
                    end.lent = (had <= end.before_cut + 0.5).then_some(had);
                    tx.release_stick_bottom(timeline);
                }
                end.kept = need;
            } else {
                end.kept = if in_it { had } else { need };
            }
        } else if was_cut {
            end.kept = 0.0;
            let lent = end.lent.take().is_some() && !went_in;
            if lent || (less > 0.5 && at_its_end && at_end) {
                // It follows the end again: with what came meanwhile, or from the same place.
                tx.scroll_to_bottom_instant(timeline);
            } else if less > 0.5 && in_it {
                end.kept = had;
                tx.release_stick_bottom(timeline);
            }
        } else if need >= end.kept {
            end.kept = 0.0;
        }
        end.was = Some((thread, need.max(end.kept)));
    }

    /// The conversation is on its way to where its end went with what the agent added.
    pub(crate) fn glides_to_end(&self) -> bool {
        self.lines.glides(self.pane(), &self.scroll_key())
    }

    /// Something else than that moves it now: where its end is out of sight the reader has left it.
    pub(crate) fn stops_gliding(&mut self) {
        let timeline = self.scroll_key();
        if self.lines.stops(self.pane(), &timeline) {
            self.sees_end(false);
        }
    }

    /// The conversations of this server go along with their agents ([`Lines::follow`]). Whether one
    /// sets out, whether one is on its way, and whether the way to an end is offered now.
    ///
    /// [`Lines::follow`]: crate::line_stays::Lines::follow
    pub(super) fn follow_ends(&mut self, ground: Ground, tx: &mut Tx) -> [bool; 3] {
        let mut all = [false; 3];
        self.every_pane(|main| {
            let own = main.follow_end(ground, tx);
            let beside = main.follow_end_beside(ground, tx);
            let away = own == Along::Stopped && main.sees_end(false);
            let is = |one| own == one || beside == one;
            let found = [is(Along::SetsOut), is(Along::Goes), away];
            all = std::array::from_fn(|at| all[at] || found[at]);
        });
        all
    }

    fn follow_end(&mut self, ground: Ground, tx: &mut Tx) -> Along {
        if self.held().is_some() {
            return Along::Rests;
        }
        let Some(thread) = self.thread().filter(|thread| thread.loaded) else {
            return Along::Rests;
        };
        let (has, catches_up) = (Had::of(thread), thread.behind || thread.copied);
        let state = &self.navigate;
        let opens = state.opening || state.was_there || state.place.is_some();
        let lent = state.end.lent.is_some() || state.end.is_left();
        let free = self.is_connected()
            && !(catches_up || opens || lent || state.away || state.scroll.is_some())
            && self.sync_words().is_none();
        let spot = Spot {
            pane: self.pane(),
            timeline: self.scroll_key(),
            thread: self.thread_id().unwrap_or_default().to_owned(),
            place: None,
        };
        self.lines.follow(tx, &spot, has, free, ground)
    }

    /// The same for the side chat, or the thread of another machine, that it shows.
    fn follow_end_beside(&mut self, ground: Ground, tx: &mut Tx) -> Along {
        let place = Some(self.place().to_owned());
        let (view, timeline, thread) = if let Some(side) = self.side_shown() {
            let view = self.side_chat(side).and_then(Chat::view);
            let timeline = crate::forks_view::side_timeline(self, side);
            (view, timeline, side.to_owned())
        } else if let Some(Surface::Linked {
            machine, thread, ..
        }) = self.surface()
        {
            let view = self.linked(machine, thread).and_then(Read::view);
            let prefix = linked::prefix(machine, thread);
            (view, linked_timeline(&prefix), prefix)
        } else {
            return Along::Rests;
        };
        let Some(view) = view.filter(|view| view.loaded) else {
            return Along::Rests;
        };
        let (has, free) = (
            Had::of(view),
            self.is_connected() && !view.behind && !view.copied,
        );
        let spot = Spot {
            pane: self.pane(),
            timeline,
            thread,
            place,
        };
        let found = self.lines.follow(tx, &spot, has, free, ground);
        if found == Along::Stopped && self.side_shown().is_some() {
            self.side_sees(&spot.thread, None, Some(true));
        }
        found
    }

    /// It goes to its end, and follows that from now on.
    pub(super) fn follows_end(&mut self) {
        let end = &mut self.navigate.end;
        end.lent = None;
        end.keeps_only_needed();
    }

    /// What is heard of the end of the conversation. True when that is news.
    pub(crate) fn sees_end(&mut self, at_end: bool) -> bool {
        // In room that is left from the notice the last words are in sight.
        let end = &self.navigate.end;
        let away = !at_end && end.lent.is_none() && !end.is_left();
        std::mem::replace(&mut self.navigate.away, away) != away
    }

    /// The reader has moved it by hand: now the end is where the room ends.
    pub(crate) fn leaves_lent(&mut self, at: &ScrollPos, tx: &mut Tx) -> bool {
        let gap = at.max[1] - at.offset[1];
        let end = &mut self.navigate.end;
        let more = end.kept - end.need;
        if more > 0.5 && gap >= more {
            // Out of sight it goes without moving anything.
            end.keeps_only_needed();
            end.lent = None;
            self.sees_end(gap - more <= 1.0);
            return true;
        }
        if end.is_left() && gap <= 1.0 {
            // What comes takes the place of the room, and does not push up what is read.
            tx.release_stick_bottom(self.scroll_key());
        }
        self.navigate.end.lent.take().is_some() && self.sees_end(gap <= 1.0)
    }

    /// New words take the place of room that was left from the notice: what is read stays until they
    /// have filled it, and from then on the end is followed. Who was brought away from the end, as by
    /// a jump to another turn or a hit, follows it no longer, and the room goes out of sight. True
    /// where that changed it.
    pub(crate) fn fills_room(&mut self, at: &ScrollPos, tx: &mut Tx) -> bool {
        let under = self.has_lines_under();
        let end = &mut self.navigate.end;
        let room = end.was.as_ref().filter(|_| !under);
        let room = room.map_or(0.0, |(_, room)| *room);
        let gap = at.max[1] - at.offset[1];
        let words = [at.max[1] + at.viewport[1] - room, gap - room];
        let had = end.words.replace(words).unwrap_or(words);
        // Only what came under what is read: earlier messages come above it, and after a jump more
        // lies under it than before.
        let came = (words[0] - had[0]).min(words[1] - had[1]).max(0.0);
        let stood = gap - came;
        if end.lent.is_some() && stood - end.lent_more() > NEAR_END {
            end.lent = None;
            return self.sees_end(false);
        }
        if !end.is_left() {
            return false;
        }
        let more = end.kept - end.need;
        if stood >= more {
            end.keeps_only_needed();
            self.sees_end(gap - more <= 1.0);
            return true;
        }
        let fits = at.max[1] <= 0.5;
        if !fits && came <= 0.5 {
            return false;
        }
        end.kept -= came;
        // As far as they can see.
        if fits || end.kept - end.need <= stood {
            end.keeps_only_needed();
            tx.scroll_to_bottom_instant(self.scroll_key());
        } else if let Some((_, room)) = &mut end.was {
            *room = end.kept;
        }
        true
    }

    /// Under the conversation stands a line about the thread, and the pill over that.
    pub(crate) fn has_lines_under(&self) -> bool {
        let lost = { self.thread() }.is_some_and(|it| it.loaded && it.problem.is_some());
        lost || self.asks_under().is_some()
    }

    /// What a subagent asks, where nothing else has it.
    pub(crate) fn asks_under(&self) -> Option<&talia_native_client::shell::Asking> {
        { self.thread_row()?.asking.as_ref() }
            // An approval is answered on its card in this conversation, and the pill asks what it can.
            .filter(|asking| !asking.approval && !self.pill_asks_of(&asking.thread))
    }

    /// Asks for the earlier messages when the reader, who scrolls up, comes near to them.
    pub(crate) fn earlier_near(&mut self, at: &ScrollPos, by_hand: bool, now: Millis) {
        let place = Place {
            offset: at.offset[1],
            max: at.max[1],
            height: at.viewport[1],
            now,
        };
        let Some((first, more)) = self.first_loaded() else {
            return;
        };
        if (self.navigate.earlier).scrolled(place, by_hand, &first, more) {
            self.load_older();
        }
    }

    /// The list says whether its first row is in sight.
    pub(crate) fn first_in_sight(&mut self, is_in_sight: bool, now: Millis) -> bool {
        self.navigate.top = is_in_sight.then(|| (now, self.top()));
        is_in_sight && self.earlier_in_sight(now)
    }

    fn top(&self) -> Top {
        top_of(self.rows.iter().map(|entry| &entry.row))
    }

    /// The first row is in sight. Where loading failed, the row asks to be pressed.
    fn earlier_in_sight(&mut self, now: Millis) -> bool {
        let first = self.first_loaded().filter(|(_, more)| *more);
        first.is_some_and(|(first, _)| self.navigate.earlier.at_top(&first, now))
            && self.load_older()
    }

    /// Asks for the next page where the first row stays in sight and its list will not say so
    /// again ([`top_of`]): what came shows no row, or a connection has come.
    fn earlier_goes_on(&mut self) {
        let Some((at, top)) = &self.navigate.top else {
            return;
        };
        let more = self.first_loaded().is_some_and(|(_, more)| more);
        if !more || *top != self.top() {
            return;
        }
        let now = self.time_noted().max(*at);
        if !self.earlier_in_sight(now) {
            return;
        }
        let revision = self.revision;
        // Else the row would offer to load for a moment between any two pages.
        if let Some(entry) = self.rows.first_mut()
            && let Row::Older(older) = &mut entry.row
        {
            *older = Older::Loading;
            entry.version = revision;
        }
    }

    /// The first item of the open thread that is loaded, and whether a page before it can be
    /// asked for. Without a connection nobody would hear it: [`Main::earlier_goes_on`] asks once
    /// there is one.
    fn first_loaded(&self) -> Option<(String, bool)> {
        let thread = self.thread()?;
        let first = thread.items.first().map(|item| item.id.clone());
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let more = connected && thread.older == Older::More;
        Some((first.unwrap_or_default(), more))
    }

    /// The conversation has moved. Where the reader is now is to be read from its rows, by the key
    /// of their list, for this thread; none at the end, or on the way to the place it opens at.
    pub(crate) fn reads_on(&mut self, at: &ScrollPos, by_hand: bool) -> Option<(String, String)> {
        if by_hand {
            self.stay();
        }
        let state = &self.navigate;
        if state.opening || state.was_there || state.place.is_some() || state.scroll.is_some() {
            return None;
        }
        let thread = self.thread_id()?.to_owned();
        let near = at.max[1] - at.offset[1] - state.end.lent_more() <= NEAR_END;
        if near || (!by_hand && self.glides_to_end()) {
            self.readings.forget(&thread);
            return None;
        }
        Some((format!("{}/rows", self.scroll_key()), thread))
    }

    /// The reader, or what they asked for, went somewhere else in the thread: the place it opens
    /// at is no longer looked for.
    pub(crate) fn stay(&mut self) {
        self.navigate.place = None;
    }

    /// A search leads somewhere in the thread that opens.
    pub(super) fn led_elsewhere(&mut self) {
        self.stay();
        self.navigate.was_there = false;
        self.navigate.scroll = None;
    }

    /// The conversation is drawn anew, by a server that is shown again: it goes to where the
    /// reader left it. False when that was its end.
    pub(super) fn return_to_place(&mut self) -> bool {
        // What a search, or a press, has asked for goes before it.
        if self.find.jump.is_some() || self.find.target.is_some() || self.goes_somewhere() {
            return true;
        }
        let left = self.thread_id().and_then(|thread| self.readings.of(thread));
        self.navigate.place = left.map(<[_]>::to_vec);
        self.navigate.sought = 0;
        self.find_place();
        self.navigate.scroll.is_some() || self.navigate.place.is_some()
    }

    /// The pane shows a conversation from now on, or something else.
    pub(super) fn conversation_shows(&mut self, shows: bool) {
        // Coming from a surface, the thread is opened first.
        if shows && self.selected.is_none() {
            return;
        }
        if std::mem::replace(&mut self.navigate.behind, !shows) && shows {
            self.return_to_place();
        }
    }

    /// All that this server shows is drawn anew: each conversation is where the reader left it, or at
    /// its end, where what came in meanwhile is.
    pub(super) fn show_places(&mut self, tx: &mut Tx) {
        self.each_pane(|main| main.show_place(tx));
    }

    /// The same for the pane with the keyboard alone: those beside it are drawn already.
    pub(super) fn show_place(&mut self, tx: &mut Tx) {
        if !self.return_to_place() {
            tx.scroll_to_bottom_instant(self.scroll_key());
        }
        crate::navigate_view::show(self, tx);
    }

    /// Goes to the row the reader left the thread at, once it is there, or to the line that holds
    /// it now. Pages that were loaded then are asked for again.
    fn find_place(&mut self) {
        let Some((place, thread)) = self.navigate.place.as_ref().zip(self.thread()) else {
            return;
        };
        let row = |left: &ScrollAnchor| {
            { self.rows.iter() }
                .position(|entry| crate::group_box::place_key(&entry.row) == left.key)
        };
        let found = { place.iter().enumerate() }.find_map(|(nth, left)| Some((nth, row(left)?)));
        // A row is named by its item, by the first of its items, or by its turn.
        let mut named = HashMap::new();
        for (at, item) in thread.items.iter().enumerate() {
            named.entry(&*item.id).or_insert(at);
            if let Some(run) = &item.run {
                named.entry(run).or_insert(at);
            }
        }
        let item = |key: &str| {
            let named = |name: &str| named.get(name).copied();
            named(key).or_else(|| named(key.split_once(':')?.1))
        };
        let loaded =
            { place.iter().enumerate() }.find_map(|(nth, left)| Some((nth, item(&left.key)?)));
        // While nothing is loaded before the first of them that is, the ones above it may still come.
        let is_there = found.is_some_and(|(nth, _)| nth == 0)
            || loaded.is_some_and(|(nth, at)| nth == 0 || at > 0);
        // The steps of a group share a place, which may begin with an earlier step by now.
        let anchor = |row: &str, offset: f64| {
            let rows = self.rows.iter().map(|entry| &entry.row);
            ScrollAnchor::new(crate::group_box::place_of(rows, row).0, offset)
        };
        let found = found.map(|(nth, at)| anchor(self.rows[at].row.key(), place[nth].local_offset));
        let found = found.or_else(|| {
            let (_, left) = loaded?;
            let holds = |key: &str| item(key).is_some_and(|at| at <= left);
            let line = { self.rows.iter() }.rfind(|entry| holds(entry.row.key()))?;
            Some(anchor(line.row.key(), 0.0))
        });
        let found = found.map(Scroll::Place);
        match thread.older {
            Older::More if !is_there && self.navigate.sought < SOUGHT => {
                self.navigate.sought += 1;
                self.load_older();
            }
            Older::Loading if !is_there => {}
            _ => {
                self.navigate.place = None;
                if found.is_some() {
                    self.navigate.scroll = found;
                }
            }
        }
    }

    /// Once, when the opened thread's rows are there: it opens where the reader left it. Else, with
    /// "Open threads at your last message", its last message of the user goes to the top, if
    /// something follows it. Whether it opens now, and nothing has asked for another place.
    fn open_in_place(&mut self) -> bool {
        if !self.navigate.opening || !self.thread().is_some_and(|thread| thread.loaded) {
            return false;
        }
        self.navigate.opening = false;
        self.veil_pages();
        // What a search has asked for goes before it.
        if self.find.jump.is_some() || self.find.target.is_some() {
            return false;
        }
        let left = self.thread_id().and_then(|thread| self.readings.of(thread));
        if let Some(left) = left.map(<[_]>::to_vec) {
            self.navigate.place = Some(left);
            return true;
        }
        if !self.device().on("openThreadsAtLastUserMessage") {
            return true;
        }
        let Some(&at) = self.navigate.turns.last() else {
            return true;
        };
        let replied = { self.rows.get(at + 1..).into_iter().flatten() }
            .any(|entry| !matches!(entry.row, Row::Working { .. } | Row::Thinking { .. }));
        if let Some(entry) = self.rows.get(at).filter(|_| replied) {
            self.navigate.scroll = Some(Scroll::Top(entry.row.key().to_owned()));
        }
        true
    }

    /// These rows are in sight now. Whether the view shows something else for it: while a thread is
    /// scrolled most rows come and go within one turn, and a view for each would be for nothing.
    /// What else is drawn after [`State::seen`] has to be compared here too.
    pub fn sees_rows(&mut self, seen: Range<usize>) -> bool {
        if self.navigate.seen == seen {
            self.rows_are_placed();
            return false;
        }
        let shown = |main: &Self| {
            let State { seen, turns, .. } = &main.navigate;
            let marks = navigate::turns_in_sight(turns, seen);
            (marks, main.current_turn(), main.reading_left())
        };
        let before = shown(self);
        self.navigate.seen = seen;
        self.rows_are_placed();
        // A thread that is not shown yet waits for the pages on the screen.
        self.navigate.opened.veil != super::page_room::Veil::Lifted || shown(self) != before
    }

    /// The message of the overview whose turn is being read.
    #[must_use]
    pub fn current_turn(&self) -> Option<usize> {
        self.current_turn_of(None)
    }

    #[must_use]
    pub fn current_turn_of(&self, side: Option<&str>) -> Option<usize> {
        let (seen, _) = self.sight(side)?;
        navigate::current_index(seen, &self.way(side)?.turns)
    }

    /// The message before or after the one being read; none at an end.
    #[must_use]
    pub fn turn_beside(&self, forward: bool) -> Option<usize> {
        self.turn_beside_of(None, forward)
    }

    fn turn_beside_of(&self, side: Option<&str>, forward: bool) -> Option<usize> {
        let way = self.way(side)?;
        let current = self.current_turn_of(side)?;
        if forward {
            let next = current + 1;
            (self.sight(side)?.1 && next < way.turns.len()).then_some(next)
        } else {
            current.checked_sub(1)
        }
    }

    /// Goes to the message at `number` of the overview.
    pub fn go_to_turn(&mut self, number: usize) {
        self.go_to_turn_of(None, number);
    }

    fn go_to_turn_of(&mut self, side: Option<&str>, number: usize) {
        let row = self
            .way(side)
            .and_then(|way| way.turns.get(number).copied());
        let row = row.and_then(|at| self.rows_read(side).nth(at));
        if let Some(key) = row.map(|row| row.key().to_owned()) {
            self.scrolls(side, Scroll::Top(key));
        }
    }

    /// Goes to the message before or after. False when there is none.
    pub fn step_turn(&mut self, forward: bool) -> bool {
        self.step_turn_of(None, forward)
    }

    /// The same in the side chat `side`, or in the open thread.
    pub fn step_turn_of(&mut self, side: Option<&str>, forward: bool) -> bool {
        let next = self.turn_beside_of(side, forward);
        if let Some(number) = next {
            self.go_to_turn_of(side, number);
        }
        next.is_some()
    }

    /// The reader, or what they asked for, goes there next.
    fn scrolls(&mut self, side: Option<&str>, to: Scroll) {
        if let Some(way) = self.way_mut(side) {
            way.place = None;
            way.scroll = Some(to);
        }
    }

    /// Goes to the end.
    pub fn go_to_end(&mut self) {
        self.stay();
        self.follows_end();
        self.navigate.scroll = Some(Scroll::End);
    }

    /// It is to be scrolled somewhere else than to its end.
    pub(crate) fn goes_somewhere(&self) -> bool {
        { self.navigate.scroll.as_ref() }.is_some_and(|scroll| *scroll != Scroll::End)
    }

    /// Once, when a thread was opened that was there already, and its rows are.
    pub(crate) fn take_was_there(&mut self) -> bool {
        self.thread().is_some_and(|thread| thread.loaded)
            && std::mem::take(&mut self.navigate.was_there)
    }

    /// Where to scroll to, once.
    pub fn take_scroll(&mut self, side: Option<&str>) -> Option<Scroll> {
        self.way_mut(side)?.scroll.take()
    }

    /// Whether the server finds in threads, and there is a thread to find in.
    #[must_use]
    pub fn finds(&self, side: Option<&str>) -> bool {
        self.conversation_of(side).is_some() && self.server_config().value()["threadFind"] == true
    }

    /// Opens find. Open already, it starts again from what is in sight. False when the server
    /// cannot.
    pub fn open_find(&mut self, now: Millis) -> bool {
        self.open_find_of(None, now)
    }

    /// The same in the side chat `side`, or in the open thread.
    pub fn open_find_of(&mut self, side: Option<&str>, now: Millis) -> bool {
        if !self.finds(side) {
            return false;
        }
        let start = self.find_position(side);
        let Some(way) = self.way_mut(side) else {
            return false;
        };
        way.hover = None;
        let opens = way.find.is_none();
        let find = way.find.get_or_insert_with(Find::new);
        let length = find.query.text.len();
        find.query.set_selection(0, length);
        if !find.words.is_empty() {
            find.start = start;
            find.offset = 0;
            find.number += 1;
            find.due = Some(now);
        }
        // What the pill says instead can be found in the conversation meanwhile. A side chat has no
        // pill.
        if opens && side.is_none() {
            self.refold();
        }
        true
    }

    pub fn close_find(&mut self) {
        self.close_find_of(None);
    }

    pub fn close_find_of(&mut self, side: Option<&str>) {
        self.find_give_up(side);
        let closed = self.way_mut(side).and_then(|way| way.find.take());
        if closed.is_some() && side.is_none() {
            self.refold();
        }
    }

    /// The first message, plan or card in sight: where a new search starts.
    fn find_position(&self, side: Option<&str>) -> Option<Start> {
        let from = self.sight(side).map_or(0, |(seen, _)| seen.start);
        let entry = self.rows_read(side).skip(from).find_map(|row| match row {
            Row::Item(item) | Row::Answer(item) => entry_of(item),
            _ => None,
        })?;
        Some(Start {
            entry: entry.to_owned(),
            occurrence: 0,
        })
    }

    /// The find field was edited. Returns when [`Main::find_tick`] is due.
    pub fn find_typed(&mut self, now: Millis) -> Option<Millis> {
        self.find_typed_in(None, now)
    }

    pub fn find_typed_in(&mut self, side: Option<&str>, now: Millis) -> Option<Millis> {
        let start = self.find_position(side);
        let find = self.find_mut(side)?;
        let words = navigate::find_query(&find.query.text);
        if words == find.words {
            return find.due;
        }
        self.find_give_up(side);
        let find = self.find_mut(side)?;
        find.words = words;
        find.start = start;
        find.offset = 0;
        find.number += 1;
        find.found = None;
        find.hit = None;
        find.row = None;
        find.index = 0;
        find.failed = false;
        find.reveal = false;
        find.searching = !find.words.is_empty();
        find.due = find.searching.then_some(now + navigate::FIND_DEBOUNCE_MS);
        find.due
    }

    /// Sends what waits to be sent. Returns when to come again.
    pub fn find_tick(&mut self, now: Millis) -> Option<Millis> {
        self.find_tick_of(None, now)
    }

    pub fn find_tick_of(&mut self, side: Option<&str>, now: Millis) -> Option<Millis> {
        let find = self.find_mut(side)?;
        if find.stale && find.due.is_none() && !find.searching {
            find.stale = false;
            find.quiet = true;
            find.due = Some(now + navigate::FIND_REFRESH_MS);
        }
        let due = find.due?;
        if due > now {
            return Some(due);
        }
        find.due = None;
        if std::mem::take(&mut find.quiet) {
            if let Some(hit) = &find.hit {
                find.start = Some(Start {
                    entry: hit.entry.clone(),
                    occurrence: hit.occurrence,
                });
                find.offset = 0;
            }
            self.find_ask(side, false);
        } else {
            self.find_ask(side, true);
        }
        None
    }

    /// Nobody waits any longer for what was asked: the server may stop.
    fn find_give_up(&mut self, side: Option<&str>) {
        let Some(find) = self.find_mut(side) else {
            return;
        };
        find.counting = false;
        find.pending = 0;
        if let Some(follow) = find.follow.take() {
            self.unfollow(follow);
        }
    }

    /// Asks the server. `moves` brings the answered hit into sight.
    fn find_ask(&mut self, side: Option<&str>, moves: bool) {
        self.find_give_up(side);
        let provider = self
            .field_row(side)
            .map(|row| row.selection.instance_id.clone());
        let thread = side.or_else(|| self.thread_id()).map(str::to_owned);
        // Without a connection a call says so at once, and a stream would wait for one.
        let streams = self.server_config().value()["threadFindProgressive"] == true
            && matches!(self.view.connection, Connection::Connected { .. });
        let (Some(thread), Some(find)) = (thread, self.find_mut(side)) else {
            return;
        };
        if find.words.is_empty() {
            return;
        }
        find.searching = true;
        find.failed = false;
        find.stale = false;
        let number = find.number;
        // What find reads is the same in the light and in the dark.
        let dark = true;
        let call = navigate::find_call(
            &thread,
            &find.words,
            dark,
            provider.as_deref(),
            find.start.as_ref(),
            find.offset,
        );
        let beside = side.is_some();
        if !streams {
            self.call(call, move |main, answer| {
                let found = answer.ok().and_then(|answer| navigate::found(&answer));
                main.find_answered((&thread, beside), number, moves, found);
            });
            return;
        }
        let follow = Follow::always(navigate::FIND_STREAM, call.payload);
        let follow = self.follow(follow, move |main, news| match news {
            // Asked anew over another connection: what comes takes the place of what came.
            News::Again => {}
            News::Values(values) => {
                for value in &values {
                    main.find_answered((&thread, beside), number, moves, navigate::found(value));
                }
            }
            News::Ended(_) => {
                let find = main.find_mut(beside.then_some(&*thread));
                if let Some(find) = find.filter(|find| find.number == number) {
                    find.follow = None;
                    // It ended before it had counted.
                    if find.searching {
                        main.find_answered((&thread, beside), number, moves, None);
                    }
                }
            }
        });
        if let Some(find) = self.find_mut(side) {
            find.follow = Some(follow);
        }
    }

    /// An answer to the request `number` in this thread, which is the open one or one `beside` it;
    /// none when it failed. A stream answers twice: with the first hit, which is gone to, and with
    /// the count.
    fn find_answered(
        &mut self,
        (thread, beside): (&str, bool),
        number: u64,
        moves: bool,
        found: Option<Found>,
    ) {
        let side = beside.then_some(thread);
        let items = self
            .conversation_of(side)
            .map(|thread| Arc::clone(&thread.items));
        if !beside && self.navigate.thread.as_deref() != Some(thread) {
            return;
        }
        let Some(find) = self.find_mut(side) else {
            return;
        };
        if find.number != number {
            return;
        }
        let counted = found.as_ref().is_none_or(|one| one.complete != Some(false));
        // A count that is asked for behind the user's back shows only when it is whole.
        if !counted && !moves {
            return;
        }
        // The hit that was gone to ahead of this count: the reader may have scrolled on since.
        let went = std::mem::replace(&mut find.counting, !counted)
            && found.as_ref().is_some_and(|found| found.hit == find.hit);
        let pending = if counted {
            find.searching = false;
            std::mem::take(&mut find.pending)
        } else {
            find.pending
        };
        let Some(found) = found else {
            // A count that failed behind the user's back leaves what is there.
            if moves {
                find.failed = true;
                find.found = None;
            }
            return;
        };
        find.items = items;
        find.index = found.active_index;
        find.hit.clone_from(&found.hit);
        find.found = Some(found);
        // A quiet count, asked because a page of older turns came, leaves a way that is
        // still being gone: a hit far back takes several pages.
        find.reveal = ((moves && !went) || find.reveal) && find.hit.is_some();
        if find.hit.is_none() {
            find.row = None;
        }
        if pending == 0 {
            self.find_reveal(side);
        } else {
            self.find_go_by(side, pending);
        }
    }

    /// Goes to the hit after or before. Returns true when there was something to step from.
    pub fn step_find(&mut self, side: Option<&str>, forward: bool) -> bool {
        let delta = if forward { 1 } else { -1 };
        let Some(find) = self.find_mut(side) else {
            return false;
        };
        if !find.steps() {
            return false;
        }
        if find.counting {
            // The count says where that is.
            find.pending += delta;
            return true;
        }
        self.find_go_by(side, delta);
        true
    }

    /// Goes `delta` hits on from the one that is shown.
    fn find_go_by(&mut self, side: Option<&str>, delta: i64) {
        let Some(find) = self.find_mut(side) else {
            return;
        };
        let Some(found) = &find.found else {
            return;
        };
        if found.total_matches == 0 {
            return;
        }
        let next = navigate::step_index(find.index, found.total_matches, delta);
        find.number += 1;
        // Behind a request that is under way the steps add up.
        if !find.searching
            && let Some(hit) = found.listed(next)
        {
            find.index = next;
            find.hit = Some(hit);
            find.reveal = true;
            self.find_reveal(side);
            return;
        }
        if find.searching {
            find.offset += delta;
        } else {
            find.start = find.hit.as_ref().map(|hit| Start {
                entry: hit.entry.clone(),
                occurrence: hit.occurrence,
            });
            find.offset = delta;
        }
        self.find_ask(side, true);
    }

    /// Asks again after a search that failed.
    pub fn retry_find(&mut self, side: Option<&str>) {
        if let Some(find) = self.find_mut(side) {
            find.number += 1;
        }
        self.find_ask(side, true);
    }

    /// Brings the shown hit into sight: opens the fold it is in, or loads older turns.
    fn find_reveal(&mut self, side: Option<&str>) {
        let Some(find) = self.find_of(side).filter(|find| find.reveal) else {
            return;
        };
        let Some(entry) = find.hit.as_ref().map(|hit| hit.entry.clone()) else {
            return;
        };
        if let Some(way) = self.way_mut(side) {
            way.place = None;
        }
        let Some(thread) = self.conversation_of(side) else {
            return;
        };
        let at = (thread.items.iter()).position(|item| entry_of(item) == Some(&*entry));
        let Some(at) = at else {
            match (side, thread.older) {
                (None, Older::More) => {
                    self.load_older();
                }
                (None, Older::Loading) => {}
                // A side chat is asked for as a whole, and has no older turns to load.
                _ => self.found_nowhere(side),
            }
            return;
        };
        let key = thread.items[at].id.clone();
        // Before the row is opened: that folds anew, and comes by here again.
        if let Some(find) = self.find_mut(side) {
            find.reveal = false;
            find.row = Some(key.clone());
        }
        self.open_to(side, at);
        self.open_hit(side, &key);
        self.scrolls(side, Scroll::Hit(key));
    }

    /// Goes to a row of the conversation.
    pub(crate) fn go_to_row(&mut self, key: &str) {
        self.scrolls(None, Scroll::Hit(key.to_owned()));
    }

    /// Opens the row of the shown hit, when the words may be in a part of it that is folded: a
    /// long message, what an agent or a task sent, an answered question, the script of a
    /// workflow's own thread.
    fn open_hit(&mut self, side: Option<&str>, key: &str) {
        let item = self
            .conversation_of(side)
            .and_then(|thread| (thread.items.iter()).find(|item| item.id == key));
        let script = item
            .filter(|_| side.is_none())
            .and_then(|item| self.opening_of(item));
        if let Some(opening) = script {
            if !opening.full {
                self.toggle_opening_script();
            }
            return;
        }
        let folds = self.conversation_of(side).is_some_and(|thread| {
            (thread.items.iter()).any(|item| {
                item.id == key && matches!(item.kind, Kind::User { .. } | Kind::Question(_))
            })
        });
        if folds && !self.open.contains(key) {
            self.toggle(key);
        }
    }

    /// The hit is in nothing that can be shown.
    fn found_nowhere(&mut self, side: Option<&str>) {
        if let Some(find) = self.find_mut(side) {
            find.reveal = false;
            find.row = None;
        }
    }
}
