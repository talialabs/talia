//! The machine a pull request's hand-offs go to. With the repository on more than one, the menu
//! of the page lists them, and what it hands to a thread happens on the chosen one, as in the web
//! app (`resolvePickableEnvironments`).

use rune::Tx;
use talia_native_client::settings::Machine;

use super::notices::Notice;
use super::pages::Page;
use super::{App, Main};
use crate::composer;

/// One machine that has the repository.
pub(crate) struct PullMachine {
    pub environment: String,
    pub label: String,
    pub kind: Machine,
    /// Its project of the repository.
    project: String,
}

type Run = Box<dyn FnOnce(&mut Main, &str) -> bool>;
type Done = Box<dyn FnOnce(&mut Main)>;

/// The machine that was chosen, and for which page.
#[derive(Clone)]
struct Chosen {
    page: String,
    environment: String,
    label: String,
    project: String,
    /// The repository, by which the project is looked at again before anything is done there.
    key: String,
}

/// A hand-off that waits for the screen of the machine it was chosen for.
struct Away {
    to: Chosen,
    run: Run,
    done: Done,
}

#[derive(Default)]
pub(super) struct State {
    chosen: Option<Chosen>,
    away: Option<Away>,
}

/// The repository of a project, by which its other copies are known.
fn repository(main: &Main, project: &str) -> Option<String> {
    let project = main
        .view
        .shell
        .projects
        .iter()
        .find(|one| one.id == project)?;
    let key = &project.repository_identity.as_ref()?.canonical_key;
    (!key.is_empty()).then(|| key.to_lowercase())
}

impl Main {
    /// The shown page's project.
    fn pulls_page_project(&self) -> Option<String> {
        self.shown_pull()?.payload["projectId"]
            .as_str()
            .map(str::to_owned)
    }

    /// The machine chosen for this page, where it is another one.
    pub(crate) fn pull_chosen(&self, page: &str) -> Option<&str> {
        let chosen = self.pull_head.machines.chosen.as_ref();
        chosen
            .filter(|chosen| chosen.page == page)
            .map(|chosen| chosen.environment.as_str())
    }

    /// Does a hand-off of the page's project: here, or on the chosen machine, where `run` gets
    /// that machine's project. `done` is for this screen, once `run` has handed it over.
    pub(super) fn on_pull_machine(
        &mut self,
        page: &str,
        project: &str,
        run: impl FnOnce(&mut Main, &str) -> bool + 'static,
        done: impl FnOnce(&mut Main) + 'static,
    ) -> bool {
        // Beside a thread the thread is where it goes, and the menu offers no other machine.
        let chosen = self.pull_head.machines.chosen.as_ref();
        let elsewhere = chosen
            .filter(|one| one.page == page && self.page() == Some(Page::Pulls))
            .cloned();
        let Some(to) = elsewhere else {
            let handed = run(self, project);
            if handed {
                done(self);
            }
            return handed;
        };
        self.pull_head.machines.away = Some(Away {
            to,
            run: Box::new(run),
            done: Box::new(done),
        });
        false
    }
}

impl App {
    /// The machines the repository of `main`'s page is on, this one first; none where it is on
    /// this one only, and none beside a thread.
    pub(crate) fn pull_machines(&self, main: &Main) -> Vec<PullMachine> {
        if main.page() != Some(Page::Pulls) {
            return Vec::new();
        }
        let shown = self.shown_server();
        let Some(project) = main.pulls_page_project() else {
            return Vec::new();
        };
        let Some(key) = repository(main, &project) else {
            return Vec::new();
        };
        let of = |environment: &str, screen: &Main, project: String| PullMachine {
            environment: environment.to_owned(),
            label: self.machine_name(environment, screen),
            kind: screen.server_config().machine(),
            project,
        };
        let others = self.machines.known.iter().filter_map(|known| {
            let environment = known.environment_id.as_str();
            let screen = self
                .screen_of(environment)
                .filter(|_| environment != shown)?;
            let mut projects = screen.view.shell.projects.iter();
            let found = projects
                .find(|one| repository(screen, &one.id).as_ref() == Some(&key))?
                .id
                .clone();
            Some(of(environment, screen, found))
        });
        let mut all: Vec<PullMachine> = others.collect();
        if !all.is_empty() {
            all.insert(0, of(shown, main, project));
        }
        all
    }

    /// An item of the menu's list of machines: the page's hand-offs go there from now on.
    pub(crate) fn choose_pull_machine(&mut self, page: &str, environment: &str) {
        let here = self.fronted() == environment;
        let chosen = self.main().and_then(|main| {
            let project = main.pulls_page_project()?;
            let key = repository(main, &project)?;
            let mut machines = self.pull_machines(main).into_iter();
            let machine = machines.find(|one| one.environment == environment)?;
            Some(Chosen {
                page: page.to_owned(),
                environment: machine.environment,
                label: machine.label,
                project: machine.project,
                key,
            })
        });
        if let Some(main) = self.main_mut() {
            main.pull_head.machines.chosen = chosen.filter(|_| !here);
        }
        // What this session may do there is what the menu's items go by.
        if let Some(main) = self.screen_of_mut(environment) {
            main.check_pull_session();
        }
    }

    /// Takes a hand-off that was left for another machine there: that machine comes to the screen,
    /// and only it hears of it.
    pub(crate) fn hand_over(&mut self, tx: &mut Tx) -> bool {
        let Some(away) = self
            .main_mut()
            .and_then(|main| main.pull_head.machines.away.take())
        else {
            return false;
        };
        let Away { to, run, done } = away;
        let from = self.fronted().to_owned();
        // The choice may be old: the machine or its project may have gone since.
        let there = self.screen_of(&to.environment);
        if there.and_then(|main| repository(main, &to.project)) != Some(to.key) {
            if let Some(main) = self.main_mut() {
                main.pull_head.machines.chosen = None;
                let title = format!("{} no longer has this repository", to.label);
                main.notify(Notice::error(title).text("Nothing was started."));
            }
            return true;
        }
        self.switch_machine(&to.environment, tx);
        if self.fronted() != to.environment {
            return true;
        }
        let handed = self.main_mut().is_some_and(|main| run(main, &to.project));
        if handed && let Some(source) = self.screen_of_mut(&from) {
            done(source);
        }
        if let Some(main) = self.main_mut() {
            composer::focus(main, tx);
        }
        true
    }
}
