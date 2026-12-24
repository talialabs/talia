//! A list whose rows come, go and change places (`Sidebar.motion.ts`): a row that leaves is gone
//! early while the others close up, one that comes is seen late, when there is room for it, and one
//! that would cross the others, or go far, fades out where it was and in where it lands.
//!
//! The rows are at their new places at once, and glide there by an offset, as in the web app:
//! what Rune knows of a list that grows moves on springs, which start later and end later.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;
use std::time::Duration;

use rune::{Curve, El, Live, ScrollPos, Spring, Transition, col};

use crate::values::{
    DROP, FAR, GONE, HERE, MOST, SHIFT, UNSEEN, USUAL, coming, even, leaving, out,
};

/// The rows move on this.
#[must_use]
pub fn curve() -> Curve {
    out(SHIFT)
}

struct Row {
    /// What its owner calls it.
    of: Rc<str>,
    /// Its key in the list: another each time it goes across the others, or Rune would slide it.
    name: Rc<str>,
    top: f32,
    height: f32,
    /// From how far above or below its place it comes.
    from: f32,
}

/// How a row that is drawn glides, and where Rune drew it last: its place in the list, and itself.
struct Glide {
    offset: Live<[f32; 2]>,
    place: Live<[f32; 4]>,
    row: Live<[f32; 4]>,
}

impl Default for Glide {
    fn default() -> Self {
        Self {
            offset: Live::new([0.0; 2]),
            place: Live::new([0.0; 4]),
            row: Live::new([0.0; 4]),
        }
    }
}

#[derive(Default)]
struct Order {
    rows: Vec<Row>,
    /// How often each row went across the others.
    turns: HashMap<Rc<str>, u32>,
    /// Of every row that was drawn, by its name.
    glides: HashMap<Rc<str>, Glide>,
    /// Where the rows that stay were seen when the list changed, until it is known how far it is
    /// scrolled now.
    seen: Option<Vec<(Rc<str>, f32)>>,
    scrolled: f32,
}

impl Order {
    /// How far from its place a row was seen last, on its way there.
    fn remaining(&self, name: &str) -> f32 {
        self.glides.get(name).map_or(0.0, |glide| {
            let [_, row, ..] = glide.row.get();
            let [_, place, ..] = glide.place.get();
            row - place
        })
    }

    fn name(&self, of: &Rc<str>) -> Rc<str> {
        self.turns
            .get(of)
            .map_or_else(|| Rc::clone(of), |turn| format!("{of}~{turn}").into())
    }

    fn rows(&self, next: &[(Cow<'_, str>, f32)]) -> Vec<Row> {
        let mut top = 0.0;
        { next.iter() }
            .map(|(of, height)| {
                let of: Rc<str> = of.as_ref().into();
                let row = Row {
                    name: self.name(&of),
                    of,
                    top,
                    height: *height,
                    from: 0.0,
                };
                top += height;
                row
            })
            .collect()
    }

    /// The rows are these from now on. Whether they move there from the ones before.
    fn change(&mut self, next: &[(Cow<'_, str>, f32)], may: bool) -> bool {
        let old = std::mem::take(&mut self.rows);
        self.rows = self.rows(next);
        let Some(crossing) = self.crossing(&old).filter(|_| may) else {
            // Nothing glides on to a place that is no longer its own.
            for glide in self.glides.values() {
                glide.offset.snap([0.0; 2]);
            }
            self.seen = None;
            return false;
        };
        for of in crossing {
            *self.turns.entry(of).or_default() += 1;
        }
        self.rows = self.rows(next);
        let before: HashMap<&str, &Row> = old.iter().map(|row| (&*row.name, row)).collect();
        let held = self.held(&old);
        let (mut seen, mut above) = (Vec::new(), None);
        let mut from = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            from.push(if let Some(was) = before.get(&*row.name) {
                let at = was.top + self.remaining(&row.name);
                seen.push((Rc::clone(&row.name), at));
                above = Some(at - row.top + held);
                0.0
            } else {
                // It comes with the one above it, or drops in.
                above.unwrap_or(-row.height.min(DROP))
            });
        }
        for (row, from) in self.rows.iter_mut().zip(from) {
            row.from = from;
        }
        self.seen = Some(seen);
        let stand: HashSet<&str> = self.rows.iter().map(|row| &*row.name).collect();
        self.glides
            .retain(|name, _| before.contains_key(&**name) || stand.contains(&**name));
        true
    }

    /// How far a list that is scrolled down goes along with the first row the person sees.
    fn held(&self, old: &[Row]) -> f32 {
        if self.scrolled < 1.0 {
            return 0.0;
        }
        let new: HashMap<&str, f32> = { self.rows.iter() }
            .map(|row| (&*row.name, row.top))
            .collect();
        { old.iter().filter(|row| row.top >= self.scrolled) }
            .find_map(|row| Some(new.get(&*row.name)? - row.top))
            .unwrap_or(0.0)
    }

    /// The rows that fade out and in. `None` where nothing is to move: a list that fills, one that
    /// stays as it is, or one that changes nearly whole.
    fn crossing(&self, old: &[Row]) -> Option<Vec<Rc<str>>> {
        let names =
            |rows: &[Row]| -> Vec<Rc<str>> { rows.iter().map(|row| Rc::clone(&row.of)).collect() };
        let mut change = change(&names(old), &names(&self.rows))?;
        let before: HashMap<&str, &Row> = old.iter().map(|row| (&*row.of, row)).collect();
        let across: HashSet<Rc<str>> = change.crossing.iter().cloned().collect();
        let held = self.held(old);
        for row in &self.rows {
            if change.fading > MOST {
                return None;
            }
            let Some(was) = before.get(&*row.of) else {
                continue;
            };
            let by = was.top + self.remaining(&was.name) + held - row.top;
            if by.abs() > row.height * FAR && !across.contains(&row.of) {
                change.crossing.push(Rc::clone(&row.of));
                change.fading += 2;
            }
        }
        (change.fading <= MOST).then_some(change.crossing)
    }

    /// The list is laid out, and scrolled by so much: the rows that moved start from where they
    /// were seen.
    fn scrolled(&mut self, to: f32) {
        let was = std::mem::replace(&mut self.scrolled, to);
        let Some(seen) = self.seen.take() else {
            return;
        };
        let tops: HashMap<&str, f32> = { self.rows.iter() }
            .map(|row| (&*row.name, row.top))
            .collect();
        for (name, at) in seen {
            let Some(top) = tops.get(&*name) else {
                continue;
            };
            let by = (at - was) - (top - to);
            let Some(Glide { offset, .. }) = self.glides.get(&name) else {
                continue;
            };
            if by.abs() < 0.01 {
                offset.snap([0.0; 2]);
            } else {
                // There at once, and on its way in the same moment.
                offset.pulse([0.0, by], [0.0; 2], Duration::ZERO);
            }
        }
    }
}

/// The rows of one list, and how they get from one order to the next.
#[derive(Clone, Default)]
pub struct Rows(Rc<RefCell<Order>>);

impl Rows {
    /// The list is drawn with these rows from its top, each with its name and its height. Whether
    /// it stands or moves: where not, it has to land at once ([`El::instant_changes`]).
    ///
    /// `may`: the change is one to be seen moving.
    #[must_use]
    pub fn place<'a>(
        &self,
        next: impl IntoIterator<Item = (Cow<'a, str>, f32)>,
        may: bool,
    ) -> bool {
        let next: Vec<_> = next.into_iter().collect();
        let mut order = self.0.borrow_mut();
        #[expect(clippy::float_cmp, reason = "the height it was given before")]
        let same = order.rows.len() == next.len() && { order.rows.iter().zip(&next) }
            .all(|(row, (of, height))| *row.of == **of && row.height == *height);
        same || order.change(&next, may)
    }

    /// The list is not on the window: what it shows next is new.
    pub fn away(&self) {
        let mut order = self.0.borrow_mut();
        if !order.rows.is_empty() {
            *order = Order::default();
        }
    }

    /// Of a row, for the list.
    #[must_use]
    pub fn key(&self, at: usize) -> String {
        let order = self.0.borrow();
        order
            .rows
            .get(at)
            .map_or_else(String::new, |row| row.name.to_string())
    }

    /// Of the row its owner calls so, where it is in this list.
    #[must_use]
    pub fn key_of(&self, of: &str) -> Option<String> {
        let order = self.0.borrow();
        let row = order.rows.iter().find(|row| *row.of == *of)?;
        Some(row.name.to_string())
    }

    /// The viewport the list is in: it says how far it is scrolled.
    #[must_use]
    pub fn viewport(&self, viewport: El) -> El {
        let rows = self.clone();
        viewport.on_scroll_offset(move |at: ScrollPos| {
            rows.0.borrow_mut().scrolled(at.offset[1]);
        })
    }

    /// A row as it is drawn, whatever is in it: the outermost element for its key.
    #[must_use]
    pub fn row(&self, at: usize, row: El) -> El {
        let mut order = self.0.borrow_mut();
        let Some((name, from, height)) =
            { order.rows.get(at) }.map(|row| (Rc::clone(&row.name), row.from, row.height))
        else {
            return row;
        };
        let glide = order.glides.entry(name).or_default();
        let offset = glide.offset.smooth_with(Curve::Instant).rest_with(curve());
        // It leaves with the one above it, which stands: only the first has none.
        let to = if at == 0 { height.min(DROP) } else { 0.0 };
        let way = |by: f32| Transition::offset(0.0, by).combined(Transition::opacity());
        col()
            .child(row.drawn_rect_into(&glide.row).live_offset(offset))
            .drawn_rect_into(&glide.place)
            // Its room is there and gone at once.
            .fold_glide(Spring::new(0.0001, 0.0))
            .fold_feather(0.0)
            .transition(Transition::asymmetric(
                way(from * (1.0 - HERE)),
                way(to * GONE),
            ))
            .transition_motion(coming(), leaving())
            .enter_delay(UNSEEN)
    }
}

/// What a row shows only under the pointer, or while the keyboard is in it: its buttons.
#[must_use]
pub fn over(part: El) -> El {
    part.group_opacity(0.0, 1.0)
        .group_motion(even(USUAL), even(USUAL))
}

/// What stands where the buttons come, and makes way for them.
#[must_use]
pub fn under(part: El) -> El {
    part.group_opacity(1.0, 0.0)
        .group_motion(even(USUAL), even(USUAL))
}

/// How a list gets from one order to the next.
struct Change<K> {
    /// The rows that would cross the others.
    crossing: Vec<K>,
    /// How many rows are seen fading in or out.
    fading: usize,
}

/// `None` where nothing moves: the same order, or a list that fills.
fn change<K: Clone + Eq + Hash>(from: &[K], to: &[K]) -> Option<Change<K>> {
    if from.is_empty() || from == to {
        return None;
    }
    let before: HashMap<&K, usize> = from.iter().enumerate().map(|(at, row)| (row, at)).collect();
    let kept: Vec<(&K, usize)> = { to.iter() }
        .filter_map(|row| before.get(row).map(|at| (row, *at)))
        .collect();
    let stays = rising(&kept.iter().map(|(_, at)| *at).collect::<Vec<_>>());
    let crossing: Vec<K> = { kept.iter().zip(stays) }
        .filter(|(_, stays)| !stays)
        .map(|((row, _), _)| (*row).clone())
        .collect();
    let gone = from.len() - kept.len();
    let come = to.len() - kept.len();
    let fading = gone + come + 2 * crossing.len();
    Some(Change { crossing, fading })
}

/// Which of `places` belong to a longest run of them that rises: these rows keep their order.
fn rising(places: &[usize]) -> Vec<bool> {
    // The ends of the runs by their length, and which came before each.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(places.len());
    for (at, place) in places.iter().enumerate() {
        let length = ends.partition_point(|&end| places.get(end) < Some(place));
        before.push(length.checked_sub(1).and_then(|it| ends.get(it)).copied());
        match ends.get_mut(length) {
            Some(end) => *end = at,
            None => ends.push(at),
        }
    }
    let mut run = vec![false; places.len()];
    let mut next = ends.last().copied();
    while let Some(at) = next {
        if let Some(it) = run.get_mut(at) {
            *it = true;
        }
        next = before.get(at).copied().flatten();
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crossing(from: &str, to: &str) -> Option<(String, usize)> {
        let of = |rows: &str| rows.chars().collect::<Vec<char>>();
        let change = change(&of(from), &of(to))?;
        Some((change.crossing.into_iter().collect(), change.fading))
    }

    #[test]
    fn only_what_breaks_the_order_crosses() {
        assert_eq!(crossing("abc", "abc"), None);
        assert_eq!(crossing("", "abc"), None);
        assert_eq!(crossing("abcd", "acd"), Some((String::new(), 1)));
        assert_eq!(crossing("abcd", "abxcd"), Some((String::new(), 1)));
        // The one that went to the top crosses, not the three it passed.
        assert_eq!(crossing("abcd", "dabc"), Some(("d".to_owned(), 2)));
        assert_eq!(crossing("abcd", "bcda"), Some(("a".to_owned(), 2)));
        assert_eq!(crossing("abcd", "dbx"), Some(("d".to_owned(), 5)));
    }
}
