//! The Active threads as the user arranges them. A thread nobody placed has a key made of the time
//! it returned, so it is only the moved one that gets a key written, even beside threads of a
//! server that is away. As the web app has it: `activeThreadSortKey` and `planPinnedReorder`
//! (`state/threadSort.ts`), `inboxActiveOrder` (`state/threadInbox.ts`, for a list with a
//! "Working" shelf), `pinOrderKey.ts` and `planSidebarThreadDrop` (`Sidebar.logic.ts`). Keys are
//! strings, and a smaller one lists higher.
//!
//! Where a server has thread groups on, [`crate::thread_groups::arrange`] orders theirs.

use std::collections::HashSet;
use std::sync::Arc;

use super::across::Placed;
use super::{Section, ThreadRow};
use crate::time::Millis;

const DIGITS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
/// What the keys nobody wrote begin with: they sort before every written word.
const TIER: char = '0';
/// How many digits such a key has, and how many moments they can tell apart.
const IMPLIED_DIGITS: u32 = 10;
const IMPLIED_LAST: i64 = 26_i64.pow(IMPLIED_DIGITS) - 1;
/// How far apart the clocks of two servers may be (`ORDER_CLOCK_SKEW_MS`).
const SKEW: i64 = 60_000;

/// The key of a thread that returned at `at`, newest first (`activeOrderKeyAt`).
#[must_use]
pub fn implied(at: Millis) -> String {
    let mut value = IMPLIED_LAST - at.clamp(0, IMPLIED_LAST);
    let mut digits = [b'a'; IMPLIED_DIGITS as usize];
    for digit in digits.iter_mut().rev() {
        *digit = DIGITS[usize::try_from(value % 26).unwrap_or_default()];
        value /= 26;
    }
    let digits = digits.iter().map(|digit| char::from(*digit));
    // The "n" at the end leaves room to place a thread directly above.
    std::iter::once(TIER).chain(digits).chain(['n']).collect()
}

/// What a thread is sorted by (`computeInboxThreadSortKey`): the key the user gave it, unless it
/// has returned since, and its return otherwise. `stamped` is when the key was written.
pub(super) fn sort_key(key: Option<&str>, stamped: Option<Millis>, returned: Millis) -> String {
    arranged(key, stamped, returned).unwrap_or_else(|| implied(returned))
}

/// The place the user gave a thread, if it still holds at `returned` (`arrangedInboxKey`).
pub(crate) fn arranged(
    key: Option<&str>,
    stamped: Option<Millis>,
    returned: Millis,
) -> Option<String> {
    let (key, stamped) = key.zip(stamped)?;
    (returned <= stamped).then(|| {
        // One written above the first row may be far in the future: a later return beats it.
        let top = implied(stamped + SKEW);
        if *key < *top { top } else { key.to_owned() }
    })
}

fn valid(key: &str) -> bool {
    let key = key.strip_prefix(TIER).unwrap_or(key);
    !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_lowercase()) && !key.ends_with('a')
}

fn digit(byte: u8) -> usize {
    usize::from(byte.saturating_sub(b'a'))
}

/// Halfway between two words of digits read as fractions; an empty one is an open end. `a < b`.
fn midpoint(a: &[u8], b: &[u8]) -> String {
    let text = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| char::from(*byte))
            .collect::<String>()
    };
    if !b.is_empty() {
        let mut same = 0;
        while same < b.len() && a.get(same).copied().unwrap_or(b'a') == b[same] {
            same += 1;
        }
        if same > 0 {
            let rest = midpoint(&a[same.min(a.len())..], &b[same..]);
            return text(&b[..same]) + &rest;
        }
    }
    let low = a.first().map_or(0, |byte| digit(*byte));
    let high = b.first().map_or(DIGITS.len(), |byte| digit(*byte));
    if high > low + 1 {
        return char::from(DIGITS[(low + high).div_ceil(2)]).to_string();
    }
    if b.len() > 1 {
        return text(&b[..1]);
    }
    let rest = midpoint(a.get(1..).unwrap_or_default(), b"");
    format!("{}{rest}", char::from(DIGITS[low]))
}

/// A key strictly between two neighbours; `None` for an open end (`pinOrderKeyBetween`). Nothing
/// when a neighbour's key is not one or they are out of order: the list is written anew then.
#[must_use]
pub fn between(before: Option<&str>, after: Option<&str>) -> Option<String> {
    let (a, b) = (before.unwrap_or_default(), after.unwrap_or_default());
    if (!a.is_empty() && !valid(a)) || (!b.is_empty() && !valid(b)) || (!b.is_empty() && a >= b) {
        return None;
    }
    let tail = |word: &str| word.as_bytes().get(1..).unwrap_or_default().to_vec();
    Some(if b.starts_with(TIER) {
        format!("{TIER}{}", midpoint(&tail(a), &tail(b)))
    } else if a.starts_with(TIER) {
        format!("{TIER}{}", midpoint(&tail(a), b""))
    } else {
        midpoint(a.as_bytes(), b.as_bytes())
    })
}

/// `count` keys in order, evenly apart (`generateSpreadPinOrderKeys`).
#[must_use]
pub fn spread(count: usize) -> Vec<String> {
    let parts = count as u64 + 1;
    let (mut width, mut space) = (2, 26_u64 * 26);
    while space <= parts * 2 {
        width += 1;
        space *= 26;
    }
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    #[allow(clippy::cast_sign_loss)]
    let at = |index: u64| (space as f64 / parts as f64 * index as f64).round() as u64;
    (1..parts)
        .map(|index| {
            let mut value = at(index);
            if value % 26 == 0 {
                value += 1;
            }
            let mut key = vec![b'a'; width];
            for digit in key.iter_mut().rev() {
                *digit = DIGITS[usize::try_from(value % 26).unwrap_or_default()];
                value /= 26;
            }
            key.into_iter().map(char::from).collect()
        })
        .collect()
}

/// The keys to write so that the rows read in the order they are given in (`planPinnedReorder`).
/// `keys` and `writable` go with the rows and `moved` is one of them; `taken` are the keys of the
/// rows elsewhere. `top` is where the first place begins, which leaves room for what returns.
fn plan(
    keys: &[Option<&str>],
    writable: &[bool],
    moved: usize,
    taken: &HashSet<&str>,
    top: &str,
) -> Vec<(usize, String)> {
    let free = |lower: Option<&str>, upper: Option<&str>| {
        let above_all = lower.is_none() && upper.is_none_or(|upper| top < upper);
        let mut key = between(if above_all { Some(top) } else { lower }, upper);
        while key.as_deref().is_some_and(|key| taken.contains(key)) {
            key = between(key.as_deref(), upper);
        }
        key
    };
    let count = keys.len();
    let key_at = |index: usize| keys.get(index).copied().flatten();
    let before = moved.checked_sub(1).map(key_at);
    let after = (moved + 1 < count).then(|| key_at(moved + 1));
    if before != Some(None)
        && after != Some(None)
        && let Some(key) = free(before.flatten(), after.flatten())
    {
        return vec![(moved, key)];
    }
    // Servers give keys alone, so two rows may have the same one. Only the smaller side of the
    // tie is split then, and a row that cannot be written elsewhere does not stop the move.
    if let Some(Some(tie)) = before
        && after == Some(Some(tie))
    {
        let (mut left, mut right) = (moved - 1, moved + 1);
        while left > 0 && key_at(left - 1) == Some(tie) {
            left -= 1;
        }
        while right + 1 < count && key_at(right + 1) == Some(tie) {
            right += 1;
        }
        let mut sides = [(left, moved), (moved, right)];
        if right - moved < moved - left {
            sides.reverse();
        }
        for (start, end) in sides {
            let mut lower = start.checked_sub(1).and_then(key_at).map(str::to_owned);
            let upper = key_at(end + 1);
            let mut writes = Vec::new();
            for (index, may) in writable.iter().enumerate().take(end + 1).skip(start) {
                if !may {
                    break;
                }
                let Some(key) = free(lower.as_deref(), upper) else {
                    break;
                };
                lower = Some(key.clone());
                writes.push((index, key));
            }
            if writes.len() == end - start + 1 {
                return writes;
            }
        }
    }
    spread(count + taken.len())
        .into_iter()
        .filter(|key| !taken.contains(key.as_str()))
        .take(count)
        .enumerate()
        .filter(|(index, key)| key_at(*index) != Some(key.as_str()))
        .collect()
}

/// One key to write, with `thread.active.reorder` to that server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyWrite {
    pub server: String,
    pub thread: String,
    pub key: String,
}

/// What to write so that `moved` stands at place `to` of the Active list, counted without it.
///
/// `active` is that list as the screen shows it, and `every` all rows of every server, listed or
/// not: theirs are keys a new one must not repeat. `writable` says which servers can be told now.
///
/// Nothing when the move changes nothing or cannot be written: the moved thread's server cannot be
/// told, one that would have to be given a new key cannot, or the thread is on the "Working" shelf.
/// A thread that comes from Pinned, Snoozed or Settled has to be unpinned, woken or un-settled
/// as well.
pub fn move_to<'a>(
    active: &[Placed<'a>],
    every: impl IntoIterator<Item = (&'a str, &'a [Arc<ThreadRow>])>,
    moved: Placed<'a>,
    to: usize,
    writable: impl Fn(&str) -> bool,
    now: Millis,
) -> Option<Vec<KeyWrite>> {
    fn name<'a>(it: &Placed<'a>) -> (&'a str, &'a str) {
        (it.server, it.row.id.as_str())
    }
    if !writable(moved.server) || moved.row.section == Section::Working {
        return None;
    }
    let from = active.iter().position(|it| name(it) == name(&moved));
    let mut order: Vec<Placed<'a>> = active.to_vec();
    if let Some(from) = from {
        order.remove(from);
    }
    if to > order.len() || from == Some(to) {
        return None;
    }
    order.insert(to, moved);
    let listed: HashSet<(&str, &str)> = order.iter().map(name).collect();
    let taken: HashSet<&str> = every
        .into_iter()
        .flat_map(|(server, rows)| rows.iter().map(move |row| Placed { server, row }))
        .filter(|it| !listed.contains(&name(it)))
        .filter_map(|it| it.row.active_key.as_deref())
        .collect();
    // One that comes from elsewhere has only what was written for it.
    let keys: Vec<Option<&str>> = order
        .iter()
        .map(|it| {
            if from.is_none() && name(it) == name(&moved) {
                it.row.active_key.as_deref()
            } else {
                Some(it.row.active_sort.as_str())
            }
        })
        .collect();
    let may: Vec<bool> = order.iter().map(|it| writable(it.server)).collect();
    let writes = plan(&keys, &may, to, &taken, &implied(now));
    if writes.iter().any(|(index, _)| !may[*index]) {
        return None;
    }
    Some(
        writes
            .into_iter()
            .map(|(index, key)| KeyWrite {
                server: order[index].server.to_owned(),
                thread: order[index].row.id.clone(),
                key,
            })
            .collect(),
    )
}
