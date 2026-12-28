//! For whom the pages of a server's settings are: all servers or one that was picked, and all
//! projects or one of them (`SettingsScopeContext.tsx`). Both stay from page to page until the
//! settings close. A page about all servers is drawn from one that stands for them: the shown
//! one, or another while that is not there (`selectScopedSettingsEnvironments`).

use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::groups::{Group, Member, groups};

use super::everywhere::SHARED;
use super::preferences::SCOPED_PAGES;
use super::settings::Page;
use super::settings_machine::ONE_MACHINE;
use super::{App, Main, Screen};

/// A project of one server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Of {
    pub(crate) server: String,
    pub(crate) project: String,
}

/// One of the projects the settings can be about.
pub(crate) struct Offered {
    pub(crate) of: Of,
    pub(crate) title: String,
    /// Where it is, as far as that is worth saying: every copy of it was put away, its folder where
    /// there are several machines, and those that have it where another is called the same.
    pub(crate) detail: String,
    pub(crate) current: bool,
}

/// One of several folders of the chosen project on one machine.
pub(crate) struct Checkout {
    pub(crate) of: Of,
    /// The folder's name, or its whole path where another is called the same.
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) current: bool,
}

/// What the shown server's screen remembers while the settings are open.
#[derive(Default)]
pub(crate) struct Remembered {
    /// The picked server where it is not the shown one.
    pub(super) server: Option<String>,
    /// The project as it was chosen, which another server may stand in for.
    project: Option<Of>,
    /// The one checkout of it that was chosen, which the list of tasks keeps to. It holds as long
    /// as it is the chosen project.
    checkout: Option<Of>,
    /// The server whose page was last given the project, and what it is there. Once that page says
    /// something else, another was chosen on it. The flag is [`lists_every_machine`] of that page:
    /// on a page of the other kind the chosen project is looked at anew.
    given: Option<(String, Option<String>, bool)>,
}

impl Remembered {
    /// Another machine was picked: its checkouts are not the one that was chosen.
    pub(super) fn forget_checkout(&mut self) {
        self.checkout = None;
    }

    /// The project as it was chosen, and on which server.
    pub(super) fn chosen_project(&self) -> Option<&Of> {
        self.project.as_ref()
    }

    /// The one checkout that was chosen, where one was.
    pub(super) fn chosen_checkout(&self) -> Option<&Of> {
        let checkout = self.checkout.as_ref();
        checkout.filter(|of| self.project.as_ref() == Some(*of))
    }
}

impl Main {
    /// The one checkout that the settings were narrowed to, where one was.
    pub(crate) fn chosen_checkout(&self) -> Option<&Of> {
        self.everywhere.remembered.chosen_checkout()
    }
}

/// Whether a page lists what every machine has, whichever was picked on another page.
fn lists_every_machine(main: &Main) -> bool {
    main.settings_page() == Some(Page::Scheduled)
}

/// Whether the head of a page has the picker of a server.
pub(crate) fn has_picker(page: Page) -> bool {
    SHARED.contains(&page) || ONE_MACHINE.contains(&page)
}

impl App {
    /// Has a page about all servers drawn from the one that stands for them. For every `poll`,
    /// before the page is looked after there.
    pub(super) fn aim_settings(&mut self, chosen: bool) -> bool {
        let Screen::Main(main) = &self.screen else {
            return false;
        };
        let picked = main.everywhere.remembered.server.as_deref();
        // It was removed while another page was open, which is of no server.
        if picked.is_some_and(|id| !self.has_screen(id) && main.settings_about() != Some(id)) {
            if let Some(main) = self.main_mut() {
                main.everywhere.forget();
            }
            return true;
        }
        let Some(page) = main.settings_page() else {
            return false;
        };
        if !SHARED.contains(&page) || main.everywhere.alone {
            return false;
        }
        let front = self.fronted();
        let now = main.settings_about().unwrap_or(front);
        let next = self.stands_for_all(page, now);
        if next == now {
            return false;
        }
        // What is written there now would go with the page.
        let busy =
            main.settings_touched() || self.server_screen(now).is_some_and(Main::settings_touched);
        if busy && !chosen {
            return false;
        }
        let about = (next != front).then_some(next);
        if let Some(main) = self.main_mut() {
            main.aim_settings_at(page, about);
        }
        true
    }

    /// The project that a page with the picker was chosen to be about, and on which server. It stays
    /// the same while another server stands in.
    pub(super) fn settings_project_chosen(&self, page: Page) -> Option<(String, String)> {
        let project = self.main()?.everywhere.remembered.project.as_ref();
        let project = project.filter(|_| SCOPED_PAGES.contains(&page))?;
        Some((project.server.clone(), project.project.clone()))
    }

    /// The server a page about all of them is drawn from, `now` where no other is better: the
    /// shown one if it is there and, for one project, has it.
    fn stands_for_all(&self, page: Page, now: &str) -> String {
        let there = |id: &str| self.server_screen(id).is_some_and(Main::takes_settings);
        let front = self.fronted();
        let project = self.main().and_then(|main| {
            let project = main.everywhere.remembered.project.as_ref();
            project.filter(|_| SCOPED_PAGES.contains(&page))
        });
        let having: Vec<String> = match project {
            Some(of) => (self
                .machines_with_that_of(&of.server, &of.project)
                .into_iter())
            .map(|one| one.environment)
            .filter(|id| there(id))
            .collect(),
            None => (self.all_servers().into_iter())
                .filter(|id| there(id))
                .collect(),
        };
        // A folder of threads without a project is of its server alone.
        if let Some(of) = project
            && having.is_empty()
            && there(&of.server)
        {
            return of.server.clone();
        }
        let best = [front, now].into_iter();
        let best = { best }.find(|id| having.iter().any(|one| one == id));
        best.or(having.first().map(String::as_str))
            .unwrap_or(now)
            .to_owned()
    }

    /// Gives the page the project the settings are about, when it is another server's than before,
    /// and from then on remembers which one that page is about. After the page is open there.
    pub(super) fn tend_scope(&mut self) -> bool {
        let front = self.fronted().to_owned();
        let Screen::Main(main) = &self.screen else {
            return false;
        };
        let scoped = main
            .settings_page()
            .is_some_and(|page| SCOPED_PAGES.contains(&page));
        let subject = main.settings_about().unwrap_or(&front).to_owned();
        let remembered = &main.everywhere.remembered;
        let given = remembered.given.as_ref();
        // A page of every machine may have been given what a picked one does not have.
        let every = lists_every_machine(main);
        let given = given.filter(|(server, _, of_every)| *server == subject && *of_every == every);
        let says = { self.server_screen(&subject) }
            .and_then(Main::kept_scope)
            .map(str::to_owned);
        let (project, stays) = match (given, &remembered.project) {
            (Some((_, given, _)), _) => (says.clone(), *given == says),
            (None, Some(of)) if scoped => {
                let picked = main.everywhere.alone && !every;
                let there = self.project_on(of, &subject, picked);
                let stays = there.is_some();
                (there, stays)
            }
            (None, _) => (says.clone(), false),
        };
        let mut changed = false;
        if scoped
            && project != says
            && let Some(server) = self.server_mut(&subject)
        {
            server.set_settings_scope(project.clone());
            changed = true;
        }
        let Some(main) = self.main_mut() else {
            return changed;
        };
        let remembered = &mut main.everywhere.remembered;
        if !scoped {
            remembered.given = None;
            return changed;
        }
        remembered.given = Some((subject.clone(), project.clone(), every));
        if !stays {
            remembered.project = project.map(|project| Of {
                server: subject.clone(),
                project,
            });
        }
        // Else it would be there again when the page comes back to this one.
        if subject != front && main.kept_scope().is_some() {
            main.set_settings_scope(None);
        }
        changed
    }

    /// What a chosen project is on `server`. None is all projects: only for a server that was
    /// picked and does not have it. For all servers, or when the server it was chosen on is gone,
    /// the page says that it is not there, and changes nothing.
    fn project_on(&self, of: &Of, server: &str, picked: bool) -> Option<String> {
        if of.server == server {
            return Some(of.project.clone());
        }
        let mut copies = self
            .machines_with_that_of(&of.server, &of.project)
            .into_iter();
        let there = copies.find(|one| one.environment == server);
        let there = there.map(|one| one.project);
        let unknown = !picked || self.server_screen(&of.server).is_none();
        there.or_else(|| unknown.then(|| of.project.clone()))
    }

    /// The project the pages with the picker are to be about; none for all of them.
    pub(crate) fn choose_settings_project(&mut self, of: Option<Of>) {
        let Some(main) = self.main_mut() else { return };
        let about = main.settings_about().map(str::to_owned);
        let given = &mut main.everywhere.remembered.given;
        *given = None;
        main.everywhere.remembered.project.clone_from(&of);
        main.everywhere.remembered.checkout = None;
        if of.is_none() {
            let subject = about.unwrap_or_else(|| self.fronted().to_owned());
            if let Some(server) = self.server_mut(&subject) {
                server.set_settings_scope(None);
            }
        }
        self.aim_settings(true);
        self.tend_page_machine();
        self.tend_everywhere();
    }

    /// The servers whose projects the settings can be about: the picked one, or all that are there,
    /// first the shown one.
    fn scope_servers(&self, main: &Main) -> Vec<(String, &Main)> {
        let front = self.fronted();
        let everywhere = !main.everywhere.alone || lists_every_machine(main);
        let first = if everywhere {
            front
        } else {
            main.settings_about().unwrap_or(front)
        };
        let there = |id: &str| self.server_screen(id).is_some_and(Main::takes_settings);
        let mut servers = vec![first.to_owned()];
        if everywhere {
            let others = self.all_servers().into_iter();
            servers.extend(others.filter(|id| id != first && there(id)));
        }
        { servers.into_iter() }
            .filter_map(|id| Some((self.server_screen(&id)?, id)))
            .map(|(screen, id)| (id, screen))
            .collect()
    }

    /// The machines the settings can be about: those that have the chosen project, where one is.
    pub(crate) fn settings_machines(&self, scoped: bool) -> Vec<&Machine> {
        let known = self.machines.known.iter();
        let project = self.main().filter(|_| scoped).and_then(|main| {
            let subject = main.settings_about().unwrap_or(self.fronted());
            let shown = self.server_screen(subject)?.settings_scope()?;
            Some((subject, shown))
        });
        let Some((subject, project)) = project else {
            return known.collect();
        };
        let having = self.machines_with_that_of(subject, project);
        known
            .filter(|one| {
                let id = &one.environment_id;
                id == subject || having.iter().any(|with| with.environment == *id)
            })
            .collect()
    }

    /// The projects of the choice: those of the picked server, or of all, the copies of one
    /// repository as one (`ProjectScopeMenu`).
    pub(crate) fn settings_projects(&self) -> Vec<Offered> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let subject = main.settings_about().unwrap_or(self.fronted());
        let shows = self.server_screen(subject).and_then(Main::settings_scope);
        let lists = self.scope_servers(main);
        let Some((first, _)) = lists.first() else {
            return Vec::new();
        };
        let several = lists.len() > 1;
        let projects =
            { lists.iter() }.map(|(id, main)| (id.as_str(), &main.view.shell.projects[..]));
        let mut groups = groups(projects, first, &main.grouping_rules());
        // What only a server has that is not there cannot be changed.
        let there = |one: &Member| self.takes_changes(one.server);
        groups.retain(|group| !several || group.members.iter().any(there));
        groups.sort_by_key(|group| group.label.to_lowercase());
        let machines_of = |group: &Group| self.machines_of(group, &lists);
        let named = |group: &Group| {
            let folder = &group.representative.project.workspace_root;
            let machines = machines_of(group);
            let same = { groups.iter() }
                .filter(|one| one.label == group.label)
                .count()
                > 1;
            let there_too = { groups.iter() }
                .filter(|one| one.label == group.label)
                .filter(|one| machines_of(one) == machines)
                .count();
            match (same, there_too > 1) {
                (false, _) if self.machines.known.len() > 1 => folder.clone(),
                (false, _) => String::new(),
                (true, false) => machines,
                (true, true) if self.machines.known.len() > 1 => format!("{machines} · {folder}"),
                (true, true) => folder.clone(),
            }
        };
        { groups.iter() }
            .map(|group| {
                let place = named(group);
                let detail = match (group.archived(), place.is_empty()) {
                    (true, true) => "Archived".to_owned(),
                    (true, false) => format!("Archived · {place}"),
                    (false, _) => place,
                };
                // On a page of every machine the chosen one may be another's alone.
                let chosen = (main.everywhere.remembered.project.as_ref())
                    .filter(|_| shows.is_some() && lists_every_machine(main));
                let current = group.members.iter().any(|one| {
                    let here =
                        one.server == subject && shows.is_some_and(|shown| one.project.id == shown);
                    let there = chosen
                        .is_some_and(|of| one.server == of.server && one.project.id == of.project);
                    here || there
                });
                let stands = self.stands_for_copies(group);
                Offered {
                    of: Of {
                        server: stands.server.to_owned(),
                        project: stands.project.id.clone(),
                    },
                    title: group.label.clone(),
                    detail,
                    current,
                }
            })
            .collect()
    }

    /// The rows of the page "Projects": the projects of all servers, those that are away too, the
    /// copies of one repository as one (`SettingsScopeNotice`). Of one name each says its machines.
    pub(crate) fn listed_projects(&self, main: &Main) -> Vec<Offered> {
        let lists: Vec<(&str, &Main)> = self.every_screen(main).collect();
        let shown = self.shown_server();
        let projects = { lists.iter() }.map(|(id, main)| (*id, &main.view.shell.projects[..]));
        let mut groups = groups(projects, shown, &main.grouping_rules());
        // Of one name the shown machine's is first.
        groups.sort_by_cached_key(|group| (group.label.to_lowercase(), group.label.clone()));
        { groups.iter() }
            .map(|group| {
                let mut named = groups.iter().filter(|one| one.label == group.label);
                let same = named.nth(1).is_some();
                let archived = group.archived().then(|| "Archived".to_owned());
                let machines = (same && lists.len() > 1).then(|| self.machines_of(group, &lists));
                let stands = self.stands_for_copies(group);
                let folder = stands.project.workspace_root.clone();
                let detail = [archived, machines, Some(folder)].into_iter().flatten();
                Offered {
                    of: Of {
                        server: stands.server.to_owned(),
                        project: stands.project.id.clone(),
                    },
                    title: group.label.clone(),
                    detail: detail.collect::<Vec<_>>().join(" · "),
                    current: false,
                }
            })
            .collect()
    }

    /// The copy whose page a project of several opens: one that can be changed, for the shown
    /// server may be away, else one whose settings are at least known. One that was put away is last.
    fn stands_for_copies<'a>(&self, group: &Group<'a>) -> Member<'a> {
        let mut members = group.members.clone();
        members.sort_by_key(|one| one.project.archived);
        let copies = || std::iter::once(group.representative).chain(members.iter().copied());
        let known = |id: &str| {
            let screen = self.server_screen(id);
            screen.is_some_and(|main| main.server_config().loaded())
        };
        { copies() }
            .find(|one| self.takes_changes(one.server))
            .or_else(|| copies().find(|one| known(one.server)))
            .unwrap_or(group.representative)
    }

    fn takes_changes(&self, server: &str) -> bool {
        self.server_screen(server).is_some_and(Main::takes_settings)
    }

    /// The names of the machines of `lists` that have a copy.
    fn machines_of(&self, group: &Group, lists: &[(impl AsRef<str>, &Main)]) -> String {
        let having = lists.iter().filter(|(id, _)| {
            let mut members = group.members.iter();
            members.any(|one| one.server == id.as_ref())
        });
        let names = having.map(|(id, screen)| self.machine_name(id.as_ref(), screen));
        names.collect::<Vec<_>>().join(", ")
    }

    /// The folders of the chosen project, where one machine has several of them and what is changed
    /// is for one (`settingsScopeCheckoutChoices`).
    pub(crate) fn settings_checkouts(&self) -> Vec<Checkout> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let subject = main.settings_about().unwrap_or(self.fronted());
        let Some(screen) = self.server_screen(subject) else {
            return Vec::new();
        };
        let Some(shown) = screen.settings_scope() else {
            return Vec::new();
        };
        let own = [(subject, &screen.view.shell.projects[..])];
        let groups = groups(own, subject, &main.grouping_rules());
        let group = { groups.into_iter() }
            .find(|group| group.members.iter().any(|one| one.project.id == shown));
        let members = group.map(|group| group.members).unwrap_or_default();
        if members.len() < 2 {
            return Vec::new();
        }
        let name = |folder: &str| {
            let last = folder.trim_end_matches(['/', '\\']);
            let last = last.rsplit(['/', '\\']).next().unwrap_or(last);
            last.to_owned()
        };
        { members.iter() }
            .map(|one| {
                let folder = &one.project.workspace_root;
                let short = name(folder);
                let mut same = members
                    .iter()
                    .filter(|other| name(&other.project.workspace_root) == short);
                let alone = same.nth(1).is_none();
                Checkout {
                    of: Of {
                        server: subject.to_owned(),
                        project: one.project.id.clone(),
                    },
                    name: if alone { short } else { folder.clone() },
                    folder: folder.clone(),
                    current: one.project.id == shown,
                }
            })
            .collect()
    }

    /// The settings are from now on for a project of the server the page is drawn from.
    pub(crate) fn show_settings_of_project(&mut self, project: &str) {
        let Some(main) = self.main() else { return };
        let server = main.settings_about().unwrap_or(self.fronted()).to_owned();
        // A page about another machine is of that one: what is chosen here is of the shown one's.
        self.stop_lending();
        self.choose_settings_project(Some(Of {
            server,
            project: project.to_owned(),
        }));
    }

    /// One folder of the shown project: the settings are about its machine alone from here on.
    pub(crate) fn choose_settings_checkout(&mut self, of: Of, page: Page) {
        self.open_settings_of(&of.server, page);
        self.choose_settings_project(Some(of.clone()));
        if let Some(main) = self.main_mut() {
            main.everywhere.remembered.checkout = Some(of);
        }
    }

    /// The machines that "All environments" leaves out now, because they are away.
    pub(crate) fn settings_left_out(&self) -> Vec<&str> {
        { self.machines.known.iter() }
            .filter(|one| self.is_away(&one.environment_id))
            .map(|one| one.label.as_str())
            .collect()
    }

    /// Whether nothing can be changed on a machine now, because it is not connected.
    pub(crate) fn is_away(&self, server: &str) -> bool {
        let screen = self.server_screen(server);
        !screen.is_some_and(|main| matches!(main.view.connection, Connection::Connected { .. }))
    }
}
