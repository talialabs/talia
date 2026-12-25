//! For whom the pages of a server's settings are: all servers or one that was picked, and all
//! projects or one of them (`SettingsScopeContext.tsx`). Both stay from page to page until the
//! settings close. A page about all servers is drawn from one that stands for them: the shown
//! one, or another while that is not there (`selectScopedSettingsEnvironments`).

use talia_native_client::shell::groups::groups;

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

/// One of the picker's projects.
pub(crate) struct Offered {
    pub(crate) of: Of,
    pub(crate) title: String,
    /// Tells it from another of the same name.
    pub(crate) detail: String,
    pub(crate) current: bool,
}

/// What the shown server's screen remembers while the settings are open.
#[derive(Default)]
pub(crate) struct Remembered {
    /// The picked server where it is not the shown one.
    pub(super) server: Option<String>,
    project: Option<Of>,
    /// The server whose page was last given the project. From then on the project is what that
    /// page says.
    given: Option<String>,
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
        let given = remembered.given.as_deref() == Some(subject.as_str());
        let says = { self.server_screen(&subject) }
            .and_then(Main::kept_scope)
            .map(str::to_owned);
        let project = match &remembered.project {
            Some(of) if !given && scoped => {
                // On a server that does not have it the page is about all projects.
                if of.server == subject {
                    Some(of.project.clone())
                } else {
                    (self
                        .machines_with_that_of(&of.server, &of.project)
                        .into_iter())
                    .find(|one| one.environment == subject)
                    .map(|one| one.project)
                }
            }
            _ => says.clone(),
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
        remembered.project = project.map(|project| Of {
            server: subject.clone(),
            project,
        });
        remembered.given = Some(subject.clone());
        // Else it would be there again when the page comes back to this one.
        if subject != front && main.kept_scope().is_some() {
            main.set_settings_scope(None);
        }
        changed
    }

    /// The project the pages with the picker are to be about; none for all of them.
    pub(crate) fn choose_settings_project(&mut self, of: Option<Of>) {
        let Some(main) = self.main_mut() else { return };
        let about = main.settings_about().map(str::to_owned);
        let given = &mut main.everywhere.remembered.given;
        *given = None;
        main.everywhere.remembered.project.clone_from(&of);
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

    /// The projects of the picker: those of the picked server, or of all, where copies of one
    /// repository on several servers are one.
    pub(crate) fn settings_projects(&self) -> Vec<Offered> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let front = self.fronted();
        let subject = main.settings_about().unwrap_or(front);
        let there = |id: &str| self.server_screen(id).is_some_and(Main::takes_settings);
        let shows = self.server_screen(subject).and_then(Main::settings_scope);
        let everywhere = !main.everywhere.alone;
        let first = if everywhere { front } else { subject };
        let mut servers = vec![first.to_owned()];
        if everywhere {
            let others = self.all_servers().into_iter();
            servers.extend(others.filter(|id| id != first && there(id)));
        }
        let several = servers.len() > 1;
        let lists: Vec<_> = { servers.iter() }
            .filter_map(|id| Some((id.as_str(), self.server_screen(id)?)))
            .collect();
        let projects = (lists.iter()).map(|(id, main)| (*id, main.view.shell.projects.as_slice()));
        let groups = groups(projects, first, &main.grouping_rules());
        let mut offered = Vec::new();
        for (server, screen) in &lists {
            for project in &screen.view.shell.projects {
                let group = groups.iter().find(|group| {
                    let mut members = group.members.iter();
                    members.any(|one| one.server == *server && one.project.id == project.id)
                });
                let of_group = |server: &str, project: Option<&str>| {
                    group.is_some_and(|group| {
                        group.members.iter().any(|one| {
                            one.server == server
                                && project.is_none_or(|project| one.project.id == project)
                        })
                    })
                };
                // A copy of one that a server before this one has.
                let mut before = lists.iter().take_while(|(id, _)| id != server);
                if before.any(|(id, _)| of_group(id, None)) {
                    continue;
                }
                // What only a server has that is not there cannot be changed.
                let mut can = lists.iter().filter(|(id, _)| there(id));
                if several && !can.any(|(id, _)| of_group(id, None)) {
                    continue;
                }
                let current = shows.is_some_and(|shown| {
                    if subject == *server {
                        project.id == shown
                    } else {
                        // Of several checkouts of one repository, the first stands for it.
                        of_group(subject, Some(shown))
                            && !offered.iter().any(|one: &Offered| one.current)
                    }
                });
                let detail = if *server == first {
                    project.workspace_root.clone()
                } else {
                    format!("{} · {}", screen.environment, project.workspace_root)
                };
                offered.push(Offered {
                    of: Of {
                        server: (*server).to_owned(),
                        project: project.id.clone(),
                    },
                    title: project.title.clone(),
                    detail,
                    current,
                });
            }
        }
        offered
    }
}
