//! The steps of an unfolded group have a room of their own: about ten lines high, with a scroll
//! bar, so that a long group does not push the conversation away (`ExpandedWorkGroupEntries`).
//!
//! In [`Row`]s they stay one row for each step. Only the lists that draw them put a run of them
//! into one place, whose key is [`key_of`].

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use rune::{El, GrowthSpec, ScrollSpec, Tx, VisibleRows, col, el};
use rune_kit::{ScrollBar, ScrollBarStyle};
use talia_native_client::timeline::Row;

use crate::app::{App, Main, PaneId};
use crate::broadcast_view;
use crate::look::Look;

/// The key of the steps in a room, which scrolls by itself.
pub(crate) const STEPS: &str = "steps";
/// The height of the line of a step that is not opened.
const LINE: f32 = 28.0;
/// The most a room takes, but for what is opened in it.
const HIGHEST: f32 = 288.0;
/// Two more lines are shown if that is all there is.
const ALLOWANCE: f32 = 2.0 * LINE;
/// What the scroll bar takes from the lines, also while all is in sight (`scrollbar-gutter`).
const GUTTER: f32 = 8.0;

/// What is known of the rooms of a pane.
#[derive(Default)]
pub struct State {
    /// How high the opened steps are, by the key of their row.
    heights: HashMap<String, f32>,
    /// How far each room is scrolled, by its key.
    offsets: HashMap<String, f32>,
    /// Those that show their end.
    at_end: HashSet<String>,
}

/// The key of the room that begins with the step `first`.
fn key_of(first: &str) -> String {
    format!("steps:{first}")
}

/// Where the places of a list are in its rows: each row has one, but the steps of a group share
/// that of their first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Places {
    starts: Rc<[usize]>,
    rows: usize,
}

impl Places {
    pub(crate) fn of<'a>(rows: impl Iterator<Item = &'a Row>) -> Self {
        let (mut starts, mut count, mut in_group) = (Vec::new(), 0, false);
        for (at, row) in rows.enumerate() {
            let member = matches!(row, Row::Member(_));
            if !(member && in_group) {
                starts.push(at);
            }
            (count, in_group) = (at + 1, member);
        }
        Self {
            starts: starts.into(),
            rows: count,
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.starts.len()
    }

    /// The rows in a place.
    pub(crate) fn rows(&self, place: usize) -> Range<usize> {
        let start = self.starts.get(place).copied().unwrap_or(self.rows);
        start..self.starts.get(place + 1).copied().unwrap_or(self.rows)
    }

    /// The same places, told by the rows in them.
    pub(crate) fn seen(&self, seen: VisibleRows) -> VisibleRows {
        let rows = |range: Range<usize>| self.rows(range.start).start..self.rows(range.end).start;
        VisibleRows {
            overlapping: rows(seen.overlapping.clone()),
            ..seen
        }
    }
}

/// The key of a place that begins with `row`.
pub(crate) fn place_key(row: &Row) -> Cow<'_, str> {
    match row {
        Row::Member(item) => key_of(&item.id).into(),
        row => row.key().into(),
    }
}

/// The key of the place in which the row `key` stands, and whether that is a room.
pub(crate) fn place_of<'a>(rows: impl Iterator<Item = &'a Row>, key: &str) -> (String, bool) {
    let mut first = None;
    for row in rows {
        match row {
            Row::Member(item) => {
                let first = first.get_or_insert(&*item.id);
                if item.id == key {
                    return (key_of(first), true);
                }
            }
            _ => first = None,
        }
    }
    (key.to_owned(), false)
}

/// What tells whether a list still has the same places: how many, and the key of the second. The
/// first is the row that loads the page before.
pub(crate) type Top = (usize, Option<String>);

/// A list says that its first row is in sight, and says so again only when the keys of its places
/// change. A page of steps that all stand under a line that was there changes none.
pub(crate) fn top_of<'a>(mut rows: impl Iterator<Item = &'a Row> + Clone) -> Top {
    let places = Places::of(rows.clone());
    let second = rows.nth(places.rows(1).start);
    (
        places.count(),
        second.map(|row| place_key(row).into_owned()),
    )
}

/// How high a room of `count` steps is taken for, before it was drawn.
pub(crate) fn estimate(count: usize) -> f32 {
    let lines = f32::from(u16::try_from(count).unwrap_or(u16::MAX));
    (lines * LINE).min(HIGHEST)
}

/// How a list finds and draws its rows by their number.
pub(crate) struct Lines<K, D> {
    pub key: K,
    pub draw: D,
    /// Changes whenever the rows or their keys do.
    pub version: u64,
}

/// The room of the steps `rows`, whose keys are `keys`. `live`: more may come, and a room that
/// shows its end goes on showing it. Its rows are painted over here for broadcast mode.
#[allow(clippy::too_many_arguments)]
pub(crate) fn view<K, D>(
    look: &Look,
    main: &Main,
    pane: PaneId,
    rows: Range<usize>,
    keys: &[&str],
    live: bool,
    lines: Lines<K, D>,
) -> El
where
    K: Fn(&App, usize) -> String + 'static,
    D: Fn(&App, usize) -> El + 'static,
{
    let Some(first) = keys.first() else {
        return el();
    };
    let state = &main.group_rooms;
    let key = key_of(first);
    let opened: f32 = (keys.iter())
        .filter(|key| main.open.contains(**key))
        .filter_map(|key| Some((state.heights.get(*key)? - LINE).max(0.0)))
        .sum();
    let window = main.navigate.size.1;
    let most = match window > 0.0 {
        true => HIGHEST.min((window / 2.0).max(4.0 * LINE)),
        false => HIGHEST,
    };
    let all = f32::from(u16::try_from(keys.len()).unwrap_or(u16::MAX)) * LINE;
    let highest = match all <= most + ALLOWANCE {
        true => most + ALLOWANCE,
        false => most,
    };
    let Lines {
        key: row_key,
        draw,
        version,
    } = lines;
    let row_key = Rc::new(row_key);
    let key_at = Rc::clone(&row_key);
    let start = rows.start;
    let steps = col()
        .key(STEPS)
        .w_full()
        .pr(GUTTER)
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            LINE,
            move |app: &App, index| key_at(app, start + index).into(),
            broadcast_view::rows(move |app: &App, index| {
                let key = row_key(app, start + index);
                measured(draw(app, start + index), key, pane)
            }),
        )
        .virtual_rows_version(version.wrapping_add(start as u64));
    // Another pane may show the same thread.
    let own = format!("{key}:{}", main.place());
    let (scrolled, ended, mounted) = (key.clone(), key.clone(), key.clone());
    let to_end = live && state.at_end.contains(&key);
    let room = col()
        .key(own.clone())
        .role("region")
        .label("Tool calls")
        .w_full()
        .max_h(highest + opened)
        .scroll(ScrollSpec {
            stick_bottom: to_end,
        })
        .scroll_edge_fade(24.0)
        .scroll_margin(24.0)
        .child(steps)
        .on_scroll_offset_state(move |app: &mut App, at: rune::ScrollPos, tx: &mut Tx| {
            with(app, pane, |state| {
                state.offsets.insert(scrolled.clone(), at.offset[1]);
            });
            tx.live_only();
        })
        .on_at_bottom_if(move |app: &mut App, end| {
            with(app, pane, |state| match end {
                true => state.at_end.insert(ended.clone()),
                false => state.at_end.remove(&ended),
            })
            .unwrap_or(false)
        })
        .on_mount(move |app: &mut App, tx: &mut Tx| {
            let left = with(app, pane, |state| state.offsets.get(&mounted).copied());
            // One that follows its end has more by now than when it was left.
            if let Some(left) = left.flatten().filter(|left| *left > 0.0 && !to_end) {
                tx.scroll_to_instant(own.clone(), 0.0, left);
            }
        })
        // There for as long as something is out of sight, whatever the system is set to: the lines
        // end so that the fade alone would not tell.
        .scroll_bar_styled(
            ScrollBarStyle::native(look.muted, look.text)
                .inside()
                .always_visible(),
        );
    col().w_full().child(room)
}

/// A step, which says how high it is while it is open: its room grows by that.
fn measured(row: El, key: String, pane: PaneId) -> El {
    col().w_full().child(row).on_layout_tx(
        move |app: &mut App, [_, _, _, height]: [f32; 4], tx: &mut Tx| {
            let news = app.main_with_mut(pane).and_then(|main| {
                main.in_pane(pane, |main| {
                    main.open.contains(&key)
                        && main.group_rooms.heights.insert(key.clone(), height) != Some(height)
                })
            });
            if news != Some(true) {
                tx.live_only();
            }
        },
    )
}

fn with<T>(app: &mut App, pane: PaneId, run: impl FnOnce(&mut State) -> T) -> Option<T> {
    let main = app.main_with_mut(pane)?;
    main.in_pane(pane, |main| run(&mut main.group_rooms))
}
