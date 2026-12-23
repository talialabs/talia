//! The first start: a server on this computer, then agents and projects: the state, and what
//! changes it.

use std::collections::{HashSet, VecDeque};
use std::sync::mpsc;

use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::welcome::{self, Agent, Candidate, Outcome, Scan};
use talia_native_client::first_run::{self, Local, Marker, Status, Supervisor};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Session, usage};

use super::notices::Notice;
use super::{App, Main, Phase, Screen};

#[derive(Default)]
pub struct State {
    /// It was seen whether this server's first start needs the welcome.
    decided: bool,
    pub welcome: Option<Welcome>,
    /// The project to open once the list has it.
    land: Option<String>,
}

/// The welcome, while it is shown: agents, then projects and their threads.
pub struct Welcome {
    /// The other agents are shown.
    pub more: bool,
    /// "Also show my usage stats from these agents".
    pub usage_too: bool,
    pub scan: Scanned,
    /// The whole list of folders is shown.
    pub all: bool,
    /// What the user picked; None: the recent ones.
    picked: Option<HashSet<String>>,
    pub importing: bool,
    /// The import is through: for the app to finish.
    ended: Option<Run>,
}

#[derive(Default)]
pub enum Scanned {
    #[default]
    Not,
    Looking,
    Found(Scan),
    Failed(String),
}

/// An import that goes through the folders one after another.
#[derive(Default)]
struct Run {
    queue: VecDeque<Candidate>,
    outcome: Outcome,
    /// The first project that got history, else the first that is complete.
    with_history: Option<String>,
    complete: Option<String>,
}

impl Default for Welcome {
    fn default() -> Self {
        Self {
            more: false,
            usage_too: true,
            scan: Scanned::Not,
            all: false,
            picked: None,
            importing: false,
            ended: None,
        }
    }
}

impl Welcome {
    /// The paths that are picked.
    #[must_use]
    pub fn selected(&self, projects: &[(&str, &str)], now: Millis) -> HashSet<String> {
        match (&self.picked, &self.scan) {
            (Some(picked), _) => picked.clone(),
            (None, Scanned::Found(scan)) => welcome::recent(scan, projects, now),
            (None, _) => HashSet::new(),
        }
    }
}

impl Main {
    /// The projects as `(id, folder)`.
    #[must_use]
    pub fn folders(&self) -> Vec<(&str, &str)> {
        { self.view.shell.projects.iter() }
            .map(|project| (project.id.as_str(), project.workspace_root.as_str()))
            .collect()
    }

    fn welcome_mut(&mut self) -> Option<&mut Welcome> {
        self.first_run.welcome.as_mut()
    }

    pub fn welcome_more(&mut self) {
        if let Some(welcome) = self.welcome_mut() {
            welcome.more = !welcome.more;
        }
    }

    pub fn welcome_usage(&mut self) {
        if let Some(welcome) = self.welcome_mut() {
            welcome.usage_too = !welcome.usage_too;
        }
    }

    pub fn welcome_all(&mut self) {
        if let Some(welcome) = self.welcome_mut() {
            welcome.all = !welcome.all;
        }
    }

    /// Turns an agent on and looks at it.
    pub fn welcome_turn_on(&mut self, agent: &Agent) {
        self.enable_provider(&agent.instance, &agent.driver, true);
        self.refresh_provider(&agent.instance);
    }

    /// "Find my projects", and "Retry".
    pub fn find_projects(&mut self) {
        let Some(welcome) = self.welcome_mut() else {
            return;
        };
        if matches!(welcome.scan, Scanned::Looking) || welcome.importing {
            return;
        }
        let usage_too = std::mem::replace(&mut welcome.usage_too, false);
        welcome.scan = Scanned::Looking;
        welcome.picked = None;
        if usage_too {
            self.allow_usage();
        }
        self.call(welcome::scan_call(), |main, answer| {
            if let Some(welcome) = main.welcome_mut() {
                welcome.scan = match answer {
                    Ok(answer) => Scanned::Found(welcome::scan(&answer)),
                    Err(refusal) => Scanned::Failed(refusal.text),
                };
            }
        });
    }

    /// Lets the server read what the agents whose history is read may still use, where the
    /// user was never asked.
    fn allow_usage(&mut self) {
        let config = self.server_config().value();
        let (first, others) = welcome::agents(config);
        let asks: Vec<usage::Ask> = first
            .into_iter()
            .chain(others)
            .filter(|agent| {
                let entry = &config["settings"]["providerInstances"][&agent.instance];
                agent.state != welcome::State::Off
                    && matches!(agent.driver.as_str(), "claudeAgent" | "codex" | "pi")
                    && entry["usageAccess"].is_null()
            })
            .map(|agent| usage::Ask {
                instance: agent.instance,
                driver: agent.driver,
                name: agent.name,
            })
            .collect();
        for ask in asks {
            let payload = usage::answer(self.server_config().value(), &ask, true);
            self.change_settings(payload);
        }
    }

    /// The box of one folder.
    pub fn welcome_pick(&mut self, path: &str, now: Millis) {
        let folders = self.folders();
        let Some(welcome) = &self.first_run.welcome else {
            return;
        };
        let mut picked = welcome.selected(&folders, now);
        if !picked.remove(path) {
            picked.insert(path.to_owned());
        }
        if let Some(welcome) = self.welcome_mut() {
            welcome.picked = Some(picked);
        }
    }

    /// The box over the list, "Select all" and "Select none".
    pub fn welcome_pick_all(&mut self, which: Pick, now: Millis) {
        let folders = self.folders();
        let Some(Welcome {
            scan: Scanned::Found(scan),
            ..
        }) = &self.first_run.welcome
        else {
            return;
        };
        let picked = match which {
            Pick::Usual => welcome::checked(scan, &folders, now),
            Pick::All => { scan.candidates.iter() }
                .map(|one| one.path.clone())
                .collect(),
            Pick::None => HashSet::new(),
        };
        if let Some(welcome) = self.welcome_mut() {
            welcome.picked = Some(picked);
        }
    }

    /// Makes the picked folders projects and imports their threads.
    fn import_picked(&mut self, now: Millis) -> bool {
        let folders = self.folders();
        let Some(welcome) = &self.first_run.welcome else {
            return false;
        };
        let Scanned::Found(scan) = &welcome.scan else {
            return false;
        };
        let picked = welcome.selected(&folders, now);
        let queue: VecDeque<Candidate> = { scan.candidates.iter() }
            .filter(|one| picked.contains(&one.path))
            .cloned()
            .collect();
        if queue.is_empty() {
            return false;
        }
        let mut run = Run {
            queue,
            ..Run::default()
        };
        run.outcome.asked = run.queue.len();
        if let Some(welcome) = self.welcome_mut() {
            welcome.importing = true;
        }
        self.import_next(run);
        true
    }

    fn import_next(&mut self, mut run: Run) {
        let Some(candidate) = run.queue.pop_front() else {
            if let Some(welcome) = self.welcome_mut() {
                welcome.ended = Some(run);
            }
            return;
        };
        let known = welcome::project_of(&candidate, &self.folders()).map(str::to_owned);
        if let Some(project) = known {
            self.import_into(run, candidate.path, project);
            return;
        }
        let project = self.new_id("project");
        let command = self.new_id("command");
        let call = welcome::create(&command, &project, &candidate);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.import_into(run, candidate.path, project),
            Err(_) => main.import_next(run),
        });
    }

    fn import_into(&mut self, mut run: Run, path: String, project: String) {
        let call = welcome::import(&project, &path);
        self.call(call, move |main, answer| {
            if let Ok(answer) = answer {
                run.outcome.add(&answer);
                if answer["importedCount"].as_u64() > Some(0) {
                    run.with_history.get_or_insert_with(|| project.clone());
                }
                if answer["skippedCount"] == 0 {
                    run.complete.get_or_insert(project);
                }
            }
            main.import_next(run);
        });
    }
}

/// What the box over the list and the two words beside it pick.
#[derive(Clone, Copy, Debug)]
pub enum Pick {
    /// The recent ones, else the new ones, else all.
    Usual,
    All,
    None,
}

/// The server on this computer, while the app looks after one.
#[derive(Default)]
pub struct Here {
    /// Where it is and how it is started. None where there is no program of a server.
    pub(crate) config: Option<Local>,
    supervisor: Option<Supervisor>,
    heard: Option<mpsc::Receiver<Status>>,
    /// None until something was said of it.
    pub status: Option<Status>,
    /// Which of the saved servers it is.
    environment_id: Option<String>,
}

/// Why the server on this computer does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    pub reason: String,
    pub lines: Vec<String>,
}

impl Here {
    /// Whether it is looked after.
    #[must_use]
    pub fn looked_after(&self) -> bool {
        self.supervisor.is_some()
    }

    #[must_use]
    pub fn trouble(&self) -> Option<Trouble> {
        match &self.status {
            Some(Status::Failed { reason, lines }) => Some(Trouble {
                reason: reason.clone(),
                lines: lines.clone(),
            }),
            _ => None,
        }
    }
}

impl App {
    /// "Start" at the end of the welcome, and "Start without an agent".
    pub fn start_welcome(&mut self) {
        let now = self.time();
        let Some(main) = self.main_mut() else {
            return;
        };
        match &main.first_run.welcome {
            Some(welcome) if !welcome.importing => {}
            _ => return,
        }
        if !main.import_picked(now) {
            self.finish_welcome(Run::default());
        }
    }

    /// After what the server said: shows the welcome where it is due, ends it where its import
    /// is through, and opens the project it ends in.
    pub(crate) fn tend_welcome(&mut self) -> bool {
        let mut changed = self.decide_welcome();
        let Some(main) = self.main_mut() else {
            return changed;
        };
        if let Some(run) = main
            .first_run
            .welcome
            .as_mut()
            .and_then(|one| one.ended.take())
        {
            self.finish_welcome(run);
            changed = true;
        }
        if let Some(main) = self.main_mut()
            && let Some(land) = &main.first_run.land
            && { main.view.shell.projects.iter() }.any(|project| project.id == *land)
            && let Some(land) = main.first_run.land.take()
        {
            main.new_thread_in(&land);
            changed = true;
        }
        changed
    }

    /// Once for the server on this computer: a server that has nothing yet gets the welcome.
    fn decide_welcome(&mut self) -> bool {
        if !self.here.looked_after() || !self.shows_this_computer() {
            return false;
        }
        let Some(main) = self.main() else {
            return false;
        };
        let shell = &main.view.shell;
        let known = matches!(main.view.connection, Connection::Connected { .. })
            && shell.loaded
            && !shell.copied
            && !main.server_config().value()["providers"].is_null();
        if main.first_run.decided || !known {
            return false;
        }
        let fresh = shell.projects.is_empty() && shell.threads.is_empty();
        let gone_through = welcome::welcomed(&self.store);
        let show = fresh && !gone_through;
        if let Some(main) = self.main_mut() {
            main.first_run.decided = true;
            main.first_run.welcome = show.then(Welcome::default);
        }
        if !fresh && !gone_through {
            self.keep_welcomed();
        }
        show
    }

    fn keep_welcomed(&mut self) {
        if let Err(error) = welcome::set_welcomed(&self.store)
            && let Some(main) = self.main_mut()
        {
            let words = "The welcome will be shown again";
            main.notify(Notice::error(words).text(error.to_string()));
        }
    }

    /// Leaves the welcome for good.
    fn finish_welcome(&mut self, run: Run) {
        self.keep_welcomed();
        let Some(main) = self.main_mut() else {
            return;
        };
        main.first_run.welcome = None;
        main.first_run.land = run.with_history.or(run.complete);
        if let Some(warning) = run.outcome.warning() {
            main.notify(Notice::error(warning));
        } else if run.outcome.imported > 0 {
            let count = run.outcome.imported;
            let threads = if count == 1 { "thread" } else { "threads" };
            main.notify(Notice::success(format!("Imported {count} {threads}")));
        }
    }

    /// Looks after the server on this computer from now on, if it is the app's to do.
    pub fn look_after(&mut self, local: Local) {
        self.here.config = Some(local);
        self.start_here();
    }

    pub(crate) fn start_here(&mut self) {
        if self.here.looked_after() || !first_run::wanted(&self.store) {
            return;
        }
        let Some(config) = self.here.config.clone() else {
            return;
        };
        self.here.environment_id = Marker::read(&self.store).environment_id;
        let (tell, heard) = mpsc::channel();
        let waker = self.waker.clone();
        let supervisor = Supervisor::start(config, self.store.clone(), move |status| {
            let _ = tell.send(status);
            if let Some(waker) = &waker {
                waker();
            }
        });
        match supervisor {
            Ok(supervisor) => {
                self.here.supervisor = Some(supervisor);
                self.here.heard = Some(heard);
            }
            Err(error) => {
                self.here.status = Some(Status::Failed {
                    reason: format!("talia's server cannot be looked after: {error}"),
                    lines: Vec::new(),
                });
            }
        }
    }

    /// The app closes: the server it started ends with it.
    pub(crate) fn stop_here(&mut self) {
        self.here.supervisor = None;
    }

    /// Whether the shown server is the one on this computer.
    fn shows_this_computer(&self) -> bool {
        self.here.environment_id.is_some() && self.machines.current == self.here.environment_id
    }

    /// True when something was said.
    pub(crate) fn hear_here(&mut self) -> bool {
        let Some(heard) = &self.here.heard else {
            return false;
        };
        let said: Vec<Status> = heard.try_iter().collect();
        let changed = !said.is_empty();
        for status in said {
            self.here.status = Some(status.clone());
            if let Status::Ready {
                environment_id,
                session,
                ..
            } = status
            {
                self.here.environment_id = Some(environment_id);
                match session {
                    Some(session) => self.signed_in_here(session),
                    None => self.reconnect_here(),
                }
            }
        }
        if changed {
            self.tell_trouble();
        }
        changed
    }

    /// The banner of the server on this computer says why it does not run.
    pub(crate) fn tell_trouble(&mut self) {
        let trouble = self.shows_this_computer().then(|| self.here.trouble());
        if let Some(main) = self.main_mut() {
            main.offline.trouble = trouble.flatten();
        }
    }

    fn signed_in_here(&mut self, session: Session) {
        let id = session.environment_id.clone();
        let mut known = self.store.machines().into_iter();
        let chosen = known.find(|machine| machine.current);
        let chosen = chosen.map(|machine| machine.environment_id);
        // The last one shown may still be opening, while the system asks for its token.
        let opening = chosen.as_ref() == Some(&id)
            && matches!(&self.screen, Screen::Pairing(pairing) if pairing.phase == Phase::Opening);
        if self.machines.current.as_ref() == Some(&id) || opening || !self.can_go_back() {
            self.take_session(session);
            return;
        }
        // Another server is shown, or is being paired: this one is kept without taking its place.
        // What was put aside of it has an address that is no more: its drafts are on the disk.
        if let Some(mut old) = self.machines.take(&id) {
            old.stop_keeping();
        }
        let was = chosen.filter(|chosen| self.machines.current.is_none() && *chosen != id);
        self.save(session);
        if let Some(was) = was {
            self.keep(
                None,
                move |store| store.choose(&was).map(drop),
                |app, _: std::io::Result<()>, _| app.read_machines(),
            );
        }
    }

    /// The server answers: one that waits to try again need not.
    fn reconnect_here(&mut self) {
        if self.shows_this_computer()
            && let Some(main) = self.main_mut()
            && !matches!(main.view.connection, Connection::Connected { .. })
        {
            main.act(Action::RetryNow);
        }
    }

    /// The banner's "Retry now": also starts the server again where the app gave that up.
    pub fn retry_connection(&mut self) {
        if self.shows_this_computer()
            && self.here.trouble().is_some()
            && let Some(supervisor) = &self.here.supervisor
        {
            supervisor.try_again();
        }
        if let Some(main) = self.main_mut() {
            main.act(Action::RetryNow);
        }
    }

    /// The banner's "Pair again": for this computer the app does it itself.
    pub fn pair_again(&mut self) {
        match &self.here.supervisor {
            Some(supervisor) if self.shows_this_computer() => supervisor.pair_again(),
            _ => self.add_machine(),
        }
    }

    /// From the pairing screen: tries the server on this computer again.
    pub fn retry_here(&mut self) {
        if let Some(supervisor) = &self.here.supervisor {
            supervisor.try_again();
            self.here.status = None;
        }
    }

    /// From the pairing screen, after this computer was removed: signs in to it again.
    pub fn connect_here(&mut self) {
        if let Some(supervisor) = &self.here.supervisor {
            supervisor.pair_again();
            self.here.status = None;
        }
    }
}
