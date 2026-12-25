//! The threads of every paired server in one list, as the web app has them
//! (`talia_native_client::shell::across`): what is in it, and the way from a row to its server's
//! screen. A press on a row, its menu, the questions about its thread and the filter by project are
//! done on the screen of the row's server, whether or not that one is shown.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{TextEdit, Tx};
use talia_native_client::connection::State as Connection;
use talia_native_client::keyboard;
use talia_native_client::shell::groups::{Group, groups};
use talia_native_client::shell::{self, Section, ThreadRow};
use talia_native_client::time::Millis;

use super::folders;
use super::settings::Page;
use super::short_list;
use super::thread_groups::{Entry, Grouped};
use super::threads::drafts::DraftRow;
use super::tidy::{shelves, working_shelf};
use super::{App, Main, Screen};
use crate::composer;

/// Where a key goes in the list.
#[derive(Clone, Copy)]
pub(crate) enum Go {
    Next { back: bool },
    Number(usize),
}

/// The rows that show the keys opening them, each by its server and thread: one for each key at
/// most.
#[derive(Clone, Debug, Default)]
pub(crate) struct RowHints(Arc<[(Arc<str>, String, String)]>);

impl RowHints {
    pub(crate) fn of(&self, server: &str, thread: &str) -> Option<String> {
        let mut rows = self.0.iter();
        let found = rows.find(|(on, id, _)| **on == *server && id == thread);
        found.map(|(.., key)| key.clone())
    }
}

/// A row of the sidebar's list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    /// The environment of its server.
    pub server: Arc<str>,
    /// That server is not the one shown.
    pub there: bool,
    pub row: Arc<ThreadRow>,
    /// The thread's id; with its server where two servers have one of that id.
    pub key: String,
    /// Its group, where its server has thread groups on.
    pub group: Option<Arc<str>>,
    /// Listed among the pinned: pinned itself, or in the group of one that is.
    pub pinned: bool,
}

impl AsRef<ThreadRow> for Listed {
    fn as_ref(&self) -> &ThreadRow {
        &self.row
    }
}

/// A row, and the same under its project's shared name.
type Made = (Arc<ThreadRow>, Arc<ThreadRow>);

/// What putting the list together costs once and is asked for several times. With thousands of
/// threads it is most of what a picture of the window takes.
#[derive(Default)]
pub(crate) struct Kept {
    /// Something asks that changes nothing meanwhile.
    steady: Cell<bool>,
    list: RefCell<Option<Arc<[Listed]>>>,
    /// Rows under their project's shared name, each with the row it was made of, by where that one
    /// is. It is held here, so no other row can be there.
    named: RefCell<HashMap<*const ThreadRow, Made>>,
}

/// While it is there, [`App::one_list`] is put together once.
pub(crate) struct Steady<'a>(&'a Kept);

impl Drop for Steady<'_> {
    fn drop(&mut self) {
        self.0.steady.set(false);
        self.0.list.take();
    }
}

impl Kept {
    /// For a stretch in which nothing changes what is listed, as while a picture is made.
    pub(crate) fn steady(&self) -> Steady<'_> {
        self.list.take();
        self.steady.set(true);
        Steady(self)
    }

    /// [`Names::named`], without making the row again that was made for the last list.
    fn named(&self, names: &Names, server: &str, row: Arc<ThreadRow>) -> Arc<ThreadRow> {
        let Some(name) = names.title(server, &row.project_id) else {
            return row;
        };
        let mut kept = self.named.borrow_mut();
        if let Some((_, made)) = kept.get(&Arc::as_ptr(&row))
            && made.project == name
        {
            return Arc::clone(made);
        }
        let made = names.named(server, &row);
        kept.insert(Arc::as_ptr(&row), (row, Arc::clone(&made)));
        made
    }

    /// Forgets the rows that nobody else has any more, once they are as many as those listed.
    fn tidy(&self, listed: usize) {
        let mut kept = self.named.borrow_mut();
        if kept.len() > 2 * listed + 64 {
            kept.retain(|_, (row, _)| Arc::strong_count(row) > 1);
        }
    }
}

/// What rows call their projects where that is not the project's own title, by server and project.
#[derive(Default)]
pub(crate) struct Names(HashMap<String, HashMap<String, String>>);

impl Names {
    /// What a row calls this project, where that is not its own title.
    pub(crate) fn title(&self, server: &str, project: &str) -> Option<&str> {
        let name = self.0.get(server)?.get(project)?;
        Some(name)
    }

    /// The row as the list of all servers draws it.
    pub(crate) fn named(&self, server: &str, row: &Arc<ThreadRow>) -> Arc<ThreadRow> {
        match self.0.get(server).and_then(|of| of.get(&row.project_id)) {
            Some(name) => {
                let mut row = ThreadRow::clone(row);
                row.project.clone_from(name);
                Arc::new(row)
            }
            None => Arc::clone(row),
        }
    }
}

impl App {
    /// The environment of the shown server; empty where none is saved.
    pub(crate) fn shown_server(&self) -> &str {
        let drawn = { self.window.drawing() }.and_then(|at| self.machines.at(at));
        drawn.map_or(self.fronted(), |(server, _)| server)
    }

    /// The screen of a server, shown or not.
    pub(crate) fn server_screen(&self, server: &str) -> Option<&Main> {
        if server == self.shown_server() {
            self.main()
        } else if server == self.fronted() {
            self.front_main()
        } else {
            self.machines.parked(server)
        }
    }

    pub(crate) fn server_mut(&mut self, server: &str) -> Option<&mut Main> {
        if server == self.shown_server() {
            self.main_mut()
        } else {
            self.machines.parked_main(server)
        }
    }

    /// Every server's screen with its environment, `main` for the shown one, which comes first.
    pub(crate) fn every_screen<'a>(
        &'a self,
        main: &'a Main,
    ) -> impl Iterator<Item = (&'a str, &'a Main)> {
        let shown = self.shown_server();
        // While one beside it is drawn, the one with the keyboard is among the others.
        let front = self.front_main().filter(|_| shown != self.fronted());
        std::iter::once((shown, main))
            .chain(front.map(|front| (self.fronted(), front)))
            .chain(
                self.machines
                    .every_parked_by_id()
                    .filter(move |(id, _)| *id != shown),
            )
    }

    /// The server on whose screen something is up, such as a question about a thread.
    pub(crate) fn screen_with<'a>(
        &'a self,
        main: &'a Main,
        up: impl Fn(&Main) -> bool,
    ) -> Option<(Arc<str>, &'a Main)> {
        let found = self.every_screen(main).find(|(_, screen)| up(screen));
        found.map(|(server, screen)| (Arc::from(server), screen))
    }

    /// Opens the settings page of a project of any server. The server that is shown stays.
    pub(crate) fn open_project_page_on(&mut self, server: &str, project: &str) {
        self.stop_lending();
        if self.is_front_machine(server) {
            if let Some(main) = self.main_mut() {
                main.set_up_project(project);
            }
            return;
        }
        if self.machines.parked(server).is_none() {
            return;
        }
        if let Some(main) = self.main_mut() {
            main.places.menu = false;
        }
        self.open_settings_of(server, Page::Projects);
        if let Some(there) = self.machines.parked_main(server) {
            there.open_project_page(project);
        }
    }

    /// "All projects" of such a page: the list is again that of the shown server's settings.
    pub(crate) fn leave_project_page_on(&mut self) {
        if let Some(main) = self.main_mut() {
            main.leave_project_page();
        }
        self.stop_lending();
        // The shown server may still have the one that was open there the last time.
        if let Some(main) = self.main_mut() {
            main.leave_project_page();
        }
        if self
            .main()
            .is_some_and(|main| main.settings_about().is_some())
        {
            if let Some(main) = self.main_mut() {
                main.open_settings(Page::Projects);
            }
            self.tend_page_machine();
            self.tend_everywhere();
        }
    }

    /// What a field on a server's screen holds, to write in it.
    pub(crate) fn text_on(
        &mut self,
        server: &str,
        field: impl FnOnce(&mut Main) -> Option<&mut TextEdit>,
    ) -> &mut TextEdit {
        let main = if server == self.machines.current.as_deref().unwrap_or_default() {
            match &mut self.screen {
                Screen::Main(main) => Some(&mut **main),
                Screen::Pairing(_) => None,
            }
        } else {
            self.machines.parked_main(server)
        };
        match main.and_then(field) {
            Some(text) => text,
            None => &mut self.nowhere,
        }
    }

    /// Does something on a server's screen and shows that server.
    pub(crate) fn open_there(&mut self, server: &str, tx: &mut Tx, act: impl FnOnce(&mut Main)) {
        if server == self.shown_server() {
            if let Some(main) = self.main_mut() {
                act(main);
            }
            return;
        }
        self.carry_view(server);
        let Some(there) = self.machines.parked_main(server) else {
            return;
        };
        // What was open there the last time is opened first, so that this goes over it.
        if there.view.shell.loaded {
            there.resume_tabs();
        }
        act(there);
        self.go_to_machine(server, tx);
        // Unlike what a server merely had open, this was asked for: the filter ends if it hides it.
        self.machines.revealed = None;
    }

    /// Going to a server opens nothing: what it had open leaves the filter as it is. Else the
    /// filter ended or stayed by whether the list of the server that was left had arrived.
    pub(super) fn seen_as_it_was(&mut self) {
        let open = self.main().and_then(Main::thread_id).map(str::to_owned);
        self.machines.revealed = open.map(|open| (self.shown_server().to_owned(), open));
    }

    /// The window's list stays as it is when another server is shown: its search, its open
    /// shelves and whether the sidebar is there.
    pub(super) fn carry_view(&mut self, to: &str) {
        let Screen::Main(main) = &self.screen else {
            return;
        };
        let shelves = (main.working_open, main.snoozed_open, main.settled_open);
        let (hidden, search) = (main.sidebar_hidden, main.search.clone());
        let highlight = main.highlight();
        if let Some(there) = self.machines.parked_main(to) {
            (there.working_open, there.snoozed_open, there.settled_open) = shelves;
            there.sidebar_hidden = hidden;
            there.search = search;
            there.set_highlight(highlight);
        }
    }

    /// Opens a row's menu on its server's screen. Only one menu is open in the window.
    pub(crate) fn row_menu_on(&mut self, server: &str, open: impl FnOnce(&mut Main, Millis)) {
        let now = self.now;
        if let Some(main) = self.main_mut() {
            main.close_row_menu();
            main.close_menu();
        }
        for main in self.machines.every_parked() {
            main.close_row_menu();
        }
        if let Some(main) = self.server_mut(server) {
            open(main, now);
        }
    }

    /// Closes the menu of a row on whichever server's screen it is: the menu of several selected
    /// threads is on that of the row that was right-clicked.
    pub(super) fn close_row_menus(&mut self) {
        if let Some(main) = self.main_mut() {
            main.close_row_menu();
        }
        for main in self.machines.every_parked() {
            if main.row_menu().is_some() {
                main.close_row_menu();
            }
        }
    }

    /// Whether the list is narrowed to projects chosen on any server.
    pub(crate) fn narrowed(&self, main: &Main) -> bool {
        self.every_screen(main)
            .any(|(_, screen)| !screen.scoped_projects().is_empty())
    }

    /// Whether more than one server is saved.
    pub(crate) fn several_servers(&self) -> bool {
        self.machines.every_parked_by_id().next().is_some()
    }

    /// The projects of every server, the copies of one repository as one.
    pub(crate) fn project_groups<'a>(&'a self, main: &'a Main) -> Vec<Group<'a>> {
        let screens: Vec<(&str, &Main)> = self.every_screen(main).collect();
        let lists = screens
            .iter()
            .map(|&(server, screen)| (server, &screen.view.shell.projects[..]));
        let mut found = groups(lists, self.shown_server(), &main.grouping_rules());
        folders::sort_groups(&screens, main, &mut found);
        found
    }

    /// With one server each project keeps its own title.
    pub(crate) fn project_names(&self, main: &Main) -> Names {
        let mut names = Names::default();
        if !self.several_servers() {
            return names;
        }
        for group in self.project_groups(main) {
            for &member in &group.members {
                let title = group.title_of(member);
                if title != member.project.title {
                    let of = names.0.entry(member.server.to_owned()).or_default();
                    of.insert(member.project.id.clone(), title.to_owned());
                }
            }
        }
        names
    }

    /// What the list is narrowed to, as the list of projects calls it.
    pub(crate) fn scoped_titles(&self, main: &Main) -> Vec<String> {
        if !self.several_servers() {
            let scoped = main.scoped_projects();
            return scoped.iter().map(|one| one.title.clone()).collect();
        }
        let scoped: HashSet<(&str, &str)> = self
            .every_screen(main)
            .flat_map(|(server, screen)| {
                let projects = screen.scoped_projects().into_iter();
                projects.map(move |one| (server, one.id.as_str()))
            })
            .collect();
        let chosen = self.project_groups(main).into_iter().filter(|group| {
            let mut members = group.members.iter();
            members.any(|one| scoped.contains(&(one.server, one.project.id.as_str())))
        });
        chosen.map(|group| group.label).collect()
    }

    /// Whether the list, narrowed as it is, has a row for a thread of a server.
    pub(crate) fn in_scope_of<'a>(
        &'a self,
        main: &'a Main,
    ) -> impl Fn(&str, &ThreadRow) -> bool + 'a {
        let current = self.shown_server();
        let narrowed = self.narrowed(main);
        move |server, row| {
            let screen = if server == current {
                Some(main)
            } else {
                self.server_screen(server)
            };
            screen.is_some_and(|screen| screen.lists(&row.project_id, narrowed))
        }
    }

    /// The list, with `main` the shown server's screen.
    pub(crate) fn one_list(&self, main: &Main) -> Arc<[Listed]> {
        if let Some(list) = &*self.kept_list.list.borrow() {
            // Every test that draws the window looks whether it may be kept.
            debug_assert_eq!(**list, *self.put_together(main));
            return Arc::clone(list);
        }
        let list: Arc<[Listed]> = self.put_together(main).into();
        if self.kept_list.steady.get() {
            *self.kept_list.list.borrow_mut() = Some(Arc::clone(&list));
        }
        list
    }

    fn put_together(&self, main: &Main) -> Vec<Listed> {
        let shown = self.in_scope_of(main);
        let shelved = working_shelf(main);
        let listed = self.grouped_list(main, shown, |listed| {
            self.dragging.arrange(listed, shelved);
        });
        self.as_listed(main, listed)
    }

    /// The rows as the sidebar draws them, whatever their order.
    pub(crate) fn as_listed(&self, main: &Main, listed: Vec<Grouped>) -> Vec<Listed> {
        let current = self.shown_server();
        let names = self.project_names(main);
        let mut ids: HashMap<&str, usize> = HashMap::new();
        for (_, row, ..) in &listed {
            *ids.entry(&row.id).or_default() += 1;
        }
        let ids: HashMap<String, usize> = { ids.into_iter() }
            .map(|(id, count)| (id.to_owned(), count))
            .collect();
        self.kept_list.tidy(listed.len());
        { listed.into_iter() }
            .map(|(server, row, group, pinned)| Listed {
                group,
                pinned,
                there: *server != *current,
                key: if ids[row.id.as_str()] > 1 {
                    format!("{server}:{}", row.id)
                } else {
                    row.id.clone()
                },
                row: self.kept_list.named(&names, &server, row),
                server,
            })
            .collect()
    }

    /// The new threads of every server that something is written in, each with its server, the
    /// latest begun first (`useSidebarDrafts`). A search is not for them, and lists none.
    pub(crate) fn every_draft(&self, main: &Main) -> Vec<(Arc<str>, DraftRow)> {
        if !main.thread_query().is_empty() {
            return Vec::new();
        }
        let (narrowed, shown) = (self.narrowed(main), self.shown_server());
        let mut found: Vec<(u64, Arc<str>, DraftRow)> = { self.every_screen(main) }
            .filter(|(server, _)| !main.hides(server))
            .flat_map(|(server, screen)| {
                let (of, here) = (Arc::<str>::from(server), server == shown);
                { screen.drafts_begun(here).into_iter() }
                    .filter(|(_, draft)| screen.lists(&draft.project, narrowed))
                    .map(move |(begun, draft)| (begun, Arc::clone(&of), draft))
            })
            .collect();
        found.sort_by_key(|(begun, ..)| std::cmp::Reverse(*begun));
        { found.into_iter() }
            .map(|(_, server, draft)| (server, draft))
            .collect()
    }

    /// Where `thread.next`, `thread.previous` and `thread.jump` stop with more than one server,
    /// each by its row's key, its server and its thread: `all` as the sidebar has it, a folded
    /// shelf left out (`orderedThreadKeys`).
    fn stops(&self, main: &Main, all: &[Listed]) -> Vec<(String, Arc<str>, String)> {
        if short_list::on(main) {
            return self.short_list(main).stops();
        }
        // Not those a closed group hides.
        let mut hidden: HashSet<String> = HashSet::new();
        for section in [Section::Active, Section::Snoozed, Section::Settled] {
            let of: Vec<Listed> = { all.iter() }
                .filter(|it| it.row.section == section)
                .cloned()
                .collect();
            let Some(lines) = self.group_lines(main, &of, section) else {
                continue;
            };
            let drawn: HashSet<usize> = { lines.iter() }
                .filter_map(|line| match line {
                    Entry::Row(at) => Some(*at),
                    _ => None,
                })
                .collect();
            let folded = of.into_iter().enumerate();
            let folded = folded.filter(|(at, _)| !drawn.contains(at));
            hidden.extend(folded.map(|(_, it)| it.key));
        }
        // Without its Working section the list holds what runs, in an order of its own.
        let shelved = working_shelf(main);
        let drawn = all.iter().filter(|it| !hidden.contains(&it.key)).cloned();
        let (mixed, mut rest): (Vec<Listed>, Vec<Listed>) = drawn.partition(|it| {
            !shelved && matches!(it.row.section, Section::Active | Section::Working)
        });
        let mixed = if folders::on(main) {
            rest.retain(|it| it.row.section != Section::Active);
            self.folder_rows(main, all, |key| hidden.contains(key))
        } else if mixed.iter().any(|it| it.group.is_some()) {
            mixed
        } else {
            shell::without_shelf(mixed)
        };
        rest.retain(|it| it.row.section == Section::Active);
        let shelves = shelves(main, all).into_iter().flat_map(|(.., rows)| rows);
        let shelves = shelves.filter(|it| !hidden.contains(&it.key));
        let listed = mixed.into_iter().chain(rest).chain(shelves);
        // The drafts stand above them.
        { self.every_draft(main).into_iter() }
            .map(|(server, draft)| (draft.id.clone(), server, draft.id))
            .chain(listed.map(|it| (it.key.clone(), Arc::clone(&it.server), it.row.id.clone())))
            .collect()
    }

    /// The keys that open a row, while their modifiers are held: it is counted as the jump
    /// counts.
    #[must_use]
    pub fn row_hint(&self, server: &str, thread: &str) -> Option<String> {
        self.row_hints().of(server, thread)
    }

    /// The keys of all rows that have them. It counts the whole list, so a picture makes it once.
    pub(crate) fn row_hints(&self) -> RowHints {
        let (Some(keys), Some(main)) = (self.shown_jump_keys(), self.main()) else {
            return RowHints::default();
        };
        // With several servers, groups or folders the jump goes by the list as it is drawn.
        let by_list = self.several_servers()
            || self.lists_groups()
            || self.lists_folders()
            || short_list::on(main);
        let stops: Vec<(Arc<str>, String)> = if by_list {
            let stops = self.stops(main, &self.one_list(main)).into_iter();
            stops.map(|(_, server, id)| (server, id)).collect()
        } else {
            let server: Arc<str> = Arc::from(self.shown_server());
            let order = main.listed_order().into_iter();
            order.map(|id| (Arc::clone(&server), id)).collect()
        };
        let hinted = stops.into_iter().zip(keys);
        RowHints(
            hinted
                .filter_map(|((server, id), key)| Some((server, id, key.clone()?)))
                .collect(),
        )
    }

    pub(super) fn go_in_list(&mut self, to: Go, tx: &mut Tx) -> bool {
        let Screen::Main(main) = &self.screen else {
            return false;
        };
        let all = self.one_list(main);
        let stops = self.stops(main, &all);
        let open = |it: &Listed| !it.there && main.thread_id() == Some(it.row.id.as_str());
        let found = match to {
            Go::Number(number) => number.checked_sub(1).and_then(|at| stops.get(at)),
            Go::Next { back } => {
                let keys: Vec<String> = stops.iter().map(|(key, ..)| key.clone()).collect();
                let current = all.iter().find(|it| open(it)).map(|it| it.key.as_str());
                let current = current.or(main.thread_id());
                let to = keyboard::adjacent(&keys, current, back);
                to.and_then(|to| stops.iter().find(|(key, ..)| key == to))
            }
        };
        let Some((_, server, thread)) = found.cloned() else {
            return false;
        };
        self.open_there(&server, tx, |main| main.open_listed(&thread));
        composer::focus_shown(self, tx);
        true
    }

    /// The threads that come after `thread` of the shown server in the list of all servers, from
    /// the top again after the last; `None` where the list does not have it.
    pub(in crate::app) fn listed_after(
        &self,
        main: &Main,
        thread: &str,
    ) -> Option<Vec<(Arc<str>, String)>> {
        let own = self.shown_server();
        let stops = self.stops(main, &self.one_list(main));
        let at = { stops.iter() }.position(|(_, server, id)| **server == *own && id == thread)?;
        let after = stops[at + 1..].iter().chain(&stops[..at]);
        let after = after.map(|(_, server, id)| (Arc::clone(server), id.clone()));
        Some(after.collect())
    }

    /// Keeps the servers that are not shown in step with the window: its open shelves, so that
    /// they ask for what their drawn rows need, and its search and the palette's, so that each
    /// searches its own messages. Returns when to look again for a search.
    pub(super) fn follow_list(&mut self, now: Millis) -> Option<Millis> {
        let Screen::Main(main) = &mut self.screen else {
            return None;
        };
        let shelves = (main.working_open, main.snoozed_open, main.settled_open);
        let search = main.search.text.clone();
        let asked = main.palette_query();
        let mut due = [main.search_changed(now), main.search_tick(now)]
            .into_iter()
            .flatten()
            .min();
        for there in self.machines.every_parked() {
            (there.working_open, there.snoozed_open, there.settled_open) = shelves;
            // One that is not connected is asked once it is.
            if !matches!(there.view.connection, Connection::Connected { .. }) {
                continue;
            }
            if there.search.text != search {
                there.search.replace_text(search.clone());
            }
            let next = [
                there.search_changed(now),
                there.search_tick(now),
                there.palette_beside(&asked, now),
            ];
            due = due.into_iter().chain(next.into_iter().flatten()).min();
        }
        due
    }

    /// A thread that is opened and that the filter hides ends the filter, also the one of another
    /// server. With one server [`Main::reveal_thread`] has done it.
    pub(super) fn reveal_across(&mut self) {
        let Screen::Main(main) = &self.screen else {
            return;
        };
        if self.machines.every_parked_by_id().next().is_none() {
            return;
        }
        let Some(open) = main.thread_row() else {
            return;
        };
        let place = (self.shown_server().to_owned(), open.id.clone());
        if self.machines.revealed.as_ref() == Some(&place) {
            return;
        }
        let project = open.project_id.clone();
        self.machines.revealed = Some(place);
        let Screen::Main(main) = &self.screen else {
            return;
        };
        if !main.lists(&project, self.narrowed(main)) {
            self.set_scope_everywhere(&[]);
        }
    }

    /// The list scrolls to a thread that was opened, by whatever way (`sidebar/routeReveal.ts`):
    /// once, when its row is there, and not while the pointer is on the row. So it does when the
    /// thread has moved to another section, unless the pointer is on the list then.
    pub(super) fn reveal_row(&mut self, tx: &mut Tx) {
        let Screen::Main(main) = &self.screen else {
            return;
        };
        let Some(open) = main.thread_id() else {
            return;
        };
        let server = self.shown_server();
        let seen = self.machines.opened_row.as_ref();
        let section = main.thread_row().map(|row| main.drawn_section(row));
        let pending = match seen {
            Some((of, thread, was, pending)) if of == server && thread == open => {
                *pending || section.is_some() && *was != section && !tx.is_hovered("thread-list")
            }
            _ => true,
        };
        // A new thread that is being written has no row, and is not looked for once it has one.
        let draft = main.new_draft().is_some();
        let hidden = main.sidebar_hidden || !main.thread_query().is_empty();
        let key = (pending && !draft && !hidden && main.thread_row().is_some())
            .then(|| self.one_list(main))
            .and_then(|list| {
                let row = list.iter().find(|it| !it.there && it.row.id == open);
                row.map(|it| [self.rows.key_of(&it.key), self.rows.next_key_of(&it.key)])
            });
        let seen = (
            server.to_owned(),
            open.to_owned(),
            section,
            pending && !draft && key.is_none(),
        );
        self.machines.opened_row = Some(seen);
        // What the pointer is on was just pressed, and stays under it.
        if let Some([key, next]) = key
            && !tx.is_hovered(&key)
        {
            tx.scroll_into_view_in("sidebar", key);
            // What this very moment brings may take the row across the others: only one of the two
            // is in the list then.
            tx.scroll_into_view_in("sidebar", next);
        }
    }

    /// A shelf that was opened is in sight: as far as its last row, and its heading in any case
    /// (`revealSidebarShelf`).
    pub(crate) fn show_shelf(&self, section: Section, heading: &str, tx: &mut Tx) {
        let Some(main) = self.main() else {
            return;
        };
        let all = self.one_list(main);
        let count = all.iter().filter(|it| it.row.section == section).count();
        let rows = shelves(main, &all).into_iter();
        let rows = { rows.filter(|(of, ..)| *of == section) }.flat_map(|(.., rows)| rows);
        let rows: Vec<Listed> = rows.collect();
        let last = if rows.len() < count {
            // The row that shows more of them.
            Some(self.rows.key_of("settled-more"))
        } else {
            rows.last().map(|it| self.rows.key_of(&it.key))
        };
        if let Some(last) = last {
            tx.scroll_into_view_in("sidebar", last);
        }
        tx.scroll_into_view_in("sidebar", heading);
    }

    /// Narrows the list to `only`, or with none of them shows every project.
    pub(crate) fn set_scope_everywhere(&mut self, only: &[(Arc<str>, String)]) -> Option<Millis> {
        let now = self.time();
        let shown = self.shown_server().to_owned();
        let mut due = None;
        let main = match &mut self.screen {
            Screen::Main(main) => Some((shown.as_str(), &mut **main)),
            Screen::Pairing(_) => None,
        };
        for (server, main) in main.into_iter().chain(self.machines.parked_mut()) {
            let elsewhere = server != shown;
            let projects: Vec<String> = { only.iter() }
                .filter(|(of, _)| **of == *server)
                .map(|(_, id)| id.clone())
                .collect();
            // Another server without a filter has none to take away, and nothing to write.
            if elsewhere && projects.is_empty() && main.scoped_projects().is_empty() {
                continue;
            }
            due = due.into_iter().chain(main.set_scope(projects, now)).min();
        }
        due
    }

    /// Brings what a server that has no pane on the window has to say of a press to the one with the
    /// keyboard. One beside it says its own over its panes.
    pub(super) fn bring_notices(&mut self) {
        // Behind the pairing screen they wait where they are.
        if self.main().is_none() {
            return;
        }
        let mut said = Vec::new();
        for (_, main) in self.machines.parked_mut().filter(|(_, main)| main.aside) {
            let server = main.environment.clone();
            let notices = main.take_plain_notices().into_iter();
            said.extend(notices.map(|notice| notice.said_of(&server)));
        }
        if let Some(main) = self.main_mut() {
            for notice in said {
                main.notify(notice);
            }
        }
    }

    /// Asks what the rows need and nobody has, of every server that is connected. Returns when to
    /// look again.
    pub(super) fn glance_tick(&mut self, now: Millis) -> Option<Millis> {
        let shown = match &mut self.screen {
            Screen::Main(main) => Some(&mut **main),
            Screen::Pairing(_) => None,
        };
        { shown.into_iter().chain(self.machines.every_parked()) }
            .filter_map(|main| main.glance_tick(now))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use talia_native_client::shell::ThreadState;

    use super::*;

    fn row(id: &str) -> Arc<ThreadRow> {
        let mut row = ThreadRow::sample(id, id, "own title", ThreadState::Completed, 0);
        "p".clone_into(&mut row.project_id);
        Arc::new(row)
    }

    fn names(title: &str) -> Names {
        let projects = HashMap::from([("p".to_owned(), title.to_owned())]);
        Names(HashMap::from([("one".to_owned(), projects)]))
    }

    /// With two servers every row under a shared name was copied for each picture.
    #[test]
    fn a_row_under_a_shared_name_is_made_once() {
        let kept = Kept::default();
        let (first, second) = (row("first"), row("second"));
        let made = kept.named(&names("Shared"), "one", Arc::clone(&first));
        assert_eq!((&*made.project, &*first.project), ("Shared", "own title"));
        let again = kept.named(&names("Shared"), "one", Arc::clone(&first));
        assert!(Arc::ptr_eq(&made, &again));
        let renamed = kept.named(&names("Other"), "one", Arc::clone(&first));
        assert_eq!(renamed.project, "Other");
        let other = kept.named(&names("Other"), "one", Arc::clone(&second));
        assert_eq!((&*other.id, &*other.project), ("second", "Other"));
        // Without another name it is the row itself.
        let own = kept.named(&Names::default(), "one", Arc::clone(&first));
        assert!(Arc::ptr_eq(&own, &first));
    }

    #[test]
    fn rows_that_nobody_has_any_more_are_forgotten() {
        let kept = Kept::default();
        let stays = row("stays");
        kept.named(&names("Shared"), "one", Arc::clone(&stays));
        for at in 0..70 {
            kept.named(&names("Shared"), "one", row(&at.to_string()));
        }
        kept.tidy(1);
        assert_eq!(kept.named.borrow().len(), 1);
    }
}
