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

use std::collections::HashMap;

use rune::{El, ScrollPos, ScrollSource, TextHit, Transition, Tx, el};

use crate::app::navigate::near_end;
use crate::app::{App, PaneId};
use crate::group_box;

/// So far under the top edge it looks for the words that stand there. The second is for a top edge
/// between two paragraphs: what is out of sight above it does not count.
const LOOKS: [f32; 2] = [1.0, 30.0];

/// A conversation in a pane.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Spot {
    pub(crate) pane: PaneId,
    /// The keys down to what scrolls, the first of which no other pane has.
    pub(crate) timeline: String,
    /// The thread: another one in the same place has other words.
    pub(crate) thread: String,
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
    held: Option<Held>,
    put: Put,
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
                    held: None,
                    put: Put::No,
                });
                lines.len() - 1
            });
        let line = &mut lines[at];
        if line.spot.thread != spot.thread {
            line.spot = spot.clone();
            line.rests = false;
            line.to_end = false;
            line.held = None;
        }
        line
    }

    /// The conversations of this pane are on their way to another place, or to their end.
    pub(crate) fn leave(&mut self, pane: PaneId, to_end: bool) {
        for line in self.0.get_mut(&pane).into_iter().flatten() {
            line.rests = false;
            line.to_end = to_end;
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
        let rests = rests && !line.to_end;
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

    /// Notes what is read.
    fn look(&mut self, tx: &mut Tx, spot: &Spot) {
        let line = self.of(spot);
        line.held = None;
        let [x, y, wide, high] = line.rect;
        if !line.rests {
            return;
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
    let [wide, _] = rune::memo::layout_size(&spot.timeline)?;
    let wide = (wide * 2.0).round() as u32;
    let mark = el().key(format!("wide-{wide}")).absolute(0.0, 0.0);
    Some(
        mark.transition(Transition::none())
            .on_mount(
                move |app: &mut App, tx: &mut Tx| match app.main_with_mut(spot.pane) {
                    Some(main) => main.lines.drawn(tx, &spot, wide),
                    None => tx.live_only(),
                },
            ),
    )
}
