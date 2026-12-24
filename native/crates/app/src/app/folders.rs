//! The list by project folders (`boringSidebarEnabled`): which folders the list has now, what is
//! folded, shown whole and dragged, and what a press on a folder does. The rules are
//! `talia_native_client::folders`; what is drawn is `folders_view.rs`.
//!
//! The folders are the window's: every server's screen holds the same [`Window`], inside the one
//! the list's selection is in.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{PointerPress, Tx};
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_client::folders::{
    Dot, Entry as Thread, Kept, Look, Order, newest_first, pinned_first, ranked, sections,
};
use talia_native_client::glance::Link;
use talia_native_client::shell::Section;
use talia_native_client::shell::groups::{Group, Member, grouped};
use talia_native_client::wire::Project;

use super::notices::Notice;
use super::one_list::Listed;
use super::selected_place::Fold;
use super::{App, Main};
use crate::composer;

/// This device shows the list by project (`boringSidebarEnabled`).
pub(crate) const ON: &str = "boringSidebarEnabled";
/// A folder's rows have two lines (`boringSidebarMultilineRows`).
const MULTILINE: &str = "boringSidebarMultilineRows";
/// In which order the projects are (`sidebarProjectSortOrder`).
pub(crate) const ORDER: &str = "sidebarProjectSortOrder";

/// What the window knows of the folders.
#[derive(Default)]
pub(crate) struct Window {
    /// What this device remembers: what is folded, and the order made by hand.
    kept: Kept,
    /// The folders where "Show more" was pressed.
    all: HashSet<String>,
    /// The folder whose menu is open, and where.
    menu: Option<(String, PointerPress)>,
    /// The folder being dragged, and the one it is over.
    dragged: Option<String>,
    over: Option<String>,
}

impl Window {
    pub(crate) fn load(&mut self, store: &Store) {
        self.kept = store.project_folders();
    }
}

/// One folder of the list as it is drawn.
#[derive(Clone, Debug)]
pub(crate) struct Folder {
    /// What the projects of it are remembered by.
    pub key: String,
    pub name: String,
    pub pinned: bool,
    pub archived: bool,
    pub open: bool,
    /// The places of its threads among those of the list.
    pub rows: Vec<usize>,
    /// How many it does not show.
    pub hidden: usize,
    /// What the ones it does not show say together.
    pub dot: Option<Dot>,
    pub can_show_less: bool,
    /// The server and project that stand for it.
    pub server: Arc<str>,
    pub project: String,
    /// That project's folder on its server.
    pub root: String,
    /// Its projects, each with its server.
    pub members: Vec<(Arc<str>, String)>,
    /// It is the one being dragged, or the one that would take it.
    pub lifted: bool,
    pub over: bool,
}

/// The pinned rows and the folders under them.
#[derive(Default)]
pub(crate) struct Tree {
    pub pinned: Vec<usize>,
    pub folders: Vec<Folder>,
}

#[must_use]
pub(crate) fn on(main: &Main) -> bool {
    main.device().on(ON)
}

#[must_use]
pub(crate) fn multiline(main: &Main) -> bool {
    main.device().on(MULTILINE)
}

#[must_use]
fn order(main: &Main) -> Order {
    Order::of(main.device().value(ORDER).as_str().unwrap_or_default())
}

/// The screens whose projects and threads make the folders, each with its server's id, the shown
/// one first.
type Screens<'a> = [(&'a str, &'a Main)];

/// The projects of the screens as the folders have them, in the order the setting says, the pinned
/// not yet first.
fn groups<'a>(screens: &Screens<'a>, main: &Main, kept: &Kept, shown: &str) -> Vec<Group<'a>> {
    let order = order(main);
    let mut members: Vec<Member<'a>> = screens
        .iter()
        .flat_map(|&(server, screen)| {
            let projects = screen.view.shell.projects.iter();
            projects.map(move |project| Member { server, project })
        })
        .collect();
    if order == Order::Manual {
        members = kept.ordered(members);
    }
    let scratch = |one: Member| {
        let screen = screens.iter().find(|(server, _)| *server == one.server);
        screen.is_some_and(|(_, screen)| screen.is_scratch(one.project))
    };
    let threads = screens.iter().flat_map(|&(server, screen)| {
        let rows = screen.view.shell.threads.iter();
        rows.map(move |row| (server, &**row))
    });
    let groups = grouped(members, shown, &main.grouping_rules(), scratch);
    ranked(groups, threads, order)
}

/// Where each project stands in the order the setting "Project order" says.
fn places<'a>(screens: &Screens<'a>, main: &Main) -> HashMap<(&'a str, &'a str), usize> {
    let kept = main.folder_window(|window| window.kept.clone());
    let shown = screens.first().map_or("", |(server, _)| *server);
    let groups = groups(screens, main, &kept, shown);
    let members = groups.iter().flat_map(|group| &group.members);
    let projects = members.map(|one| (one.server, one.project.id.as_str()));
    projects.zip(0..).collect()
}

/// The groups of a list of projects in that order, as the palette and the pickers have them
/// (`useSortedProjectGroups`).
pub(crate) fn sort_groups<'a>(screens: &Screens<'a>, main: &Main, groups: &mut [Group<'a>]) {
    let places = places(screens, main);
    groups.sort_by_key(|group| {
        let members = group.members.iter();
        let found = members.filter_map(|one| {
            let project = (one.server, one.project.id.as_str());
            places.get(&project).copied()
        });
        found.min().unwrap_or(usize::MAX)
    });
}

/// The list by folders: `all` is the list as `App::one_list` makes it, and `open` the thread that
/// is open, with its server.
fn tree(screens: &Screens, main: &Main, shown: &str, all: &[Listed]) -> Tree {
    let (kept, show_all, dragged, over) = main.folder_window(|window| {
        (
            window.kept.clone(),
            window.all.clone(),
            window.dragged.clone(),
            window.over.clone(),
        )
    });
    let mut folders = pinned_first(groups(screens, main, &kept, shown));
    let scoped: HashSet<(&str, &str)> = screens
        .iter()
        .flat_map(|&(server, screen)| {
            let projects = screen.scoped_projects().into_iter();
            projects.map(move |one| (server, one.id.as_str()))
        })
        .collect();
    if !scoped.is_empty() {
        folders.retain(|group| {
            let mut members = group.members.iter();
            !group.archived()
                && members.any(|one| scoped.contains(&(one.server, one.project.id.as_str())))
        });
    }
    let listed = all.iter().enumerate();
    let listed =
        listed.filter(|(_, it)| matches!(it.row.section, Section::Active | Section::Working));
    let (pinned, open): (Vec<_>, Vec<_>) = listed.partition(|(_, it)| it.pinned);
    let pinned = pinned.into_iter().map(|(at, _)| at).collect();
    let mut threads: Vec<Thread> = open
        .iter()
        .map(|&(_, it)| {
            let screen = screens.iter().find(|(server, _)| *server == &*it.server);
            Thread {
                server: &it.server,
                row: &it.row,
                link: screen.and_then(|(_, screen)| Link::of(&screen.view.connection)),
            }
        })
        .collect();
    newest_first(&mut threads);
    // Where each of them stands in the list: looked up, as there can be thousands.
    let listed_at: HashMap<(&str, &str), usize> = { open.iter() }
        .map(|&(at, it)| ((&*it.server, it.row.id.as_str()), at))
        .collect();
    let places: Vec<usize> = { threads.iter() }
        .filter_map(|thread| {
            listed_at
                .get(&(thread.server, thread.row.id.as_str()))
                .copied()
        })
        .collect();
    let selected = threads.iter().position(|thread| {
        thread.server == shown && main.thread_id() == Some(thread.row.id.as_str())
    });
    let narrowed = !scoped.is_empty();
    let chosen = selected.and_then(|at| threads.get(at));
    let holds = |group: &Group| {
        let mut members = group.members.iter();
        chosen.is_some_and(|it| {
            members.any(|one| one.server == it.server && one.project.id == it.row.project_id)
        })
    };
    // The one with the open thread is open, unless it was closed over it.
    let opened =
        |group: &Group| holds(group) && !main.is_shut(&Fold::Folder(group.key().to_owned()));
    let look = |group: &Group| Look {
        open: kept.is_open(group) || opened(group),
        all: show_all.contains(group.key()),
        keep_empty: narrowed || (group.pinned() && !group.archived()),
    };
    let found = sections(&folders, &threads, look, selected);
    let folders = found
        .into_iter()
        .filter_map(|found| {
            let group = folders.get(found.group)?;
            let stands = group.representative;
            let members = group.members.iter();
            Some(Folder {
                key: group.key().to_owned(),
                name: group.label.clone(),
                pinned: group.pinned(),
                archived: group.archived(),
                open: found.open,
                rows: { found.rows.iter() }
                    .filter_map(|&at| places.get(at).copied())
                    .collect(),
                hidden: found.hidden,
                dot: found.dot,
                can_show_less: found.can_show_less,
                server: Arc::from(stands.server),
                project: stands.project.id.clone(),
                root: stands.project.workspace_root.clone(),
                members: members
                    .map(|one| (Arc::from(one.server), one.project.id.clone()))
                    .collect(),
                lifted: dragged.as_deref() == Some(group.key()),
                over: over.as_deref() == Some(group.key()),
            })
        })
        .collect();
    Tree { pinned, folders }
}

impl App {
    /// The list is by folders, so the keys count it as drawn.
    pub(crate) fn lists_folders(&self) -> bool {
        self.main().is_some_and(on)
    }

    /// The screens whose threads the list has, the shown one first.
    fn folder_screens<'a>(&'a self, main: &'a Main) -> Vec<(&'a str, &'a Main)> {
        { self.every_screen(main) }
            .filter(|(server, _)| !main.hides(server))
            .collect()
    }

    pub(crate) fn folder_tree(&self, main: &Main, all: &[Listed]) -> Tree {
        tree(&self.folder_screens(main), main, self.shown_server(), all)
    }

    /// The pinned rows and those of the folders as they are drawn from the top, without those a
    /// closed group `hides`.
    pub(crate) fn folder_rows(
        &self,
        main: &Main,
        all: &[Listed],
        hides: impl Fn(&str) -> bool,
    ) -> Vec<Listed> {
        let tree = self.folder_tree(main, all);
        let pinned = { tree.pinned.iter() }
            .filter_map(|&at| all.get(at))
            .filter(|it| !hides(&it.key));
        let folded = tree.folders.iter().flat_map(|folder| &folder.rows);
        pinned
            .chain(folded.filter_map(|&at| all.get(at)))
            .cloned()
            .collect()
    }

    /// Every server, whether or not the list leaves it out: the order kept holds them all.
    fn ordered_screens<'a>(&'a self, main: &'a Main) -> Vec<(&'a str, &'a Main)> {
        self.every_screen(main).collect()
    }

    /// Changes what is kept of the folders, and keeps it. When that fails the folders stay as they
    /// were, and a message says it.
    fn keep_folders(&mut self, change: impl FnOnce(&mut Kept, &[Group<'_>])) {
        let Some(main) = self.main() else {
            return;
        };
        let was = main.folder_window(|window| window.kept.clone());
        let mut kept = was.clone();
        {
            let screens = self.ordered_screens(main);
            let groups = groups(&screens, main, &was, self.shown_server());
            change(&mut kept, &groups);
        }
        if kept == was {
            return;
        }
        let written = main
            .list_store()
            .map_or(Ok(()), |store| store.keep_project_folders(&kept));
        let Some(main) = self.main_mut() else {
            return;
        };
        match written {
            Ok(()) => main.folder_window(|window| window.kept = kept),
            Err(error) => {
                let said = Notice::error("The folders were not saved");
                main.notify(said.text(error.to_string()));
            }
        }
    }

    pub(crate) fn toggle_folder(&mut self, key: &str) {
        self.keep_folders(|kept, groups| {
            if let Some(group) = groups.iter().find(|group| group.key() == key) {
                kept.toggle(group);
            }
        });
    }

    /// Folds or unfolds a folder, unless it is drawn so already.
    pub(crate) fn turn_folder(&mut self, folder: &Folder, open: bool) -> bool {
        if folder.open == open {
            return false;
        }
        if let Some(main) = self.main() {
            let fold = Fold::Folder(folder.key.clone());
            main.keep_shut(fold, !open);
        }
        self.keep_folders(|kept, groups| {
            let group = groups.iter().find(|group| group.key() == folder.key);
            if let Some(group) = group.filter(|group| kept.is_open(group) != open) {
                kept.toggle(group);
            }
        });
        true
    }

    /// The dragged folder was let go on another: it goes to its place.
    pub(crate) fn drop_folder(&mut self, dragged: &str, target: &str) {
        self.keep_folders(|kept, groups| {
            kept.reorder(groups, dragged, target);
        });
    }

    /// Whether the folders can be put in another order by hand now.
    #[must_use]
    pub(crate) fn folders_move(&self, main: &Main) -> bool {
        order(main) == Order::Manual
    }

    pub(crate) fn lift_folder(&mut self, key: &str) {
        self.carry(true);
        if let Some(main) = self.main() {
            main.folder_window(|window| window.dragged = Some(key.to_owned()));
        }
    }

    pub(crate) fn folder_over(&mut self, key: Option<&str>) {
        if let Some(main) = self.main() {
            main.folder_window(|window| window.over = key.map(str::to_owned));
        }
    }

    pub(crate) fn end_folder_drag(&mut self) {
        self.carry(false);
        if let Some(main) = self.main() {
            main.folder_window(|window| {
                window.dragged = None;
                window.over = None;
            });
        }
    }

    pub(crate) fn toggle_folder_all(&mut self, key: &str) {
        if let Some(main) = self.main() {
            main.folder_window(|window| {
                if !window.all.remove(key) {
                    window.all.insert(key.to_owned());
                }
            });
        }
    }

    /// A new thread in the folder: in the open thread's project where that is one of it, else in
    /// the one that stands for it (`startThreadInProjectFolder`).
    pub(crate) fn new_in_folder(&mut self, folder: &Folder, tx: &mut Tx) {
        let shown: Arc<str> = Arc::from(self.shown_server());
        let open = (self.main()).and_then(|main| Some(main.thread_row()?.project_id.clone()));
        let open = open.map(|project| (shown, project));
        let (server, project) = open
            .filter(|one| folder.members.contains(one))
            .unwrap_or_else(|| (Arc::clone(&folder.server), folder.project.clone()));
        self.open_there(&server, tx, |main| main.new_thread_in(&project));
        composer::focus_shown(self, tx);
    }

    /// Whether each server of the folder keeps pins, and is there to be told.
    #[must_use]
    pub(crate) fn can_pin_folder(&self, folder: &Folder) -> bool {
        folder.members.iter().all(|(server, _)| {
            self.server_screen(server).is_some_and(|screen| {
                let capabilities = &screen.server_config().value()["environment"]["capabilities"];
                capabilities["projectOrganization"].as_bool() == Some(true)
                    && matches!(screen.view.connection, Connection::Connected { .. })
            })
        })
    }

    pub(crate) fn pin_folder(&mut self, folder: &Folder, pinned: bool) {
        for (server, project) in &folder.members {
            if let Some(main) = self.server_mut(server) {
                main.pin_project(project, pinned);
            }
        }
    }

    pub(crate) fn open_folder_menu(&mut self, key: &str, at: PointerPress) {
        if let Some(main) = self.main_mut() {
            main.close_row_menu();
            main.close_menu();
            main.folder_window(|window| window.menu = Some((key.to_owned(), at)));
        }
    }

    pub(crate) fn close_folder_menu(&mut self) {
        if let Some(main) = self.main() {
            main.folder_window(|window| window.menu = None);
        }
    }

    /// The folder whose menu is open, and where.
    #[must_use]
    pub(crate) fn folder_menu(&self, main: &Main) -> Option<(Folder, PointerPress)> {
        let (key, at) = main.folder_window(|window| window.menu.clone())?;
        if !on(main) {
            return None;
        }
        let all = self.one_list(main);
        let tree = self.folder_tree(main, &all);
        let folder = tree.folders.into_iter().find(|folder| folder.key == key)?;
        Some((folder, at))
    }

    /// A thread's row let go on a folder: the dialog that moves it there, where the folder has a
    /// project of the thread's server and the thread can move (`resolveFolderMove`).
    pub(crate) fn move_to_folder(&mut self, server: &str, thread: &str, folder: &Folder) {
        let Some(project) = self.folder_target(server, thread, folder) else {
            return;
        };
        if let Some(main) = self.server_mut(server) {
            main.open_move(thread);
            main.choose_destination(super::thread_menu::Choice::Project(project));
        }
    }

    /// The project of the folder that a thread of this server can be moved to.
    #[must_use]
    pub(crate) fn folder_target(
        &self,
        server: &str,
        thread: &str,
        folder: &Folder,
    ) -> Option<String> {
        let main = self.server_screen(server)?;
        let row = main.listed(thread)?;
        if !row.menu.movable || !row.can_archive {
            return None;
        }
        let here = || folder.members.iter().filter(|(of, _)| **of == *server);
        if here().any(|(_, project)| *project == row.project_id) {
            return None;
        }
        let projects = &main.view.shell.projects;
        here()
            .find(|(_, id)| {
                let project = projects.iter().find(|project| project.id == *id);
                project.is_some_and(|project| !project.archived && !main.is_scratch(project))
            })
            .map(|(_, id)| id.clone())
    }
}

impl Main {
    /// This server's projects in the order the setting "Project order" says.
    pub(crate) fn projects_in_order<'a>(
        &'a self,
        projects: impl IntoIterator<Item = &'a Arc<Project>>,
    ) -> Vec<&'a Arc<Project>> {
        let server = self.quotes.environment.as_str();
        let places = places(&[(server, self)], self);
        let mut projects: Vec<_> = projects.into_iter().collect();
        projects.sort_by_key(|one| places.get(&(server, one.id.as_str())).copied());
        projects
    }

    /// The project a new thread is in when nothing says which (`resolveDefaultProjectRef`): the
    /// first as the user put them, whatever the setting is.
    pub(crate) fn first_project(&self) -> Option<&Arc<Project>> {
        let server = self.quotes.environment.as_str();
        let kept = self.folder_window(|window| window.kept.clone());
        let all = self.view.shell.projects.iter();
        let open = all.filter(|project| !project.archived);
        let members = open.map(|project| Member { server, project }).collect();
        kept.ordered(members).first().map(|one| one.project)
    }

    /// The threads of this screen alone, in the order the folders list them.
    pub(super) fn folder_order(&self) -> Vec<String> {
        let server: Arc<str> = Arc::from(self.quotes.environment.as_str());
        let narrowed = !self.scoped_projects().is_empty();
        let listed: Vec<Listed> = { self.view.shell.threads.iter() }
            .filter(|row| self.lists(&row.project_id, narrowed))
            .map(|row| Listed {
                server: Arc::clone(&server),
                there: false,
                row: Arc::clone(row),
                key: row.id.clone(),
                group: None,
                pinned: row.pinned,
            })
            .collect();
        let screens = [(&*server, self)];
        let tree = tree(&screens, self, &server, &listed);
        let top = { tree.pinned.iter() }.chain(tree.folders.iter().flat_map(|folder| &folder.rows));
        top.filter_map(|&at| listed.get(at))
            .map(|it| it.row.id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use serde_json::json;
    use talia_native_client::shell::groups::MODE;

    use super::*;
    use crate::app::Server;
    use crate::folders_scenes::{fill, project, thread};

    /// The rows of these screens, as the list has them.
    fn listed(screens: &Screens) -> Vec<Listed> {
        { screens.iter() }
            .flat_map(|&(server, main)| {
                let server: Arc<str> = Arc::from(server);
                main.view.shell.threads.iter().map(move |row| Listed {
                    server: Arc::clone(&server),
                    there: !server.is_empty(),
                    row: Arc::clone(row),
                    key: format!("{server}:{}", row.id),
                    group: None,
                    pinned: false,
                })
            })
            .collect()
    }

    #[test]
    fn the_folders_join_checkouts_by_the_grouping_rule() {
        let checkout = |id: &str, root: &str| {
            let mut one = project(id, id, root, 1);
            one["repositoryIdentity"] = json!({
                "canonicalKey": "example.com/lamp",
                "locator": {"source": "git-remote", "remoteName": "origin",
                    "remoteUrl": "https://example.com/lamp"},
            });
            one
        };
        let mut main = Main::new(Server::Scripted(Vec::new()));
        let projects = vec![checkout("p1", "/one"), checkout("p2", "/two")];
        let threads = vec![
            thread("t1", "p1", "Count the berths", 1),
            thread("t2", "p2", "Log the arrivals", 2),
        ];
        fill(&mut main, projects, threads);
        let folders = |main: &Main| {
            let screens = [("", main)];
            tree(&screens, main, "", &listed(&screens)).folders.len()
        };
        assert_eq!(folders(&main), 1);
        main.keep_preference(MODE, json!("separate"));
        assert_eq!(folders(&main), 2);
    }

    /// Two servers with threads of the same ids: each row of a folder is that of its server and its
    /// project. It prints what one tree of them takes (`--no-capture`).
    #[test]
    fn every_row_of_a_long_list_is_found_in_its_folder() {
        const PROJECTS: usize = 30;
        const EACH: usize = 750;
        let screen = |of: &str| {
            let mut main = Main::new(Server::Scripted(Vec::new()));
            let projects = (0..PROJECTS)
                .map(|at| {
                    let id = format!("p{at}");
                    project(&id, &id, &format!("/{of}/{at}"), 1)
                })
                .collect();
            let threads = (0..EACH)
                .map(|at| {
                    let of = format!("p{}", at % PROJECTS);
                    thread(&format!("t{at}"), &of, "Count the berths", (at % 60) as u8)
                })
                .collect();
            fill(&mut main, projects, threads);
            main
        };
        let (here, there) = (screen("here"), screen("there"));
        let screens = [("", &here), ("there", &there)];
        let all = listed(&screens);
        assert_eq!(all.len(), 2 * EACH);

        // Every folder shows all it has.
        let folders = tree(&screens, &here, "", &all).folders;
        let keys = folders.iter().map(|folder| folder.key.clone());
        let keys: Vec<String> = keys.collect();
        here.folder_window(|window| window.all = keys.into_iter().collect());

        let started = Instant::now();
        let found = tree(&screens, &here, "", &all);
        let took = started.elapsed();

        assert_eq!(found.folders.len(), 2 * PROJECTS);
        let mut rows = HashSet::new();
        for folder in &found.folders {
            assert_eq!(folder.rows.len(), EACH / PROJECTS);
            for &at in &folder.rows {
                let it = &all[at];
                let member = (Arc::clone(&it.server), it.row.project_id.clone());
                assert!(folder.members.contains(&member), "{}", it.key);
                rows.insert(at);
            }
        }
        assert_eq!(rows.len(), all.len());
        eprintln!("one folder tree of {} threads: {took:?}", all.len());
    }
}
