//! Where a drag goes in the list by what threads need ([`super::inbox`]), and what a drop tells the
//! servers: `resolveSidebarDropTarget`, `resolveSidebarDropVerb` (`Sidebar.logic.ts`), `planDrop`
//! and `planGroupDrop` (`Sidebar.tsx`) of the `refurnish` fork at `121103fdb0`;
//! `tests/upstream/short_drag.mjs` records what they answer.
//!
//! Unlike in the list of cards nothing is put in order by hand but what is pinned: Idle goes by
//! activity, a group by what its threads need. A group is pinned on this device alone.

use std::sync::Arc;

use super::ThreadRow;
use super::across::Placed;
use super::order::{Step, Told, pin_among};
use crate::thread_groups::Group;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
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
    PinnedDivider,
    /// The slot between Pinned and the first group. It draws nothing.
    GroupsHeader,
    NeedsHeader,
    IdleHeader,
    /// Idle while it has no row.
    ActivePlaceholder,
    Drafts,
    WorkingHeader,
    SnoozedHeader,
    SettledHeader,
    /// Settled while it has no row.
    SettledPlaceholder,
}

impl Marker {
    /// The section of what comes below it, where that is another one.
    fn starts(self) -> Option<Section> {
        match self {
            Self::PinnedHeader => Some(Section::Pinned),
            Self::PinnedDivider | Self::IdleHeader | Self::ActivePlaceholder => {
                Some(Section::Active)
            }
            // What the app fills itself takes no drop.
            Self::NeedsHeader | Self::Drafts | Self::WorkingHeader => Some(Section::Working),
            Self::SnoozedHeader => Some(Section::Snoozed),
            Self::SettledHeader => Some(Section::Settled),
            Self::GroupsHeader | Self::SettledPlaceholder => None,
        }
    }
}

/// One entry of the list (`SidebarListItem`). A thread and a heading go by a name of the caller's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Marker(Marker),
    Thread {
        name: String,
        section: Section,
        /// The group it lists under.
        group: Option<String>,
        /// Its group is closed: it keeps its place and draws no row.
        hidden: bool,
    },
    /// A group's heading; its threads follow it.
    Group {
        name: String,
        section: Section,
        group: String,
    },
}

/// An entry of the list, by what it goes by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    Name(String),
    Marker(Marker),
}

impl Item {
    #[must_use]
    pub fn is_at(&self, at: &At) -> bool {
        match (self, at) {
            (Self::Marker(marker), At::Marker(at)) => marker == at,
            (Self::Thread { name, .. } | Self::Group { name, .. }, At::Name(at)) => name == at,
            _ => false,
        }
    }

    fn name(&self) -> Option<&str> {
        match self {
            Self::Marker(_) => None,
            Self::Thread { name, .. } | Self::Group { name, .. } => Some(name),
        }
    }

    #[must_use]
    pub fn group(&self) -> Option<&str> {
        match self {
            Self::Marker(_) => None,
            Self::Thread { group, .. } => group.as_deref(),
            Self::Group { group, .. } => Some(group),
        }
    }

    fn is_heading(&self) -> bool {
        matches!(self, Self::Group { .. })
    }

    fn is_member(&self, of: &str) -> bool {
        !self.is_heading() && self.group() == Some(of)
    }
}

/// Where a drag over an entry puts the dragged one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub section: Section,
    /// The single pins as the drop orders them.
    pub pinned: Vec<String>,
    /// The headings and threads of the section, as the drop orders them. None of Settled.
    pub rows: Vec<String>,
    /// The group the dropped thread ends in.
    pub group: Option<String>,
    /// The pinned group that a dropped one goes above; none where it goes last.
    pub next_group: Option<String>,
    /// It keeps its place and its group.
    pub stays: bool,
}

fn section_at(items: &[&Item], end: usize) -> Section {
    { items.iter().take(end).rev() }
        .find_map(|item| match item {
            Item::Marker(marker) => marker.starts(),
            _ => None,
        })
        .unwrap_or(Section::Pinned)
}

/// Where the drag of `dragged` over `over` goes; none where it cannot land. Over any row of a group
/// a thread joins it, elsewhere it leaves its own. Groups stand above the single rows
/// (`resolveSidebarDropTarget`).
#[must_use]
pub fn target(items: &[Item], dragged: &str, over: &At) -> Option<Target> {
    let from = items.iter().position(|item| item.name() == Some(dragged))?;
    let to = items.iter().position(|item| item.is_at(over))?;
    let (active, over) = (&items[from], &items[to]);
    let mut end = from + 1;
    if let Item::Group { group, .. } = active {
        while items.get(end).is_some_and(|item| item.is_member(group)) {
            end += 1;
        }
    }
    let block = &items[from..end];
    let rest: Vec<&Item> = items[..from].iter().chain(&items[end..]).collect();
    let all: Vec<&Item> = items.iter().collect();
    let stays = (from..end).contains(&to);
    let down = to > from;
    let source = section_at(&all, from);
    let mut at = if stays {
        from
    } else if down {
        to + 1 - block.len()
    } else {
        to
    };
    let mut section = section_at(&rest, at);
    let mut group = active.group();
    let place = |marker: Marker| { rest.iter() }.position(|item| **item == Item::Marker(marker));
    let after = |marker: Marker| place(marker).map_or(0, |at| at + 1);
    let grouped = |at: usize| rest.get(at).is_some_and(|item| item.group().is_some());
    // The slot below the last group, or where the first one would stand.
    let groups_start = after(Marker::GroupsHeader).max(after(Marker::PinnedDivider));
    let mut groups_end = groups_start;
    while grouped(groups_end) {
        groups_end += 1;
    }
    let lists_groups = groups_end > groups_start || place(Marker::GroupsHeader).is_some();

    if stays {
        // Held over its own place a row keeps its group.
    } else if active.is_heading() {
        if *over == Item::Marker(Marker::GroupsHeader) && !down {
            // Nothing stands between the two: a group lifted past the first one is in Pinned.
            at = place(Marker::PinnedDivider)?;
            section = Section::Pinned;
        }
        if section == Section::Active && source == Section::Pinned {
            at = at.max(groups_start).min(groups_end);
        } else if section != Section::Pinned {
            return None;
        }
        // Never inside another group, and above the single pins.
        while grouped(at) && !rest[at].is_heading() {
            at = if down { at + 1 } else { at.checked_sub(1)? };
        }
        while at > 0 && matches!(rest[at - 1], Item::Thread { group: None, .. }) {
            at -= 1;
        }
    } else {
        let host = over.group();
        let host_section = section_at(&all, to);
        if let Some(host) =
            host.filter(|_| matches!(host_section, Section::Pinned | Section::Active))
        {
            // The order inside a group is not made by hand.
            if group == Some(host) && matches!(source, Section::Pinned | Section::Active) {
                return None;
            }
            group = Some(host);
            section = host_section;
            if over.is_heading() && !down {
                at += 1;
            }
        } else if section == Section::Pinned {
            group = None;
            at = at.max(after(Marker::PinnedHeader));
            while grouped(at) {
                at += 1;
            }
        } else if section == Section::Active {
            group = None;
            let idle = place(Marker::IdleHeader);
            if lists_groups {
                if !down && Some(at) == idle {
                    at += 1;
                }
                if at < groups_end.max(idle.map_or(0, |idle| idle + 1)) {
                    return None;
                }
            }
        }
    }
    if matches!(section, Section::Working | Section::Snoozed) {
        return None;
    }

    let mut pinned = Vec::new();
    let mut rows = [Vec::new(), Vec::new()];
    let mut next_group = None;
    let mut current = Section::Pinned;
    let single = !active.is_heading() && group.is_none();
    let moved = { rest[..at].iter().copied() }
        .chain(block)
        .chain(rest[at..].iter().copied());
    for (index, item) in moved.enumerate() {
        let Some(name) = item.name() else {
            if let Item::Marker(marker) = item {
                current = marker.starts().unwrap_or(current);
            }
            if matches!(current, Section::Snoozed | Section::Settled) {
                break;
            }
            continue;
        };
        if current == Section::Working {
            continue;
        }
        let of_pinned = current == Section::Pinned;
        rows[usize::from(!of_pinned)].push(name.to_owned());
        if !of_pinned {
            continue;
        }
        let own = (at..at + block.len()).contains(&index);
        match item {
            Item::Thread { group: None, .. } if !own => pinned.push(name.to_owned()),
            Item::Thread { .. } if own && single => pinned.push(name.to_owned()),
            Item::Group { group, .. } if index >= at + block.len() => {
                next_group.get_or_insert_with(|| group.clone());
            }
            _ => {}
        }
    }
    let [in_pinned, in_active] = rows;
    Some(Target {
        section,
        pinned,
        rows: match section {
            Section::Pinned => in_pinned,
            Section::Active => in_active,
            _ => Vec::new(),
        },
        group: group.map(str::to_owned),
        next_group,
        stays,
    })
}

/// What a drop goes by besides the entries.
pub struct World<'a, W, G> {
    pub items: &'a [Item],
    /// The sections are open: a closed one takes no drop.
    pub pinned_open: bool,
    pub idle_open: bool,
    /// The single pinned threads, in order.
    pub pinned: &'a [Placed<'a>],
    /// All rows, as each server has them.
    pub every: &'a [(&'a str, &'a [Arc<ThreadRow>])],
    /// Whether this server can be told, and whether it has groups switched on.
    pub writable: W,
    pub grouping: G,
}

/// A drop of a thread: where it goes, and what the servers are told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub target: Target,
    pub steps: Vec<Step>,
}

/// What a dragged row says it will do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Pin,
    Unpin,
    Settle,
    Unsettle,
    Wake,
}

impl Verb {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Pin => "Pin",
            Self::Unpin => "Unpin",
            Self::Settle => "Settle",
            Self::Unsettle => "Un-settle",
            Self::Wake => "Wake",
        }
    }
}

/// The word on the dragged row, which lists in `listed`. Joining a group has none: the row steps in
/// under the heading (`dragVerb`).
#[must_use]
pub fn verb(listed: Section, pinned: bool, target: &Target) -> Option<Verb> {
    let parked = matches!(listed, Section::Snoozed | Section::Settled);
    if !parked && target.group.is_some() && target.section != Section::Settled {
        return None;
    }
    let from = match listed {
        _ if parked => listed,
        _ if pinned => Section::Pinned,
        _ => Section::Active,
    };
    match (from, target.section) {
        (from, to) if from == to => None,
        (_, Section::Working | Section::Snoozed) => None,
        (_, Section::Pinned) => Some(Verb::Pin),
        (_, Section::Settled) => Some(Verb::Settle),
        (Section::Pinned, _) => Some(Verb::Unpin),
        (Section::Settled, _) => Some(Verb::Unsettle),
        _ => Some(Verb::Wake),
    }
}

impl<W: Fn(&str) -> bool, G: Fn(&str) -> bool> World<'_, W, G> {
    /// The target, unless the drop changes nothing or lands in a closed section.
    fn open_target(&self, dragged: &str, over: &At) -> Option<Target> {
        let target = target(self.items, dragged, over)?;
        let closed = match target.section {
            Section::Pinned => !self.pinned_open,
            Section::Active => target.group.is_none() && !self.idle_open,
            _ => false,
        };
        (!target.stays && !closed).then_some(target)
    }

    /// The groups that are pinned after the heading of `group` drops on `over`; none where that
    /// changes nothing (`planGroupDrop`).
    #[must_use]
    pub fn drop_group(
        &self,
        pinned_groups: &[String],
        dragged: &str,
        over: &At,
    ) -> Option<(Target, Vec<String>)> {
        let id = self
            .items
            .iter()
            .find(|item| item.name() == Some(dragged))?;
        let id = id.group().filter(|_| id.is_heading())?;
        let target = self.open_target(dragged, over)?;
        let mut next: Vec<String> = { pinned_groups.iter() }
            .filter(|one| *one != id)
            .cloned()
            .collect();
        if target.section == Section::Pinned {
            let before = target.next_group.as_ref();
            let at = before.and_then(|before| next.iter().position(|one| one == before));
            next.insert(at.unwrap_or(next.len()), id.to_owned());
        }
        (next != pinned_groups).then_some((target, next))
    }

    /// What the drop of a thread does; none where it changes nothing or cannot be done
    /// (`planDrop`). `group_of` is a group of the list by its id.
    #[must_use]
    pub fn drop_thread<'a>(
        &'a self,
        moved: Placed<'a>,
        dragged: &str,
        over: &At,
        group_of: impl Fn(&str) -> Option<Group>,
    ) -> Option<Dropped> {
        let listed = self.items.iter().find_map(|item| match item {
            Item::Thread { name, section, .. } if name == dragged => Some(*section),
            _ => None,
        })?;
        // A row of Working only goes out of the list.
        if listed == Section::Working || !(self.writable)(moved.server) {
            return None;
        }
        let target = self.open_target(dragged, over)?;
        let parked = matches!(listed, Section::Snoozed | Section::Settled);
        let pinned = moved.row.pinned;
        let groups = (self.grouping)(moved.server);
        let from = { moved.row.group.as_ref() }
            .filter(|_| groups)
            .map(|member| member.group.clone());
        let step = |told| Step {
            server: moved.server.to_owned(),
            thread: moved.row.id.clone(),
            told,
        };
        let regroup = |to: Option<Group>| step(Told::Group(Box::new((to, from.clone()))));
        let settles = target.section == Section::Settled;
        if let Some(to) = target.group.as_ref().filter(|_| !parked && !settles) {
            let to = group_of(to)?;
            let same = from.as_ref().is_some_and(|from| from.id == to.id);
            if same || !groups {
                return None;
            }
            // It keeps its pin and stands first there.
            let section = if pinned {
                Section::Pinned
            } else {
                Section::Active
            };
            let steps = vec![regroup(Some(to))];
            return Some(Dropped {
                target: Target { section, ..target },
                steps,
            });
        }
        // One that comes back from Snoozed or Settled keeps its group wherever it lands.
        let leaves = from.is_some() && !parked && !settles;
        let settled = moved.row.settled;
        let mut steps = Vec::new();
        if target.section == Section::Active || parked && target.group.is_some() {
            if !parked && !pinned && !leaves {
                return None;
            }
            steps.extend(pinned.then(|| step(Told::Unpin)));
            steps.extend(settled.then(|| step(Told::Unsettle)));
            steps.extend((listed == Section::Snoozed).then(|| step(Told::Unsnooze)));
        } else if settles {
            if listed == Section::Settled {
                return None;
            }
            steps.push(step(Told::Settle));
        } else {
            let own = |it: &Placed<'_>| it.server == moved.server && it.row.id == moved.row.id;
            let from = self.pinned.iter().position(own);
            let to = target.pinned.iter().position(|name| name == dragged)?;
            if from == Some(to) {
                return None;
            }
            let every = self.every.iter().copied();
            steps = pin_among(
                self.pinned,
                every,
                moved,
                to,
                pinned && !parked,
                &self.writable,
            )?;
        }
        steps.extend(leaves.then(|| regroup(None)));
        let target = if parked && target.group.is_some() {
            Target {
                section: Section::Active,
                ..target
            }
        } else {
            target
        };
        (!steps.is_empty()).then_some(Dropped { target, steps })
    }
}
