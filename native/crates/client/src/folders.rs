//! The list by project folders, the web app's "boring sidebar" (`SidebarProjectFolders`): which
//! folders there are and in which order, which threads each shows, and what is kept of it on this
//! device (`packages/client-runtime/src/state/threadListLayout.ts`, `apps/web/src/uiStateStore.ts`,
//! `apps/web/src/hooks/useSidebarProjectGroups.ts`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;

use serde::{Deserialize, Serialize};

use crate::glance::{self, Link, Mark};
use crate::pull_code::order::collate;
use crate::shell::groups::{Group, Member, normalized, place};
use crate::shell::{Section, ThreadRow};
use crate::store::Store;
use crate::time::{Millis, millis};

/// How many threads a folder shows before "Show more".
pub const PREVIEW: usize = 6;

/// What the threads a folder does not show say together, the most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dot {
    Attention,
    Failed,
    Working,
    Unread,
}

impl Dot {
    /// What the folder's name for a screen reader ends with.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Attention => "needs you",
            Self::Failed => "failed",
            Self::Working => "working",
            Self::Unread => "done",
        }
    }

    fn of(row: &ThreadRow, link: Option<Link>) -> Option<Self> {
        match glance::shown(row, link).mark? {
            Mark::Approval | Mark::Input | Mark::NeedsYou | Mark::Request | Mark::Limited => {
                Some(Self::Attention)
            }
            Mark::Failed => Some(Self::Failed),
            Mark::SettingUp | Mark::Goal | Mark::Working | Mark::Waiting => Some(Self::Working),
            Mark::Done => Some(Self::Unread),
            // Woken covers what is done.
            Mark::Woke => row.glance.is_unseen().then_some(Self::Unread),
            Mark::Connecting | Mark::Reconnecting | Mark::Offline => None,
        }
    }
}

/// A thread of the list as a folder needs it.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub server: &'a str,
    pub row: &'a ThreadRow,
    /// How its server is reached, where it is not.
    pub link: Option<Link>,
}

/// The threads of the folders in their order: the one last sent to first
/// (`sortWorkingThreadsBySend`).
pub fn newest_first(threads: &mut [Entry<'_>]) {
    threads.sort_by(|a, b| {
        let sent = b.row.sent.cmp(&a.row.sent);
        sent.then_with(|| a.row.id.cmp(&b.row.id))
            .then_with(|| a.server.cmp(b.server))
    });
}

/// What the user made of one folder.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub open: bool,
    /// "Show more" was pressed.
    pub all: bool,
    /// It stands there without threads too.
    pub keep_empty: bool,
}

/// One folder of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    /// Which of the groups.
    pub group: usize,
    pub open: bool,
    /// Which of the threads it shows, in their order.
    pub rows: Vec<usize>,
    pub hidden: usize,
    /// Of what is hidden.
    pub dot: Option<Dot>,
    pub can_show_less: bool,
}

/// `buildProjectFolderSections`: the threads in the folders of their projects, both in the order
/// they come in. A thread whose project is in no group is left out. `selected`, the open thread, is
/// shown in a closed folder too.
pub fn sections(
    groups: &[Group<'_>],
    threads: &[Entry<'_>],
    look: impl Fn(&Group<'_>) -> Look,
    selected: Option<usize>,
) -> Vec<Folder> {
    let mut of: HashMap<(&str, &str), usize> = HashMap::new();
    for (at, group) in groups.iter().enumerate() {
        for member in &group.members {
            of.insert((member.server, &member.project.id), at);
        }
    }
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); groups.len()];
    for (at, thread) in threads.iter().enumerate() {
        let group = of.get(&(thread.server, thread.row.project_id.as_str()));
        if let Some(bucket) = group.and_then(|&group| buckets.get_mut(group)) {
            bucket.push(at);
        }
    }
    let mut folders = Vec::new();
    for (group, (shape, all)) in groups.iter().zip(buckets).enumerate() {
        let look = look(shape);
        if all.is_empty() && !look.keep_empty {
            continue;
        }
        let preview = if look.open { PREVIEW } else { 0 };
        let tail = all.get(preview..).unwrap_or_default();
        let hidden: Vec<usize> = (tail.iter().copied())
            .filter(|&at| selected != Some(at))
            .collect();
        let lists_all = look.open && look.all || hidden.is_empty();
        let can_show_less = look.open && look.all && !hidden.is_empty();
        let (rows, hidden) = if lists_all {
            (all, Vec::new())
        } else {
            let selected = tail.iter().filter(|&&at| selected == Some(at));
            let rows = all.iter().take(preview).chain(selected).copied().collect();
            (rows, hidden)
        };
        let dots = hidden.iter().filter_map(|&at| {
            let thread = threads.get(at)?;
            Dot::of(thread.row, thread.link)
        });
        folders.push(Folder {
            group,
            open: look.open,
            rows,
            dot: dots.min(),
            hidden: hidden.len(),
            can_show_less,
        });
    }
    folders
}

/// In which order the projects are (`sidebarProjectSortOrder`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// The one last written to first.
    LastMessage,
    Created,
    /// As the user put them.
    Manual,
}

impl Order {
    /// The setting's value.
    #[must_use]
    pub fn of(value: &str) -> Self {
        match value {
            "created_at" => Self::Created,
            "manual" => Self::Manual,
            _ => Self::LastMessage,
        }
    }
}

/// `sortLogicalProjectsByRanks`: the groups by their newest thread, one without a thread by the
/// project that stands for it. In the order the user made they stay as they are.
#[must_use]
pub fn ranked<'a>(
    groups: Vec<Group<'a>>,
    threads: impl IntoIterator<Item = (&'a str, &'a ThreadRow)>,
    order: Order,
) -> Vec<Group<'a>> {
    if order == Order::Manual {
        return groups;
    }
    let mut newest: HashMap<(&str, &str), Option<Millis>> = HashMap::new();
    for (server, row) in threads {
        if row.section == Section::Unlisted {
            continue;
        }
        let at = match order {
            Order::Created => row.created,
            _ => row.written,
        };
        let known = newest.entry((server, &row.project_id)).or_default();
        *known = (*known).max(at);
    }
    let rank = |group: &Group| {
        let members = group.members.iter();
        let threads =
            members.filter_map(|one| newest.get(&(one.server, one.project.id.as_str())).copied());
        threads.max().unwrap_or_else(|| {
            let project = group.representative.project;
            match (order, project.updated_at.as_str()) {
                (Order::Created, _) | (_, "") => millis(&project.created_at),
                (_, updated) => millis(updated),
            }
        })
    };
    let mut ranked: Vec<_> = groups.into_iter().map(|one| (rank(&one), one)).collect();
    ranked.sort_by(|(a, one), (b, other)| {
        b.cmp(a)
            .then_with(|| {
                collate(
                    &one.representative.project.title,
                    &other.representative.project.title,
                )
            })
            .then_with(|| collate(&one.key, &other.key))
    });
    ranked.into_iter().map(|(_, group)| group).collect()
}

/// `pickableProjectGroups`, then the ones put away: the order of the folders.
#[must_use]
pub fn pinned_first(groups: Vec<Group<'_>>) -> Vec<Group<'_>> {
    let mut groups = groups;
    groups.sort_by_key(|group| match (group.archived(), group.pinned()) {
        (true, _) => 2,
        (false, true) => 0,
        (false, false) => 1,
    });
    groups
}

/// What the user made of the folders, on this device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The folders opened or closed, by each of [`keys`]: what was closed stays so when its
    /// projects are grouped another way.
    expanded: BTreeMap<String, bool>,
    /// The folders of the servers ([`place`]) in the order the user made, those of servers that are
    /// away now too.
    order: Vec<String>,
}

/// What a folder is remembered by, the most specific first (`sidebarFolderExpansionKeys`).
fn keys(group: &Group<'_>) -> Vec<String> {
    let places = || group.places.iter().copied();
    let path = |one: Member<'_>| {
        let root = normalized(&one.project.workspace_root);
        format!("legacy-project-cwd:{root}")
    };
    std::iter::once(group.key.clone())
        .chain(places().map(place))
        .chain(places().map(path))
        .collect()
}

impl Kept {
    #[must_use]
    pub fn is_open(&self, group: &Group<'_>) -> bool {
        let kept = keys(group);
        kept.iter()
            .find_map(|key| self.expanded.get(key))
            .copied()
            .unwrap_or(true)
    }

    pub fn toggle(&mut self, group: &Group<'_>) {
        let open = !self.is_open(group);
        for key in keys(group) {
            self.expanded.insert(key, open);
        }
    }

    /// `orderItemsByPreferredIds`: the projects as the user put them, new ones last. Of two at one
    /// folder only the first moves.
    #[must_use]
    pub fn ordered<'a>(&self, projects: Vec<Member<'a>>) -> Vec<Member<'a>> {
        let mut left: Vec<Option<Member>> = projects.into_iter().map(Some).collect();
        let mut ordered = Vec::with_capacity(left.len());
        let mut at: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, one) in left.iter().enumerate().rev() {
            if let Some(one) = one {
                at.entry(place(*one)).or_default().push(index);
            }
        }
        for key in &self.order {
            let next = at.get_mut(key).and_then(Vec::pop);
            ordered.extend(next.and_then(|index| left.get_mut(index)?.take()));
        }
        ordered.extend(left.into_iter().flatten());
        ordered
    }

    /// `reorderProjects`: `dragged` goes to where `target` is among all groups, in the order they
    /// have without the pinned ones first. Projects of servers that are away keep their places in
    /// the order. False when nothing changes.
    pub fn reorder(&mut self, groups: &[Group<'_>], dragged: &str, target: &str) -> bool {
        let at = |key: &str| groups.iter().position(|one| one.key == key);
        let (Some(from), Some(to)) = (at(dragged), at(target)) else {
            return false;
        };
        if from == to {
            return false;
        }
        let mut moved: Vec<&Group> = groups.iter().collect();
        let dragged = moved.remove(from);
        moved.insert(to, dragged);
        let ordered: Vec<String> = (moved.iter())
            .flat_map(|group| group.places.iter().copied().map(place))
            .collect();
        let loaded: HashSet<&String> = ordered.iter().collect();
        let mut seen = HashSet::new();
        let mut next = ordered.iter();
        let mut order = Vec::with_capacity(ordered.len());
        for key in &self.order {
            if !seen.insert(key) {
                continue;
            }
            match loaded.contains(key) {
                true => order.extend(next.next().cloned()),
                false => order.push(key.clone()),
            }
        }
        order.extend(next.cloned());
        let changed = order != self.order;
        self.order = order;
        changed
    }
}

const FILE: &str = "project-folders.json";

impl Store {
    #[must_use]
    pub fn project_folders(&self) -> Kept {
        let kept = std::fs::read(self.folder().join(FILE)).ok();
        kept.and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_project_folders(&self, kept: &Kept) -> io::Result<()> {
        self.make_folder()?;
        let kept = talia_json::stringify(&serde_json::json!(kept));
        std::fs::write(self.folder().join(FILE), kept)
    }
}

#[cfg(test)]
mod made_by_old {
    use std::collections::BTreeMap;

    use crate::Store;
    use crate::thread_groups::{Part, toggle};
    use crate::window_frame::{Confirm, Frame, Kept as Window, Zoom};

    #[test]
    fn made_by_the_old_writers() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let folders = super::Kept {
            expanded: BTreeMap::from([
                ("github.com/keeper/lamp".to_owned(), false),
                ("legacy-project-cwd:/home/keeper/lamp".to_owned(), false),
                ("project:one".to_owned(), true),
            ]),
            order: vec!["here:project:two".to_owned(), "here:project:one".to_owned()],
        };
        store.keep_project_folders(&folders).expect("folders");
        let window = Window {
            frame: Some(Frame {
                position: (-12, 40),
                size: (1280, 800),
                scale: 2.0,
                maximized: false,
                full_screen: true,
            }),
            zoom: Zoom::new(-2),
            confirm: Confirm::Twice,
        };
        store.keep_window(window).expect("window");
        let mut toggled = Vec::new();
        toggle(&mut toggled, Part::Active, "lamp room");
        toggle(&mut toggled, Part::Settled, "oil \"store\"");
        store.keep_toggled_groups(&toggled).expect("groups");
        store.keep_list_width(Some(312.5)).expect("width");
        let hidden = ["env-tower".to_owned(), "env-shed".to_owned()];
        store.keep_hidden_servers(&hidden).expect("hidden");
        let mut said = String::new();
        for name in ["project-folders.json", "window.json", "thread-groups.json", "list.json"] {
            let bytes = std::fs::read_to_string(folder.path().join(name)).expect("written");
            said.push_str(&format!("\nOLD {name} [{bytes}]"));
        }
        panic!("{said}");
    }
}
