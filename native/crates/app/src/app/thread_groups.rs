//! Groups of threads on the screen: what the row's menu does with them, and the window that adds a
//! thread to a group, renames one or takes its threads out (`ThreadGroupDialog.tsx`). A group is
//! of no one server, so the window is the app's and each change goes to its thread's server.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::group_icon;
use talia_native_client::project_setup::icon as project_icon;
use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::{self, Section, ThreadRow};
use talia_native_client::thread_groups::{self, Group, Line, Part};
use talia_native_client::threads::snooze::{self, Preset};

use super::folders;
use super::group_icon::IconEdit;
use super::one_list::Listed;
use super::selected_place::Fold;
use super::tidy::working_shelf;
use super::{App, Main};
use crate::app::notices::Notice;

const FAILED: &str = "Some threads could not be updated";

/// What the window is about.
pub enum Asks {
    /// These threads into a group, a new one or one there is.
    Add(Vec<Grouping>),
    Rename(Group),
    Dissolve(Group),
    /// "Unpin group" of the short list, which pins a group as a whole.
    Unpin(Group),
}

#[derive(Default)]
struct Sent {
    waiting: usize,
    /// Those that were refused: only they are sent again, as the others are not any more in the
    /// group they were in.
    failed: Vec<Grouping>,
    /// Every change was answered and none refused: the window is over.
    over: bool,
    /// A refusal was said, for all that were sent together.
    told: bool,
}

pub struct Dialog {
    pub asks: Asks,
    pub name: TextEdit,
    /// The picker of "Edit group".
    pub icon: Option<IconEdit>,
    /// Another for each window, so that each takes the keyboard anew.
    pub number: u64,
    sent: Rc<RefCell<Sent>>,
}

impl Dialog {
    /// A change is on its way: nothing in the window can be pressed.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.sent.borrow().waiting > 0
    }
}

/// A thread of the list: its server, its row, its group and whether it is among the pinned.
pub(crate) type Grouped = (Arc<str>, Arc<ThreadRow>, Option<Arc<str>>, bool);

#[derive(Default)]
pub struct Groups {
    pub(super) dialog: Option<Dialog>,
    asked: u64,
    /// The headings the user turned from how they start, read from this device when first needed.
    toggled: OnceCell<Vec<String>>,
    /// The heading whose menu is open.
    menu: Option<(Part, Group)>,
    /// The list open beside that menu.
    sub: Option<Beside>,
    /// The times "Snooze group" offers, as of when the menu opened.
    presets: Vec<Preset>,
}

/// A list beside a heading's menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Beside {
    Places,
    Times,
}

/// The heading of one group in one part of the list.
pub(crate) struct Head {
    pub part: Part,
    pub group: Group,
    /// Its threads, as places among those of the block, also while it is closed.
    pub rows: Vec<usize>,
    pub closed: bool,
    /// It holds the open thread.
    pub open_here: bool,
}

/// A line of a block of the list that has headings.
#[derive(Clone)]
pub(crate) enum Entry {
    Head(Arc<Head>),
    /// The thread at this place of those of the block.
    Row(usize),
    /// A project folder's heading, its thread at this place of those of the list, and its "Show
    /// more" (`app/folders.rs`).
    Folder(Arc<folders::Folder>),
    Folded(usize),
    More(Arc<folders::Folder>),
}

/// One thread, and the group it was in when the user asked.
#[derive(Clone)]
pub struct Grouping {
    pub server: Arc<str>,
    pub thread: String,
    pub was: Option<Group>,
}

impl App {
    /// The open window.
    #[must_use]
    pub fn group_dialog(&self) -> Option<&Dialog> {
        self.groups
            .dialog
            .as_ref()
            .filter(|dialog| !dialog.sent.borrow().over)
    }

    /// What the window's field writes into.
    pub(crate) fn group_name(&mut self) -> &mut TextEdit {
        match &mut self.groups.dialog {
            Some(dialog) => &mut dialog.name,
            None => &mut self.nowhere,
        }
    }

    pub fn ask_group(&mut self, asks: Asks) {
        let name = match &asks {
            Asks::Add(_) | Asks::Dissolve(_) | Asks::Unpin(_) => "",
            Asks::Rename(group) => &group.name,
        };
        let icon = match &asks {
            Asks::Rename(group) => Some(IconEdit::new(
                group.icon.as_ref(),
                group_icon::color_index(project_icon::color(&group.name)),
                project_icon::monogram(&group.name),
            )),
            Asks::Add(_) | Asks::Dissolve(_) | Asks::Unpin(_) => None,
        };
        self.groups.asked += 1;
        self.groups.dialog = Some(Dialog {
            icon,
            name: TextEdit::new(name),
            number: self.groups.asked,
            sent: Rc::default(),
            asks,
        });
    }

    pub fn close_group_dialog(&mut self) {
        if self.group_dialog().is_some_and(|dialog| !dialog.busy()) {
            self.groups.dialog = None;
        }
    }

    /// The threads of the servers that have groups on, each with its server.
    pub(crate) fn grouping_rows<'a>(
        &'a self,
        main: &'a Main,
    ) -> impl Iterator<Item = (&'a str, &'a ThreadRow)> {
        self.every_screen(main)
            .filter(|(_, screen)| thread_groups::enabled(screen.server_config().value()))
            .flat_map(|(server, screen)| {
                let rows = screen.view.shell.threads.iter();
                rows.map(move |row| (server, &**row))
            })
    }

    /// The groups that threads in the groups `has` can join (`joinableGroups`).
    #[must_use]
    pub(crate) fn groups_to_join(&self, main: &Main, has: &[Option<&str>]) -> Vec<Group> {
        let listed = thread_groups::listed(self.grouping_rows(main).map(|(_, row)| row));
        thread_groups::joinable(listed, has)
    }

    /// The groups the window offers for its thread, narrowed by what is typed, and the one the
    /// typed name is (`namedGroup`).
    #[must_use]
    pub fn offered_groups(&self, main: &Main) -> (Vec<Group>, Option<Group>) {
        let Some(dialog) = self.group_dialog() else {
            return Default::default();
        };
        let Asks::Add(threads) = &dialog.asks else {
            return Default::default();
        };
        let listed = thread_groups::listed(self.grouping_rows(main).map(|(_, row)| row));
        let typed = thread_groups::name(&dialog.name.text).map(|name| name.to_lowercase());
        let named = { listed.iter() }
            .find(|group| typed == Some(group.name.to_lowercase()))
            .cloned();
        let has = threads
            .iter()
            .map(|one| Some(one.was.as_ref()?.id.as_str()));
        let mut offered = thread_groups::joinable(listed, &has.collect::<Vec<_>>());
        if let Some(typed) = typed {
            offered.retain(|group| group.name.to_lowercase().contains(&typed));
        }
        (offered, named)
    }

    /// The window's button: into the named group, or with a new name, and out of it for all.
    pub fn submit_group(&mut self) {
        if let Some(Asks::Unpin(group)) = self.group_dialog().map(|dialog| &dialog.asks) {
            let id = group.id.clone();
            self.groups.dialog = None;
            self.unpin_group_in_short(&id);
            return;
        }
        let Some(main) = self.main() else {
            return;
        };
        let (_, named) = self.offered_groups(main);
        let Some(dialog) = self.group_dialog() else {
            return;
        };
        let typed = thread_groups::name(&dialog.name.text);
        // The server an id is to be made for, where the group is a new one.
        let mut new_on = None;
        let group = match (&dialog.asks, typed) {
            (Asks::Dissolve(_) | Asks::Unpin(_), _) => None,
            (_, None) => return,
            (Asks::Rename(group), Some(name)) => {
                let edit = dialog.icon.as_ref();
                let Some(icon) = edit.and_then(IconEdit::chosen) else {
                    return;
                };
                Some(Group {
                    id: group.id.clone(),
                    name,
                    icon,
                })
            }
            (Asks::Add(threads), Some(name)) => {
                if named.is_none() {
                    new_on = threads.first().map(|one| Arc::clone(&one.server));
                }
                named.or(Some(Group {
                    name,
                    ..Group::default()
                }))
            }
        };
        let group = match (group, new_on) {
            (Some(mut group), Some(server)) => {
                let Some(main) = self.server_mut(&server) else {
                    return;
                };
                group.id = main.new_id("group").replace(':', "-");
                Some(group)
            }
            (group, _) => group,
        };
        self.apply_group(group);
    }

    /// Sends the window's change to every thread it is about.
    pub fn apply_group(&mut self, group: Option<Group>) {
        let Some(dialog) = self.group_dialog().filter(|dialog| !dialog.busy()) else {
            return;
        };
        let sent = Rc::clone(&dialog.sent);
        let changes = match &dialog.asks {
            Asks::Add(threads) => {
                let left = std::mem::take(&mut sent.borrow_mut().failed);
                if left.is_empty() {
                    threads.clone()
                } else {
                    left
                }
            }
            // Every member, also those the list does not show now.
            Asks::Rename(of) | Asks::Dissolve(of) => match self.main() {
                Some(main) => { self.grouping_rows(main) }
                    .filter_map(|(server, row)| {
                        let has = &row.group.as_deref()?.group;
                        (has.id == of.id).then(|| Grouping {
                            server: Arc::from(server),
                            thread: row.id.clone(),
                            was: Some(has.clone()),
                        })
                    })
                    .collect(),
                None => return,
            },
            // It is kept on this device: no thread changes.
            Asks::Unpin(_) => return,
        };
        *sent.borrow_mut() = Sent {
            over: changes.is_empty(),
            ..Sent::default()
        };
        for change in changes {
            self.send_group(change, group.as_ref(), &sent);
        }
    }

    /// A thread of the list with the group it is in now.
    pub(crate) fn grouping(&self, server: &str, thread: &str) -> Option<Grouping> {
        let row = self.server_screen(server)?.listed(thread)?;
        Some(Grouping {
            server: Arc::from(server),
            thread: thread.to_owned(),
            was: row.group.as_deref().map(|member| member.group.clone()),
        })
    }

    /// Takes one thread out of its group, or puts it into one, without a window.
    pub fn set_group(&mut self, server: &str, thread: &str, group: Option<&Group>) {
        let one = self.grouping(server, thread);
        self.set_groups(one.into_iter().collect(), group);
    }

    /// The same for several: what fails of them is said once.
    pub(crate) fn set_groups(&mut self, threads: Vec<Grouping>, group: Option<&Group>) {
        let sent = Rc::default();
        for change in threads {
            self.send_group(change, group, &sent);
        }
    }

    fn send_group(&mut self, change: Grouping, group: Option<&Group>, sent: &Rc<RefCell<Sent>>) {
        let Some(main) = self.server_mut(&change.server) else {
            return;
        };
        let command = main.new_id("command");
        let payload = thread_groups::set(&command, &change.thread, group, change.was.as_ref());
        sent.borrow_mut().waiting += 1;
        let sent = Rc::clone(sent);
        main.call(Call::command(payload), move |main, answer| {
            let mut sent = sent.borrow_mut();
            sent.waiting -= 1;
            if let Err(refusal) = answer {
                sent.failed.push(change);
                if !std::mem::replace(&mut sent.told, true) {
                    main.notify(Notice::error(FAILED).text(refusal_words(&refusal)));
                }
            }
            sent.over = sent.waiting == 0 && sent.failed.is_empty();
        });
    }

    /// The rows of `merged` with those of a group together, as the servers that have groups on
    /// have them: each with its group, and whether it is listed among the pinned.
    pub(crate) fn grouped_list<'a>(
        &'a self,
        main: &'a Main,
        shown: impl Fn(&str, &ThreadRow) -> bool,
        dragged: impl FnOnce(&mut Vec<(Arc<str>, Arc<ThreadRow>)>),
    ) -> Vec<Grouped> {
        // Without a Working section what runs is in the list, wherever groups are on: what is
        // in none gets its order in `without_shelf`.
        let mixed = !working_shelf(main)
            && self.every_screen(main).any(|(server, screen)| {
                !main.hides(server) && thread_groups::enabled(screen.server_config().value())
            });
        let mut grouping = HashSet::new();
        // A server that the filter by machine leaves out has no thread in the list.
        let lists: Vec<(&str, Cow<'_, [Arc<ThreadRow>]>)> = { self.every_screen(main) }
            .filter(|(server, _)| !main.hides(server))
            .map(|(server, screen)| {
                let rows = &screen.view.shell.threads[..];
                let groups = thread_groups::enabled(screen.server_config().value());
                if groups {
                    grouping.insert(server);
                }
                let rows = if mixed {
                    Cow::Owned(rows.iter().map(shell::unshelved).collect())
                } else if groups {
                    Cow::Owned(rows.iter().map(thread_groups::in_place).collect())
                } else {
                    Cow::Borrowed(rows)
                };
                (server, rows)
            })
            .collect();
        let placed = merged(
            lists.iter().map(|(server, rows)| (*server, &rows[..])),
            shown,
        );
        let mut listed: Vec<(Arc<str>, Arc<ThreadRow>)> = { placed.iter() }
            .map(|it| (Arc::from(it.server), Arc::clone(it.row)))
            .collect();
        dragged(&mut listed);
        let placed: Vec<Placed<'_>> = { listed.iter() }
            .map(|(server, row)| Placed { server, row })
            .collect();
        let group_of = in_group(&grouping);
        let (arranged, pinned) = thread_groups::arrange(placed, &group_of, !mixed);
        { arranged.iter().enumerate() }
            .map(|(at, it)| {
                let group = group_of(it).map(Arc::from);
                let server = Arc::from(it.server);
                (server, Arc::clone(it.row), group, at < pinned)
            })
            .collect()
    }

    /// Whether the shown server has thread groups on, so that its list may hold headings.
    pub(crate) fn lists_groups(&self) -> bool {
        let main = self.main();
        main.is_some_and(|main| thread_groups::enabled(main.server_config().value()))
    }

    pub(super) fn toggled_groups(&self) -> &[String] {
        self.groups
            .toggled
            .get_or_init(|| self.store.toggled_groups())
    }

    /// Each group's icon, by the first of its threads that has one (`threadGroupIcons`).
    pub(crate) fn group_icons(&self, main: &Main) -> HashMap<String, Value> {
        let mut icons = HashMap::new();
        for (_, row) in self.grouping_rows(main) {
            let group = row.group.as_deref().filter(|_| row.listed);
            let Some(group) = group.map(|member| &member.group) else {
                continue;
            };
            if let Some(icon) = &group.icon {
                icons
                    .entry(group.id.clone())
                    .or_insert_with(|| icon.clone());
            }
        }
        icons
    }

    /// The lines of one block of the list. None where none of its threads is in a group, and on
    /// the "Working" shelf, which holds no grouped thread.
    pub(crate) fn group_lines(
        &self,
        main: &Main,
        threads: &[Listed],
        section: Section,
    ) -> Option<Arc<[Entry]>> {
        if threads.iter().all(|it| it.group.is_none()) {
            return None;
        }
        let pinned = threads.iter().take_while(|it| it.pinned).count();
        let parts = match section {
            Section::Active => vec![
                (Part::Pinned, 0..pinned),
                (Part::Active, pinned..threads.len()),
            ],
            Section::Snoozed => vec![(Part::Snoozed, 0..threads.len())],
            Section::Settled => vec![(Part::Settled, 0..threads.len())],
            Section::Working | Section::Unlisted => return None,
        };
        let icons = self.group_icons(main);
        let mut lines = Vec::new();
        for (part, range) in parts {
            let of = &threads[range.clone()];
            let groups: Vec<Option<&str>> = of.iter().map(|it| it.group.as_deref()).collect();
            let open = |at: usize| {
                let it = &of[at];
                !it.there && main.thread_id() == Some(it.row.id.as_str())
            };
            let closed = |group: &str, holds| self.group_closed(main, part, group, holds);
            for line in thread_groups::outline_with(&groups, open, closed) {
                lines.push(match line {
                    Line::Row(at) => Entry::Row(range.start + at),
                    Line::Heading(heading) => {
                        // By its own threads: a group that is all settled keeps its heading.
                        let first = heading.rows.first().and_then(|&at| of.get(at));
                        let member = first.and_then(|it| it.row.group.as_deref());
                        let Some(member) = member else {
                            continue;
                        };
                        let mut group = member.group.clone();
                        if let Some(icon) = icons.get(&group.id) {
                            group.icon = Some(icon.clone());
                        }
                        Entry::Head(Arc::new(Head {
                            part,
                            group,
                            rows: { heading.rows.iter() }.map(|at| range.start + at).collect(),
                            closed: heading.closed,
                            open_here: heading.open_here,
                        }))
                    }
                });
            }
        }
        Some(lines.into())
    }

    /// Whether a group is closed in this part of the list. The one that `holds` the open thread is
    /// open, unless it was closed over it.
    pub(super) fn group_closed(&self, main: &Main, part: Part, group: &str, holds: bool) -> bool {
        let opened = holds && !main.is_shut(&Fold::Group(part, group.to_owned()));
        !opened && thread_groups::closed(part, group, self.toggled_groups())
    }

    /// Opens a closed group and closes an open one, as it was drawn; it stays so on this device.
    pub(crate) fn turn_group(&mut self, head: &Head) {
        let (part, group) = (head.part, &head.group.id);
        let close = !head.closed;
        if let Some(main) = self.main() {
            let fold = Fold::Group(part, group.clone());
            main.keep_shut(fold, close);
        }
        if thread_groups::closed(part, group, self.toggled_groups()) != close {
            self.toggle_group(part, group);
        }
    }

    fn toggle_group(&mut self, part: Part, group: &str) {
        let mut toggled = self.toggled_groups().to_vec();
        thread_groups::toggle(&mut toggled, part, group);
        let kept = self.store.keep_toggled_groups(&toggled);
        self.groups.toggled = OnceCell::from(toggled);
        if let Err(error) = kept
            && let Some(main) = self.main_mut()
        {
            let notice = Notice::error("The group was not saved as it is");
            main.notify(notice.text(error.to_string()));
        }
    }

    pub(crate) fn group_menu_open(&self, part: Part, group: &str) -> bool {
        let menu = self.groups.menu.as_ref();
        menu.is_some_and(|(of, it)| *of == part && it.id == group)
    }

    /// The heading whose menu is open, while a thread is still in its group.
    pub(crate) fn group_menu(&self, main: &Main) -> Option<(Part, &Group)> {
        let (part, group) = self.groups.menu.as_ref()?;
        let kept = self.every_screen(main).any(|(_, screen)| {
            let rows = screen.view.shell.threads.iter();
            rows.filter_map(|row| row.group.as_deref())
                .any(|member| member.group.id == group.id)
        });
        kept.then_some((*part, group))
    }

    pub(crate) fn set_group_menu(&mut self, menu: Option<(Part, Group)>) {
        let first = menu
            .as_ref()
            .and_then(|(part, group)| self.heading_threads(*part, &group.id).into_iter().next());
        let screen = first.and_then(|(server, _)| self.server_screen(&server));
        let presets = screen.map(|main| snooze::presets(main.server_config().value(), self.now));
        self.groups.presets = presets.unwrap_or_default();
        self.groups.sub = None;
        self.groups.menu = menu;
    }

    pub(crate) fn group_list(&self) -> (Option<Beside>, &[Preset]) {
        (self.groups.sub, &self.groups.presets)
    }

    pub(crate) fn show_group_list(&mut self, which: Beside, open: bool) {
        if open {
            self.groups.sub = Some(which);
        } else if self.groups.sub == Some(which) {
            self.groups.sub = None;
        }
    }
}

/// The group each thread stands in, on the servers that have groups on.
fn in_group<'a, 'b>(grouping: &'b HashSet<&str>) -> impl Fn(&Placed<'a>) -> Option<&'a str> + 'b {
    move |it: &Placed<'a>| {
        let member = it.row.group.as_deref()?;
        (grouping.contains(it.server)).then_some(member.group.id.as_str())
    }
}
