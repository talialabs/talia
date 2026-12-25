//! The machine a project is added on.
//!
//! With several servers "Add project" first asks which one. Its dialog and its two forms then are
//! that server's own, on its screen, while the window goes on showing the server it shows: so a
//! step can ask and tell no other machine than the one it names. The window goes to the machine
//! once the project is there.

use std::sync::Arc;

use rune::{Key, KeyEvent, Tx};
use talia_native_client::connection::State as Connection;

use super::notices::Notice;
use super::places::Step;
use super::starts::create::Kind;
use super::{App, Main, pins};

/// What it takes to add a project (`AuthOrchestrationOperateScope`).
const OPERATE: &str = "orchestration:operate";

/// What the choice of the machine leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    /// The places a project can come from.
    Sources,
    /// The form of a new project.
    NewProject,
}

/// A machine as the steps name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub name: String,
    pub connected: bool,
}

/// A machine that can be chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offered {
    pub id: String,
    pub name: String,
    /// The window shows it.
    pub here: bool,
}

fn connected(main: &Main) -> bool {
    matches!(main.view.connection, Connection::Connected { .. })
}

impl Main {
    /// The dialog that adds a project, or one of its two forms, is open here.
    fn is_adding(&self) -> bool {
        self.places.adding.is_some() || self.starts.making.form.is_some()
    }

    fn end_adding(&mut self) {
        self.close_add_project();
        self.close_making();
    }

    /// Whether a project can be added here. What the session may do is not known at once; until
    /// then the server is the one to refuse.
    fn can_add(&self, then: Then) -> bool {
        connected(self)
            && self.may(OPERATE) != Some(false)
            && (then == Then::Sources || self.new_projects_root().is_some())
    }
}

impl App {
    /// "Add project", from anywhere.
    pub fn add_project(&mut self) {
        self.begin_adding(Then::Sources);
    }

    /// "New project", from anywhere.
    pub fn new_project(&mut self) {
        self.begin_adding(Then::NewProject);
    }

    fn begin_adding(&mut self, then: Then) {
        self.close_adding();
        if self.several_servers() {
            for server in self.all_servers() {
                if let Some(main) = self.server_mut(&server).filter(|main| connected(main)) {
                    main.ask_session();
                }
            }
            match &self.adding_offers(then)[..] {
                [only] => {
                    let only = only.id.clone();
                    self.add_on(&only, then);
                }
                _ => self.ask_adding_machine(then),
            }
        } else if let Some(main) = self.main_mut() {
            main.places.elsewhere = false;
            main.places.chosen = false;
            main.start_adding(then);
        }
    }

    /// Asks which machine gets the project. The first has the keys by name, so that Return cannot
    /// take the next one when it leaves.
    fn ask_adding_machine(&mut self, then: Then) {
        let first = self.adding_offers(then).into_iter().next();
        if let Some(main) = self.main_mut() {
            main.ask_machine(then, first.map(|one| one.id));
        }
    }

    /// The machines that are connected and may add a project: the pinned ones first, then the one
    /// that is shown, then by name.
    #[must_use]
    pub fn adding_offers(&self, then: Then) -> Vec<Offered> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let shown = self.shown_server();
        let can = self.every_screen(main).filter(|(_, one)| one.can_add(then));
        let mut found: Vec<Offered> = can
            .map(|(id, _)| Offered {
                id: id.to_owned(),
                name: self.machine_name(id, main),
                here: id == shown,
            })
            .collect();
        found.sort_by_cached_key(|one| (!one.here, one.name.to_lowercase(), one.id.clone()));
        pins::pinned_first(&mut found, &main.pinned_machines(), |one| &one.id);
        found
    }

    /// Goes on with this machine. One that has gone meanwhile is said to have, and no other takes
    /// its place.
    pub fn add_on(&mut self, server: &str, then: Then) {
        let can = { self.server_screen(server) }.is_some_and(|main| main.can_add(then));
        if !can {
            let away = self
                .server_screen(server)
                .is_none_or(|main| !connected(main));
            let name = { self.main() }.map(|main| self.machine_name(server, main));
            let name = name.unwrap_or_default();
            self.adding_failed(if away {
                format!("{name} is not connected.")
            } else {
                format!("No project can be added on {name}.")
            });
            return;
        }
        self.close_adding();
        let elsewhere = server != self.shown_server();
        if let Some(main) = self.server_mut(server) {
            main.places.elsewhere = elsewhere;
            main.places.chosen = true;
            main.start_adding(then);
        }
    }

    /// The server whose dialog or form is open.
    pub(crate) fn adding_server(&self) -> Option<Arc<str>> {
        let (server, _) = self.adding_screen(self.main()?)?;
        Some(server)
    }

    /// The same with its screen, `main` being the shown one.
    pub(crate) fn adding_screen<'a>(&'a self, main: &'a Main) -> Option<(Arc<str>, &'a Main)> {
        self.screen_with(main, Main::is_adding)
    }

    /// The screen that the open dialog or form is of.
    pub(crate) fn adding_main(&mut self) -> Option<&mut Main> {
        let server = self.adding_server()?;
        self.server_mut(&server)
    }

    /// The machine that the open step works on, once there is a second one it could be.
    pub(crate) fn adding_on(&self, server: &str, main: &Main) -> Option<Machine> {
        let asks = { main.places.adding.as_ref() }
            .is_some_and(|adding| matches!(adding.step, Step::Machine(_)));
        (self.several_servers() && !asks).then(|| Machine {
            name: self.machine_name(server, main),
            connected: connected(main),
        })
    }

    pub(crate) fn close_adding(&mut self) {
        while let Some(main) = self.adding_main() {
            main.end_adding();
        }
    }

    /// Back by one step: before the sources comes the choice of the machine.
    pub(crate) fn adding_back(&mut self) {
        let several = self.several_servers();
        let Some(main) = self.adding_main() else {
            return;
        };
        let first = { main.places.adding.as_ref() }.is_some_and(|one| one.step == Step::Source);
        if !(first && several && main.places.chosen) {
            main.add_project_back();
            return;
        }
        main.end_adding();
        self.ask_adding_machine(Then::Sources);
    }

    /// Does what makes or fetches something on the machine of the open step. While that machine
    /// is away this says so instead.
    pub(crate) fn on_adding(&mut self, act: impl FnOnce(&mut Main)) {
        let several = self.several_servers();
        let Some(server) = self.adding_server() else {
            return;
        };
        if several
            && self
                .server_screen(&server)
                .is_none_or(|one| !connected(one))
        {
            let name = { self.main() }.map(|main| self.machine_name(&server, main));
            let name = name.unwrap_or_default();
            self.adding_failed(format!("{name} is not connected."));
            return;
        }
        if let Some(main) = self.server_mut(&server) {
            act(main);
        }
    }

    /// Takes a row of the sources.
    pub(crate) fn choose_add_source(&mut self, row: usize, tx: &mut Tx) {
        let Some(server) = self.adding_server() else {
            return;
        };
        let sources = { self.server_screen(&server) }.map(Main::add_sources);
        let sets_up = sources.is_some_and(|all| {
            let kind = all.get(row).map(|one| &one.kind);
            matches!(kind, Some(Kind::Host(_, false)))
        });
        // The settings where a host is set up are those of that machine, so the window goes there.
        if sets_up {
            self.open_there(&server, tx, |main| main.choose_add_source(row));
        } else if let Some(main) = self.server_mut(&server) {
            main.choose_add_source(row);
        }
    }

    /// In the dialog; over the window for a form, which has no place for it.
    fn adding_failed(&mut self, words: String) {
        if let Some(main) = self.adding_main()
            && let Some(adding) = &mut main.places.adding
        {
            adding.error = Some(words);
        } else if let Some(main) = self.main_mut() {
            main.notify(Notice::error(words));
        }
    }

    /// The keys of the dialog, wherever in it they are typed. True when it took this one.
    pub(crate) fn adding_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.key == Key::Escape {
            self.adding_back();
            return true;
        }
        // Return held on the button that opened the dialog takes nothing in it.
        if event.key == Key::Enter && tx.key_repeat() {
            return true;
        }
        let now = self.time();
        let step = self.adding_main().and_then(|main| {
            let adding = main.places.adding.as_ref()?;
            let marked = (adding.machine.clone(), adding.highlighted());
            Some((adding.step.clone(), marked))
        });
        let (then, on) = match step {
            Some((Step::Machine(then), (on, _))) => (then, on),
            Some((Step::Source, (_, Some(row)))) if event.key == Key::Enter && !event.mods.cmd => {
                self.choose_add_source(row, tx);
                return true;
            }
            Some((step, _)) if step.browses() && event.key == Key::Enter => {
                let mut taken = true;
                self.on_adding(|main| taken = main.add_project_key(event, now));
                return taken;
            }
            Some(_) => {
                let main = self.adding_main();
                return main.is_some_and(|main| main.add_project_key(event, now));
            }
            None => return false,
        };
        let offers = self.adding_offers(then);
        // With none marked the first looks marked.
        let at = on.as_ref().map_or(Some(0), |on| {
            { offers.iter() }.position(|one| one.id == *on)
        });
        let next = match event.key {
            Key::Enter => {
                // The one that was marked, also when it has just left the list.
                if let Some(server) = on.or_else(|| offers.first().map(|one| one.id.clone())) {
                    self.add_on(&server, then);
                }
                return true;
            }
            Key::Down | Key::Up if offers.is_empty() => return true,
            Key::Down => at.map_or(0, |at| (at + 1) % offers.len()),
            Key::Up => at.map_or(offers.len().saturating_sub(1), |at| {
                (at + offers.len() - 1) % offers.len()
            }),
            _ => return false,
        };
        if let Some(next) = offers.into_iter().nth(next)
            && let Some(main) = self.adding_main()
            && let Some(adding) = &mut main.places.adding
        {
            adding.machine = Some(next.id);
            adding.error = None;
        }
        true
    }

    /// Goes to a server that got a project from here, and opens the project's new thread. Also
    /// asks for the machine where a screen of one server could not.
    pub(super) fn relay_added(&mut self, tx: &mut Tx) -> bool {
        let mut asked = false;
        for server in self.all_servers() {
            let unasked = { self.server_mut(&server) }
                .is_some_and(|main| std::mem::take(&mut main.places.machine_unasked));
            asked |= unasked && server == self.shown_server();
        }
        if asked && self.several_servers() {
            self.add_project();
        }
        for server in self.all_servers() {
            let came = { self.server_mut(&server) }.is_some_and(|main| {
                main.places.added.is_some() && std::mem::take(&mut main.places.elsewhere)
            });
            if came {
                self.open_there(&server, tx, Main::open_added_project);
                return true;
            }
        }
        asked
    }
}

impl Main {
    /// "Add project" of a part that has only this screen: the app asks for the machine at its next
    /// step ([`App::relay_added`]).
    pub(crate) fn ask_add_project(&mut self) {
        self.places.machine_unasked = true;
        self.places.elsewhere = false;
        self.places.chosen = false;
        self.open_add_project();
    }

    fn start_adding(&mut self, then: Then) {
        match then {
            Then::Sources => self.open_add_project(),
            Then::NewProject => self.open_new_project(),
        }
    }

    /// What is said when the server goes for good while a project is being added there.
    pub(super) fn adding_lost(&self) -> Option<Notice> {
        if let Some(Step::Workspace { .. }) = self.places.adding.as_ref().map(|one| &one.step) {
            let why = format!("{} was removed.", self.environment);
            return Some(Notice::error("Could not change the workspace.").text(why));
        }
        let asks = { self.places.adding.as_ref() }
            .is_some_and(|adding| !matches!(adding.step, Step::Machine(_)));
        let open = asks || self.starts.making.form.is_some();
        let under_way = self.places.elsewhere && self.starts.making.busy;
        (open || under_way).then(|| {
            Notice::error("No project was added").text(format!("{} was removed.", self.environment))
        })
    }
}
