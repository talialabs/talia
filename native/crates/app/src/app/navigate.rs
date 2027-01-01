//! Getting around in a long thread: what of it is in sight, the way to its end, from one message
//! of the user to the next, and find in the thread. One [`State`] is for one view of a thread.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use rune::{ScrollAnchor, ScrollPos, TextEdit, WakeKey};
use talia_native_client::Follow;
use talia_native_client::earlier::{Earlier, Place};
use talia_native_client::navigate::{self, Found, Hit, Start};
use talia_native_client::requests::Reply;
use talia_native_client::thread::{Item, Kind, Older};
use talia_native_client::time::Millis;

use super::*;
use crate::group_box::{Top, top_of};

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
    /// How far the conversation's end was below what showed, and the size of that, when it was
    /// last told of.
    rested: Option<(f32, [f32; 2])>,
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

impl Main {
    /// The rows have changed, or the thread that is shown.
    pub(super) fn navigate_refold(&mut self) {
        let thread = self.thread_id().map(str::to_owned);
        if self.navigate.thread != thread {
            self.navigate.thread = thread;
            self.find_give_up();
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
        let turns: Vec<usize> = (self.rows.iter().enumerate())
            .filter(|(_, entry)| {
                matches!(&entry.row, Row::Item(item) if matches!(item.kind, Kind::User { .. }))
            })
            .map(|(index, _)| index)
            .collect();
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
        self.navigate.turns = turns.into();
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
        let items = self.thread().map(|thread| Arc::clone(&thread.items));
        if let Some(find) = &mut self.navigate.find
            && !find.words.is_empty()
            && let (Some(before), Some(now)) = (&find.items, &items)
            && !Arc::ptr_eq(before, now)
        {
            find.stale = true;
        }
        self.find_reveal();
        self.earlier_goes_on();
    }

    /// The conversation has moved, or its size has changed. True when it was at its end and has
    /// lost it to what opened beside or under it: it goes there again
    /// (`keepEndOnViewportResize`).
    pub(crate) fn lost_end(&mut self, at: &ScrollPos, by_hand: bool) -> bool {
        let gap = at.max[1] - at.offset[1];
        let before = self.navigate.rested.replace((gap, at.viewport));
        let Some((was, [width, height])) = before.filter(|(was, _)| !by_hand && *was <= NEAR_END)
        else {
            return false;
        };
        let other_width = (at.viewport[0] - width).abs() > 0.5;
        let lower = height - at.viewport[1] > 0.5;
        // By a line of the message field the rows glide.
        (other_width && gap > 1.0 && gap > was) || (lower && gap > NEAR_END)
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
        if near_end(at) {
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

    /// The row that stands at `number` of the overview.
    fn turn_row(&self, number: usize) -> Option<&Entry> {
        self.rows.get(*self.navigate.turns.get(number)?)
    }

    /// The message of the overview whose turn is being read.
    #[must_use]
    pub fn current_turn(&self) -> Option<usize> {
        navigate::current_index(&self.navigate.seen, &self.navigate.turns)
    }

    /// The message before or after the one being read; none at an end.
    #[must_use]
    pub fn turn_beside(&self, forward: bool) -> Option<usize> {
        let current = self.current_turn()?;
        if forward {
            let next = current + 1;
            (self.navigate.away && next < self.navigate.turns.len()).then_some(next)
        } else {
            current.checked_sub(1)
        }
    }

    /// Goes to the message at `number` of the overview.
    pub fn go_to_turn(&mut self, number: usize) {
        if let Some(key) = self
            .turn_row(number)
            .map(|entry| entry.row.key().to_owned())
        {
            self.stay();
            self.navigate.scroll = Some(Scroll::Top(key));
        }
    }

    /// Goes to the message before or after. False when there is none.
    pub fn step_turn(&mut self, forward: bool) -> bool {
        let next = self.turn_beside(forward);
        if let Some(number) = next {
            self.go_to_turn(number);
        }
        next.is_some()
    }

    /// Goes to the end.
    pub fn go_to_end(&mut self) {
        self.stay();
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
    pub fn take_scroll(&mut self) -> Option<Scroll> {
        self.navigate.scroll.take()
    }

    /// Whether the server finds in threads, and there is a thread to find in.
    #[must_use]
    pub fn finds(&self) -> bool {
        self.thread().is_some() && self.server_config().value()["threadFind"] == true
    }

    /// Opens find. Open already, it starts again from what is in sight. False when the server
    /// cannot.
    pub fn open_find(&mut self, now: Millis) -> bool {
        if !self.finds() {
            return false;
        }
        self.navigate.hover = None;
        let start = self.find_position();
        let opens = self.navigate.find.is_none();
        let find = self.navigate.find.get_or_insert_with(Find::new);
        let length = find.query.text.len();
        find.query.set_selection(0, length);
        if !find.words.is_empty() {
            find.start = start;
            find.offset = 0;
            find.number += 1;
            find.due = Some(now);
        }
        // What the pill says instead can be found in the conversation meanwhile.
        if opens {
            self.refold();
        }
        true
    }

    pub fn close_find(&mut self) {
        self.find_give_up();
        if self.navigate.find.take().is_some() {
            self.refold();
        }
    }

    /// The first message, plan or card in sight: where a new search starts.
    fn find_position(&self) -> Option<Start> {
        let rows = self.rows.get(self.navigate.seen.start..)?;
        let entry = rows.iter().find_map(|entry| match &entry.row {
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
        let start = self.find_position();
        let find = self.navigate.find.as_mut()?;
        let words = navigate::find_query(&find.query.text);
        if words == find.words {
            return find.due;
        }
        self.find_give_up();
        let find = self.navigate.find.as_mut()?;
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
        let find = self.navigate.find.as_mut()?;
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
            self.find_ask(false);
        } else {
            self.find_ask(true);
        }
        None
    }

    /// Nobody waits any longer for what was asked: the server may stop.
    fn find_give_up(&mut self) {
        let Some(find) = self.navigate.find.as_mut() else {
            return;
        };
        find.counting = false;
        find.pending = 0;
        if let Some(follow) = find.follow.take() {
            self.unfollow(follow);
        }
    }

    /// Asks the server. `moves` brings the answered hit into sight.
    fn find_ask(&mut self, moves: bool) {
        self.find_give_up();
        let provider = self
            .thread_row()
            .map(|row| row.selection.instance_id.clone());
        let thread = self.thread_id().map(str::to_owned);
        // Without a connection a call says so at once, and a stream would wait for one.
        let streams = self.server_config().value()["threadFindProgressive"] == true
            && matches!(self.view.connection, Connection::Connected { .. });
        let (Some(thread), Some(find)) = (thread, self.navigate.find.as_mut()) else {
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
        if !streams {
            self.call(call, move |main, answer| {
                let found = answer.ok().and_then(|answer| navigate::found(&answer));
                main.find_answered(&thread, number, moves, found);
            });
            return;
        }
        let follow = Follow::always(navigate::FIND_STREAM, call.payload);
        let follow = self.follow(follow, move |main, news| match news {
            // Asked anew over another connection: what comes takes the place of what came.
            News::Again => {}
            News::Values(values) => {
                for value in &values {
                    main.find_answered(&thread, number, moves, navigate::found(value));
                }
            }
            News::Ended(_) => {
                let find = main.navigate.find.as_mut();
                if let Some(find) = find.filter(|find| find.number == number) {
                    find.follow = None;
                    // It ended before it had counted.
                    if find.searching {
                        main.find_answered(&thread, number, moves, None);
                    }
                }
            }
        });
        if let Some(find) = self.navigate.find.as_mut() {
            find.follow = Some(follow);
        }
    }

    /// An answer to the request `number` in `thread`; none when it failed. A stream answers twice:
    /// with the first hit, which is gone to, and with the count.
    fn find_answered(&mut self, thread: &str, number: u64, moves: bool, found: Option<Found>) {
        let items = self.thread().map(|thread| Arc::clone(&thread.items));
        if self.navigate.thread.as_deref() != Some(thread) {
            return;
        }
        let Some(find) = self.navigate.find.as_mut() else {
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
            self.find_reveal();
        } else {
            self.find_go_by(pending);
        }
    }

    /// Goes to the hit after or before. Returns true when there was something to step from.
    pub fn step_find(&mut self, forward: bool) -> bool {
        let delta = if forward { 1 } else { -1 };
        let Some(find) = self.navigate.find.as_mut() else {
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
        self.find_go_by(delta);
        true
    }

    /// Goes `delta` hits on from the one that is shown.
    fn find_go_by(&mut self, delta: i64) {
        let Some(find) = self.navigate.find.as_mut() else {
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
            self.find_reveal();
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
        self.find_ask(true);
    }

    /// Asks again after a search that failed.
    pub fn retry_find(&mut self) {
        if let Some(find) = self.navigate.find.as_mut() {
            find.number += 1;
        }
        self.find_ask(true);
    }

    /// Brings the shown hit into sight: opens the fold it is in, or loads older turns.
    fn find_reveal(&mut self) {
        let Some(find) = self.navigate.find.as_ref().filter(|find| find.reveal) else {
            return;
        };
        let Some(entry) = find.hit.as_ref().map(|hit| hit.entry.clone()) else {
            return;
        };
        self.stay();
        let Some(thread) = self.thread() else {
            return;
        };
        let at = (thread.items.iter()).position(|item| entry_of(item) == Some(&*entry));
        let Some(at) = at else {
            match thread.older {
                Older::More => {
                    self.load_older();
                }
                Older::Loading => {}
                _ => self.found_nowhere(),
            }
            return;
        };
        let key = thread.items[at].id.clone();
        // Before the row is opened: that folds anew, and comes by here again.
        if let Some(find) = self.navigate.find.as_mut() {
            find.reveal = false;
            find.row = Some(key.clone());
        }
        self.open_to(at);
        self.open_hit(&key);
        self.navigate.scroll = Some(Scroll::Hit(key));
    }

    /// Goes to a row of the conversation.
    pub(crate) fn go_to_row(&mut self, key: &str) {
        self.stay();
        self.navigate.scroll = Some(Scroll::Hit(key.to_owned()));
    }

    /// Opens the row of the shown hit, when the words may be in a part of it that is folded: a
    /// long message, what an agent or a task sent, an answered question, the script of a
    /// workflow's own thread.
    fn open_hit(&mut self, key: &str) {
        let item = self
            .thread()
            .and_then(|thread| (thread.items.iter()).find(|item| item.id == key));
        let script = item.and_then(|item| self.opening_of(item));
        if let Some(opening) = script {
            if !opening.full {
                self.toggle_opening_script();
            }
            return;
        }
        let folds = self.thread().is_some_and(|thread| {
            (thread.items.iter()).any(|item| {
                item.id == key && matches!(item.kind, Kind::User { .. } | Kind::Question(_))
            })
        });
        if folds && !self.open.contains(key) {
            self.toggle(key);
        }
    }

    /// The hit is in nothing that can be shown.
    fn found_nowhere(&mut self) {
        if let Some(find) = self.navigate.find.as_mut() {
            find.reveal = false;
            find.row = None;
        }
    }
}
