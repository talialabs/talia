//! The Active threads as the user arranges them. A thread nobody placed has a key made of the time
//! it returned, so it is only the moved one that gets a key written, even beside threads of a
//! server that is away. As the web app has it: `activeThreadSortKey` and `planPinnedReorder`
//! (`state/threadSort.ts`), `inboxActiveOrder` (`state/threadInbox.ts`, for a list with a
//! "Working" shelf), `pinOrderKey.ts` and `planSidebarThreadDrop` (`Sidebar.logic.ts`). Keys are
//! strings, and a smaller one lists higher.
//!
//! The pinned threads are dragged the same way, and a row can be dragged from one block to the
//! other ([`drop_at`]). Until the server has it, the list is shown as the drop leaves it
//! ([`Held`], the web app's `SidebarOptimisticDrop`).
//!
//! Where a server has thread groups on, [`crate::thread_groups::arrange`] orders theirs.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use super::across::Placed;
use super::{Section, ThreadRow};
use crate::thread_groups::{self, Group};
use crate::threads::actions;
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

/// The key that lists a pinned thread above those with the keys `pinned`, of every server
/// (`topOfPinnedRunOrderKey`). Without a key it would list below all that have one. None when the
/// first of them is not a key.
#[must_use]
pub fn above_pins<'a>(pinned: impl IntoIterator<Item = &'a str>) -> Option<String> {
    between(None, pinned.into_iter().min())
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
/// rows elsewhere. `top` is where the first place begins, which leaves room for what returns;
/// the pinned threads have none.
pub(crate) fn plan(
    keys: &[Option<&str>],
    writable: &[bool],
    moved: usize,
    taken: &HashSet<&str>,
    top: Option<&str>,
) -> Vec<(usize, String)> {
    let free = |lower: Option<&str>, upper: Option<&str>| {
        let above_all = lower.is_none() && top.is_some_and(|top| upper.is_none_or(|it| top < it));
        let mut key = between(if above_all { top } else { lower }, upper);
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
    let writes = plan(&keys, &may, to, &taken, Some(&implied(now)));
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

/// Where a row is dropped: among the pinned threads or among the active ones under them, at a
/// place counted without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Pinned(usize),
    Active(usize),
}

impl Spot {
    #[must_use]
    pub fn pinned(self) -> bool {
        matches!(self, Self::Pinned(_))
    }
}

/// One thing a drop tells a server. They are sent in turn, and the rest is not sent once one is
/// refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub server: String,
    pub thread: String,
    pub told: Told,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Unpin,
    Settle,
    Unsettle,
    Unsnooze,
    /// Pins it at a key.
    Pin(String),
    PinnedKey(String),
    ActiveKey(String),
    /// Pins it above all others, where the place it was dropped at cannot be written.
    PinTop,
    /// Into a group or out of its own: the group it gets, then the one it had at the drop.
    Group(Box<(Option<Group>, Option<Group>)>),
}

impl Step {
    #[must_use]
    pub fn command(&self, command: &str) -> Value {
        let thread = self.thread.as_str();
        match &self.told {
            Told::Unpin => actions::unpin(command, thread),
            Told::Settle => actions::settle(command, thread),
            Told::Unsettle => actions::unsettle(command, thread),
            Told::Unsnooze => actions::unsnooze(command, thread),
            Told::Pin(key) => actions::pin_at(command, thread, key),
            Told::PinnedKey(key) => actions::reorder_pinned(command, thread, key),
            Told::ActiveKey(key) => actions::reorder_active(command, thread, key),
            Told::PinTop => actions::pin(command, thread),
            Told::Group(groups) => {
                let (to, was) = &**groups;
                thread_groups::set(command, thread, to.as_ref(), was.as_ref())
            }
        }
    }

    /// What is said when the server refuses it.
    #[must_use]
    pub fn failed(&self) -> &'static str {
        match self.told {
            Told::Unpin => "Failed to unpin thread",
            Told::Settle => "Failed to settle thread",
            Told::Unsettle => "Failed to un-settle thread",
            Told::Unsnooze => "Failed to wake thread",
            Told::Pin(_) | Told::PinTop => "Failed to pin thread",
            Told::PinnedKey(_) => "Failed to reorder pinned threads",
            Told::ActiveKey(_) => "Failed to reorder active threads",
            Told::Group(_) => "Failed to update the thread group",
        }
    }

    fn key(&self) -> Option<&str> {
        match &self.told {
            Told::Unpin
            | Told::Settle
            | Told::Unsettle
            | Told::Unsnooze
            | Told::PinTop
            | Told::Group(_) => None,
            Told::Pin(key) | Told::PinnedKey(key) | Told::ActiveKey(key) => Some(key),
        }
    }
}

/// What a drop of `moved` at `spot` tells the servers (`planSidebarThreadDrop`). `pinned` and
/// `active` are the two blocks of the list as the screen shows them, `every` and `writable` as
/// for [`move_to`]. Nothing when the drop changes nothing or cannot be written.
pub fn drop_at<'a>(
    pinned: &[Placed<'a>],
    active: &[Placed<'a>],
    every: impl IntoIterator<Item = (&'a str, &'a [Arc<ThreadRow>])>,
    moved: Placed<'a>,
    spot: Spot,
    writable: impl Fn(&str) -> bool,
    now: Millis,
) -> Option<Vec<Step>> {
    let step = |server: &str, thread: &str, told| Step {
        server: server.to_owned(),
        thread: thread.to_owned(),
        told,
    };
    match spot {
        Spot::Active(to) => {
            let writes = move_to(active, every, moved, to, writable, now)?;
            let unpin =
                { moved.row.pinned }.then(|| step(moved.server, &moved.row.id, Told::Unpin));
            let keys = writes
                .into_iter()
                .map(|write| step(&write.server, &write.thread, Told::ActiveKey(write.key)));
            let steps: Vec<Step> = unpin.into_iter().chain(keys).collect();
            (!steps.is_empty()).then_some(steps)
        }
        Spot::Pinned(to) => pin_to(pinned, every, moved, to, writable),
    }
}

/// The pinned threads that hold a place a write could be next to, in the order in which `moved`
/// stands at `to`, and the keys to write, each with its place among them (`arrange`). Nothing when
/// that cannot be written.
type PinWrites<'a> = (Vec<Placed<'a>>, Vec<(usize, String)>);

fn pin_writes<'a>(
    pinned: &[Placed<'a>],
    every: impl IntoIterator<Item = (&'a str, &'a [Arc<ThreadRow>])>,
    moved: Placed<'a>,
    to: usize,
    writable: impl Fn(&str) -> bool,
) -> Option<PinWrites<'a>> {
    let name = |it: &Placed<'a>| (it.server, it.row.id.as_str());
    if !writable(moved.server) {
        return None;
    }
    let from = pinned.iter().position(|it| name(it) == name(&moved));
    let mut order: Vec<Placed<'a>> = pinned.to_vec();
    if let Some(from) = from {
        order.remove(from);
    }
    if to > order.len() || from == Some(to) {
        return None;
    }
    order.insert(to, moved);
    // One that has no key and takes none holds no place a write could be next to.
    let placed: Vec<Placed<'a>> = order
        .iter()
        .filter(|it| writable(it.server) || it.row.pin_key.is_some())
        .copied()
        .collect();
    let listed: HashSet<(&str, &str)> = placed.iter().map(name).collect();
    let taken: HashSet<&str> = every
        .into_iter()
        .flat_map(|(server, rows)| rows.iter().map(move |row| Placed { server, row }))
        .filter(|it| !listed.contains(&name(it)))
        .filter_map(|it| it.row.pin_key.as_deref())
        .collect();
    let keys: Vec<Option<&str>> = placed.iter().map(|it| it.row.pin_key.as_deref()).collect();
    let may: Vec<bool> = placed.iter().map(|it| writable(it.server)).collect();
    let at = placed.iter().position(|it| name(it) == name(&moved))?;
    let writes = plan(&keys, &may, at, &taken, None);
    if writes.iter().any(|(index, _)| !may[*index]) {
        return None;
    }
    // Pinned threads without a key list after those with one: one that takes no key and stands
    // above what is written would end up below it.
    let written: HashSet<(&str, &str)> = writes
        .iter()
        .map(|(index, _)| name(&placed[*index]))
        .collect();
    let mut frozen = false;
    for it in &order {
        if frozen && written.contains(&name(it)) {
            return None;
        }
        frozen |= !writable(it.server) && it.row.pin_key.is_none();
    }
    Some((placed, writes))
}

fn pin_to<'a>(
    pinned: &[Placed<'a>],
    every: impl IntoIterator<Item = (&'a str, &'a [Arc<ThreadRow>])>,
    moved: Placed<'a>,
    to: usize,
    writable: impl Fn(&str) -> bool,
) -> Option<Vec<Step>> {
    if moved.row.section == Section::Working {
        return None;
    }
    let name = |it: &Placed<'a>| (it.server, it.row.id.as_str());
    let joins = !pinned.iter().any(|it| name(it) == name(&moved));
    let (placed, writes) = pin_writes(pinned, every, moved, to, writable)?;
    let at = placed.iter().position(|it| name(it) == name(&moved))?;
    let step = |it: &Placed<'a>, told| Step {
        server: it.server.to_owned(),
        thread: it.row.id.clone(),
        told,
    };
    if !joins {
        let keys = writes.into_iter();
        let steps: Vec<Step> = keys
            .map(|(index, key)| step(&placed[index], Told::PinnedKey(key)))
            .collect();
        return (!steps.is_empty()).then_some(steps);
    }
    // The pin goes first, then what the others have to be given.
    let (own, others): (Vec<_>, Vec<_>) = writes.into_iter().partition(|(index, _)| *index == at);
    let (_, key) = own.into_iter().next()?;
    let others = others
        .into_iter()
        .map(|(index, key)| step(&placed[index], Told::PinnedKey(key)));
    Some(
        std::iter::once(step(&moved, Told::Pin(key)))
            .chain(others)
            .collect(),
    )
}

/// What tells the servers that `moved` stands at `to` among the single pinned threads. One that
/// `keeps` its pin is only given its place.
pub(super) fn pin_among<'a>(
    pinned: &[Placed<'a>],
    every: impl IntoIterator<Item = (&'a str, &'a [Arc<ThreadRow>])>,
    moved: Placed<'a>,
    to: usize,
    keeps: bool,
    writable: impl Fn(&str) -> bool,
) -> Option<Vec<Step>> {
    let (placed, writes) = pin_writes(pinned, every, moved, to, writable)?;
    let own = |it: &Placed<'a>| it.server == moved.server && it.row.id == moved.row.id;
    let mut steps = Vec::new();
    if !keeps {
        let key = writes.iter().find(|(index, _)| own(&placed[*index]));
        let told = key.map_or(Told::PinTop, |(_, key)| Told::Pin(key.clone()));
        steps.push(Step {
            server: moved.server.to_owned(),
            thread: moved.row.id.clone(),
            told,
        });
    }
    let others = { writes.into_iter() }.filter_map(|(index, key)| {
        let it = &placed[index];
        (moved.row.pinned || !own(it)).then(|| Step {
            server: it.server.to_owned(),
            thread: it.row.id.clone(),
            told: Told::PinnedKey(key),
        })
    });
    steps.extend(others);
    Some(steps)
}

/// A thread of one server. Two servers may both have a thread of one id.
type Name = (String, String);

fn name_of(it: &Placed) -> Name {
    (it.server.to_owned(), it.row.id.clone())
}

/// A drop the servers have not caught up with: the list is shown as it leaves it.
#[derive(Clone, Debug)]
pub struct Held {
    thread: Name,
    pinned: bool,
    /// The block it was dropped in, as it reads then.
    order: Vec<Name>,
    /// Every thread that block had, shown or not.
    known: HashSet<Name>,
    /// For each thread that is given a key.
    keys: HashMap<Name, Given>,
}

#[derive(Clone, Debug)]
struct Given {
    key: String,
    /// The key it had at the drop.
    had: Option<String>,
    /// When the server had written its place among the active ones, at the drop.
    stamped: Option<Millis>,
}

impl Held {
    /// `listed` are the pinned and active rows as the screen showed them when the drop was made,
    /// `every` all rows as each server has them. No other drop is made while one is held.
    #[must_use]
    pub fn new(
        listed: &[Placed],
        every: &[(&str, &[Arc<ThreadRow>])],
        moved: Placed,
        spot: Spot,
        steps: &[Step],
    ) -> Self {
        let pinned = spot.pinned();
        let thread = name_of(&moved);
        let mut order: Vec<Name> = listed
            .iter()
            .filter(|it| it.row.pinned == pinned)
            .map(name_of)
            .filter(|name| *name != thread)
            .collect();
        let (Spot::Pinned(to) | Spot::Active(to)) = spot;
        order.insert(to.min(order.len()), thread.clone());
        let known = block(every, pinned)
            .map(|it| name_of(&it))
            .chain([thread.clone()])
            .collect();
        let keys = steps
            .iter()
            .filter_map(|step| {
                let key = step.key()?;
                let name = (step.server.clone(), step.thread.clone());
                let row = find(every, &name);
                let given = Given {
                    key: key.to_owned(),
                    had: row.and_then(|row| stored(row, pinned)).map(str::to_owned),
                    stamped: row.and_then(|row| row.active_at),
                };
                Some((name, given))
            })
            .collect();
        Self {
            thread,
            pinned,
            order,
            known,
            keys,
        }
    }

    /// Puts `listed`, the pinned rows and then the active ones, each with its server, in the order
    /// of the drop.
    pub fn apply(&self, listed: &mut [(Arc<str>, Arc<ThreadRow>)]) {
        let is = |name: &Name, server: &str, row: &ThreadRow| name.0 == server && name.1 == row.id;
        if !listed
            .iter()
            .any(|(server, row)| is(&self.thread, server, row))
        {
            return;
        }
        for (server, row) in listed.iter_mut() {
            let moved = is(&self.thread, server, row);
            let key = self.keys.iter().find(|(name, _)| is(name, server, row));
            if !moved && key.is_none() {
                continue;
            }
            let row = Arc::make_mut(row);
            if moved {
                row.pinned = self.pinned;
            }
            if let Some((_, Given { key, .. })) = key {
                if self.pinned {
                    row.pin_key = Some(key.clone());
                } else {
                    row.active_key = Some(key.clone());
                    row.active_sort.clone_from(key);
                    row.made_sort.clone_from(key);
                }
            }
        }
        // Stable: the other block, and what the drop did not know of, keep their order.
        listed.sort_by_key(|(server, row)| {
            let dropped = self.order.iter().position(|name| is(name, server, row));
            let place = (row.pinned == self.pinned).then_some(dropped.unwrap_or(usize::MAX));
            (!row.pinned, place)
        });
    }

    /// Whether the servers' rows say enough to be shown as they are (`isOptimisticDropReleased`):
    /// the keys have landed, another's write has, or the thread or its block is not what it was.
    #[must_use]
    pub fn over(&self, every: &[(&str, &[Arc<ThreadRow>])]) -> bool {
        let Some(moved) = find(every, &self.thread) else {
            return true;
        };
        if moved.section != Section::Active {
            return true;
        }
        let mut landed = true;
        for (name, given) in &self.keys {
            let row = find(every, name);
            let now = row.and_then(|row| stored(row, self.pinned));
            // Among the active ones a key counts from the time it was written (`sort_key`), so
            // the key a thread already had has landed only once that time is new. The web app
            // compares keys alone, and shows its own write of the time before the server does.
            let unstamped = !self.pinned
                && given.had.as_deref() == Some(given.key.as_str())
                && row.is_some_and(|row| row.active_at == given.stamped);
            if now == Some(given.key.as_str()) && !unstamped {
                continue;
            }
            landed = false;
            if given.had.as_deref() != now {
                return true;
            }
        }
        if moved.pinned != self.pinned {
            return false;
        }
        // Another thread came into the block or left it.
        let now: HashSet<Name> = block(every, self.pinned).map(|it| name_of(&it)).collect();
        landed || now != self.known
    }
}

fn find<'a>(every: &[(&str, &'a [Arc<ThreadRow>])], name: &Name) -> Option<&'a Arc<ThreadRow>> {
    let (_, rows) = every.iter().find(|(server, _)| *server == name.0)?;
    rows.iter().find(|row| row.id == name.1)
}

/// The pinned threads, or the active ones under them, of every server.
fn block<'e, 'a: 'e>(
    every: &'e [(&'a str, &'a [Arc<ThreadRow>])],
    pinned: bool,
) -> impl Iterator<Item = Placed<'a>> + 'e {
    every
        .iter()
        .flat_map(|&(server, rows)| rows.iter().map(move |row| Placed { server, row }))
        .filter(move |it| it.row.section == Section::Active && it.row.pinned == pinned)
}

/// The key the server has for a row, in one block or the other.
fn stored(row: &ThreadRow, pinned: bool) -> Option<&str> {
    if pinned {
        row.pin_key.as_deref()
    } else {
        row.active_key.as_deref()
    }
}
