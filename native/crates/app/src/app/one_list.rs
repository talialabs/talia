//! The threads of every paired server in one list, as the web app has them
//! (`talia_native_client::shell::across`): what is in it, and the way from a row to its server's
//! screen. A press on a row, its menu, the questions about its thread and the filter by project are
//! done on the screen of the row's server, whether or not that one is shown.

use std::collections::HashMap;
use std::sync::Arc;

use rune::{TextEdit, Tx};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ThreadRow;
use talia_native_client::shell::across::merged;
use talia_native_client::time::Millis;
use talia_native_client::wire::Project;

use super::{App, Main, Screen};

/// A row of the sidebar's list.
#[derive(Clone)]
pub(crate) struct Listed {
    /// The environment of its server.
    pub server: Arc<str>,
    /// That server is not the one shown.
    pub there: bool,
    pub row: Arc<ThreadRow>,
    /// The thread's id; with its server where two servers have one of that id.
    pub key: String,
}

impl App {
    /// The environment of the shown server; empty where none is saved.
    pub(crate) fn shown_server(&self) -> &str {
        self.machines.current.as_deref().unwrap_or_default()
    }

    /// The screen of a server, shown or not.
    pub(crate) fn server_screen(&self, server: &str) -> Option<&Main> {
        if server == self.shown_server() {
            self.main()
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
        std::iter::once((self.shown_server(), main)).chain(self.machines.every_parked_by_id())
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
        self.switch_machine(server, tx);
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

    /// The projects the list is narrowed to, of every server.
    pub(crate) fn scoped<'a>(&'a self, main: &'a Main) -> Vec<&'a Arc<Project>> {
        self.every_screen(main)
            .flat_map(|(_, screen)| screen.scoped_projects())
            .collect()
    }

    /// Whether the list is narrowed to projects chosen on any server.
    pub(crate) fn narrowed(&self, main: &Main) -> bool {
        !self.scoped(main).is_empty()
    }

    /// The list, with `main` the shown server's screen.
    pub(crate) fn one_list(&self, main: &Main) -> Vec<Listed> {
        let current = self.shown_server();
        let narrowed = self.narrowed(main);
        let lists = self
            .every_screen(main)
            .map(|(server, main)| (server, &main.view.shell.threads[..]));
        let placed = merged(lists, |server, row| {
            let screen = if server == current {
                Some(main)
            } else {
                self.machines.parked(server)
            };
            screen.is_some_and(|screen| screen.lists(&row.project_id, narrowed))
        });
        let mut ids: HashMap<&str, usize> = HashMap::new();
        for it in &placed {
            *ids.entry(&it.row.id).or_default() += 1;
        }
        { placed.iter() }
            .map(|it| Listed {
                server: Arc::from(it.server),
                there: it.server != current,
                row: Arc::clone(it.row),
                key: if ids[it.row.id.as_str()] > 1 {
                    format!("{}:{}", it.server, it.row.id)
                } else {
                    it.row.id.clone()
                },
            })
            .collect()
    }

    /// Keeps the servers that are not shown in step with the window: its open shelves, so that
    /// they ask for what their drawn rows need, and its search, so that each searches its own
    /// messages. Returns when to look again for the search.
    pub(super) fn follow_list(&mut self, now: Millis) -> Option<Millis> {
        let Screen::Main(main) = &mut self.screen else {
            return None;
        };
        let shelves = (main.working_open, main.snoozed_open, main.settled_open);
        let search = main.search.text.clone();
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
            let next = [there.search_changed(now), there.search_tick(now)];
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
            self.set_scope_everywhere(None);
        }
    }

    /// Picks `only` as the one project of the list, or with `None` shows every project.
    pub(crate) fn set_scope_everywhere(&mut self, only: Option<(&str, &str)>) -> Option<Millis> {
        let now = self.time();
        let shown = self.shown_server().to_owned();
        let mut due = None;
        let main = match &mut self.screen {
            Screen::Main(main) => Some((shown.as_str(), &mut **main)),
            Screen::Pairing(_) => None,
        };
        for (server, main) in main.into_iter().chain(self.machines.parked_mut()) {
            let chosen = only.filter(|(of, _)| *of == server);
            let elsewhere = server != shown;
            let projects: Vec<String> = chosen.map(|(_, id)| id.to_owned()).into_iter().collect();
            // Another server without a filter has none to take away, and nothing to write.
            if elsewhere && projects.is_empty() && main.scoped_projects().is_empty() {
                continue;
            }
            due = due.into_iter().chain(main.set_scope(projects, now)).min();
        }
        due
    }

    /// Brings what a server that is not shown has to say of a press to the screen that is shown.
    pub(super) fn bring_notices(&mut self) {
        // Behind the pairing screen they wait where they are.
        if self.main().is_none() {
            return;
        }
        let mut said = Vec::new();
        for (_, main) in self.machines.parked_mut() {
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
