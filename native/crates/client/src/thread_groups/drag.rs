//! Where a drag goes in a list with group headings, and what it writes: the web app's
//! `resolveSidebarDropTarget`, `planSidebarGroupMove` and `planSidebarThreadDrop`
//! (`Sidebar.logic.ts`) with `planDrop` (`Sidebar.tsx`), which puts them together. Rows go by
//! names the caller gives them, one per thread across all servers.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{Group, Member};
use crate::shell::across::Placed;
use crate::shell::order::{self, between, implied, plan};
use crate::shell::{Section as Lists, ThreadRow};
use crate::time::Millis;

/// The parts of the list, from the top. "Working" holds no grouped thread and takes no drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Pinned,
    Active,
    Working,
    Snoozed,
    Settled,
}

/// What stands between the rows (`SidebarListMarker`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    PinnedHeader,
    ActivePlaceholder,
    SettledPlaceholder,
    PinnedDivider,
    WorkingHeader,
    SnoozedHeader,
    SettledHeader,
}

impl Marker {
    fn placeholder(self) -> bool {
        matches!(self, Self::ActivePlaceholder | Self::SettledPlaceholder)
    }
}

/// One entry of the list as it is shown (`SidebarListItem`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Marker {
        id: String,
        marker: Marker,
    },
    Thread {
        id: String,
        section: Section,
        group: Option<String>,
        /// A member of a closed group: it keeps its place and draws no row.
        hidden: bool,
    },
    /// A group's heading; its members follow it.
    Heading {
        id: String,
        section: Section,
        group: String,
        closed: bool,
    },
}

impl Item {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Marker { id, .. } | Self::Thread { id, .. } | Self::Heading { id, .. } => id,
        }
    }

    fn group(&self) -> Option<&str> {
        match self {
            Self::Thread { group, .. } => group.as_deref(),
            Self::Heading { group, .. } => Some(group),
            Self::Marker { .. } => None,
        }
    }

    fn marker(&self) -> Option<Marker> {
        match self {
            Self::Marker { marker, .. } => Some(*marker),
            _ => None,
        }
    }

    fn thread(&self) -> bool {
        matches!(self, Self::Thread { .. })
    }

    fn heading(&self) -> bool {
        matches!(self, Self::Heading { .. })
    }

    /// A thread without a group.
    fn loose(&self) -> bool {
        matches!(self, Self::Thread { group: None, .. })
    }

    fn member_of(&self, of: &str) -> bool {
        matches!(self, Self::Thread { group: Some(group), .. } if group == of)
    }

    #[must_use]
    pub fn hidden_in(&self, of: &str) -> bool {
        self.member_of(of) && matches!(self, Self::Thread { hidden: true, .. })
    }
}

/// A thread of the list, or of one a group has there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub pinned: bool,
    pub settled: bool,
    pub group: Option<String>,
    pub pin_key: Option<String>,
    /// What the Active list sorts it by; for one that is not there, the key written for it.
    pub active_key: Option<String>,
    /// Its server can be told now.
    pub writable: bool,
    /// Its server has groups on.
    pub grouping: bool,
    /// The part it is listed in; none for one that is not listed.
    pub listed: Option<Section>,
}

/// What a drag is over.
#[derive(Clone, Debug, Default)]
pub struct World {
    pub items: Vec<Item>,
    pub rows: HashMap<String, Row>,
    /// The Pinned and the Active list, in order.
    pub pinned: Vec<String>,
    pub active: Vec<String>,
}

/// Where a drag over an entry puts the dragged one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub section: Section,
    pub pinned: Vec<String>,
    pub active: Vec<String>,
    /// The group the dropped thread ends in.
    pub group: Option<String>,
    /// The threads whose keys bound what is written. Set where the section lists a group.
    pub bounds: Option<(Option<String>, Option<String>)>,
    /// The member that becomes first in the group the thread leaves the head of.
    pub heir: Option<String>,
    /// The members that list above the thread in the group it ends in.
    pub above: Option<Vec<String>>,
    /// It keeps its place and its group.
    pub stays: bool,
}

fn section_at(items: &[&Item], index: usize) -> Section {
    let mut section = Section::Pinned;
    for marker in items.iter().take(index).filter_map(|item| item.marker()) {
        section = match marker {
            Marker::PinnedDivider => Section::Active,
            Marker::WorkingHeader => Section::Working,
            Marker::SnoozedHeader => Section::Snoozed,
            Marker::SettledHeader => Section::Settled,
            _ => section,
        };
    }
    section
}

/// A thread under a heading or between members joins the group; elsewhere in Pinned or Active it
/// leaves its own. A heading moves with its members, within its part and never into another
/// group. None where the drag cannot go (`resolveSidebarDropTarget`).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn target(items: &[Item], dragged: &str, over: &str) -> Option<Target> {
    let from = items.iter().position(|item| item.id() == dragged)?;
    let to = items.iter().position(|item| item.id() == over)?;
    let (active, over) = (&items[from], &items[to]);
    if active.marker().is_some() {
        return None;
    }
    let moves_group = match active {
        Item::Heading { group, section, .. } => Some((group.as_str(), *section)),
        _ => None,
    };
    let mut end = from + 1;
    if let Some((group, _)) = moves_group {
        while items.get(end).is_some_and(|it| it.member_of(group)) {
            end += 1;
        }
    }
    let block: Vec<&Item> = items[from..end].iter().collect();
    let rest: Vec<&Item> = items[..from].iter().chain(&items[end..]).collect();
    let down = to > from;
    let mut at = if down {
        from.max((to + 1).saturating_sub(block.len()))
    } else {
        to
    };
    let member = |list: &[&Item], index: usize, group: &str| {
        list.get(index).is_some_and(|it| it.member_of(group))
    };
    if moves_group.is_some() {
        let prior = at.checked_sub(1).and_then(|index| rest.get(index));
        let host = prior.and_then(|it| it.group());
        if let Some(host) = host
            && member(&rest, at, host)
        {
            if down {
                while member(&rest, at, host) {
                    at += 1;
                }
            } else {
                while at > 0 && member(&rest, at - 1, host) {
                    at -= 1;
                }
                at = at.saturating_sub(1);
            }
        }
    } else if let Item::Heading { group, closed, .. } = over
        && !down
    {
        // A closed heading takes the drop, whichever member the open thread leaves visible.
        if *closed || !items.get(to + 1).is_some_and(|it| it.member_of(group)) {
            at += 1;
        }
    } else if down
        && let Item::Thread {
            group: Some(group), ..
        } = over
    {
        while rest.get(at).is_some_and(|it| it.hidden_in(group)) {
            at += 1;
        }
    }
    let at = at.min(rest.len());
    let moved: Vec<&Item> = (rest[..at].iter())
        .chain(&block)
        .chain(&rest[at..])
        .copied()
        .collect();
    let section = section_at(&moved, at);
    if matches!(section, Section::Working | Section::Snoozed) {
        return None;
    }
    if let Some((_, own)) = moves_group
        && (section != own || section == Section::Settled)
    {
        return None;
    }
    let (mut pinned_order, mut active_order) = (Vec::new(), Vec::new());
    let mut lists_group = active.group().is_some();
    let mut current = Section::Pinned;
    for item in &moved {
        match item.marker() {
            Some(Marker::PinnedDivider) => current = Section::Active,
            Some(Marker::WorkingHeader | Marker::SnoozedHeader | Marker::SettledHeader) => break,
            Some(_) => {}
            None if item.thread() => {
                if current == Section::Pinned {
                    pinned_order.push(item.id().to_owned());
                } else {
                    active_order.push(item.id().to_owned());
                }
            }
            None => lists_group |= current == section,
        }
    }
    let before = at.checked_sub(1).map(|index| moved[index]);
    let after = moved.get(at + block.len()).copied();
    let own = active.group();
    let group = if moves_group.is_some() || section == Section::Settled || to == from {
        own
    } else {
        match before {
            Some(Item::Heading { group, .. }) => Some(group.as_str()),
            Some(Item::Thread {
                group: Some(group), ..
            }) if after.is_some_and(|it| it.member_of(group)) || own == Some(group.as_str()) => {
                Some(group.as_str())
            }
            _ => None,
        }
    };
    // Active lists groups before the other threads: a row cannot land across that line.
    let below = moved.iter().enumerate().skip(at + block.len());
    let below = below.into_iter().find(|(index, item)| match item.marker() {
        Some(marker) => !marker.placeholder(),
        None => {
            item.thread()
                || item
                    .group()
                    .is_some_and(|group| member(&moved, index + 1, group))
        }
    });
    let below = below.map(|(_, item)| *item);
    let crosses = match group {
        None => below.is_some_and(|it| it.heading() || (it.thread() && !it.loose())),
        Some(_) => before.is_some_and(Item::loose),
    };
    if section == Section::Active && crosses {
        return None;
    }
    // The first member of a row's unit: the row itself, or the first member of its group.
    let lead = |start: Option<usize>, up: bool| -> Option<String> {
        let mut index = start;
        loop {
            let here = index?;
            let item = *moved.get(here)?;
            let next = if up {
                here.checked_sub(1)
            } else {
                Some(here + 1)
            };
            if let Some(marker) = item.marker() {
                // The Pinned label and the placeholders sit inside a part, before its rows.
                if marker == Marker::PinnedHeader || marker.placeholder() {
                    index = next;
                    continue;
                }
                return None;
            }
            // In Active, a unit is bounded only by units of its own kind.
            if section == Section::Active && item.loose() == group.is_some() {
                index = next;
                continue;
            }
            let Some(of) = item.group() else {
                return Some(item.id().to_owned());
            };
            let mut first = here;
            while first > 0 && member(&moved, first - 1, of) {
                first -= 1;
            }
            if item.heading() {
                first += 1;
            }
            if member(&moved, first, of) {
                return Some(moved[first].id().to_owned());
            }
            index = next;
        }
    };
    let joins = active.thread() && group.is_some();
    let next = items.get(from + 1);
    let heir = match (active, next) {
        (
            Item::Thread {
                group: Some(of), ..
            },
            Some(next),
        ) if from > 0
            && items[from - 1].heading()
            && next.member_of(of)
            && !(group == Some(of) && before.is_some_and(Item::heading)) =>
        {
            Some(next.id().to_owned())
        }
        _ => None,
    };
    let mut top = at;
    if let Some(group) = group.filter(|_| joins) {
        while top > 0 && member(&moved, top - 1, group) {
            top -= 1;
        }
    }
    let id_of = |it: &Item| it.id().to_owned();
    let bounds = (lists_group && section != Section::Settled).then(|| {
        let lower = match before {
            Some(it) if joins && it.thread() => Some(id_of(it)),
            _ => lead(at.checked_sub(if joins { 2 } else { 1 }), true),
        };
        let upper = if joins {
            let group = group.unwrap_or_default();
            after.filter(|it| it.member_of(group)).map(id_of)
        } else {
            lead(Some(at + block.len()), false)
        };
        (lower, upper)
    });
    Some(Target {
        section,
        pinned: pinned_order,
        active: active_order,
        group: group.map(str::to_owned),
        bounds,
        heir,
        above: joins.then(|| moved[top..at].iter().map(|it| id_of(it)).collect()),
        stays: at == from && group == own,
    })
}

/// A key to write, by row name.
type Write = (String, String);

/// What the keys of one part are written among.
struct Keys<'a> {
    world: &'a World,
    section: Section,
    now: Millis,
}

impl<'a> Keys<'a> {
    fn of(&self, id: &str) -> Option<&'a str> {
        let row = self.world.rows.get(id)?;
        if self.section == Section::Pinned {
            row.pin_key.as_deref()
        } else {
            row.active_key.as_deref()
        }
    }

    fn writable(&self, id: &str) -> bool {
        self.world.rows.get(id).is_some_and(|row| row.writable)
    }

    fn all(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.world.rows.keys().filter_map(|id| self.of(id))
    }

    /// Where the first place begins, which leaves room for what returns.
    fn top(&self) -> Option<String> {
        (self.section == Section::Active).then(|| implied(self.now))
    }

    /// `count` new keys between two threads (`orderKeysWithin`). None where one of them has no
    /// key or there is no room. `placed` are keys that are about to be written.
    fn within(
        &self,
        before: Option<&str>,
        after: Option<&str>,
        count: usize,
        placed: Option<&(&str, String)>,
    ) -> Option<Vec<String>> {
        let key_of = |id: &str| match placed {
            Some((of, key)) if *of == id => Some(key.clone()),
            _ => self.of(id).map(str::to_owned),
        };
        let before = match before {
            None => None,
            Some(id) => Some(key_of(id)?),
        };
        let after = match after {
            None => None,
            Some(id) => Some(key_of(id)?),
        };
        let mut taken: HashSet<&str> = self.all().collect();
        if let Some((of, key)) = placed {
            taken = (self.world.rows.keys())
                .filter(|id| id.as_str() != *of)
                .filter_map(|id| self.of(id))
                .collect();
            taken.insert(key.as_str());
        }
        let top = self.top();
        let mut lower = match (&before, top) {
            (None, Some(top)) if after.as_ref().is_none_or(|after| top < *after) => Some(top),
            _ => before,
        };
        let mut keys = Vec::new();
        while keys.len() < count {
            let mut key = between(lower.as_deref(), after.as_deref());
            while key.as_deref().is_some_and(|key| taken.contains(key)) {
                key = between(key.as_deref(), after.as_deref());
            }
            keys.push(key.clone()?);
            lower = key;
        }
        Some(keys)
    }

    /// The writes for a thread dropped at its place in `order` (`arrange` in
    /// `planSidebarThreadDrop`). None where it cannot be written.
    fn thread(
        &self,
        moved: &str,
        source: Section,
        target: &Target,
        order: &[String],
    ) -> Option<Vec<Write>> {
        if !self.writable(moved) {
            return None;
        }
        let Some((before, after)) = &target.bounds else {
            return self.reorder(moved, order);
        };
        let pinned = target.section == Section::Pinned;
        let own = self.of(moved);
        // A group sits at its first member. The next one takes that key, so the group stays put.
        let mut heir: Option<(&str, String)> = None;
        if let (Some(id), Some(own)) = (target.heir.as_deref(), own)
            && source == target.section
            && (pinned || self.of(id).is_some())
        {
            if !self.writable(id) {
                return None;
            }
            let mut key = own.to_owned();
            if pinned {
                // Equal keys order by thread, and the heir's differs: it takes one on its side.
                let at = order.iter().position(|one| one == id);
                let tied = |one: &String| one != moved && one != id && self.of(one) == Some(own);
                let above = order.iter().take(at.unwrap_or_default()).any(tied);
                let below = order.iter().skip(at.map_or(0, |at| at + 1)).any(tied);
                if above || below {
                    let lower = self.all().filter(|key| *key < own).max();
                    let upper = self.all().filter(|key| *key > own).min();
                    key = match (above, below) {
                        (true, true) => return None,
                        (true, false) => between(Some(own), upper)?,
                        _ => between(lower, Some(own))?,
                    };
                }
            }
            heir = Some((id, key));
        }
        let placed = |id: &str| match &heir {
            Some((of, _)) if *of == id => true,
            _ => self.of(id).is_some(),
        };
        // A pinned group lists members with no key last: each one above the drop takes a key.
        let above = target.above.as_deref().filter(|_| pinned);
        let from = above.and_then(|above| above.iter().position(|id| !placed(id)));
        let mut run: Vec<&str> = match (above, from) {
            (Some(above), Some(from)) => above[from..].iter().map(String::as_str).collect(),
            _ => Vec::new(),
        };
        run.push(moved);
        let open = from.is_some_and(|from| from > 0)
            || (above.is_some() && after.as_deref().is_some_and(|id| !placed(id)));
        let keys = if from == Some(0) || run.iter().any(|id| !self.writable(id)) {
            None
        } else {
            let lower = match (above, from) {
                (Some(above), Some(from)) if from > 0 => Some(above[from - 1].as_str()),
                _ => before.as_deref(),
            };
            let upper = after.as_deref().filter(|_| !open);
            self.within(lower, upper, run.len(), heir.as_ref())
        };
        let Some(keys) = keys else {
            // With no key to write, a thread that changes part takes its default place.
            return (source != target.section).then(Vec::new);
        };
        let mut writes: Vec<Write> = (run.iter())
            .zip(keys)
            .map(|(id, key)| ((*id).to_owned(), key))
            .collect();
        let last = writes.pop()?;
        let heir = heir.map(|(id, key)| (id.to_owned(), key));
        Some(std::iter::once(last).chain(heir).chain(writes).collect())
    }

    /// The writes where the part lists no group (`planPinnedReorder`).
    fn reorder(&self, moved: &str, order: &[String]) -> Option<Vec<Write>> {
        let ids: Vec<&str> = (order.iter().map(String::as_str))
            .filter(|id| self.writable(id) || self.of(id).is_some())
            .collect();
        let listed: HashSet<&str> = ids.iter().copied().collect();
        let taken: HashSet<&str> = (self.world.rows.keys())
            .filter(|id| !listed.contains(id.as_str()))
            .filter_map(|id| self.of(id))
            .collect();
        let keys: Vec<Option<&str>> = ids.iter().map(|id| self.of(id)).collect();
        let may: Vec<bool> = ids.iter().map(|id| self.writable(id)).collect();
        let at = ids.iter().position(|id| *id == moved)?;
        let top = self.top();
        let writes = plan(&keys, &may, at, &taken, top.as_deref());
        if writes.iter().any(|(index, _)| !may[*index]) {
            return None;
        }
        // A row with no key that takes none cannot be passed.
        let assigned: HashSet<&str> = writes.iter().map(|(index, _)| ids[*index]).collect();
        let (mut frozen_above, mut assigned_above) = (false, false);
        for id in order {
            let frozen = !self.writable(id) && self.of(id).is_none();
            let written = assigned.contains(id.as_str());
            if (self.section == Section::Active && frozen && assigned_above)
                || (self.section == Section::Pinned && written && frozen_above)
            {
                return None;
            }
            frozen_above |= frozen;
            assigned_above |= written;
        }
        Some(
            (writes.into_iter())
                .map(|(index, key)| (ids[index].to_owned(), key))
                .collect(),
        )
    }
}

/// One thing a drop tells a server, about the row of that name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Unpin,
    Unsettle,
    Unsnooze,
    Settle,
    Pin(Option<String>),
    PinnedKey(String),
    ActiveKey(String),
    /// Into a group, or out of its own.
    Group(Option<String>),
}

/// What letting go does: what the servers are told, in turn, and where the row ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drop {
    pub source: Section,
    pub section: Section,
    pub group: Option<String>,
    pub steps: Vec<(String, Told)>,
    /// The Pinned and then the Active rows as the drop leaves them.
    pub order: Vec<String>,
}

/// The drop of the row or heading `dragged` over the entry `over` (`planDrop`). `members` are a
/// dragged group's threads in the part, in order. None where nothing would change or be written.
#[must_use]
pub fn drop(world: &World, dragged: &str, over: &str, now: Millis) -> Option<Drop> {
    let target = target(&world.items, dragged, over)?;
    let pinned = target.section == Section::Pinned;
    let (order, current) = if pinned {
        (&target.pinned, &world.pinned)
    } else {
        (&target.active, &world.active)
    };
    let keys = Keys {
        world,
        section: target.section,
        now,
    };
    let key_step = |(id, key): Write| {
        let told = if !pinned {
            Told::ActiveKey(key)
        } else if world.rows.get(&id).is_some_and(|row| row.pinned) {
            Told::PinnedKey(key)
        } else {
            // An unpinned member of a pinned group has no key to reorder: the key pins it.
            Told::Pin(Some(key))
        };
        (id, told)
    };
    let item = world.items.iter().find(|item| item.id() == dragged)?;
    if let Item::Heading { group, section, .. } = item {
        if order.len() <= current.len() && order.iter().zip(current).all(|(a, b)| a == b) {
            return None;
        }
        // Unpinned members of a pinned group follow its pinned ones and hold no place.
        let members: Vec<&str> = (world.items.iter())
            .filter(|item| item.member_of(group))
            .map(Item::id)
            .filter(|id| !pinned || world.rows.get(*id).is_some_and(|row| row.pinned))
            .collect();
        let (before, after) = target.bounds.as_ref()?;
        if members.is_empty() || members.iter().any(|id| !keys.writable(id)) {
            return None;
        }
        let written = keys.within(before.as_deref(), after.as_deref(), members.len(), None)?;
        let writes = (members.iter())
            .zip(written)
            .map(|(id, key)| ((*id).to_owned(), key));
        return Some(Drop {
            source: *section,
            section: target.section,
            group: Some(group.clone()),
            steps: writes.map(key_step).collect(),
            order: [target.pinned, target.active].concat(),
        });
    }
    let row = world.rows.get(dragged)?;
    let listed = row.listed?;
    // An unpinned member of a pinned group lists under Pinned. A drop there pins it.
    let source = if listed == Section::Pinned && !row.pinned {
        Section::Active
    } else {
        listed
    };
    // A server with groups off refuses the group, so the row is not offered a place in one.
    if target.group.is_some()
        && target.group != row.group
        && matches!(listed, Section::Pinned | Section::Active)
        && !row.grouping
    {
        return None;
    }
    let kept = !moves(source, &target, order, current);
    // None where nothing is to be done, also where it cannot be written.
    let writes: Option<Vec<Write>> = if source == Section::Working || target.stays || kept {
        None
    } else if target.section == Section::Settled {
        (source != Section::Settled).then(Vec::new)
    } else {
        keys.thread(dragged, source, &target, order)
            // In its own part, a pinned row with nothing to write stays as it is.
            .filter(|writes| !(pinned && source == Section::Pinned && writes.is_empty()))
    };
    let pins = pinned && source != Section::Pinned;
    // A pin with no key goes to the top of Pinned, and the thread's group would go with it.
    if let Some(writes) = &writes
        && pins
        && (listed == Section::Pinned || target.group.is_some())
        && !writes.iter().any(|(id, _)| id == dragged)
    {
        return None;
    }
    let change = target.group != row.group
        && matches!(listed, Section::Pinned | Section::Active)
        && row.writable;
    let steps = match writes {
        None => {
            // Only a drop that keeps the order can change the group with no key write.
            if !change || target.section != source || target.heir.is_some() || order != current {
                return None;
            }
            Vec::new()
        }
        Some(mut writes) => {
            let mut steps = Vec::new();
            let name = dragged.to_owned();
            if target.section == Section::Settled {
                steps.push((name, Told::Settle));
            } else if pins {
                let own = writes.iter().position(|(id, _)| id == dragged);
                let key = own.map(|at| writes[at].1.clone());
                // A thread that is already pinned keeps its own write among the others.
                if let Some(at) = own
                    && !row.pinned
                {
                    writes.remove(at);
                }
                steps.push((name, Told::Pin(key)));
                steps.extend(writes.into_iter().map(key_step));
            } else {
                if !pinned {
                    if row.pinned {
                        steps.push((name.clone(), Told::Unpin));
                    }
                    if row.settled {
                        steps.push((name.clone(), Told::Unsettle));
                    }
                    if source == Section::Snoozed {
                        steps.push((name, Told::Unsnooze));
                    }
                }
                steps.extend(writes.into_iter().map(key_step));
            }
            steps
        }
    };
    let mut steps = steps;
    if change {
        steps.push((dragged.to_owned(), Told::Group(target.group.clone())));
    }
    Some(Drop {
        source,
        section: target.section,
        group: target.group,
        steps,
        order: [target.pinned, target.active].concat(),
    })
}

/// Whether the drop moves the thread at all: not one that keeps its part and its order and
/// leaves no heir.
fn moves(source: Section, target: &Target, order: &[String], current: &[String]) -> bool {
    source != target.section
        || target.heir.is_some()
        || order != current
        || target.section == Section::Settled
}

/// A row of the list, or of a shelf under it, as the screen shows it.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    pub placed: Placed<'a>,
    pub group: Option<&'a str>,
    /// Listed among the pinned: pinned itself, or a member of a group with one that is.
    pub pinned: bool,
}

/// What a row goes by.
#[must_use]
pub fn row_name(server: &str, thread: &str) -> String {
    format!("{server}:{thread}")
}

/// What a marker goes by.
#[must_use]
pub fn marker_name(marker: Marker) -> String {
    format!("marker {marker:?}")
}

/// What a heading goes by.
#[must_use]
pub fn heading_name(pinned: bool, group: &str) -> String {
    let part = if pinned { "pinned" } else { "active" };
    format!("heading {part} {group}")
}

/// A row's group, where its server has groups on.
fn group_in<'a>(grouping: &HashSet<&str>) -> impl Fn(&Placed<'a>) -> Option<&'a str> {
    |it: &Placed<'a>| {
        let member = it.row.group.as_deref();
        let member = member.filter(|_| grouping.contains(it.server));
        member.map(|member| member.group.id.as_str())
    }
}

/// The list to drag in. `shown` are its rows from the top, those of the shelves among them,
/// `every` all rows of every server. `closed` says whether a heading is closed, `open` whether a row is the open
/// thread's, `grouping` and `writable` whether a server has groups on and can be told now.
/// `shelved` is whether the list has a Working section.
#[must_use]
pub fn world(
    shown: &[Shown<'_>],
    every: &[(&str, &[Arc<ThreadRow>])],
    closed: impl Fn(Section, &str) -> bool,
    open: impl Fn(&Placed) -> bool,
    grouping: impl Fn(&str) -> bool,
    writable: impl Fn(&str) -> bool,
    shelved: bool,
) -> World {
    let mut world = World::default();
    let group_of = |server: &str, row: &ThreadRow| {
        let member = row.group.as_deref().filter(|_| grouping(server));
        member.map(|member| member.group.id.clone())
    };
    for &(server, rows) in every {
        for row in rows {
            let held = Row {
                pinned: row.pinned,
                settled: row.settled,
                group: group_of(server, row),
                pin_key: row.pin_key.clone(),
                active_key: row.active_key.clone(),
                writable: writable(server),
                grouping: grouping(server),
                listed: None,
            };
            world.rows.insert(row_name(server, &row.id), held);
        }
    }
    // What the Active threads are sorted by, the keys of groups' members among them.
    let active: Vec<Placed<'_>> = { shown.iter() }
        .filter(|it| !it.pinned && it.placed.row.section == Lists::Active)
        .map(|it| it.placed)
        .collect();
    let context: Vec<Placed<'_>> = (every.iter())
        .flat_map(|&(server, rows)| rows.iter().map(move |row| Placed { server, row }))
        .filter(|it| !matches!(it.row.section, Lists::Unlisted))
        .collect();
    let grouped: HashSet<&str> = (every.iter().map(|(server, _)| *server))
        .filter(|server| grouping(server))
        .collect();
    let in_group = group_in(&grouped);
    for (it, key) in active
        .iter()
        .zip(super::active_keys(&active, &context, &in_group, shelved))
    {
        if let Some(row) = world.rows.get_mut(&row_name(it.server, &it.row.id)) {
            row.active_key = Some(key);
        }
    }
    let marker = |marker: Marker| Item::Marker {
        id: marker_name(marker),
        marker,
    };
    let lists = |it: &Shown<'_>| match it.placed.row.section {
        _ if it.pinned => Section::Pinned,
        Lists::Working => Section::Working,
        Lists::Snoozed => Section::Snoozed,
        Lists::Settled => Section::Settled,
        _ => Section::Active,
    };
    for section in [
        Section::Pinned,
        Section::Active,
        Section::Working,
        Section::Snoozed,
        Section::Settled,
    ] {
        let mut here = shown.iter().filter(|it| lists(it) == section).peekable();
        match section {
            Section::Pinned => world.items.push(marker(Marker::PinnedHeader)),
            Section::Active => {
                world.items.push(marker(Marker::PinnedDivider));
                world.items.push(marker(Marker::ActivePlaceholder));
            }
            Section::Working if here.peek().is_some() => {
                world.items.push(marker(Marker::WorkingHeader));
            }
            Section::Snoozed if here.peek().is_some() => {
                world.items.push(marker(Marker::SnoozedHeader));
            }
            // The web app has its place also where nothing is settled.
            Section::Settled => {
                world.items.push(marker(Marker::SettledHeader));
                world.items.push(marker(Marker::SettledPlaceholder));
            }
            _ => {}
        }
        let mut headed = HashSet::new();
        for it in here {
            let name = row_name(it.placed.server, &it.placed.row.id);
            let group = it.group.map(str::to_owned);
            let shut = it.group.is_some_and(|group| closed(section, group));
            if let Some(group) = it.group
                && headed.insert(group)
            {
                world.items.push(Item::Heading {
                    id: match section {
                        Section::Pinned => heading_name(true, group),
                        Section::Active => heading_name(false, group),
                        _ => format!("heading {section:?} {group}"),
                    },
                    section,
                    group: group.to_owned(),
                    closed: shut,
                });
            }
            if let Some(row) = world.rows.get_mut(&name) {
                row.listed = Some(section);
            }
            match section {
                Section::Pinned => world.pinned.push(name.clone()),
                Section::Active => world.active.push(name.clone()),
                _ => {}
            }
            world.items.push(Item::Thread {
                id: name,
                section,
                group,
                hidden: shut && !open(&it.placed),
            });
        }
    }
    world
}

/// The group of that id as a thread of it carries it.
fn group_named(every: &[(&str, &[Arc<ThreadRow>])], id: &str) -> Option<Group> {
    let members = every.iter().flat_map(|(_, rows)| rows.iter());
    let mut members = members.filter_map(|row| row.group.as_deref());
    let mut found: Option<&Group> = None;
    for member in members.by_ref().filter(|member| member.group.id == id) {
        if found.is_none_or(|group| group.icon.is_none()) {
            found = Some(&member.group);
        }
    }
    found.cloned()
}

/// A drop as it is told to the servers, each step about one thread.
#[must_use]
pub fn steps(drop: &Drop, every: &[(&str, &[Arc<ThreadRow>])]) -> Vec<order::Step> {
    let rows: HashMap<String, (&str, &Arc<ThreadRow>)> = (every.iter())
        .flat_map(|&(server, rows)| rows.iter().map(move |row| (server, row)))
        .map(|(server, row)| (row_name(server, &row.id), (server, row)))
        .collect();
    let step = |(name, told): &(String, Told)| {
        let &(server, row) = rows.get(name)?;
        let told = match told {
            Told::Unpin => order::Told::Unpin,
            Told::Unsettle => order::Told::Unsettle,
            Told::Unsnooze => order::Told::Unsnooze,
            Told::Pin(Some(key)) => order::Told::Pin(key.clone()),
            Told::Pin(None) => order::Told::PinTop,
            Told::PinnedKey(key) => order::Told::PinnedKey(key.clone()),
            Told::ActiveKey(key) => order::Told::ActiveKey(key.clone()),
            Told::Group(to) => order::Told::Group(Box::new((
                to.as_deref().and_then(|id| group_named(every, id)),
                row.group.as_deref().map(|member| member.group.clone()),
            ))),
            Told::Settle => order::Told::Settle,
        };
        Some(order::Step {
            server: server.to_owned(),
            thread: row.id.clone(),
            told,
        })
    };
    drop.steps.iter().filter_map(step).collect()
}

/// What one thread is told to become.
#[derive(Clone, Debug, Default)]
struct Change {
    pinned: Option<bool>,
    pin_key: Option<(Option<String>, String)>,
    /// The key it had, the one it gets, and when its old one was written.
    active_key: Option<(Option<String>, String, Option<Millis>)>,
    group: Option<(Option<String>, Option<Group>)>,
    /// It goes to the settled threads, or comes from them.
    settled: Option<bool>,
    wakes: bool,
}

/// A drop among headings the servers have not caught up with: the rows are shown as it leaves
/// them.
#[derive(Clone, Debug)]
pub struct Pending {
    changes: HashMap<(String, String), Change>,
    order: Vec<String>,
    at: Millis,
}

fn group_id(row: &ThreadRow) -> Option<&str> {
    row.group.as_deref().map(|member| member.group.id.as_str())
}

impl Pending {
    #[must_use]
    pub fn new(
        steps: &[order::Step],
        order: Vec<String>,
        every: &[(&str, &[Arc<ThreadRow>])],
        at: Millis,
    ) -> Self {
        let mut changes: HashMap<(String, String), Change> = HashMap::new();
        for step in steps {
            let row = find(every, &step.server, &step.thread);
            let change = changes
                .entry((step.server.clone(), step.thread.clone()))
                .or_default();
            let had_pin = || row.and_then(|row| row.pin_key.clone());
            match &step.told {
                order::Told::Unpin => change.pinned = Some(false),
                order::Told::Settle => change.settled = Some(true),
                order::Told::Unsettle => change.settled = Some(false),
                order::Told::Unsnooze => change.wakes = true,
                order::Told::PinTop => change.pinned = Some(true),
                order::Told::Pin(key) => {
                    change.pinned = Some(true);
                    change.pin_key = Some((had_pin(), key.clone()));
                }
                order::Told::PinnedKey(key) => change.pin_key = Some((had_pin(), key.clone())),
                order::Told::ActiveKey(key) => {
                    let had = row.and_then(|row| row.active_key.clone());
                    let stamped = row.and_then(|row| row.active_at);
                    change.active_key = Some((had, key.clone(), stamped));
                }
                order::Told::Group(groups) => {
                    let (to, was) = &**groups;
                    let was = was.as_ref().map(|group| group.id.clone());
                    change.group = Some((was, to.clone()));
                }
            }
        }
        Self { changes, order, at }
    }

    /// Shows each row as it is to be, in the part and at the place the drop gives it.
    pub fn apply(&self, listed: &mut [(Arc<str>, Arc<ThreadRow>)]) {
        for (server, row) in listed.iter_mut() {
            let name = (server.to_string(), row.id.clone());
            let Some(change) = self.changes.get(&name) else {
                continue;
            };
            self.change(Arc::make_mut(row), change);
        }
        let places: HashMap<&str, usize> = (self.order.iter().enumerate())
            .map(|(at, name)| (name.as_str(), at))
            .collect();
        listed.sort_by_cached_key(|(server, row)| {
            let place = places.get(row_name(server, &row.id).as_str());
            (row.section != Lists::Active, place.copied())
        });
    }

    /// One row as it is to be, where the drop changes it. What works goes on working.
    #[must_use]
    pub fn of_row(&self, server: &str, row: &ThreadRow) -> Option<Arc<ThreadRow>> {
        let change = self.changes.get(&(server.to_owned(), row.id.clone()))?;
        let mut new = row.clone();
        self.change(&mut new, change);
        if row.section == Lists::Working && new.section == Lists::Active {
            new.section = Lists::Working;
        }
        Some(Arc::new(new))
    }

    fn change(&self, row: &mut ThreadRow, change: &Change) {
        // What is dragged out of a shelf is in the list; what is settled leaves it.
        row.section = match change.settled {
            Some(true) => Lists::Settled,
            _ => Lists::Active,
        };
        if let Some(settled) = change.settled {
            row.settled = settled;
            row.pinned &= !settled;
        }
        if change.wakes || change.settled == Some(true) || change.pinned == Some(true) {
            row.snooze = None;
        }
        if let Some(pinned) = change.pinned {
            row.pinned = pinned;
        }
        if let Some((_, key)) = &change.pin_key {
            row.pin_key = Some(key.clone());
        }
        if let Some((_, group)) = &change.group {
            row.group = group.clone().map(|group| {
                let mut member = row.group.as_deref().cloned().unwrap_or_else(|| Member {
                    created: self.at,
                    ..Member::drafted(Group::default())
                });
                member.group = group;
                Arc::new(member)
            });
        }
        if let Some((_, key, _)) = &change.active_key {
            row.active_key = Some(key.clone());
            row.active_sort.clone_from(key);
            row.made_sort.clone_from(key);
            if let Some(member) = &mut row.group {
                Arc::make_mut(member).stamped = Some(self.at);
            }
        }
    }

    /// Whether the servers' rows say enough to be shown as they are: all has landed, or another's
    /// write has, or a thread is gone.
    #[must_use]
    pub fn over(&self, every: &[(&str, &[Arc<ThreadRow>])]) -> bool {
        let mut landed = true;
        for ((server, thread), change) in &self.changes {
            let Some(row) = find(every, server, thread) else {
                return true;
            };
            if change.settled.is_some_and(|settled| row.settled != settled)
                || (change.wakes && row.snooze.is_some())
            {
                landed = false;
            }
            if change.pinned.is_some_and(|pinned| row.pinned != pinned) {
                landed = false;
            }
            if let Some((had, key)) = &change.pin_key
                && row.pin_key.as_ref() != Some(key)
            {
                landed = false;
                if row.pin_key != *had {
                    return true;
                }
            }
            if let Some((had, key, stamped)) = &change.active_key {
                let unstamped = had.as_ref() == Some(key) && row.active_at == *stamped;
                if row.active_key.as_ref() != Some(key) || unstamped {
                    landed = false;
                    if row.active_key != *had {
                        return true;
                    }
                }
            }
            if let Some((was, to)) = &change.group {
                let now = group_id(row);
                if now != to.as_ref().map(|group| group.id.as_str()) {
                    landed = false;
                    if now != was.as_deref() {
                        return true;
                    }
                }
            }
        }
        landed
    }
}

fn find<'a>(
    every: &[(&str, &'a [Arc<ThreadRow>])],
    server: &str,
    thread: &str,
) -> Option<&'a Arc<ThreadRow>> {
    let (_, rows) = every.iter().find(|(of, _)| *of == server)?;
    rows.iter().find(|row| row.id == thread)
}
