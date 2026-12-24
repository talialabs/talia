//! A list whose rows come, go and change places (`Sidebar.motion.ts`): a row that leaves is gone
//! early while the others close up, one that comes is seen late, when there is room for it, and one
//! that would cross the others fades out where it was and in where it lands.

use std::collections::HashMap;
use std::hash::Hash;

use rune::{Curve, El, Spring, Transition};

pub use crate::values::MOST;
use crate::values::{GONE, HERE, SHIFT, USUAL, even, out};

/// The rows move on this.
#[must_use]
pub fn curve() -> Curve {
    out(SHIFT)
}

/// One row, whatever is in it: the outermost element of what the list draws for its key.
#[must_use]
pub fn row(row: El) -> El {
    row.fold_glide(Spring::new(SHIFT, 0.0))
        .fold_feather(0.0)
        .transition(Transition::opacity())
        .transition_motion(out(SHIFT * (1.0 - HERE)), out(SHIFT * GONE))
        .enter_delay(SHIFT * HERE)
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
#[derive(Debug, PartialEq, Eq)]
pub struct Change<K> {
    /// The rows that would cross the others. Their keys have to change, or they slide over them.
    pub crossing: Vec<K>,
    /// How many rows are seen fading in or out.
    pub fading: usize,
}

/// `None` where nothing moves: the same order, or a list that fills.
#[must_use]
pub fn change<K: Clone + Eq + Hash>(from: &[K], to: &[K]) -> Option<Change<K>> {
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
