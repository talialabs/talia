//! What is read of a long answer stays where it is when its conversation gets another width, as
//! beside a panel that opens: the words break elsewhere then, and those above it take more lines
//! or fewer.
//!
//! Rune keeps which row stands at the top, and an answer is one row. Its `El::scroll_anchor` would
//! keep the words, but it holds in every commit, also against a fold that opens or closes. So they
//! are noted whenever the conversation has moved, and put back in the frame that has the other
//! width: what reads a layout is drawn again in the commit that changes it, and what is mounted
//! there is heard before that frame is shown. `El::on_layout` and `El::on_scroll_offset_state` are
//! heard too late: their answer shows one frame after the jump.
//!
//! What stands beside a thread is another list in another pane, as by "Move to tab". It is put where
//! the one before it was read in the same way, by [`Lines::left`].
//!
//! Who reads at the end of an answer that is written goes along with it ([`Lines::follow`]).

use std::collections::HashMap;
use std::sync::Arc;

use rune::{El, ScrollAnchor, ScrollPos, ScrollSource, TextHit, Transition, Tx, el};
use talia_native_client::thread::agent::Alone;
use talia_native_client::thread::{Item, RunStatus, RunTimes, ThreadView};

use crate::app::navigate::near_end;
use crate::app::{App, PaneId};
use crate::{group_box, navigate_view};

/// So far under the top edge it looks for the words that stand there. The second is for a top edge
/// between two paragraphs: what is out of sight above it does not count.
const LOOKS: [f32; 2] = [1.0, 30.0];

/// This much under what shows still counts as none (Rune's `AT_BOTTOM`).
const AT_END: f32 = 1.0;
/// After so many drawings a glide that has not begun does not.
const LOOKS_FOR_IT: u8 = 2;

/// A conversation in a pane.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Spot {
    pub(crate) pane: PaneId,
    /// The keys down to what scrolls, the first of which no other pane has.
    pub(crate) timeline: String,
    /// The thread: another one in the same place has other words.
    pub(crate) thread: String,
    /// Of what is read beside a thread, and can go to another pane: [`crate::app::Pane::place`] of
    /// the one it is in.
    pub(crate) place: Option<String>,
}

/// Where the conversations of a server are read, as far as they have been laid out.
#[derive(Default)]
pub(crate) struct Lines(HashMap<PaneId, Vec<Line>>);

struct Line {
    spot: Spot,
    /// What scrolls, in the window.
    rect: [f32; 4],
    /// The width it was drawn with last, in half points.
    wide: Option<u32>,
    /// It stands somewhere above its end.
    rests: bool,
    /// It is on the way to its end, and nothing is read until it is there or the reader takes it.
    to_end: bool,
    /// How much of it lies under what shows.
    under: f32,
    /// It glides to where its end went ([`Lines::follow`]).
    glide: Glide,
    /// What was in it at the last look for that.
    had: Option<Had>,
    held: Option<Held>,
    /// The row at the top edge, for a conversation that can go to another pane: words there are
    /// not always found.
    row: Option<ScrollAnchor>,
    /// Of such a one: the row with the chosen hit of its find, and how far under the top edge the
    /// hit is.
    hit: Option<(String, f32)>,
    put: Put,
}

/// Whether a conversation glides to its new end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Glide {
    #[default]
    No,
    /// It was asked to, so many looks ago. Words that took no room move nothing.
    Asked(u8),
    Goes,
}

/// What a thread says, as far as it makes its conversation longer.
#[derive(Clone)]
pub(crate) struct Had {
    items: Arc<[Arc<Item>]>,
    runs: Arc<[RunTimes]>,
    works: bool,
}

impl Had {
    pub(crate) fn of(thread: &ThreadView) -> Self {
        let runs = thread.runs.iter();
        let alone = thread.alone.as_ref();
        Self {
            items: Arc::clone(&thread.items),
            runs: Arc::clone(&thread.runs),
            works: runs.rev().any(|run| run.status == RunStatus::Running)
                || alone.is_some_and(Alone::is_live),
        }
    }

    /// The agent has said or done more, or has just ended. Earlier messages come above all of it.
    fn goes_on_from(&self, before: &Self) -> bool {
        let first = |had: &Self| had.items.first().map(|item| item.id.clone());
        let same = Arc::ptr_eq(&self.items, &before.items) && Arc::ptr_eq(&self.runs, &before.runs);
        !same && (self.works || before.works) && first(self) == first(before)
    }
}

/// Where a conversation was read in the pane that it has left.
pub(crate) struct Left {
    spot: Spot,
    /// It was somewhere above its end.
    pub(crate) rests: bool,
    held: Option<Held>,
    row: Option<ScrollAnchor>,
    hit: Option<(String, f32)>,
    /// How high it was there.
    pub(crate) high: f32,
}

impl Left {
    /// The pane, by its place.
    pub(crate) fn place(&self) -> Option<&str> {
        self.spot.place.as_deref()
    }

    /// How far under the top edge the hit in this row was.
    pub(crate) fn hit_in(&self, row: &str) -> Option<f32> {
        let (of, top) = self.hit.as_ref()?;
        (of == row).then_some(*top)
    }
}

/// The words at the top edge. Their top is what stays.
struct Held {
    path: String,
    /// From the top edge of what scrolls.
    top: f32,
    bottom: f32,
}

/// Whether what is read has been put back. Until the reader goes on, it is the same that stays at the
/// next width: with fewer lines it may have gone out of sight meanwhile, and a panel that opens
/// again would find other words.
#[derive(Default)]
enum Put {
    #[default]
    No,
    Now,
    /// How far down that was, and how far down one can go.
    At([f32; 2]),
}

impl Lines {
    /// The line of this place, without what it knew of another thread there.
    fn of(&mut self, spot: &Spot) -> &mut Line {
        let lines = self.0.entry(spot.pane).or_default();
        let at = lines
            .iter()
            .position(|line| line.spot.timeline == spot.timeline)
            .unwrap_or_else(|| {
                lines.push(Line {
                    spot: spot.clone(),
                    rect: [0.0; 4],
                    wide: None,
                    rests: false,
                    to_end: false,
                    under: 0.0,
                    glide: Glide::No,
                    had: None,
                    held: None,
                    row: None,
                    hit: None,
                    put: Put::No,
                });
                lines.len() - 1
            });
        let line = &mut lines[at];
        if line.spot.thread != spot.thread {
            line.spot = spot.clone();
            line.rests = false;
            line.to_end = false;
            line.under = 0.0;
            line.glide = Glide::No;
            line.had = None;
            line.held = None;
            line.row = None;
            line.hit = None;
        }
        line
    }

    fn shown(&self, pane: PaneId, timeline: &str) -> Option<&Line> {
        let mut lines = self.0.get(&pane)?.iter();
        lines.find(|line| line.spot.timeline == timeline)
    }

    /// The conversation glides to its end by itself: what reads where it stands takes it for being
    /// there.
    pub(crate) fn glides(&self, pane: PaneId, timeline: &str) -> bool {
        self.shown(pane, timeline)
            .is_some_and(|line| line.glide != Glide::No)
    }

    /// Something else moves it from now on. Whether it did glide, and is not at its end.
    pub(crate) fn stops(&mut self, pane: PaneId, timeline: &str) -> bool {
        let lines = self.0.get_mut(&pane);
        let mut lines = lines.into_iter().flatten();
        let Some(line) = lines.find(|line| line.spot.timeline == timeline) else {
            return false;
        };
        std::mem::take(&mut line.glide) != Glide::No && line.under > AT_END
    }

    /// `has`: what is in the conversation now, called once for every drawing and before it. Who is at
    /// its end goes along with what the agent adds: the new words are there at once, under those that
    /// stand where they were, and all of it goes up to the new end. What comes before it is there
    /// only moves the end: it goes on from where it is, as fast as it was. `may`: nothing speaks
    /// against it now. True when it sets out, and the drawing has to let it.
    pub(crate) fn follow(&mut self, tx: &mut Tx, spot: &Spot, has: Had, may: bool) -> bool {
        // One that was never drawn is at its end at once.
        let lines = self.0.get_mut(&spot.pane).into_iter().flatten();
        let Some(line) = { lines }.find(|line| line.spot == *spot) else {
            return false;
        };
        line.glide = match line.glide {
            Glide::Asked(looks) if looks < LOOKS_FOR_IT => Glide::Asked(looks + 1),
            Glide::Asked(_) => Glide::No,
            glide => glide,
        };
        let before = line.had.replace(has.clone());
        let came = before.is_some_and(|before| has.goes_on_from(&before));
        if !came || !may || line.glide == Glide::Goes || line.under > AT_END {
            return false;
        }
        line.glide = Glide::Asked(0);
        // Held at its end it would be at the new one in the same frame.
        tx.release_stick_bottom(spot.timeline.clone());
        tx.scroll_to_bottom(spot.timeline.clone());
        true
    }

    /// Where the conversation of `spot` was read before it came to this pane, if it is drawn here
    /// for the first time. `shown`: the places that show it now. What another pane goes on showing
    /// has not come from there.
    pub(crate) fn left(&mut self, spot: &Spot, shown: &[String]) -> Option<Left> {
        spot.place.as_ref()?;
        if self.of(spot).wide.is_some() {
            return None;
        }
        let gone = |line: &mut Line| {
            let place = line.spot.place.as_ref();
            line.spot.thread == spot.thread && place.is_some_and(|place| !shown.contains(place))
        };
        let lines = self.0.values_mut();
        let gone: Vec<Line> = lines.flat_map(|lines| lines.extract_if(.., gone)).collect();
        let line = gone.into_iter().next()?;
        Some(Left {
            spot: line.spot,
            rests: line.rests,
            held: line.held,
            row: line.row,
            hit: line.hit,
            high: line.rect[3],
        })
    }

    /// Brings what was read there to the same place here. A new list is at its end by itself.
    pub(crate) fn put_back(&mut self, tx: &mut Tx, spot: &Spot, left: Left) {
        if !left.rests {
            return;
        }
        let here = |path: &str| {
            let rest = path.strip_prefix(&left.spot.timeline)?;
            Some(format!("{}{rest}", spot.timeline))
        };
        let held = left.held.and_then(|held| {
            let path = here(&held.path)?;
            Some(Held { path, ..held })
        });
        tx.release_stick_bottom(spot.timeline.clone());
        if let Some(held) = held {
            tx.scroll_key_to(held.path.clone(), held.top);
            let line = self.of(spot);
            line.rests = true;
            line.held = Some(held);
            line.put = Put::Now;
        } else if let Some(row) = left.row {
            let key = format!("{}/rows/{}", spot.timeline, row.key);
            tx.scroll_to_anchor(ScrollAnchor::new(key, row.local_offset));
        }
    }

    /// Of what is read beside a thread only what is still `shown` is kept: closed and opened again
    /// it is at its end.
    pub(crate) fn keep_shown(&mut self, shown: &[String]) {
        for lines in self.0.values_mut() {
            lines.retain(|line| line.spot.place.is_none() || shown.contains(&line.spot.thread));
        }
    }

    /// The conversations of this pane are on their way to another place, or to their end.
    pub(crate) fn leave(&mut self, pane: PaneId, to_end: bool) {
        for line in self.0.get_mut(&pane).into_iter().flatten() {
            line.rests = false;
            line.to_end = to_end;
            line.glide = Glide::No;
            line.held = None;
        }
    }

    /// The conversation has moved or has another length. `rests`: it is not at its end, and not on
    /// the way to a place.
    pub(crate) fn moved(&mut self, tx: &mut Tx, spot: &Spot, at: &ScrollPos, rests: bool) {
        let by_hand = matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum);
        let now = [at.offset[1], at.max[1]];
        let line = self.of(spot);
        line.to_end &= !by_hand && !near_end(at);
        line.under = at.max[1] - at.offset[1];
        line.glide = match line.glide {
            _ if by_hand => Glide::No,
            Glide::Asked(_) if line.under > AT_END => Glide::Goes,
            Glide::Goes if line.under <= AT_END => Glide::No,
            glide => glide,
        };
        let rests = rests && !line.to_end && line.glide == Glide::No;
        line.rests = rests;
        if rests && !by_hand {
            let same = |put: [f32; 2]| { put.iter().zip(now) }.all(|(a, b)| (a - b).abs() < 0.5);
            match line.put {
                Put::Now => {
                    line.put = Put::At(now);
                    return;
                }
                Put::At(put) if same(put) => return,
                _ => {}
            }
        }
        line.put = Put::No;
        self.look(tx, spot);
    }

    /// Where the conversation stands in the window.
    pub(crate) fn stands(&mut self, tx: &mut Tx, spot: &Spot, rect: [f32; 4]) {
        let line = self.of(spot);
        if line.rect != rect {
            line.rect = rect;
            if matches!(line.put, Put::No) {
                self.look(tx, spot);
            }
        }
    }

    /// Notes where the chosen hit stands, for a find that can go to another pane.
    pub(crate) fn look_for_hit(&self, tx: &mut Tx, pane: PaneId, timeline: &str) {
        let mut lines = self.0.get(&pane).into_iter().flatten();
        let Some(line) = lines.find(|line| line.spot.timeline == timeline) else {
            return;
        };
        if line.spot.place.is_none() {
            return;
        }
        let of = line.spot.clone();
        let hit = [navigate_view::HIT];
        tx.read_highlights_after_layout(timeline, hit, move |app: &mut App, found, tx| {
            tx.live_only();
            let Some(main) = app.main_with_mut(of.pane) else {
                return;
            };
            let row = { main.find_of(Some(&of.thread)) }.and_then(|find| find.row.clone());
            let top = { found.highlights.first() }.and_then(|hit| Some(hit.as_ref()?.top()));
            let mut lines = main.lines.0.get_mut(&of.pane).into_iter().flatten();
            // It can have left the pane meanwhile.
            if let Some(line) = lines.find(|line| line.spot == of) {
                line.hit = row.zip(top);
            }
        });
    }

    /// Notes what is read.
    fn look(&mut self, tx: &mut Tx, spot: &Spot) {
        self.look_for_hit(tx, spot.pane, &spot.timeline);
        let line = self.of(spot);
        line.held = None;
        line.row = None;
        let [x, y, wide, high] = line.rect;
        if !line.rests {
            return;
        }
        if spot.place.is_some() {
            let of = spot.clone();
            let rows = format!("{}/rows", spot.timeline);
            tx.read_anchors(rows, 1, move |app: &mut App, rows, tx| {
                if let Some(main) = app.main_with_mut(of.pane) {
                    main.lines.of(&of).row = rows.into_iter().next();
                }
                tx.live_only();
            });
        }
        for down in LOOKS.into_iter().filter(|down| *down < high) {
            let (of, at) = (spot.clone(), (x + wide / 2.0, y + down));
            let found = move |app: &mut App, hit: Option<TextHit>, tx: &mut Tx| {
                if let (Some(main), Some(hit)) = (app.main_with_mut(of.pane), hit) {
                    main.lines.found(&of, &hit);
                }
                tx.live_only();
            };
            tx.text_at_in(spot.timeline.clone(), at.0, at.1, true, found);
        }
    }

    fn found(&mut self, spot: &Spot, hit: &TextHit) {
        let line = self.of(spot);
        if line.held.as_ref().is_some_and(|held| held.bottom > 0.0) {
            return;
        }
        let first = spot.timeline.split('/').next().unwrap_or_default();
        // The same thread can be read in two panes, and only the first is found by its keys.
        let ([x, top, _, high], [left, edge, wide, _]) = (hit.rect(), line.rect);
        let here = (left..left + wide).contains(&x);
        let from = hit.path().find(&format!("{first}/"));
        let from = from.filter(|from| here && is_said(&hit.path()[*from..]));
        line.held = from.map(|from| Held {
            path: hit.path()[from..].to_owned(),
            top: top - edge,
            bottom: top + high - edge,
        });
    }

    /// It is drawn with this width now. What was read goes back to its place if it had another.
    fn drawn(&mut self, tx: &mut Tx, spot: &Spot, wide: u32) {
        let line = self.of(spot);
        let other = line.wide.replace(wide).is_some_and(|before| before != wide);
        match line.held.as_ref().filter(|_| other) {
            Some(held) => {
                tx.scroll_key_to(held.path.clone(), held.top);
                line.put = Put::Now;
            }
            None => tx.live_only(),
        }
    }
}

/// Words of an answer or of a sent message, in the conversation itself. What is printed, a failure
/// or an opened group of steps scrolls in a room of its own, which would move in the place of the
/// conversation. There the row stays, as Rune keeps it.
fn is_said(path: &str) -> bool {
    let said = |key: &str| key.starts_with("text:") || key.starts_with("sent:");
    path.split('/').any(said) && !path.split('/').any(|key| key == group_box::STEPS)
}

/// To be put into what scrolls. It is new with every width, so that it is heard of in the frame
/// that has it.
pub(crate) fn mark(spot: Spot) -> Option<El> {
    let [wide, high] = rune::memo::layout_size(&spot.timeline)?;
    let wide = (wide * 2.0).round() as u32;
    let mark = el().key(format!("wide-{wide}")).absolute(0.0, 0.0);
    Some(
        mark.transition(Transition::none())
            .on_mount(
                move |app: &mut App, tx: &mut Tx| match app.main_with_mut(spot.pane) {
                    Some(main) => {
                        navigate_view::comes_along(main, &spot, high, tx);
                        main.lines.drawn(tx, &spot, wide);
                    }
                    None => tx.live_only(),
                },
            ),
    )
}
