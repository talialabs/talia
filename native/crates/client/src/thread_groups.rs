//! Groups of threads in the list (`packages/client-runtime/src/state/threadGroups.ts`, and
//! `layoutThreadGroupSection` in `threadListLayout.ts`): which groups there are to join, where
//! their threads stand in the list, which headings are closed, and the command that changes a
//! thread's group. Behind the server's `threadGroupsEnabled` setting, off by default.
//!
//! A group is no record of its own: a thread carries it, and threads with one id are one group,
//! also across servers.

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::shell::across::Placed;
use crate::shell::{Section, ThreadRow, order};
use crate::store::Store;
use crate::time::Millis;

pub mod drag;

/// The longest a name can be, in UTF-16 units.
pub const NAME_MAX: usize = 80;

/// How many closed or opened groups are remembered.
const TOGGLED_MAX: usize = 200;

/// The group a thread is in, as it carries it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// As the server has it (`ProjectIconOverride`); it goes back unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
}

/// A listed thread's group, and the times that give the group its place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Member {
    pub group: Group,
    pub(crate) created: Millis,
    /// When it was created, or unsettled again if later.
    pub(crate) anchor: Millis,
    /// When its newest run was asked for or ended.
    pub(crate) run: Millis,
    /// When the user last moved it among the active ones.
    pub(crate) stamped: Option<Millis>,
}

impl Member {
    /// A group for pictures and tests that have no server.
    #[must_use]
    pub fn sample(id: &str, name: &str) -> Self {
        Self {
            group: Group {
                id: id.to_owned(),
                name: name.to_owned(),
                icon: None,
            },
            ..Self::default()
        }
    }
}

impl Member {
    /// The group of a thread that is not there yet.
    #[must_use]
    pub fn drafted(group: Group) -> Self {
        Self {
            group,
            created: 0,
            anchor: 0,
            run: 0,
            stamped: None,
        }
    }
}

/// Whether a server has the switch on, by its config.
#[must_use]
pub fn enabled(config: &Value) -> bool {
    config["settings"]["threadGroupsEnabled"].as_bool() == Some(true)
}

/// A typed name as the contract takes it, or none when nothing is left (`threadGroupName`).
#[must_use]
pub fn name(typed: &str) -> Option<String> {
    let clean: String = typed
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut units = 0;
    let cut: String = trim(&clean)
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= NAME_MAX
        })
        .collect();
    let cut = trim(&cut);
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// `String.prototype.trim`, which also takes the byte order mark.
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() && c != '\u{85}' || c == '\u{feff}')
}

/// `thread.group.set`: into a group, or out of it with none. `was` is the group the thread had
/// when the user chose: the server refuses if it has another by now.
#[must_use]
pub fn set(command: &str, thread: &str, group: Option<&Group>, was: Option<&Group>) -> Value {
    json!({
        "type": "thread.group.set",
        "commandId": command,
        "threadId": thread,
        "group": group,
        "expectedGroup": was,
    })
}

/// The groups a thread can join: one per id among the listed threads, by name. A group whose
/// threads have all been settled is left out. `rows` are those of the servers that have the
/// switch on.
#[must_use]
pub fn listed<'a>(rows: impl IntoIterator<Item = &'a ThreadRow>) -> Vec<Group> {
    let mut order: Vec<&str> = Vec::new();
    // For each id: the group as said by the first that has an icon, and whether one is unsettled.
    let mut found: HashMap<&str, (&Group, bool)> = HashMap::new();
    for row in rows {
        let Some(member) = row.group.as_deref().filter(|_| row.listed) else {
            continue;
        };
        let group = &member.group;
        let entry = found.entry(&group.id).or_insert_with(|| {
            order.push(&group.id);
            (group, false)
        });
        if entry.0.icon.is_none() && group.icon.is_some() {
            entry.0 = group;
        }
        entry.1 |= !row.settled;
    }
    let mut groups: Vec<Group> = order
        .iter()
        .filter_map(|id| found.get(id))
        .filter(|(_, open)| *open)
        .map(|(group, _)| (*group).clone())
        .collect();
    groups.sort_by(|a, b| by_name(&a.name, &b.name));
    groups
}

/// As `localeCompare` orders plain names: letters regardless of case, then lower case first.
fn by_name(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

/// The groups a menu offers for some threads: each that does not hold all of them.
#[must_use]
pub fn joinable(listed: Vec<Group>, threads: &[Option<&str>]) -> Vec<Group> {
    { listed.into_iter() }
        .filter(|group| threads.iter().any(|has| *has != Some(group.id.as_str())))
        .collect()
}

/// A grouped thread does not wait on the "Working" shelf: its group stays in place while it
/// works. Given to [`crate::shell::across::merged`] in place of the row of a server with the
/// switch on.
#[must_use]
pub fn in_place(row: &Arc<ThreadRow>) -> Arc<ThreadRow> {
    let mut row = Arc::clone(row);
    if row.group.is_some() && row.section == Section::Working {
        Arc::make_mut(&mut row).section = Section::Active;
    }
    row
}

/// The merged list with the threads of a group together (`partitionThreadList`). A pinned thread
/// keeps its whole group among the pinned; in the Active, Working and Snoozed lists groups come
/// before the threads without one; Pinned and Settled keep their order, each group where its
/// first thread is. `group` is a row's group id, none where its server has the switch off.
/// `shelved` is whether the list has a Working section: without one the rows are those of
/// [`crate::shell::unshelved`], and a run moves nothing.
///
/// With the rows, how many of the first of them are listed as Pinned: the pinned ones and the
/// others of their groups.
#[must_use]
pub fn arrange<'a>(
    placed: Vec<Placed<'a>>,
    group: impl Fn(&Placed<'a>) -> Option<&'a str>,
    shelved: bool,
) -> (Vec<Placed<'a>>, usize) {
    if placed.iter().all(|it| group(it).is_none()) {
        let pinned = { placed.iter() }
            .filter(|it| it.row.section == Section::Active && it.row.pinned)
            .count();
        return (placed, pinned);
    }
    let mut parts: [Vec<Placed<'a>>; 5] = Default::default();
    for it in placed {
        let part = match it.row.section {
            Section::Active if it.row.pinned => 0,
            Section::Active | Section::Unlisted => 1,
            Section::Working => 2,
            Section::Snoozed => 3,
            Section::Settled => 4,
        };
        parts[part].push(it);
    }
    let [mut pinned, mut active, working, snoozed, settled] = parts;
    let held: HashSet<&str> = pinned.iter().filter_map(&group).collect();
    let (with, rest): (Vec<_>, Vec<_>) =
        { active.into_iter() }.partition(|it| group(it).is_some_and(|id| held.contains(id)));
    pinned.extend(with);
    active = rest;
    // Members that are settled or snoozed still hold their group's place among the active.
    let context: Vec<Placed<'a>> = [&active, &working, &snoozed, &settled]
        .into_iter()
        .flatten()
        .copied()
        .collect();
    sort_active(&mut active, &context, &group, shelved);
    sort_pinned(&mut pinned, &group);
    let mut all = together(pinned, &group, false);
    let among_pinned = all.len();
    all.extend(together(active, &group, true));
    all.extend(together(working, &group, true));
    all.extend(together(snoozed, &group, true));
    all.extend(together(settled, &group, false));
    (all, among_pinned)
}

/// A thread's own place among the members of its group, and the one the oldest member gives the
/// group when it has none of its own.
struct Own {
    created: Millis,
    /// When that place was written.
    at: Millis,
    key: Option<String>,
    first: Option<String>,
}

/// The sort keys of the listed members of groups (`groupMemberKeys`): a group stays where its
/// oldest thread is, whatever its members do, and they are listed oldest first below it. `own` is
/// asked for the oldest with when the second was created, none for a group of one.
fn member_keys<'a>(
    listed: &[Placed<'a>],
    context: &[Placed<'a>],
    group: &impl Fn(&Placed<'a>) -> Option<&'a str>,
    own: impl Fn(&Placed<'a>, &Member, Option<Option<Millis>>) -> Own,
) -> HashMap<(&'a str, &'a str), Option<String>> {
    let id = |it: &Placed<'a>| (it.server, it.row.id.as_str());
    let shown: HashSet<_> = listed.iter().map(id).collect();
    let mut groups: HashMap<&str, Vec<(&Placed<'a>, &'a Member)>> = HashMap::new();
    let others = context.iter().filter(|it| !shown.contains(&id(it)));
    for it in listed.iter().chain(others) {
        if let (Some(group), Some(member)) = (group(it), it.row.group.as_deref()) {
            groups.entry(group).or_default().push((it, member));
        }
    }
    let mut keys = HashMap::new();
    for mut members in groups.into_values() {
        if !members.iter().any(|(it, _)| shown.contains(&id(it))) {
            continue;
        }
        members.sort_by_key(|(it, member)| (member.created, it.row.id.as_str(), it.server));
        let formed = members.get(1).map(|(_, member)| member.created);
        let own: Vec<Own> = members
            .iter()
            .enumerate()
            .map(|(at, (it, member))| own(it, member, (at == 0).then_some(formed)))
            .collect();
        let has = |own: &Own| own.key.is_some();
        let first = own
            .first()
            .and_then(|one| one.key.clone().or(one.first.clone()));
        let mut floor = first.clone();
        if own.first().is_some_and(has) {
            let lowest = own.iter().filter_map(|one| one.key.clone()).min();
            floor = lowest.min(floor);
        }
        for (at, (it, _)) in members.iter().enumerate() {
            let mut key = if at == 0 {
                first.clone()
            } else {
                own[at].key.clone()
            };
            if key.is_none() {
                let before = own
                    .iter()
                    .filter(|one| one.at < own[at].created)
                    .filter_map(|one| one.key.clone())
                    .max();
                // "n" sorts it just after, with room on both sides for a later drop.
                floor = before.max(floor).map(|base| format!("{base}n"));
                key.clone_from(&floor);
            }
            if shown.contains(&id(it)) {
                keys.insert(id(it), key);
            }
        }
    }
    keys
}

/// What each of the Active threads is sorted by, in their order (`activeSortKeys`): a member of
/// a group by the key of [`member_keys`], any other by its own. Without a Working section the
/// place a user gave a thread holds whatever it does since.
pub(crate) fn active_keys<'a>(
    active: &[Placed<'a>],
    context: &[Placed<'a>],
    group: &impl Fn(&Placed<'a>) -> Option<&'a str>,
    shelved: bool,
) -> Vec<String> {
    let mut keys = member_keys(active, context, group, |it, member, oldest| {
        // The oldest thread's last return before the group formed (`inboxOriginAt`).
        let origin = oldest.map_or(0, |formed| match formed {
            Some(formed) if member.run > formed => formed,
            _ => member.run,
        });
        let (placed, key) = if shelved {
            let placed = member.anchor.max(origin);
            let key = order::arranged(it.row.active_key.as_deref(), member.stamped, placed);
            (placed, key)
        } else {
            (member.anchor, it.row.active_key.clone())
        };
        Own {
            created: member.created,
            at: member.stamped.unwrap_or(Millis::MIN),
            key,
            first: Some(order::implied(placed)),
        }
    });
    { active.iter() }
        .map(|it| {
            let key = keys.remove(&(it.server, it.row.id.as_str())).flatten();
            key.unwrap_or_else(|| it.row.active_sort.clone())
        })
        .collect()
}

/// `sortActiveThreadsByOrderKey` with the keys of [`active_keys`].
fn sort_active<'a>(
    active: &mut [Placed<'a>],
    context: &[Placed<'a>],
    group: &impl Fn(&Placed<'a>) -> Option<&'a str>,
    shelved: bool,
) {
    let keys = active_keys(active, context, group, shelved);
    let mut keyed: Vec<(String, Placed<'a>)> =
        keys.into_iter().zip(active.iter().copied()).collect();
    keyed.sort_by(|(a, x), (b, y)| {
        (a, x.row.id.as_str(), x.server).cmp(&(b, y.row.id.as_str(), y.server))
    });
    for (place, (_, it)) in active.iter_mut().zip(keyed) {
        *place = it;
    }
}

/// `sortPinnedThreadsByOrderKey`: those with a key by it, then the others newest first, the
/// threads of a group oldest first where its oldest is.
pub(crate) fn sort_pinned<'a>(
    pinned: &mut [Placed<'a>],
    group: &impl Fn(&Placed<'a>) -> Option<&'a str>,
) {
    let keys = member_keys(pinned, &[], group, |it, member, _| Own {
        created: member.created,
        at: Millis::MIN,
        key: it.row.pin_key.clone(),
        first: it.row.pin_key.clone(),
    });
    let key = |it: &Placed<'a>| match keys.get(&(it.server, it.row.id.as_str())) {
        Some(key) => key.clone(),
        None => it.row.pin_key.clone(),
    };
    let created = |it: &Placed<'a>| {
        let member = it.row.group.as_deref().filter(|_| group(it).is_some());
        // A pinned row without a group is in order of when it was created.
        member.map_or(it.row.order, |member| member.created)
    };
    let mut oldest: HashMap<&str, Millis> = HashMap::new();
    for it in pinned.iter().filter(|it| key(it).is_none()) {
        if let Some(group) = group(it) {
            let at = oldest.entry(group).or_insert(Millis::MAX);
            *at = (*at).min(created(it));
        }
    }
    pinned.sort_by_cached_key(|it| {
        let key = key(it);
        let group = group(it);
        let place = group.and_then(|group| oldest.get(group).copied());
        let keyless = key.is_none().then(|| {
            let place = Reverse(place.unwrap_or_else(|| created(it)));
            (place, group.unwrap_or_default(), created(it))
        });
        (key.is_none(), key, keyless, it.row.id.as_str(), it.server)
    });
}

/// Each group's rows side by side (`adjacentGroupMembers`): where its first one is, or with
/// `first`, the groups before every row without one.
pub(crate) fn together<'a, T>(
    rows: Vec<T>,
    group: &impl Fn(&T) -> Option<&'a str>,
    first: bool,
) -> Vec<T> {
    let mut blocks: Vec<(bool, Vec<T>)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for row in rows {
        match group(&row) {
            Some(id) => match at.get(id) {
                Some(block) => blocks[*block].1.push(row),
                None => {
                    at.insert(id, blocks.len());
                    blocks.push((true, vec![row]));
                }
            },
            None => blocks.push((false, vec![row])),
        }
    }
    if first {
        // Stable: each keeps its order among its own kind.
        blocks.sort_by_key(|(grouped, _)| !grouped);
    }
    blocks.into_iter().flat_map(|(_, rows)| rows).collect()
}

/// A part of the list a group can have a heading in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Pinned,
    Active,
    Snoozed,
    Settled,
}

impl Part {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::Active => "active",
            Self::Snoozed => "snoozed",
            Self::Settled => "settled",
        }
    }

    /// What is set aside starts closed.
    #[must_use]
    pub fn starts_closed(self) -> bool {
        matches!(self, Self::Snoozed | Self::Settled)
    }

    /// Pinned and Active never list one group both, so they share what the user did with it.
    fn key(self, group: &str) -> String {
        if self.starts_closed() {
            format!("{}:{group}", self.name())
        } else {
            group.to_owned()
        }
    }
}

/// Whether a heading is closed. `toggled` holds what the user turned from how it starts.
#[must_use]
pub fn closed(part: Part, group: &str, toggled: &[String]) -> bool {
    let key = part.key(group);
    toggled.contains(&key) != part.starts_closed()
}

/// Turns a heading over (`toggleThreadGroupCollapse`).
pub fn toggle(toggled: &mut Vec<String>, part: Part, group: &str) {
    let key = part.key(group);
    if let Some(at) = toggled.iter().position(|one| *one == key) {
        toggled.remove(at);
    } else {
        toggled.push(key);
        let over = toggled.len().saturating_sub(TOGGLED_MAX);
        toggled.drain(..over);
    }
}

/// A line of one part of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Heading(Heading),
    /// The row at this place of those given.
    Row(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub group: String,
    /// The places of its rows, also while it is closed.
    pub rows: Vec<usize>,
    pub closed: bool,
    /// It holds the open thread.
    pub open_here: bool,
}

/// The headings of one part, and the rows left once closed groups hide theirs; a closed group
/// still shows the open thread. The rows are in the order of [`arrange`].
#[must_use]
pub fn outline(
    part: Part,
    groups: &[Option<&str>],
    open: impl Fn(usize) -> bool,
    toggled: &[String],
) -> Vec<Line> {
    outline_with(groups, open, |group, _| closed(part, group, toggled))
}

/// [`outline`] where `closed` says whether a group is, by its id and whether it holds the open
/// thread.
#[must_use]
pub fn outline_with(
    groups: &[Option<&str>],
    open: impl Fn(usize) -> bool,
    closed: impl Fn(&str, bool) -> bool,
) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut members: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, group) in groups.iter().enumerate() {
        if let Some(group) = group {
            members.entry(group).or_default().push(at);
        }
    }
    let mut shut: HashSet<&str> = HashSet::new();
    for (at, group) in groups.iter().enumerate() {
        let Some(group) = *group else {
            lines.push(Line::Row(at));
            continue;
        };
        if let Some(rows) = members.remove(group) {
            let open_here = rows.iter().any(|row| open(*row));
            let closed = closed(group, open_here);
            if closed {
                shut.insert(group);
            }
            lines.push(Line::Heading(Heading {
                group: group.to_owned(),
                open_here,
                rows,
                closed,
            }));
        }
        if !shut.contains(group) || open(at) {
            lines.push(Line::Row(at));
        }
    }
    lines
}

/// How many pull requests a group's threads have, each counted once: a fork keeps its source's
/// (`threadGroupPullRequestCount`).
#[must_use]
pub fn pull_requests<'a>(rows: impl IntoIterator<Item = &'a ThreadRow>) -> usize {
    let mut seen = HashSet::new();
    for row in rows {
        let mut any = false;
        for link in crate::thread_pulls::visible(&row.pulls) {
            any = true;
            seen.insert((link.repository.to_lowercase(), link.number));
        }
        if !any && let Some(pull) = &row.pull {
            seen.insert((pull.repository.to_lowercase(), pull.number));
        }
    }
    seen.len()
}

/// The file of the headings the user turned from how they start, on this device.
const TOGGLED: &str = "thread-groups.json";

impl Store {
    /// What [`closed`] and [`toggle`] take.
    #[must_use]
    pub fn toggled_groups(&self) -> Vec<String> {
        let kept = std::fs::read(self.folder().join(TOGGLED)).ok();
        kept.and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_toggled_groups(&self, toggled: &[String]) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let kept = talia_json::stringify(&json!(toggled));
        self.put_private_as::<Vec<String>>(TOGGLED, kept.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folded_headings_are_not_written_in_place() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        store.keep_toggled_groups(&["a".to_owned()]).expect("kept");
        // A second name of the same file sees only what is written into it.
        let held = folder.path().join("held");
        std::fs::hard_link(folder.path().join(TOGGLED), &held).expect("a link");
        store.keep_toggled_groups(&["b".to_owned()]).expect("kept");
        assert_eq!(std::fs::read_to_string(held).expect("read"), r#"["a"]"#);
        assert_eq!(store.toggled_groups(), ["b"]);
    }

    #[test]
    fn the_folded_headings_are_private_and_half_a_file_is_set_aside() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        let file = folder.path().join(TOGGLED);
        let half = r#"["pinned:a"#;
        std::fs::write(&file, half).expect("written");
        store.keep_toggled_groups(&["b".to_owned()]).expect("kept");
        let aside = folder.path().join("thread-groups.json.bad");
        assert_eq!(std::fs::read_to_string(aside).expect("set aside"), half);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(file).expect("there").permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn a_name_is_trimmed_and_cut_as_the_web_app_cuts_it() {
        assert_eq!(name("  a\tb\n "), Some("a b".to_owned()));
        assert_eq!(name(" \u{feff} "), None);
        let long = format!("{}{}", "x".repeat(79), "😀tail");
        assert_eq!(name(&long), Some("x".repeat(79)));
    }

    #[test]
    fn what_the_user_turned_is_remembered_up_to_a_number() {
        let mut toggled = Vec::new();
        for at in 0..=TOGGLED_MAX {
            toggle(&mut toggled, Part::Active, &format!("g{at}"));
        }
        assert_eq!(toggled.len(), TOGGLED_MAX);
        assert_eq!(toggled.first().map(String::as_str), Some("g1"));
        assert!(closed(Part::Pinned, "g1", &toggled));
        assert!(closed(Part::Settled, "g1", &toggled));
        toggle(&mut toggled, Part::Settled, "g1");
        assert!(!closed(Part::Settled, "g1", &toggled));
    }
}
