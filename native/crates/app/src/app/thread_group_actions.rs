//! What the menu of a group's heading does to the threads under it (`SidebarThreadGroup.tsx` and
//! its handlers in `Sidebar.tsx`), and where "New thread in group" can start one.

use std::sync::Arc;

use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::thread_groups::{self, Group, Part};
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::Preset;
use talia_native_client::tidy::Pick;

use super::{App, tidy};

/// A thread a heading acts on: its server and its row.
pub(crate) type Member = (Arc<str>, Arc<ThreadRow>);

/// A project of a server where a thread of the group can be started.
pub(crate) struct Place {
    pub server: Arc<str>,
    pub project: String,
    pub label: String,
    /// The machine's name, when the places are on more than one.
    pub machine: Option<String>,
}

impl App {
    /// The threads listed under the heading of `group` in `part`, also while it is closed.
    pub(crate) fn heading_threads(&self, part: Part, group: &str) -> Vec<Member> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let part_of = |section, pinned| match section {
            Section::Active if pinned => Some(Part::Pinned),
            Section::Active => Some(Part::Active),
            Section::Snoozed => Some(Part::Snoozed),
            Section::Settled => Some(Part::Settled),
            Section::Working | Section::Unlisted => None,
        };
        let all = self.one_list(main);
        { all.iter() }
            .filter(|it| it.group.as_deref() == Some(group))
            .filter(|it| part_of(it.row.section, it.pinned) == Some(part))
            .map(|it| (Arc::clone(&it.server), Arc::clone(&it.row)))
            .collect()
    }

    /// "Pin group" or "Unpin group", "Settle group" or "Reopen group", and "Wake group".
    pub(crate) fn act_on_group(&mut self, part: Part, group: &str, action: RowAction) {
        let threads = match action {
            // Also the pinned members the list hides: any of them would keep the group pinned.
            RowAction::Unpin => match self.main() {
                Some(main) => { self.grouping_rows(main) }
                    .filter(|(_, row)| row.pinned)
                    .filter(|(_, row)| row.group.as_deref().is_some_and(|it| it.group.id == group))
                    .map(|(server, row)| (Arc::from(server), Arc::new(row.clone())))
                    .collect(),
                None => return,
            },
            _ => self.heading_threads(part, group),
        };
        self.set_group_menu(None);
        // Each pin goes to the top of Pinned, so the last thread is pinned first, whichever
        // server it is of.
        if action == RowAction::Pin {
            let servers = threads.iter().map(|(server, _)| Arc::clone(server));
            self.gathered(servers.collect(), |app| {
                for (server, row) in threads.iter().rev() {
                    if let Some(main) = app.server_mut(server) {
                        main.row_action(&row.id, action);
                    }
                }
            });
            return;
        }
        self.on_each(&threads, |main, id| main.row_action(id, action));
    }

    /// What is refused of them is said once, as for several selected threads.
    pub(crate) fn snooze_group(&mut self, part: Part, group: &str, preset: &Preset) {
        let picks = self.heading_picks(part, group);
        let now = self.now;
        self.set_group_menu(None);
        tidy::snooze_picks(self, &picks, preset, now);
    }

    /// "Custom…".
    pub(crate) fn snooze_group_custom(&mut self, part: Part, group: &str) {
        let picks = self.heading_picks(part, group);
        let now = self.now;
        self.set_group_menu(None);
        tidy::snooze_custom_of(self, picks, now);
    }

    fn heading_picks(&self, part: Part, group: &str) -> Vec<Pick> {
        { self.heading_threads(part, group).into_iter() }
            .map(|(server, row)| Pick::new(&server, &row.id))
            .collect()
    }

    /// Each server's threads together, so that none of them is opened as they leave the list.
    fn on_each(&mut self, threads: &[Member], act: impl Fn(&mut super::Main, &str)) {
        let mut servers: Vec<&Arc<str>> = Vec::new();
        for (server, _) in threads {
            if !servers.contains(&server) {
                servers.push(server);
            }
        }
        for server in servers {
            let ids: Vec<String> = { threads.iter() }
                .filter(|(of, _)| of == server)
                .map(|(_, row)| row.id.clone())
                .collect();
            if let Some(main) = self.server_mut(server) {
                main.on_leaving(&ids, &act);
            }
        }
        let picks = threads.iter();
        let picks: Vec<Pick> = picks.map(|(of, row)| Pick::new(of, &row.id)).collect();
        if let Some(main) = self.main_mut() {
            main.part_with(&picks);
        }
    }

    /// Each project and machine that holds a thread of the group, in member order, where a
    /// thread can be started (`threadGroupDestinations`).
    pub(crate) fn group_places(&self, group: &str) -> Vec<Place> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let mut places: Vec<Place> = Vec::new();
        for (server, screen) in self.every_screen(main) {
            let connected = matches!(screen.view.connection, Connection::Connected { .. });
            if !connected || !thread_groups::enabled(screen.server_config().value()) {
                continue;
            }
            for row in &screen.view.shell.threads {
                let member = row.group.as_deref();
                let here = |it: &Place| *it.server == *server && it.project == row.project_id;
                if member.is_none_or(|it| it.group.id != group) || places.iter().any(here) {
                    continue;
                }
                let projects = &screen.view.shell.projects;
                let Some(project) = projects.iter().find(|it| it.id == row.project_id) else {
                    continue;
                };
                places.push(Place {
                    server: Arc::from(server),
                    project: project.id.clone(),
                    label: project.title.clone(),
                    machine: None,
                });
            }
        }
        if places.iter().any(|it| it.server != places[0].server) {
            for place in &mut places {
                let known = self.machines.known.iter();
                place.machine = { known }
                    .find(|one| *one.environment_id == *place.server)
                    .map(|one| one.label.clone());
            }
        }
        places
    }

    /// "New thread in group", on the server of `place`, which is shown for it.
    pub(crate) fn new_thread_in_group(
        &mut self,
        server: &str,
        project: &str,
        group: Group,
        tx: &mut rune::Tx,
    ) {
        self.set_group_menu(None);
        self.open_there(server, tx, |main| main.new_thread_of(project, Some(group)));
    }
}
