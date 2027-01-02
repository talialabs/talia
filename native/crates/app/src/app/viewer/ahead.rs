//! The pictures of the rows above and below the screen, got before somebody scrolls there.
//!
//! By the rows of the thread and not by what is drawn: the list makes its rows half a window ahead
//! only, which at a wheel's speed is no time at all on a slow line.
//!
//! A server on this computer costs nobody's line, so its pictures are got early in both directions.
//! With any other one, what is on the screen is got first. Then what lies within [`MARGIN`] of it,
//! so that a first move from rest shows no empty box, and nothing further while the thread is only
//! looked at. A scroll gets one or two on the side it goes to, and no more than [`AT_ONCE`] that
//! came onto the conversation's screen are on their way at a time.
//!
//! What is on the screen is known once its row was drawn, and a frame can be slow. A thread that
//! opens at its end shows its last rows for certain, so their pictures are asked for as soon as it
//! is here ([`Main::get_pictures_at_end`]).

use std::ops::Range;
use std::rc::Rc;

use rune::{El, IntersectionEntry, IntersectionSpec, ScrollPos, Tx, el};
use talia_native_client::attached;
use talia_native_client::connection::State as Connection;
use talia_native_client::routes;
use talia_native_client::thread::Kind;
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;

use super::{Answer, Origin, attached_key, kept, named_by, pictured, tool_key};
use crate::app::conversation::Loaded;
use crate::app::{App, Entry, Main};
use crate::pane_view;
use crate::rows::heads;
use crate::thread::{SCROLL, estimate};

/// So many pictures each way.
const AHEAD: usize = 8;
/// And no further than this many rows.
const ROWS: usize = 40;
/// How many are on their way at a time: who scrolls meanwhile waits for these at most.
const BESIDE: usize = 2;
/// How many on the screen may be on their way from another computer before the next one waits. So a
/// flick through many asks for these, and then for those where it ends.
const AT_ONCE: usize = 3;
/// A scroll by hand that has not moved for this long has stopped.
const STOPPED: Millis = 250;
/// How far above and below the screen a picture of another computer is got too, in points: T3
/// Code's list draws rows so far beyond it (`drawDistance`).
const MARGIN: f32 = 250.0;
/// What stands under the last row of a conversation at most, such as the pill over the field.
const UNDER: f32 = 60.0;
/// How tall the pictures of a sent message are, as [`estimate`] has it.
const SENT: f32 = 200.0;
/// How tall a picture of an answer is: a screenshot of 16 to 10. A taller one brings the next one up
/// further off than is thought, by less than [`MARGIN`].
const NAMED: f32 = 300.0;

/// What has pictures within [`MARGIN`] that were not asked for from there, each by a name of its
/// own and with what asks for them; the first to come so near stands first.
pub(super) type Near = Vec<(String, Rc<dyn Fn(&mut Main)>)>;

/// `shown`, which has pictures that `want` asks for, so that another computer's are also got when
/// it comes near the conversation's screen ([`Main::get_pictures_ahead`]). A server on this
/// computer gets further ahead by the rows.
pub(crate) fn when_near(
    main: &Main,
    shown: El,
    name: String,
    want: impl Fn(&mut Main) + 'static,
) -> El {
    if main.is_on_this_computer() {
        return shown;
    }
    let pane = main.pane();
    let want: Rc<dyn Fn(&mut Main)> = Rc::new(want);
    let gone = name.clone();
    let margin = [MARGIN, 0.0, MARGIN, 0.0];
    // Over all of it, and no press or pointer meets it.
    let around = el()
        .key("near")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .inert();
    let around = around
        .on_intersection(
            IntersectionSpec::new().root(SCROLL).root_margin(margin),
            move |app: &mut App, entry: IntersectionEntry, tx: &mut Tx| {
                tx.request_poll();
                let want = entry.is_intersecting.then(|| want.clone());
                pane_view::act_in(app, pane, |app| {
                    if let Some(main) = app.main_mut() {
                        main.seen.near.retain(|(other, _)| *other != name);
                        let near = want.map(|want| (name.clone(), want));
                        main.seen.near.extend(near);
                    }
                });
            },
        )
        // A row can be gone before it is said to have left.
        .on_unmount(move |app: &mut App, _: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.seen.near.retain(|(other, _)| *other != gone);
                }
            });
        });
    shown.child(around)
}

/// [`when_near`] for the pictures of a sent message.
pub(crate) fn sent_when_near(main: &Main, shown: El, ids: &[String]) -> El {
    let Some(first) = ids.first() else {
        return shown;
    };
    let (name, ids) = (attached_key(first), ids.to_vec());
    when_near(main, shown, name, move |main| {
        main.want_sent_pictures(None, &ids)
    })
}

/// How the conversation is scrolled by hand.
#[derive(Default)]
pub(in crate::app) struct Scrolled {
    /// The offset and the largest one, as the list said them last.
    last: Option<(f32, f32)>,
    /// How far each move of the last [`STOPPED`] went, down as a positive way.
    lately: Vec<(Millis, f32)>,
    /// The height of what is seen.
    view: f32,
}

impl Scrolled {
    /// Takes in where the list stands. True when a scroll begins, or turns.
    fn moved(&mut self, [offset, max, view]: [f32; 3], by_hand: bool, now: Millis) -> bool {
        let before = self.heading(now).map(|(up, _)| up);
        let Some((was, end)) = self.last.replace((offset, max)) else {
            return false;
        };
        // What comes in above, as older messages, moves the offset and the largest one alike.
        let (by, from_end) = (offset - was, offset - was - (max - end));
        let by = if by.abs() < from_end.abs() {
            by
        } else {
            from_end
        };
        if !by_hand || by.abs() < 0.5 {
            return false;
        }
        self.lately.retain(|(at, _)| now - at < STOPPED);
        self.lately.push((now, by));
        self.view = view;
        before != self.heading(now).map(|(up, _)| up)
    }

    /// Whether it goes up, and how many pictures beyond the screen it is likely to reach; none once
    /// it has stopped. Two when it goes faster than two screens a second.
    fn heading(&self, now: Millis) -> Option<(bool, usize)> {
        let &(at, by) = self.lately.last()?;
        if now - at >= STOPPED {
            return None;
        }
        let lately = self.lately.iter().filter(|(at, _)| now - at < STOPPED);
        let gone: f32 = lately.map(|(_, by)| by.abs()).sum();
        let many = if gone > self.view / 2.0 { 2 } else { 1 };
        Some((by < 0.0, many))
    }
}

#[derive(Clone)]
enum Next {
    /// Of a message, by its attachment.
    Sent(String),
    /// Of an answer or a step, by what it is kept under.
    Named(String, Origin),
}

impl Next {
    fn name(&self) -> String {
        match self {
            Self::Sent(id) => attached_key(id),
            Self::Named(key, _) => key.clone(),
        }
    }
}

impl Main {
    /// Goes on with them, in all panes.
    pub(in crate::app) fn get_pictures_ahead(&mut self, now: Millis) {
        let (mut ahead, mut seen) = (0, 0);
        self.every_pane(|main| {
            main.seen.looked = main.navigate.seen.clone();
            for name in main.pictures_under_way() {
                if main.seen.ahead.contains(&name) {
                    ahead += 1;
                } else {
                    seen += 1;
                }
            }
        });
        if !self.is_on_this_computer() {
            self.get_pictures_of_elsewhere(ahead, seen, now);
            return;
        }
        // A slow line belongs to what is looked at.
        if seen > 0 {
            return;
        }
        self.every_pane(|main| {
            while ahead < BESIDE
                && let Some(next) = main.next_ahead()
            {
                main.get_early(next);
                ahead += 1;
            }
        });
    }

    /// First those on the screen that waited for room, then those just beyond it, then, while
    /// somebody scrolls, those that they are about to reach. `ahead` and `seen` are on their way.
    fn get_pictures_of_elsewhere(&mut self, ahead: usize, seen: usize, now: Millis) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        let mut under_way = ahead + seen;
        self.every_pane(|main| {
            while under_way < AT_ONCE
                && let Some(next) = main.next_held()
            {
                main.seen.held.remove(&next.name());
                main.begin_picture(next);
                under_way += 1;
            }
        });
        // What is on the screen has the line to itself until it is here.
        if under_way > ahead {
            return;
        }
        self.every_pane(|main| {
            while under_way < BESIDE && !main.seen.near.is_empty() {
                let (_, want) = main.seen.near.remove(0);
                let before = main.pictures_under_way().len();
                want(main);
                let now = main.pictures_under_way();
                under_way += now.len().saturating_sub(before);
                // Nothing that is on its way here is in sight: these are got early.
                main.seen.ahead.extend(now);
            }
        });
        self.every_pane(|main| {
            let Some((up, many)) = main.seen.scrolled.heading(now) else {
                return;
            };
            while under_way < BESIDE
                && let Some(next) = main.next_toward(up, many)
            {
                main.get_early(next);
                under_way += 1;
            }
        });
    }

    /// The thread that opens is here, and it opens at its end: asks for the pictures that will be
    /// on the screen there, before anything of it was drawn. By how tall the rows are at a guess,
    /// so what stands higher than that is asked for once it is seen, as every other.
    pub(in crate::app) fn get_pictures_at_end(&mut self) {
        if self.aside || !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        let room = AT_ONCE.saturating_sub(self.pictures_under_way().len());
        for next in self.pictures_at_end().into_iter().take(room) {
            if self.is_unasked(&next) {
                self.begin_picture(next);
            }
        }
    }

    /// The last ones first. None while it is not known how tall the conversation is.
    fn pictures_at_end(&self) -> Vec<Next> {
        let tall = self.navigate.size.1;
        let cwd = self.folder_of(None);
        let mut found = Vec::new();
        let mut under = UNDER;
        for Entry { row, .. } in self.rows.iter().rev() {
            let Some((words, picture)) = heights(row) else {
                break;
            };
            under += words;
            for next in pictures_of(row, cwd.as_deref()).into_iter().rev() {
                if under >= tall {
                    return found;
                }
                found.push(next);
                under += picture;
            }
            if under >= tall {
                break;
            }
        }
        found
    }

    fn begin_picture(&mut self, next: Next) {
        match next {
            Next::Sent(id) => self.load_picture(id),
            Next::Named(key, origin) => self.want_picture(None, key, origin),
        }
    }

    /// Before it is seen.
    fn get_early(&mut self, next: Next) {
        let name = next.name();
        self.begin_picture(next);
        self.seen.ahead.insert(name);
    }

    /// Whether the server is this computer's: what is got early takes nobody's line. An address of
    /// a home network is not taken for that: a VPN gives the same ones, over any line. There is a
    /// way in use from the first connection on; before it nothing is got ahead anyway.
    pub(in crate::app) fn is_on_this_computer(&self) -> bool {
        let way = self.view.way.as_ref();
        way.is_none_or(|way| routes::Kind::of(&way.saved) == routes::Kind::Loopback)
    }

    /// The list has moved. True when a scroll began or turned that pictures are to be got for.
    pub(crate) fn pictures_scrolled(&mut self, at: &ScrollPos, by_hand: bool, now: Millis) -> bool {
        let at = [at.offset[1], at.max[1], at.viewport[1]];
        self.seen.scrolled.moved(at, by_hand, now) && !self.is_on_this_computer()
    }

    /// Whether a picture that the conversation asks for waits: the line to another computer is
    /// full. Only one that [`Self::next_held`] finds again by its row does, so one whose row has
    /// left the screen by then is not asked for. What is asked for from `beside` the conversation
    /// never waits, also where the conversation has it too: no row would bring it back there.
    pub(in crate::app) fn holds_back(&mut self, beside: Option<&str>, name: &str) -> bool {
        if beside.is_some()
            || self.is_on_this_computer()
            || self.pictures_under_way().len() < AT_ONCE
        {
            return false;
        }
        // Also a little beyond the screen: the list tells of its rows a moment after a picture
        // of them has come onto it.
        let waits = self.pictures_around(ROWS).any(|next| next.name() == name);
        if waits {
            // It is waited for now, also if it was asked for early once, in vain.
            self.seen.look_at(name);
            self.seen.held.insert(name.to_owned());
        }
        waits
    }

    /// Of the rows on the screen and `more` to either side.
    fn pictures_around(&self, more: usize) -> impl Iterator<Item = Next> {
        let cwd = self.folder_of(None);
        let rows = self.rows_on_screen().and_then(|seen| {
            let around = seen.start.saturating_sub(more)..(seen.end + more).min(self.rows.len());
            self.rows.get(around)
        });
        let rows = rows.unwrap_or_default().iter();
        rows.flat_map(move |entry| pictures_of(&entry.row, cwd.as_deref()))
    }

    /// The names of the conversation's pictures: those of the rows on the screen, and the others.
    /// All are on it while it is not known which rows are.
    pub(super) fn pictures_by_sight(&self) -> (Vec<String>, Vec<String>) {
        let cwd = self.folder_of(None);
        let on_screen = self.rows_on_screen().unwrap_or(0..self.rows.len());
        let (mut seen, mut far) = (Vec::new(), Vec::new());
        for (at, entry) in self.rows.iter().enumerate() {
            let to = match on_screen.contains(&at) {
                true => &mut seen,
                false => &mut far,
            };
            let pictures = pictures_of(&entry.row, cwd.as_deref());
            to.extend(pictures.iter().map(Next::name));
        }
        (seen, far)
    }

    fn next_held(&self) -> Option<Next> {
        if self.seen.held.is_empty() {
            return None;
        }
        { self.pictures_around(0) }
            .find(|next| self.seen.held.contains(&next.name()) && self.is_unasked(next))
    }

    /// The nearest that nobody asked for among the `many` next ones on the side the scroll goes to.
    fn next_toward(&self, up: bool, many: usize) -> Option<Next> {
        let seen = self.rows_on_screen()?;
        let cwd = self.folder_of(None);
        let of = |entry: &Entry| {
            let mut pictures = pictures_of(&entry.row, cwd.as_deref());
            if up {
                pictures.reverse();
            }
            pictures
        };
        let (edge, beyond): (usize, Vec<&Entry>) = if up {
            let above = self.rows.get(..seen.start)?.iter().rev();
            (seen.start, above.take(ROWS).collect())
        } else {
            let below = self.rows.get(seen.end..)?.iter();
            (seen.end.checked_sub(1)?, below.take(ROWS).collect())
        };
        // Of the row at the edge only what has not come into sight: the rest is not ahead.
        let edge = self.rows.get(edge).map(of).unwrap_or_default();
        { edge.into_iter() }
            .filter(|next| self.is_unasked(next))
            .chain(beyond.into_iter().flat_map(of))
            .take(many)
            .find(|next| self.is_unasked(next))
    }

    /// The rows that the list says are on the screen are those of this moment.
    pub(crate) fn rows_are_placed(&mut self) {
        let seen = self.navigate.seen.clone();
        // What stands over the first message stays there, or goes, when others come before it.
        let is_head = |at: &usize| {
            let down_to = self.rows.get(..=*at).unwrap_or_default();
            heads(down_to.iter().map(|entry| &entry.row))
        };
        let over = seen.clone().take_while(is_head).count();
        let first = self.rows.get(seen.start + over);
        self.seen.first = first.map(|entry| (entry.row.key().to_owned(), over));
    }

    /// Somebody has scrolled on since it was last looked for what is ahead.
    pub(crate) fn sees_other_rows(&self) -> bool {
        self.seen.looked != self.navigate.seen
    }

    /// The rows on the screen, also when others came before them since the list told of them.
    pub(in crate::app) fn rows_on_screen(&self) -> Option<Range<usize>> {
        let (seen, (first, over)) = (&self.navigate.seen, self.seen.first.as_ref()?);
        let is_first = |entry: &Entry| entry.row.key() == *first;
        let start = if self.rows.get(seen.start + over).is_some_and(is_first) {
            seen.start
        } else {
            self.rows.iter().position(is_first)?.saturating_sub(*over)
        };
        Some(start..(start + seen.len()).min(self.rows.len()))
    }

    fn pictures_under_way(&self) -> Vec<String> {
        let sent = { self.sent_pictures().iter() }
            .filter(|(_, one)| matches!(one, Loaded::Loading))
            .map(|(id, _)| attached_key(id));
        let named = { self.seen.answers.iter() }
            .filter(|(_, one)| matches!(one, Answer::Loading))
            .map(|(key, _)| key.clone());
        sent.chain(named).collect()
    }

    /// The nearest that nobody asked for, above or below. What lies behind was mostly seen. For
    /// a server on this computer.
    fn next_ahead(&self) -> Option<Next> {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return None;
        }
        let seen = self.rows_on_screen()?;
        let cwd = self.folder_of(None);
        let of = |entry: &Entry| pictures_of(&entry.row, cwd.as_deref());
        let up = |entry: &Entry| of(entry).into_iter().rev();
        let (before, below) = self.rows.split_at(seen.end);
        let (above, shown) = before.split_at(seen.start);
        let above: Vec<Next> = { above.iter().rev().take(ROWS) }
            .flat_map(up)
            .take(AHEAD)
            .collect();
        let below: Vec<Next> = below.iter().take(ROWS).flat_map(of).take(AHEAD).collect();
        // A row can be on the screen with its words only.
        { shown.iter().rev().flat_map(up) }
            .chain((0..AHEAD).flat_map(|at| {
                let both = [above.get(at), below.get(at)];
                both.into_iter().flatten().cloned()
            }))
            .find(|next| self.is_unasked(next))
    }

    /// Once is enough: one that was lost with the connection is asked for again when it is seen.
    fn is_unasked(&self, next: &Next) -> bool {
        !self.seen.ahead.contains(&next.name())
            && match next {
                Next::Sent(id) => matches!(self.sent_pictures().get(id), Some(Loaded::Waiting)),
                Next::Named(key, _) => !self.seen.answers.contains_key(key),
            }
    }
}

/// How tall a row is without its pictures, and each of those. None where only drawing it tells.
fn heights(row: &Row) -> Option<(f32, f32)> {
    let whole = estimate(row);
    match row {
        Row::Viewed { .. } => Some((0.0, whole)),
        Row::Item(item) => match &item.kind {
            Kind::User { attachments, .. } if !attachments.is_empty() => Some((whole - SENT, SENT)),
            Kind::User { .. }
            | Kind::Assistant { .. }
            | Kind::Plan { .. }
            | Kind::SentMessage(_)
            | Kind::Tool(_) => Some((whole, NAMED)),
            _ => None,
        },
        Row::Answer(_)
        | Row::Meta { .. }
        | Row::Group { .. }
        | Row::Member(_)
        | Row::Fold { .. }
        | Row::Thinking { .. }
        | Row::Working { .. } => Some((whole, NAMED)),
        _ => None,
    }
}

/// What a row shows, from its top. Not what an opened step shows: that is got when it is seen.
fn pictures_of(row: &Row, cwd: Option<&str>) -> Vec<Next> {
    let item = match row {
        Row::Item(item) | Row::Answer(item) | Row::Member(item) => item,
        Row::Viewed { pictures, .. } => {
            let there = pictures.iter().filter(|picture| !picture.pending);
            let named = there.map(|picture| {
                let origin = Origin::Viewed {
                    item: picture.item.clone(),
                    path: picture.path.clone(),
                };
                Next::Named(kept(None, &tool_key(&origin)), origin)
            });
            return named.collect();
        }
        _ => return Vec::new(),
    };
    let (sent, words) = match &item.kind {
        Kind::User {
            attachments, text, ..
        } => (attached::attached(attachments), text.as_str()),
        Kind::Question(asked) => (attached::attached(&asked.files), ""),
        Kind::Assistant {
            text,
            streaming: false,
        }
        | Kind::Plan {
            text,
            streaming: false,
        }
        | Kind::SentMessage(text) => (Vec::new(), text.as_str()),
        _ => return Vec::new(),
    };
    let named = if words.contains("![") {
        named_by(words)
    } else {
        Vec::new()
    };
    let sent = sent.into_iter().filter(|one| one.picture);
    let named = named.into_iter().filter(|source| pictured(source, cwd));
    sent.map(|one| Next::Sent(one.id))
        .chain(named.map(|source| {
            let origin = Origin::Named {
                item: String::new(),
                source: source.clone(),
            };
            Next::Named(kept(None, &source), origin)
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: f32 = 800.0;
    const END: f32 = 5_000.0;

    fn at_end() -> Scrolled {
        let mut scrolled = Scrolled::default();
        scrolled.moved([END, END, VIEW], false, 0);
        scrolled
    }

    #[test]
    fn a_slow_scroll_reaches_one_and_a_fast_one_two_until_it_stops() {
        let mut scrolled = at_end();
        assert_eq!(scrolled.heading(0), None);
        assert!(
            scrolled.moved([END - 100.0, END, VIEW], true, 1_000),
            "it begins"
        );
        assert_eq!(scrolled.heading(1_000), Some((true, 1)));
        assert!(
            !scrolled.moved([END - 450.0, END, VIEW], true, 1_100),
            "it goes on"
        );
        assert_eq!(scrolled.heading(1_100), Some((true, 2)));
        // The first move is too long ago to count.
        assert_eq!(scrolled.heading(1_250), Some((true, 1)));
        assert_eq!(scrolled.heading(1_349), Some((true, 1)));
        assert_eq!(scrolled.heading(1_350), None);
        assert!(
            scrolled.moved([END - 400.0, END, VIEW], true, 1_400),
            "it begins anew"
        );
        assert_eq!(scrolled.heading(1_400), Some((false, 1)));
        assert!(
            scrolled.moved([END - 500.0, END, VIEW], true, 1_410),
            "it turns"
        );
    }

    #[test]
    fn what_the_app_moves_and_what_comes_in_above_is_no_scroll() {
        let mut scrolled = at_end();
        assert!(
            !scrolled.moved([END - 500.0, END, VIEW], false, 100),
            "a jump"
        );
        assert_eq!(scrolled.heading(100), None);
        // Older messages come in above while the wheel goes up.
        let taller = END + 2_000.0;
        assert!(scrolled.moved([taller - 540.0, taller, VIEW], true, 200));
        assert_eq!(scrolled.heading(200), Some((true, 1)));
        // An answer grows below while it goes up.
        let taller = taller + 2_000.0;
        assert!(!scrolled.moved([END + 1_420.0, taller, VIEW], true, 210));
        assert_eq!(scrolled.heading(210), Some((true, 1)));
    }
}
