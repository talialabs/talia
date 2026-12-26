//! Which place of the cards what is dragged is at. The web app takes the row whose middle is nearest
//! to that of the one on the pointer, by the places the rows had when it was picked up
//! (`Sidebar.drag.ts`). Here it is the edge between two of the others that is nearest to the upper
//! edge of the one on the pointer, by where they stand without it. That comes to the same, also for
//! a group; and as it does not hang on where the list makes room now, that never moves the goal.

use std::collections::HashMap;

use talia_native_client::shell::Section;
use talia_native_client::thread_groups::Part;
use talia_native_client::thread_groups::drag::Marker;
use talia_native_parts::list::Laid;

use super::drag::{At, Goal, Moving};
use super::one_list::Listed;
use super::{App, Main};
use crate::sidebar::EMPTY_PLACE;
use crate::thread_groups_view;

/// One of the others, among the pinned and the active.
struct Other {
    at: At,
    /// Its place in the list with what is dragged in it.
    rank: usize,
    pinned: bool,
    top: f32,
    height: f32,
}

impl App {
    /// What is dragged is over the list, or has left it.
    pub(crate) fn aim_in_cards(&mut self) {
        let goals = self.goals();
        self.aim_at(&goals);
    }

    /// It was let go over the list.
    pub(crate) fn drop_in_cards(&mut self, at: [f32; 2]) {
        // Where the pointer has not moved it is what was shown, whatever came meanwhile.
        let shown = self.shown_goals(at);
        self.let_go_at(at);
        let goals = shown.unwrap_or_else(|| self.goals());
        self.drop_at(&goals);
    }

    /// What is dragged is over a place with no thread of its own.
    pub(crate) fn aim_at_place(&mut self, over: Option<Marker>) {
        let goal = over.map(Goal::Marker);
        self.aim_at(goal.as_slice());
    }

    pub(crate) fn drop_at_place(&mut self, over: Marker, at: [f32; 2]) {
        self.let_go_at(at);
        self.drop_at(&[Goal::Marker(over)]);
    }

    /// Whether the list has a place for the active ones, as it draws none.
    pub(crate) fn lacks_active(&self, main: &Main) -> bool {
        self.drop_places(main).contains(&Marker::ActivePlaceholder)
            && !{ self.drawn_rows(main).into_iter() }.any(|it| is_active(&it) && !it.pinned)
    }

    /// Where it would go, and where else if it cannot go there.
    fn goals(&self) -> Vec<Goal> {
        let Some((moving, top, pointer)) = self.on_pointer() else {
            return Vec::new();
        };
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let rest = self.resting(main);
        let laid = self.rows.laid();
        let shelf = { laid.iter() }.find(|it| it.block > 0);
        let place = if self.lacks_active(main) {
            EMPTY_PLACE
        } else {
            0.0
        };
        if shelf.is_some_and(|shelf| pointer >= shelf.top + place) {
            // The settled ones take it themselves; they are the last, also of what is below them.
            let end = laid.last().map_or(0.0, |last| last.top + last.height);
            let settles = moving.heading.is_none() && pointer >= end + place;
            return { settles.then_some(Goal::Marker(Marker::SettledHeader)) }
                .into_iter()
                .collect();
        }
        among(moving, &rest, &laid, &self.dragged_lines(), top)
    }
}

/// It stands above the shelves.
fn is_active(it: &Listed) -> bool {
    it.row.section == Section::Active
}

/// `held` are the lines of the list that are on the pointer.
fn among(moving: &Moving, rest: &[Listed], laid: &[Laid], held: &[String], top: f32) -> Vec<Goal> {
    let mut known: HashMap<String, (At, usize, bool)> = HashMap::new();
    for (rank, it) in rest.iter().enumerate().filter(|(_, it)| is_active(it)) {
        let row = At::Row(it.server.clone(), it.row.id.clone());
        known.insert(it.key.clone(), (row, rank, it.pinned));
        if let Some(group) = &it.group {
            let part = if it.pinned {
                Part::Pinned
            } else {
                Part::Active
            };
            let heading = At::Heading(part, group.to_string());
            { known.entry(thread_groups_view::key(part, group)) }
                .or_insert((heading, rank, it.pinned));
        }
    }
    let mut others: Vec<Other> = Vec::new();
    let mut from = None;
    let mut under = 0.0;
    for it in laid.iter().take_while(|it| it.block == 0) {
        let entry = known.remove(&*it.of);
        let held = held.iter().any(|of| **of == *it.of);
        if entry.is_none() && !held {
            // What is written and not sent, above them all.
            continue;
        }
        let from = *from.get_or_insert(it.top);
        if let Some((at, rank, pinned)) = entry.filter(|_| !held) {
            others.push(Other {
                at,
                rank,
                pinned,
                top: from + under,
                height: it.height,
            });
            under += it.height;
        }
    }
    // The edges: that above each of them, and that below the last.
    let edge = |at: usize| {
        others.get(at).map_or_else(
            || { others.last() }.map_or(from.unwrap_or(top), |last| last.top + last.height),
            |it| it.top,
        )
    };
    let nearest = |edges: std::ops::RangeInclusive<usize>| {
        edges.min_by(|a, b| {
            let far = |at: &usize| (edge(*at) - top).abs();
            far(a).total_cmp(&far(b))
        })
    };
    let last_pinned = others.partition_point(|it| it.pinned);
    let between = |at: usize, pinned: bool| Goal::Between {
        above: at.checked_sub(1).map(|at| others[at].at.clone()),
        below: others.get(at).map(|it| it.at.clone()),
        pinned,
    };
    if let Some((part, group)) = &moving.heading {
        // A group stays in its part, and goes as far as it can.
        let pinned = *part == Part::Pinned;
        let edges = if pinned {
            0..=last_pinned
        } else {
            last_pinned..=others.len()
        };
        let Some(at) = nearest(edges) else {
            return Vec::new();
        };
        let home = rest.iter().position(|it| {
            is_active(it) && it.pinned == pinned && it.group.as_deref() == Some(group.as_str())
        });
        let home = home.map_or(at, |home| others.partition_point(|it| it.rank < home));
        let back: Vec<usize> = if at < home {
            (at..home).collect()
        } else {
            (home + 1..=at).rev().collect()
        };
        return back.into_iter().map(|at| between(at, pinned)).collect();
    }
    let Some(at) = nearest(0..=others.len()) else {
        return Vec::new();
    };
    let has = |pinned: bool| rest.iter().any(|it| is_active(it) && it.pinned == pinned);
    // Last of the pinned and first of the active are one edge. Which of them it is says the way to
    // it: a quarter of a row past it is on the other side.
    let pinned = if at != last_pinned {
        at < last_pinned
    } else if !has(true) {
        // Over the search field is a place for the first one.
        false
    } else {
        let quarter = |of: Option<&Other>| of.map_or(QUARTER, |it| QUARTER.min(it.height / 4.0));
        let past = top - edge(at);
        let above = at.checked_sub(1).and_then(|at| others.get(at));
        if past < -quarter(above) {
            true
        } else if past > quarter(others.get(at)) {
            false
        } else {
            moving.pinned
        }
    };
    if !pinned && !has(false) {
        return vec![Goal::Marker(Marker::ActivePlaceholder)];
    }
    vec![between(at, pinned)]
}

/// Of a card.
const QUARTER: f32 = crate::sidebar::PITCH / 4.0;
