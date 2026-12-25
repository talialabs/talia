//! The name and the pin of a project that several machines have: both are of the project and not of
//! one copy of it, so a change goes to every machine or, while one of them cannot take it, to none
//! (`useProjectGroupUpdate.ts`). Unlike there, one that refuses does not keep the change from the
//! others, and each that refused is named.

use std::sync::Arc;

use talia_native_client::Call;
use talia_native_client::places::projects;
use talia_native_client::shell::groups::{groups, same_folder};

use super::notices::Notice;
use super::palette_rest::why;
use super::{App, Main};

/// What is changed of a project wherever it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Title(String),
    Pinned(bool),
}

impl Change {
    fn call(&self, command: &str, project: &str) -> Call {
        match self {
            Change::Title(title) => projects::rename(command, project, title),
            Change::Pinned(on) => projects::organize(command, project, "pinned", *on),
        }
    }

    fn failed(&self) -> &'static str {
        match self {
            Change::Title(_) => "Failed to rename project",
            Change::Pinned(true) => "Failed to pin project",
            Change::Pinned(false) => "Failed to unpin project",
        }
    }
}

/// What a server's screen has of this.
#[derive(Default)]
pub(super) struct State {
    /// Changes of its projects that the servers are still to be told of.
    outbox: Vec<(String, Change)>,
    /// What this server did not take, and why.
    refused: Vec<(&'static str, String)>,
    /// Pins, and names, that were sent and not answered.
    pinning: usize,
    naming: usize,
}

/// A project on one machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Copied {
    pub(crate) server: String,
    pub(crate) project: String,
    pub(crate) machine: String,
    pub(crate) title: String,
    pub(crate) pinned: bool,
    /// The machine is not connected.
    pub(crate) away: bool,
}

impl App {
    /// The copies of a project that are called as it is: on each machine that has one the same
    /// folder of the repository, itself first. Of several there
    /// the newest that was not put away.
    pub(crate) fn named_with(&self, main: &Main, project: &str) -> Vec<Copied> {
        let screens: Vec<_> = self.every_screen(main).collect();
        self.copies(&screens, self.shown_server(), project, true)
    }

    /// The copies of a project that are pinned with it: all that the lists show as one project.
    pub(crate) fn pinned_with(&self, main: &Main, project: &str) -> Vec<Copied> {
        let screens: Vec<_> = self.every_screen(main).collect();
        self.copies(&screens, self.shown_server(), project, false)
    }

    /// The copies of a project that its settings are for: those it shares its name with.
    pub(super) fn copies_of(&self, server: &str, project: &str) -> Vec<Copied> {
        let screens: Vec<_> = self.all_screens().collect();
        self.copies(&screens, server, project, true)
    }

    fn copies(
        &self,
        screens: &[(&str, &Main)],
        server: &str,
        project: &str,
        named: bool,
    ) -> Vec<Copied> {
        let Some((_, own)) = screens.iter().find(|(id, _)| *id == server) else {
            return Vec::new();
        };
        let lists = { screens.iter() }.map(|(id, main)| (*id, &main.view.shell.projects[..]));
        let found = groups(lists, server, &own.grouping_rules());
        let is_it = |id: &str, one: &str| id == server && one == project;
        let group = found.iter().find(|group| {
            let mut members = group.members.iter();
            members.any(|one| is_it(one.server, &one.project.id))
        });
        let Some(group) = group else {
            return Vec::new();
        };
        let mut members = group.members.clone();
        members.sort_by_key(|one| !is_it(one.server, &one.project.id));
        if named && let Some(first) = members.first().copied() {
            members.retain(|one| same_folder(first.project, one.project));
            let mut chosen = vec![first];
            for one in &members {
                let Some(held) = chosen.iter_mut().find(|held| held.server == one.server) else {
                    chosen.push(*one);
                    continue;
                };
                let (now, next) = (held.project, one.project);
                let newer = (!next.archived, &next.updated_at) > (!now.archived, &now.updated_at);
                if held.server != server && newer {
                    *held = *one;
                }
            }
            members = chosen;
        }
        { members.into_iter() }
            .filter_map(|one| {
                let (_, screen) = screens.iter().find(|(id, _)| *id == one.server)?;
                Some(Copied {
                    server: one.server.to_owned(),
                    project: one.project.id.clone(),
                    machine: self.machine_name(one.server, screen),
                    title: one.project.title.clone(),
                    pinned: one.project.pinned,
                    away: self.is_away(one.server),
                })
            })
            .collect()
    }

    /// Pins these projects, which the list shows as one, or unpins them.
    pub(crate) fn pin_projects(&mut self, members: &[(Arc<str>, String)], pinned: bool) {
        let copies: Vec<Copied> = { members.iter() }
            .filter_map(|(server, project)| {
                let screen = self.server_screen(server)?;
                let one = screen.project(project)?;
                Some(Copied {
                    server: server.to_string(),
                    project: project.clone(),
                    machine: self.machine_name(server, screen),
                    title: one.title.clone(),
                    pinned: one.pinned,
                    away: self.is_away(server),
                })
            })
            .collect();
        self.change_copies(&copies, &Change::Pinned(pinned));
    }

    /// Sends the names and pins that were changed to every machine that has the project, and says
    /// which did not take one. For every `poll`, and before the app ends.
    pub(super) fn tend_project_copies(&mut self) -> bool {
        let mut changed = false;
        for server in self.all_servers() {
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            for (project, change) in std::mem::take(&mut main.project_setup.copies.outbox) {
                changed = true;
                let screens: Vec<_> = self.all_screens().collect();
                let named = matches!(change, Change::Title(_));
                let copies = self.copies(&screens, &server, &project, named);
                drop(screens);
                // It has just gone: its server says so.
                if copies.is_empty() {
                    if let Some(main) = self.server_mut(&server) {
                        main.change_copy(&project, change, false);
                    }
                    continue;
                }
                let went = self.change_copies(&copies, &change);
                if let (false, Change::Title(title)) = (went, &change)
                    && let Some(main) = self.server_mut(&server)
                {
                    main.rename_refused(&project, title);
                }
            }
        }
        let mut said = Vec::new();
        for server in self.all_servers() {
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            let mut refused = std::mem::take(&mut main.project_setup.copies.refused);
            refused.dedup();
            if refused.is_empty() {
                continue;
            }
            let Some(main) = self.server_screen(&server) else {
                continue;
            };
            let machine = self.machine_name(&server, main);
            said.extend(
                { refused.into_iter() }.map(|(what, why)| (format!("{what} on {machine}"), why)),
            );
        }
        for (title, why) in said {
            changed = true;
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error(title).text(why));
            }
        }
        changed
    }

    /// Whether the change was sent. It is not while one of the machines cannot take it, which is
    /// said.
    fn change_copies(&mut self, copies: &[Copied], change: &Change) -> bool {
        let several = copies.iter().any(|one| one.server != copies[0].server);
        if several && let Some(why) = self.cannot_change(copies, change) {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error(change.failed()).text(why));
            }
            return false;
        }
        for one in copies {
            if let Some(main) = self.server_mut(&one.server) {
                main.change_copy(&one.project, change.clone(), several);
            }
        }
        true
    }

    /// Why these copies cannot all be changed now.
    fn cannot_change(&self, copies: &[Copied], change: &Change) -> Option<String> {
        copies.iter().find_map(|one| {
            let name = &one.machine;
            let screen = self.server_screen(&one.server)?;
            if one.away {
                Some(format!("Connect {name} and try again."))
            } else if matches!(change, Change::Pinned(_)) && !screen.organizes_projects() {
                Some(format!(
                    "{name} does not keep pins. Update it and try again."
                ))
            } else {
                None
            }
        })
    }
}

impl Main {
    /// Has the project called `title` on every machine that has it.
    pub(super) fn rename_project_to(&mut self, project: &str, title: &str) {
        let change = Change::Title(title.to_owned());
        let outbox = &mut self.project_setup.copies.outbox;
        outbox.push((project.to_owned(), change));
    }

    /// "Pin project" and "Unpin project", on every machine that has it.
    pub fn pin_project(&mut self, project: &str, pinned: bool) {
        let change = Change::Pinned(pinned);
        let outbox = &mut self.project_setup.copies.outbox;
        outbox.push((project.to_owned(), change));
    }

    /// A pin was sent and not answered.
    pub(crate) fn pinning_project(&self) -> bool {
        self.project_setup.copies.pinning > 0
    }

    /// A name was sent and not answered.
    pub(crate) fn naming_project(&self) -> bool {
        self.project_setup.copies.naming > 0
    }

    fn change_copy(&mut self, project: &str, change: Change, several: bool) {
        let call = change.call(&self.new_id("command"), project);
        let pins = matches!(change, Change::Pinned(_));
        let sent = &mut self.project_setup.copies;
        sent.pinning += usize::from(pins);
        sent.naming += usize::from(!pins);
        let project = project.to_owned();
        self.call(call, move |main, answer| {
            let sent = &mut main.project_setup.copies;
            sent.pinning -= usize::from(pins);
            sent.naming -= usize::from(!pins);
            let Err(refusal) = answer else { return };
            if let Change::Title(title) = &change {
                main.rename_refused(&project, title);
            }
            // Where several have it the machine is named, by the app, which knows them.
            if several {
                let refused = &mut main.project_setup.copies.refused;
                refused.push((change.failed(), why(&refusal)));
            } else {
                main.notify(Notice::error(change.failed()).text(why(&refusal)));
            }
        });
    }
}
