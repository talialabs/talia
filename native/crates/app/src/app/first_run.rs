//! The first start: a server on this computer, then agents and projects: the state, and what
//! changes it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc;

use serde_json::json;
use talia_native_client::access::Extent;
use talia_native_client::browser::host::is_here;
use talia_native_client::connect::over_connect;
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::welcome::{self, Agent, Candidate, Outcome, Scan, Selection};
use talia_native_client::first_run::{self, Local, Marker, Status, Supervisor, sessions};
use talia_native_client::ssh::over_ssh;
use talia_native_client::time::Millis;
use talia_native_client::{Action, Call, NOT_REACHED, Session, usage};

use super::notices::Notice;
use super::outside::ByHand;
use super::sessions::Listing;
use super::unwritten::Change;
use super::welcome_pages::Place;
use super::{App, Main, Phase, Screen};

#[derive(Default)]
pub struct State {
    /// It was seen whether this server's first start needs the welcome.
    decided: bool,
    /// The server is not looked after, and no import of it was found cut short.
    none_cut_short: bool,
    pub welcome: Option<Welcome>,
    /// "Also copy API keys", of the next import from T3 Code. Off until the person ticks it, and
    /// after each one; it is written down nowhere.
    pub copies_keys: bool,
    /// The server is being told of it, and the first message goes after that.
    pub(super) tells_keys: bool,
    /// The thread that the server was told of, and what it was told: `None` while no answer has
    /// said that it heard.
    pub(super) keys_told: Option<(String, Option<bool>)>,
    /// The project to open once the list has it.
    pub(super) land: Option<String>,
    /// The agents whose installations the welcome shows.
    watched: Vec<String>,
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
    picks: Option<Selection>,
    pub importing: bool,
    /// The page that is shown (`welcome_pages`).
    pub place: Place,
    /// "Import" was pressed on the page of T3 Code: it begins after the last page.
    pub imports: bool,
    /// The project that the end of the last page opens.
    pub(super) land: Option<String>,
    /// The import is through: for the app to finish.
    ended: Option<Run>,
    /// "Start" was pressed, now or before the app was closed, and not all of it came.
    pub(super) started: bool,
    /// What is ticked of the sessions, where the server lists them.
    pub listing: Listing,
    /// Opened from the settings to import projects: the list is there without a ready agent,
    /// and it can be left.
    pub review: bool,
    /// Opened again from Settings, About: its first page, and it can be left.
    pub reopened: bool,
    /// A search is under way, and another is due after it.
    pub searching: bool,
    again: bool,
    /// "Set up all": the agents still to go through, and the one whose sign-in was opened.
    pub setup: VecDeque<String>,
    setup_open: Option<String>,
    /// Those of them whose installation was asked for, and whether the agents were looked at
    /// again once it was over.
    setup_installs: HashMap<String, bool>,
}

#[derive(Default)]
pub enum Scanned {
    #[default]
    Not,
    Looking,
    Found(Scan),
    /// The sessions one by one: talia's own list.
    Listed(sessions::List),
    Failed(String),
}

impl Scanned {
    fn there(&self) -> bool {
        matches!(self, Self::Found(_) | Self::Listed(_))
    }
}

/// An import that goes through the folders one after another.
#[derive(Default)]
struct Run {
    queue: VecDeque<Candidate>,
    outcome: Outcome,
    /// Folders whose history the server answered for.
    answered: usize,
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
            picks: None,
            importing: false,
            place: Place::Agents,
            imports: false,
            land: None,
            ended: None,
            started: false,
            listing: Listing::default(),
            review: false,
            reopened: false,
            searching: false,
            again: false,
            setup: VecDeque::new(),
            setup_open: None,
            setup_installs: HashMap::new(),
        }
    }
}

impl Welcome {
    /// The paths that are picked.
    #[must_use]
    pub fn selected(&self, projects: &[(&str, &str)], now: Millis) -> HashSet<String> {
        match &self.scan {
            Scanned::Found(scan) => welcome::selected(self.picks.as_ref(), scan, projects, now),
            _ => HashSet::new(),
        }
    }

    /// Whether the history of the agents is listed.
    pub(super) fn has_list(&self) -> bool {
        self.scan.there()
    }

    /// What came before `place` is through.
    pub(super) fn goes_to(&mut self, place: Place, land: Option<String>) {
        self.place = place;
        self.importing = false;
        self.started = false;
        self.listing.result = None;
        self.land = land.or(self.land.take());
    }

    /// The welcome, with what was kept of an earlier one.
    fn with(kept: Option<welcome::Kept>) -> Self {
        let mut one = Self::default();
        if let Some(kept) = kept {
            (one.picks, one.started) = (kept.selection, kept.started);
            one.listing = Listing::with(kept.sessions);
        }
        one
    }
}

/// An agent whose past sessions can be imported.
fn has_history(driver: &str) -> bool {
    matches!(driver, "claudeAgent" | "codex" | "pi")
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

    /// "Browse": the wizard that adds a provider, with the ACP Registry in sight.
    pub fn welcome_browse_agents(&mut self) {
        self.open_add_provider();
        self.show_more_drivers();
    }

    /// The agents are looked at anew, and a new one can bring more history to import.
    pub(super) fn welcome_added_provider(&mut self, driver: &str) {
        let refresh = Call::read("server.refreshProviders", json!({}));
        self.call(refresh, |_, _| ());
        if has_history(driver) {
            self.search_again();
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

    /// Whether the welcome is what the window shows.
    #[must_use]
    pub fn welcome_shown(&self) -> bool {
        self.first_run.welcome.is_some() && self.settings_page().is_none()
    }

    /// Whether the welcome has its projects: once an agent is ready, or when it was opened for
    /// them. What is not on the screen is not imported.
    #[must_use]
    pub fn projects_open(&self) -> bool {
        let Some(welcome) = &self.first_run.welcome else {
            return false;
        };
        let (first, others) = welcome::agents(self.server_config().value());
        let mut all = first.iter().chain(&others);
        welcome.review || all.any(|one| one.state == welcome::State::Ready)
    }

    /// Turns an agent on and looks at it, and searches its history if the others' was searched.
    pub fn welcome_turn_on(&mut self, agent: &Agent) {
        let call = welcome::turn_on(self.server_config(), &agent.instance, &agent.driver);
        let instance = agent.instance.clone();
        let has_history = has_history(&agent.driver);
        self.settings_trying();
        self.call(call, move |main, answer| match answer {
            Ok(settings) => {
                main.settings_saved(settings);
                main.refresh_provider(&instance);
                if has_history {
                    main.search_again();
                }
            }
            Err(refusal) => {
                if let Some(welcome) = main.welcome_mut() {
                    welcome.setup.retain(|one| *one != instance);
                }
                main.settings_failed(refusal.text);
            }
        });
    }

    /// "Set up all": turns on what is off, installs what is missing, and opens one sign-in after
    /// another.
    pub fn welcome_set_up_all(&mut self) {
        let all = welcome::to_set_up(self.server_config().value());
        let Some(welcome) = self.welcome_mut() else {
            return;
        };
        let new: Vec<Agent> = { all.into_iter() }
            .filter(|one| !welcome.setup.contains(&one.instance))
            .collect();
        for agent in &new {
            welcome.setup_installs.remove(&agent.instance);
            welcome.setup.push_back(agent.instance.clone());
        }
        for agent in new {
            if agent.state == welcome::State::Off {
                self.welcome_turn_on(&agent);
            }
        }
        self.welcome_next_setup();
    }

    /// "Set up all" installs at once all that is missing, each as soon as it can be asked for.
    fn welcome_start_installs(&mut self) {
        let Some(welcome) = &self.first_run.welcome else {
            return;
        };
        let waiting: Vec<String> = { welcome.setup.iter() }
            .filter(|one| !welcome.setup_installs.contains_key(*one))
            .cloned()
            .collect();
        if waiting.is_empty() {
            return;
        }
        let (first, others) = welcome::agents(self.server_config().value());
        for instance in waiting {
            let mut all = first.iter().chain(&others);
            let missing = all.any(|one| {
                one.instance == instance && one.state == welcome::State::Install && one.installs
            });
            if !missing {
                continue;
            }
            // Nothing is asked while that cannot be done; one that runs already is waited for.
            self.start_install(&instance);
            if self.updates.installs.busy(&instance)
                && let Some(welcome) = self.welcome_mut()
            {
                welcome.setup_installs.insert(instance, false);
            }
        }
    }

    /// Whether "Set up all" still has to wait for this agent's installation. Not where it did
    /// not work, or cannot be asked for: what there is to do then is on the agent's own part.
    fn welcome_waits_for_install(&mut self, instance: &str) -> bool {
        let welcome = self.first_run.welcome.as_ref();
        let asked = welcome.and_then(|one| one.setup_installs.get(instance).copied());
        let Some(looked) = asked else {
            // The session, or the sign-in that holds it, may still be on the way.
            return self.install_part(instance).is_some_and(|part| {
                !part.read_only && part.lost.is_none() && part.shown.install.is_some()
            });
        };
        if self.updates.installs.busy(instance) {
            return true;
        }
        if !self.updates.installs.succeeded(instance) {
            return false;
        }
        if !looked {
            if let Some(welcome) = self.welcome_mut() {
                welcome.setup_installs.insert(instance.to_owned(), true);
            }
            self.refresh_provider(instance);
        }
        true
    }

    /// The installations that the welcome shows are followed while it is there.
    fn welcome_watch_installs(&mut self) {
        let wanted: Vec<String> = if self.welcome_shown() {
            let (first, others) = welcome::agents(self.server_config().value());
            { first.into_iter().chain(others) }
                .filter(|one| one.state == welcome::State::Install && one.installs)
                .map(|one| one.instance)
                .collect()
        } else {
            Vec::new()
        };
        if wanted != self.first_run.watched {
            self.first_run.watched.clone_from(&wanted);
            self.watch_installs(wanted);
        }
    }

    /// The next sign-in of "Set up all", when none is open. One that was closed is left.
    pub(crate) fn welcome_next_setup(&mut self) {
        self.welcome_start_installs();
        loop {
            let waiting = self.first_run.welcome.as_ref();
            if waiting.is_none_or(|one| one.setup.is_empty()) || self.sign_in_dialog().is_some() {
                return;
            }
            let (first, others) = welcome::agents(self.server_config().value());
            let Some(welcome) = self.welcome_mut() else {
                return;
            };
            let Some(next) = welcome.setup.front().cloned() else {
                return;
            };
            let mut all = first.iter().chain(&others);
            let agent = all.find(|one| one.instance == next);
            match agent.map(|one| (one.state, one.signs_in, one.installs)) {
                // Its state is still to come.
                Some((welcome::State::Off | welcome::State::Checking, ..)) => return,
                Some((welcome::State::SignIn, true, _))
                    if welcome.setup_open.as_ref() != Some(&next) =>
                {
                    welcome.setup_open = Some(next.clone());
                    self.open_sign_in(&next, false);
                    return;
                }
                Some((welcome::State::Install, _, true))
                    if self.welcome_waits_for_install(&next) =>
                {
                    return;
                }
                _ => {}
            }
            if let Some(welcome) = self.welcome_mut() {
                welcome.setup.pop_front();
                welcome.setup_open = None;
            }
        }
    }

    /// "Find my projects", and "Retry".
    pub fn find_projects(&mut self) {
        let Some(welcome) = self.welcome_mut() else {
            return;
        };
        if welcome.searching || welcome.importing {
            return;
        }
        let usage_too = std::mem::replace(&mut welcome.usage_too, false);
        welcome.searching = true;
        // A list that is there stays until the new one comes.
        if !welcome.scan.there() {
            welcome.scan = Scanned::Looking;
        }
        if usage_too {
            self.allow_usage();
        }
        // Another server, or an older one, has only whole folders.
        let one_by_one = sessions::offered(self.server_config().value());
        let call = match one_by_one {
            true => sessions::list_call(),
            false => welcome::scan_call(),
        };
        self.call(call, move |main, answer| {
            let Some(welcome) = main.welcome_mut() else {
                return;
            };
            welcome.searching = false;
            match answer {
                Ok(answer) if one_by_one => main.sessions_listed(&answer),
                Ok(answer) => welcome.scan = Scanned::Found(welcome::scan(&answer)),
                Err(refusal) if !welcome.scan.there() => {
                    welcome.scan = Scanned::Failed(refusal.text);
                }
                Err(_) => {}
            }
            let again = |one: &mut Welcome| std::mem::take(&mut one.again);
            if main.welcome_mut().is_some_and(again) {
                main.find_projects();
            }
        });
    }

    /// The agents whose history is read have changed.
    fn search_again(&mut self) {
        let Some(welcome) = self.welcome_mut() else {
            return;
        };
        if welcome.searching {
            welcome.again = true;
        } else if !matches!(welcome.scan, Scanned::Not) {
            self.find_projects();
        }
    }

    /// What a welcome asks for as it opens: the agents as they are now, and the folders where
    /// they are what it is opened for, or were picked from before.
    fn welcome_opened(&mut self) {
        let refresh = Call::read("server.refreshProviders", json!({"omitProviders": true}));
        // A state that stays old is put right by "Check again".
        self.call(refresh, |_, _| ());
        // For "Browse", which adds a provider.
        self.check_session();
        if let Some(welcome) = self.welcome_mut()
            && (welcome.review
                || welcome.started
                || welcome.picks.is_some()
                || welcome.listing.picked_from())
        {
            welcome.usage_too = false;
            self.find_projects();
        }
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

    fn pick_these(&mut self, picked: &HashSet<String>, opted_out: bool) {
        if let Some(welcome) = self.welcome_mut()
            && let Scanned::Found(scan) = &welcome.scan
        {
            welcome.picks = Some(Selection::of(scan, picked, opted_out));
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
        self.pick_these(&picked, false);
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
        self.pick_these(&picked, matches!(which, Pick::None));
    }

    /// Makes the picked folders projects and imports their threads.
    fn import_picked(&mut self, now: Millis) -> bool {
        if !self.projects_open() {
            return false;
        }
        let folders = self.folders();
        let Some(welcome) = &self.first_run.welcome else {
            return false;
        };
        let scan = match &welcome.scan {
            Scanned::Found(scan) => scan,
            Scanned::Listed(_) => return self.import_sessions(),
            _ => return false,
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
        // As they are picked now: after a restart mid-import they stay so, also once they exist.
        let opted_out = welcome.picks.as_ref().is_some_and(|one| one.opted_out);
        self.pick_these(&picked, opted_out);
        if let Some(welcome) = self.welcome_mut() {
            welcome.importing = true;
            welcome.started = true;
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
            Err(refusal) => {
                run.stop_if_away(&refusal.tag);
                main.import_next(run);
            }
        });
    }

    fn import_into(&mut self, mut run: Run, path: String, project: String) {
        let call = welcome::import(&project, &path);
        self.call(call, move |main, answer| {
            match answer {
                Ok(answer) => {
                    run.answered += 1;
                    run.outcome.add(&answer);
                    if answer["importedCount"].as_u64() > Some(0) {
                        run.with_history.get_or_insert_with(|| project.clone());
                    }
                    if answer["skippedCount"] == 0 {
                        run.complete.get_or_insert(project);
                    }
                }
                Err(refusal) => run.stop_if_away(&refusal.tag),
            }
            main.import_next(run);
        });
    }
}

impl Run {
    /// Without a server the rest is not asked for: it is kept for later.
    fn stop_if_away(&mut self, tag: &str) {
        if tag == NOT_REACHED {
            self.queue.clear();
        }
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
    /// Its program was started once ahead, while a version just installed shows that it runs.
    warmed: bool,
    heard: Option<mpsc::Receiver<Status>>,
    /// None until something was said of it.
    pub status: Option<Status>,
    /// Which of the saved servers it is.
    environment_id: Option<String>,
    /// Said by a scene or a test, where no server is started.
    shown_as_own: bool,
}

/// Why the server on this computer does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    pub reason: String,
    pub lines: Vec<String>,
}

impl Here {
    /// What was heard of a server that was stopped is no longer so.
    pub(crate) fn forget(&mut self) {
        self.heard = None;
        self.status = None;
    }

    pub(crate) fn environment_id(&self) -> Option<&str> {
        self.environment_id.as_deref()
    }

    /// Whether it is looked after.
    #[must_use]
    pub fn looked_after(&self) -> bool {
        self.supervisor.is_some()
    }

    /// Whether this server is one on this computer that is stopped when the app quits.
    pub(crate) fn ends_with_the_app(&self, environment_id: &str) -> bool {
        let ends = self
            .supervisor
            .as_ref()
            .is_some_and(Supervisor::ends_with_it);
        (ends || self.shown_as_own) && self.environment_id.as_deref() == Some(environment_id)
    }

    /// See [`Supervisor::publish`]. None where nothing looks after a server.
    pub(super) fn publish(&self, port: Option<u16>) -> Option<mpsc::Receiver<std::io::Result<()>>> {
        { self.supervisor.as_ref() }.map(|supervisor| supervisor.publish(port))
    }

    /// See [`Supervisor::every_scope`].
    pub(super) fn ask_every_scope(&self, session_id: &str) {
        if let Some(supervisor) = &self.supervisor {
            supervisor.every_scope(session_id);
        }
    }

    /// See [`Supervisor::goes_by`]. Said only where it is news: an order interrupts what the
    /// supervisor is at.
    pub(super) fn goes_by(&self, marker: &Marker, session_id: &str, extent: Extent, by_key: bool) {
        let mut now = marker.clone();
        now.went_by(session_id, extent, by_key);
        if let Some(supervisor) = self.supervisor.as_ref().filter(|_| now != *marker) {
            supervisor.goes_by(session_id, extent, by_key);
        }
    }

    /// See [`Supervisor::ended`].
    pub(super) fn session_ended(&self, session_id: &str) {
        if let Some(supervisor) = &self.supervisor {
            supervisor.ended(session_id);
        }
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
            Some(welcome)
                if !welcome.importing
                    && welcome.place == Place::Agents
                    && welcome.listing.result.is_none() => {}
            _ => return,
        }
        if main.import_picked(now) {
            self.keep_import();
        } else {
            self.finish_welcome(Run::default(), true);
        }
    }

    /// Something else than "Start" was chosen in the welcome: it does not come again by itself.
    pub(super) fn end_welcome(&mut self) {
        if !self.leave_welcome() && self.close_later_page().is_none() {
            self.finish_welcome(Run::default(), false);
        }
    }

    /// The box of one folder of the welcome.
    pub fn welcome_pick(&mut self, path: &str, now: Millis) {
        if let Some(main) = self.main_mut() {
            main.welcome_pick(path, now);
        }
        self.keep_import();
    }

    /// The box over the welcome's list, "Select all" and "Select none".
    pub fn welcome_pick_all(&mut self, which: Pick, now: Millis) {
        if let Some(main) = self.main_mut() {
            main.welcome_pick_all(which, now);
        }
        self.keep_import();
    }

    /// Settings, Projects, "Import projects and their threads": the welcome at its projects.
    pub fn import_projects(&mut self) {
        let kept = self.kept_import();
        let Some(main) = self.main_mut() else {
            return;
        };
        main.close_settings();
        // One that is still there, behind the settings, is come back to.
        if main.first_run.welcome.is_none() {
            main.first_run.decided = true;
            main.first_run.welcome = Some(Welcome {
                review: true,
                all: true,
                ..Welcome::with(kept)
            });
            main.welcome_opened();
        }
        self.tell_menu_bar();
    }

    /// Settings, About, "Welcome page": the welcome again, from its agents.
    pub fn open_welcome(&mut self) {
        let kept = self.kept_import();
        let Some(main) = self.main_mut() else {
            return;
        };
        main.close_settings();
        // One that is still there, behind the settings, is come back to.
        if main.first_run.welcome.is_none() {
            main.first_run.decided = true;
            main.first_run.welcome = Some(Welcome {
                reopened: true,
                ..Welcome::with(kept)
            });
            main.welcome_opened();
        }
        self.tell_menu_bar();
    }

    /// "Back" and Escape of a welcome that was opened from the settings. True when it was left.
    pub(crate) fn leave_welcome(&mut self) -> bool {
        let Some(main) = self.main_mut() else {
            return false;
        };
        let welcome = main.first_run.welcome.as_ref();
        if !welcome.is_some_and(|one| (one.review || one.reopened) && !one.importing) {
            return false;
        }
        main.first_run.welcome = None;
        main.drop_adding();
        self.tell_menu_bar();
        true
    }

    /// The shown server, if it can be this computer's: what an import leaves is kept for it alone.
    pub(super) fn this_server(&self) -> Option<String> {
        let shown = self.machines.current.clone()?;
        let elsewhere = (self.machines.known.iter())
            .any(|one| one.environment_id == shown && !first_run::loopback(&one.origin));
        (!elsewhere).then_some(shown)
    }

    fn kept_import(&self) -> Option<welcome::Kept> {
        let server = self.this_server()?;
        welcome::kept(&self.store).filter(|kept| kept.server == server)
    }

    /// Writes down what is picked, and whether it is on its way.
    pub(super) fn keep_import(&mut self) {
        let Some(server) = self.this_server() else {
            return;
        };
        let welcome = self.main().and_then(|main| main.first_run.welcome.as_ref());
        let Some(welcome) = welcome else {
            return;
        };
        let kept = welcome::Kept {
            server,
            selection: welcome.picks.clone(),
            started: welcome.started,
            sessions: welcome.listing.to_keep(welcome.started),
        };
        if let Err(error) = welcome::keep(&self.store, &kept)
            && let Some(main) = self.main_mut()
        {
            let words = "What you picked was not kept";
            main.notify(Notice::error(words).text(error.to_string()));
        }
    }

    /// After what the server said: shows the welcome where it is due, ends it where its import
    /// is through, and opens the project it ends in.
    pub(crate) fn tend_welcome(&mut self) -> bool {
        let mut changed = self.decide_welcome() | self.tend_sessions();
        let Some(main) = self.main_mut() else {
            return changed;
        };
        main.welcome_watch_installs();
        main.welcome_next_setup();
        if let Some(run) = main
            .first_run
            .welcome
            .as_mut()
            .and_then(|one| one.ended.take())
        {
            self.finish_welcome(run, true);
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

    /// Once for the server on this computer: a server that has nothing yet gets the welcome, and
    /// so does one whose import did not get through.
    fn decide_welcome(&mut self) -> bool {
        let ours = self.here.looked_after() && self.shows_this_computer();
        let Some(main) = self.main() else {
            return false;
        };
        let shell = &main.view.shell;
        let known = matches!(main.view.connection, Connection::Connected { .. })
            && shell.loaded
            && !shell.copied
            && !main.server_config().value()["providers"].is_null();
        if main.first_run.decided || !known || !ours && main.first_run.none_cut_short {
            return false;
        }
        let gone_through = welcome::welcomed(&self.store);
        let kept = self.kept_import();
        // What was on its way is offered again, also by an app that does not start this server. The
        // pages after it wait for that: somebody went back from one of them.
        let page = self.kept_page().is_some();
        let cut_short = (!gone_through || page) && kept.as_ref().is_some_and(|one| one.started);
        let resumes = page && !cut_short;
        if !ours && !cut_short && !resumes {
            if let Some(main) = self.main_mut() {
                main.first_run.none_cut_short = true;
            }
            return false;
        }
        let Some(main) = self.main() else {
            return false;
        };
        let shell = &main.view.shell;
        let fresh = shell.projects.is_empty() && shell.threads.is_empty();
        let show = fresh && !gone_through || cut_short || resumes;
        if let Some(main) = self.main_mut() {
            main.first_run.decided = true;
            main.first_run.welcome = show.then(|| Welcome::with(kept));
            if show {
                main.welcome_opened();
            }
        }
        if resumes {
            self.welcome_resumes();
        }
        if !fresh && !gone_through && !cut_short {
            self.keep_welcomed();
        }
        if show {
            self.tell_menu_bar();
        }
        show
    }

    pub(super) fn keep_welcomed(&mut self) {
        if let Err(error) = welcome::set_welcomed(&self.store)
            && let Some(main) = self.main_mut()
        {
            let words = "The welcome will be shown again";
            main.notify(Notice::error(words).text(error.to_string()));
        }
    }

    /// Leaves the agents and projects: for good, unless something picked did not come. `goes_on`:
    /// to the next page first, where there is one.
    fn finish_welcome(&mut self, run: Run, goes_on: bool) {
        let Some(main) = self.main() else {
            return;
        };
        let Some(welcome) = &main.first_run.welcome else {
            return;
        };
        let failed = run.answered < run.outcome.asked;
        // "Start" before the search was back: what was to be imported is not even listed.
        let unseen = welcome.started && !welcome.scan.there();
        // One that was cut short is offered again, also when something else was chosen now.
        let left = failed || unseen || welcome.started && !goes_on;
        // The picks of a list that was hidden are for when it is opened again.
        let picked = welcome.picks.is_some() || welcome.listing.picked_from();
        // Nor was a list seen whose search is not back.
        let put_by = picked && (!main.projects_open() || !welcome.scan.there());
        let here = self.this_server().is_some();
        if here && left {
            self.keep_import();
        } else if here {
            self.keep_welcomed();
            if put_by {
                if let Some(welcome) = self
                    .main_mut()
                    .and_then(|main| main.first_run.welcome.as_mut())
                {
                    welcome.started = false;
                }
                self.keep_import();
            } else {
                welcome::forget_kept(&self.store);
            }
        }
        let land = run.with_history.or(run.complete);
        // The pages after it are for when everything before them is through. What was picked in a
        // list that is hidden for want of an agent does not wait for that: it stays in the settings.
        let stays = goes_on && !left && self.welcome_goes_on(land.clone());
        let Some(main) = self.main_mut() else {
            return;
        };
        if !stays {
            main.first_run.welcome = None;
            main.first_run.land = land;
            main.drop_adding();
        }
        if let Some(warning) = run.outcome.warning() {
            // Until it is closed, as there ("Some history was not imported").
            let notice = Notice::error(warning).stays();
            main.notify(if failed {
                notice.text("Settings, Projects has \"Import projects and their threads\".")
            } else {
                notice
            });
        } else if run.outcome.imported > 0 {
            let count = run.outcome.imported;
            let threads = if count == 1 { "thread" } else { "threads" };
            main.notify(Notice::success(format!("Imported {count} {threads}")));
        }
        self.tell_menu_bar();
    }

    /// As if the app had started the server that is shown, for scenes and tests.
    pub fn show_as_own(&mut self) {
        self.here.environment_id = Some(self.shown_server().to_owned());
        self.here.shown_as_own = true;
    }

    /// Looks after the server on this computer from now on, if it is the app's to do.
    pub fn look_after(&mut self, local: Local) {
        self.here.config = Some(local);
        self.start_here();
    }

    /// Which of the saved servers is the one on this computer, as the last start knew it.
    pub(super) fn name_here(&mut self) {
        self.here.environment_id = Marker::read(&self.store).environment_id;
    }

    pub(crate) fn start_here(&mut self) {
        let off = self.store.local_off();
        if off || self.here.looked_after() || !first_run::wanted(&self.store) {
            return;
        }
        let Some(config) = self.here.config.clone() else {
            return;
        };
        // A version that was just installed may go back: until it runs, no server of it touches data.
        if self.updater.proving() {
            if !std::mem::replace(&mut self.here.warmed, true) {
                config.warm();
            }
            return;
        }
        self.name_here();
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

    /// The server the app started ends, and is waited for.
    pub(crate) fn stop_here(&mut self) {
        self.here.supervisor = None;
    }

    /// The app closes: the server it started ends with it.
    pub(super) fn leave_here(&mut self) {
        if let Some(supervisor) = self.here.supervisor.take() {
            self.last_work.add(move || drop(supervisor));
        }
    }

    pub(super) fn ask_to_replace(&mut self, was: String, session: Session) {
        if matches!(self.screen, Screen::Main(_)) {
            self.add_machine();
        }
        let asked = self.time();
        if let Screen::Pairing(pairing) = &mut self.screen {
            pairing.phase = Phase::Replace {
                was,
                session: Box::new(session),
                asked,
            };
        }
    }

    /// This computer's server, the web app's primary environment: the one the app looks after,
    /// else one that is on this computer all the same.
    pub(super) fn this_computer(&self) -> Option<&str> {
        let here = self.here.environment_id();
        let mut local = (self.machines.known.iter())
            .filter(|one| first_run::loopback(&one.origin))
            .map(|one| one.environment_id.as_str());
        let first = local.clone().next();
        local.find(|one| Some(*one) == here).or(first)
    }

    /// Whether the shown server is the one on this computer, and not one elsewhere with its id.
    fn shows_this_computer(&self) -> bool {
        let shown = self.machines.current.as_deref();
        shown.is_some_and(|id| self.is_this_computer(id))
    }

    /// Whether this saved server is the one on this computer.
    pub(crate) fn is_this_computer(&self, environment_id: &str) -> bool {
        let mut known = self.machines.known.iter();
        self.here.environment_id.as_deref() == Some(environment_id)
            && known
                .find(|one| one.environment_id == environment_id)
                .is_none_or(|one| first_run::loopback(&one.origin))
    }

    /// The same before the server on this computer has said who it is: by what it wrote down there. Not where the app does not
    /// look after that server, and so never comes to know its folder.
    pub(super) fn is_state_here(&self, environment_id: &str, origin: &str) -> bool {
        let state = { self.here.config.as_ref() }.map(|local| local.base_dir.join("userdata"));
        first_run::loopback(origin)
            && !self.store.local_off()
            && first_run::wanted(&self.store)
            && state.is_some_and(|state| is_here(&state, environment_id))
    }

    /// Has the servers on the window know which of them is this computer's.
    pub(super) fn note_servers_here(&mut self) {
        let Some(id) = self.here.environment_id.clone() else {
            return;
        };
        let is = self.is_this_computer(&id);
        let state = { self.here.config.as_ref() }.map(|local| local.base_dir.join("userdata"));
        for main in self.each_on_window_mut() {
            let is = is && main.quotes.environment == id;
            main.note_server_here(state.clone().filter(|_| is));
        }
    }

    /// The person removed a server from this device.
    pub(crate) fn removed_here(&self, environment_id: &str) {
        if let Some(supervisor) = &self.here.supervisor {
            supervisor.removed(environment_id);
        }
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
                self.here.environment_id = Some(environment_id.clone());
                match session {
                    Some(session) if self.goes_over_to(&session) => {}
                    Some(session) => self.signed_in_here(session),
                    // Switched off while it was not known to be this computer's, which cannot be.
                    None if self.is_this_computer(&environment_id)
                        && self.machines.off.contains(&environment_id) =>
                    {
                        self.connect_next(vec![environment_id], None);
                    }
                    None if self.is_this_computer(&environment_id) => {
                        self.connect_now(&environment_id);
                    }
                    None => {}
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

    /// A sign-in to the server on this computer was made. It takes nothing from the person:
    /// a screen of that server goes over to the new one as when it is paired again by hand, and
    /// a pairing screen they are at stays.
    fn signed_in_here(&mut self, session: Session) {
        let id = session.environment_id.clone();
        // A server elsewhere with the same id: a data folder was copied. Asked, as by hand.
        let was = self.gives_way(&session, None);
        // One over the account is reached without it from here on.
        if let Some(was) = was.filter(|was| !first_run::loopback(was) && !over_connect(was)) {
            self.ask_to_replace(was, session);
            return;
        }
        self.is_on_again(&id);
        let chosen = self.current_soon();
        let shown = self.machines.current.as_ref() == Some(&id);
        let takes = match &self.screen {
            // The last one shown may still be opening, while the system asks for its token.
            // Else only a screen with nothing of the person's on it, and nowhere to go back to.
            Screen::Pairing(pairing) => {
                let opening = chosen.as_ref() == Some(&id)
                    && matches!(pairing.phase, Phase::Opening | Phase::Starting(_));
                let busy = matches!(pairing.phase, Phase::Asking | Phase::Replace { .. });
                opening || (pairing.link.text.is_empty() && !busy && !self.can_go_back())
            }
            Screen::Main(_) => shown,
        };
        if takes {
            // What is on the screen is put aside first: that is what goes over to the new one.
            if shown {
                self.park();
            }
            self.take_session(session);
            return;
        }
        // Another server is shown, or is being paired: this one is kept without taking its place.
        let was = chosen.filter(|chosen| self.machines.current.is_none() && *chosen != id);
        self.take_session_aside(session.clone());
        // One that had no screen is followed as the others are.
        self.connect_aside(session);
        self.read_machines();
        if let Some(was) = was {
            self.keep_change(
                Change::Choose(was.clone()),
                None,
                move |store| store.choose(&was).map(drop),
                |app, _: std::io::Result<()>, _| app.read_machines(),
            );
        }
    }

    /// This server can be reached from now on: its screen, shown or not, does not wait until it
    /// tries again by itself. One that is reached over another way than its own looks at that one.
    pub(super) fn connect_now(&mut self, server: &str) {
        if let Some(main) = self.server_mut(server)
            && (!matches!(main.view.connection, Connection::Connected { .. })
                || main.is_on_another_way())
        {
            main.act(Action::Reach);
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
        if let Some(shown) = self.machines.current.clone() {
            self.begin_own_ways(&shown);
            // What the client tries is the door on this computer, which leads nowhere without SSH.
            self.ssh_retry(&shown);
        }
    }

    /// "Reconnect" on the row of a machine that turned the app away: it is not tried again by
    /// itself.
    pub(crate) fn reconnect_machine(&mut self, id: &str) {
        if self.is_front_machine(id) {
            self.retry_connection();
        } else if let Some(main) = self.server_mut(id) {
            main.act(Action::RetryNow);
            self.begin_own_ways(id);
            self.ssh_retry(id);
        }
    }

    /// The banner's "Pair again": for this computer the app does it itself.
    pub fn pair_again(&mut self, tx: &mut rune::Tx) {
        match &self.here.supervisor {
            Some(supervisor) if self.shows_this_computer() => supervisor.pair_again(),
            _ => {
                let shown = self.machines.current.clone();
                self.add_machine();
                if let Some(shown) = shown {
                    self.ssh_pair_anew(&shown, tx);
                }
            }
        }
    }

    /// "Pair again" of one server's row. For this computer the app does it itself.
    pub fn pair_machine_again(&mut self, environment_id: &str, tx: &mut rune::Tx) {
        self.pair_way_again(environment_id, None, tx);
    }

    /// The same for the way that is saved at this address: it alone gets the new token.
    pub fn pair_way_again(&mut self, environment_id: &str, way: Option<&str>, tx: &mut rune::Tx) {
        if let Some(supervisor) = &self.here.supervisor
            && self.is_this_computer(environment_id)
        {
            return supervisor.pair_again();
        }
        let mut known = self.machines.known.iter();
        let first = known
            .find(|one| one.environment_id == environment_id)
            .map(|one| one.origin.as_str());
        // The address of a tunnel or of the account is of no use for another pairing.
        let origin = { way.or(first) }
            .filter(|way| !over_ssh(way) && !over_connect(way))
            .map(|way| way.trim_end_matches('/').to_owned());
        let meant = { way.or(first) }.map(|way| (environment_id.to_owned(), way.to_owned()));
        let again = ByHand::Machine(environment_id.to_owned(), way.map(str::to_owned));
        if self
            .main_mut()
            .is_some_and(|main| main.ask_before_pairing(again))
        {
            return;
        }
        self.add_environment(origin.as_deref());
        if let Screen::Pairing(pairing) = &mut self.screen {
            pairing.again = meant;
        }
        if origin.is_none() {
            self.ssh_pair_anew(environment_id, tx);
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

#[cfg(test)]
mod review {
    //! Review of c3e50d297.
    use talia_native_client::{Event, NOT_CONNECTED, Refusal};

    use crate::app::{Pairing, Server};

    use rune::{TextEdit, Tx};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use talia_native_client::ssh::{Saved, Target};
    use talia_native_client::{Store, Vault};

    use super::super::keeping::hold;
    use super::*;

    fn session(port: u16) -> Session {
        Session {
            origin: format!("http://127.0.0.1:{port}"),
            environment_id: "here".into(),
            label: "This computer".into(),
            token: "made up".into(),
        }
    }

    /// The comment that is left after this computer is signed in to again.
    fn comment_after(port: u16, by_hand: bool) -> String {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        app.take_session(session(1));
        let main = app.main_mut().expect("a server is shown");
        main.write_comment("issue");
        main.issues.comment = TextEdit::new("half a comment");
        if by_hand {
            // As the pairing screen does it: the shown screen is put aside first.
            app.add_machine();
            app.take_session(session(port));
        } else {
            app.signed_in_here(session(port));
        }
        let main = app.main_mut().expect("a server is shown");
        main.write_comment("issue");
        main.issues.comment.text.to_string()
    }

    #[test]
    fn review_what_was_typed_stays_when_paired_by_hand() {
        assert_eq!(comment_after(1, true), "half a comment");
    }

    #[test]
    fn review_what_was_typed_stays_after_pair_again() {
        assert_eq!(comment_after(1, false), "half a comment");
    }

    #[test]
    fn review_what_was_typed_stays_when_the_port_moved() {
        assert_eq!(comment_after(2, false), "half a comment");
    }

    fn elsewhere(id: &str, origin: &str) -> Session {
        Session {
            origin: origin.into(),
            environment_id: id.into(),
            label: "Elsewhere".into(),
            token: "of the one elsewhere".into(),
        }
    }

    /// Another server is shown while this computer's comes back at another port.
    #[test]
    fn review_what_was_typed_stays_where_it_was_put_aside() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        app.take_session(session(1));
        let main = app.main_mut().expect("a server is shown");
        main.write_comment("issue");
        main.issues.comment = TextEdit::new("half a comment");
        app.hear_all_kept();
        app.add_machine();
        app.take_session(elsewhere("elsewhere", "https://box.example"));
        app.hear_all_kept();
        app.signed_in_here(session(2));
        app.hear_all_kept();
        assert_eq!(app.machines.current.as_deref(), Some("elsewhere"));
        app.add_machine();
        let here = app.store.open("here").expect("kept").expect("its token");
        assert_eq!(here.origin, "http://127.0.0.1:2");
        app.show_machine(here, None);
        let main = app.main_mut().expect("a server is shown");
        main.write_comment("issue");
        assert_eq!(&*main.issues.comment.text, "half a comment");
    }

    /// A data folder that was copied to another computer has the same id there. By hand the app
    /// asks before one takes the other's place (`Phase::Replace`).
    #[test]
    fn review_a_server_elsewhere_with_this_id_is_not_written_over_unasked() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        app.take_session(elsewhere("here", "https://box.example"));
        app.hear_all_kept();
        app.signed_in_here(session(1));
        app.hear_all_kept();
        let kept = app.store.open("here").expect("kept").expect("its token");
        assert_eq!(kept.origin, "https://box.example");
    }

    /// Control: what is shown stays the current one, and no token goes to another's place.
    #[test]
    fn review_the_shown_server_stays_and_both_tokens_are_kept() {
        for paired_screen in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let mut app = App::new(Store::in_home(home.path()), || 0);
            app.take_session(elsewhere("elsewhere", "https://box.example"));
            app.hear_all_kept();
            if paired_screen {
                app.add_machine();
            }
            app.signed_in_here(session(1));
            app.hear_all_kept();
            let token = |id: &str| app.store.open(id).expect("kept").expect("a token").token;
            assert_eq!(token("elsewhere"), "of the one elsewhere".into());
            assert_eq!(token("here"), "made up".into());
            let current = app.store.load().expect("one is current").environment_id;
            assert_eq!(current, "elsewhere", "pairing screen: {paired_screen}");
        }
    }

    fn question(app: &App) -> Option<&str> {
        match &app.screen {
            Screen::Pairing(pairing) => match &pairing.phase {
                Phase::Replace { was, .. } => Some(was),
                _ => None,
            },
            Screen::Main(_) => None,
        }
    }

    /// Another running app holds the lock, so that the first is not in the file as the others come.
    #[test]
    fn sign_ins_close_together_are_both_kept_and_the_shown_server_is_the_next_starts() {
        for paired_screen in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let store = Store::new(home.path());
            let mut app = App::new(store.clone(), || 0);
            let held = hold(&store);
            app.take_session(elsewhere("elsewhere", "https://box.example"));
            if paired_screen {
                app.add_machine();
            }
            app.signed_in_here(session(1));
            if !paired_screen {
                app.add_machine();
            }
            app.signed_in_here(session(2));
            assert!(store.machines().is_empty());
            // The page that the person is on stays, and Back leads where they came from.
            assert!(matches!(app.screen, Screen::Pairing(_)) && app.can_go_back());
            app.leave_pairing(&mut Tx::default());
            assert_eq!(app.machines.current.as_deref(), Some("elsewhere"));
            drop(held);
            app.hear_all_kept();
            let opened = |id: &str| store.open(id).expect("kept").expect("a token");
            assert_eq!(opened("elsewhere").token, "of the one elsewhere".into());
            assert_eq!(opened("here").token, "made up".into());
            assert_eq!(opened("here").origin, "http://127.0.0.1:2");
            assert_eq!(store.machines().len(), 2);
            let current = store.load().expect("one is current").environment_id;
            assert_eq!(current, "elsewhere", "pairing screen: {paired_screen}");
        }
    }

    #[test]
    fn a_server_that_is_not_in_the_file_yet_is_not_replaced_unasked() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut app = App::new(store.clone(), || 0);
        let held = hold(&store);
        app.take_session(elsewhere("here", "https://box.example"));
        let here = session(1);
        assert_eq!(
            app.gives_way(&here, None).as_deref(),
            Some("https://box.example")
        );
        app.signed_in_here(here);
        assert_eq!(question(&app), Some("https://box.example"));
        drop(held);
        app.hear_all_kept();
        assert_eq!(question(&app), Some("https://box.example"));
        let kept = store.open("here").expect("kept").expect("its token");
        assert_eq!(kept.origin, "https://box.example");
        assert_eq!(kept.token, "of the one elsewhere".into());
        assert_eq!(store.machines().len(), 1);
    }

    /// A Keychain that says no until it is opened.
    #[derive(Debug, Default)]
    struct Keychain {
        open: AtomicBool,
        entries: Mutex<HashMap<String, String>>,
        /// It gives nothing up.
        keeps: AtomicBool,
        /// Why it says no, where that is not "locked".
        why: Mutex<Option<&'static str>>,
        /// This file goes to the other place once the Keychain has given something up.
        moves: Mutex<Option<[std::path::PathBuf; 2]>>,
    }

    impl Vault for Keychain {
        fn get(&self, account: &str) -> std::io::Result<Option<String>> {
            Ok(self.entries.lock().unwrap().get(account).cloned())
        }

        fn set(&self, account: &str, token: &str) -> std::io::Result<()> {
            if !self.open.load(Ordering::SeqCst) {
                let why = self.why.lock().unwrap().unwrap_or("locked");
                return Err(std::io::Error::other(why));
            }
            let mut entries = self.entries.lock().unwrap();
            entries.insert(account.to_owned(), token.to_owned());
            Ok(())
        }

        fn delete(&self, account: &str) -> std::io::Result<bool> {
            if self.keeps.load(Ordering::SeqCst) {
                return Err(std::io::Error::other("locked"));
            }
            if let Some([from, to]) = self.moves.lock().unwrap().take() {
                std::fs::rename(&from, to).unwrap();
                std::fs::create_dir(from).unwrap();
            }
            Ok(self.entries.lock().unwrap().remove(account).is_some())
        }
    }

    #[test]
    fn sign_ins_that_could_not_be_saved_are_all_held_and_none_is_replaced_unasked() {
        let home = tempfile::tempdir().unwrap();
        let keychain = Arc::new(Keychain::default());
        let store = Store::new(home.path()).kept_in(keychain.clone());
        let mut app = App::new(store.clone(), || 0);
        app.take_session(elsewhere("elsewhere", "https://box.example"));
        app.signed_in_here(session(1));
        app.hear_all_kept();
        assert!(store.machines().is_empty() && app.machines.known.len() == 2);
        // The same id at another address asks, and what waits goes on waiting.
        app.signed_in_here(elsewhere("elsewhere", "http://127.0.0.1:2"));
        assert_eq!(question(&app), Some("https://box.example"));
        keychain.open.store(true, Ordering::SeqCst);
        app.save_again();
        app.hear_all_kept();
        assert!(!app.machines.unsaved());
        let opened = |id: &str| store.open(id).expect("kept").expect("a token");
        assert_eq!(opened("elsewhere").token, "of the one elsewhere".into());
        assert_eq!(opened("elsewhere").origin, "https://box.example");
        assert_eq!(opened("here").token, "made up".into());
        assert_eq!((store.machines().len(), app.machines.known.len()), (2, 2));
    }

    /// What was asked later goes before what was asked earlier, also while none of it is written.
    #[test]
    fn a_pairing_behind_a_later_one_or_a_removal_is_no_question() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut app = App::new(store.clone(), || 0);
        let held = hold(&store);
        let [one, two] = ["https://one.example", "https://two.example"];
        app.take_session(elsewhere("elsewhere", one));
        app.take_session(elsewhere("elsewhere", two));
        let asks = |app: &App, origin| app.gives_way(&elsewhere("elsewhere", origin), None);
        assert_eq!(asks(&app, two), None);
        assert_eq!(asks(&app, one).as_deref(), Some(two));
        app.remove_machine("elsewhere", &mut Tx::default());
        assert_eq!(asks(&app, one), None);
        app.take_session(elsewhere("elsewhere", one));
        drop(held);
        app.hear_all_kept();
        let origins = { store.machines().into_iter() }.map(|one| one.origin);
        assert_eq!(origins.collect::<Vec<_>>(), [one]);
        assert!(app.main().is_some());
    }

    const ONE_TWO: [&str; 2] = ["https://one.example", "https://two.example"];

    /// A server with two ways in the store, and the app that knows it.
    fn two_ways(store: &Store, id: &str, [one, two]: [&str; 2]) -> App {
        store.save(&elsewhere(id, one)).unwrap();
        let more = store.add_way(&elsewhere(id, two));
        assert_eq!(more.unwrap(), talia_native_client::Added::Saved);
        App::new(store.clone(), || 0)
    }

    /// "Pair again" at a way, and the server answers at another address: what the question names, and
    /// the yes to it. Where there is nothing to ask, it is taken at once.
    fn paired_again(app: &mut App, id: &str, way: &str, origin: &str) -> Option<String> {
        paired_again_by(app, way, elsewhere(id, origin))
    }

    fn paired_again_by(app: &mut App, way: &str, session: Session) -> Option<String> {
        app.screen = Screen::Pairing(Box::default());
        if let Screen::Pairing(pairing) = &mut app.screen {
            pairing.again = Some((session.environment_id.clone(), way.to_owned()));
        }
        let Some(was) = app.gives_way_asked(&session) else {
            app.take_session(session);
            return None;
        };
        if let Screen::Pairing(pairing) = &mut app.screen {
            pairing.phase = Phase::Replace {
                was: was.clone(),
                session: Box::new(session),
                asked: -60_000,
            };
        }
        app.answer_replace(true);
        Some(was)
    }

    fn ways_of(store: &Store, id: &str) -> Vec<String> {
        let (_, mut ways) = store.machines_by_way();
        let mut ways = ways.remove(id).expect("it is saved");
        ways.sort();
        ways
    }

    fn ways(store: &Store) -> Vec<String> {
        ways_of(store, "elsewhere")
    }

    #[test]
    fn with_two_ways_the_one_that_was_meant_goes_and_the_other_is_no_question() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut app = two_ways(&store, "elsewhere", ONE_TWO);
        let held = hold(&store);
        let [one, two] = ["https://one.example", "https://two.example"];
        let [three, four] = ["https://three.example", "https://four.example"];
        for (way, origin) in [(two, three), (one, four)] {
            let was = paired_again(&mut app, "elsewhere", way, origin);
            assert_eq!(was.as_deref(), Some(way));
        }
        let asks = |origin| app.gives_way(&elsewhere("elsewhere", origin), None);
        assert!(asks(three).is_none() && asks(four).is_none());
        assert_eq!(ways(&store), [one, two]);
        drop(held);
        app.hear_all_kept();
        assert_eq!(ways(&store), [four, three]);
    }

    /// A Keychain that took the two ways and says no from then on.
    fn two_ways_and_locked(
        home: &std::path::Path,
        id: &str,
        ways: [&str; 2],
    ) -> (Arc<Keychain>, Store, App) {
        let keychain = Arc::new(Keychain::default());
        keychain.open.store(true, Ordering::SeqCst);
        let store = Store::new(home).kept_in(keychain.clone());
        let app = two_ways(&store, id, ways);
        keychain.open.store(false, Ordering::SeqCst);
        (keychain, store, app)
    }

    /// The code is used up, so the person pairs once more: no question is needed for that, and the
    /// other way keeps its place and its token.
    #[test]
    fn a_pairing_instead_of_one_that_was_not_saved_takes_the_place_that_one_had() {
        for heard in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let (keychain, store, mut app) = two_ways_and_locked(home.path(), "elsewhere", ONE_TWO);
            let [one, two] = ["https://one.example", "https://two.example"];
            let three = "https://three.example";
            // Not the one that the store would choose by itself.
            let by_itself = app.gives_way(&elsewhere("elsewhere", three), None);
            assert_eq!(by_itself.as_deref(), Some(two));
            let was = paired_again(&mut app, "elsewhere", one, three);
            assert_eq!(was.as_deref(), Some(one));
            if heard {
                app.hear_all_kept();
                assert!(app.machines.unsaved());
            }
            assert!(
                app.gives_way(&elsewhere("elsewhere", three), None)
                    .is_none()
            );
            app.take_session(elsewhere("elsewhere", three));
            app.hear_all_kept();
            keychain.open.store(true, Ordering::SeqCst);
            app.save_again();
            app.hear_all_kept();
            assert_eq!(ways(&store), [three, two], "heard: {heard}");
        }
    }

    #[test]
    fn a_server_chosen_behind_a_save_is_where_back_leads_and_the_next_starts() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut app = App::new(store.clone(), || 0);
        app.take_session(elsewhere("one", "https://one.example"));
        app.hear_all_kept();
        app.add_machine();
        app.take_session(elsewhere("two", "https://two.example"));
        app.hear_all_kept();
        // Neither the one that the file names nor the one that is saved last.
        let held = hold(&store);
        app.add_machine();
        app.take_session(elsewhere("three", "https://three.example"));
        let tx = &mut Tx::default();
        app.switch_machine("one", tx);
        app.add_machine();
        app.signed_in_here(session(1));
        app.leave_pairing(tx);
        assert_eq!(app.machines.current.as_deref(), Some("one"));
        drop(held);
        app.hear_all_kept();
        assert_eq!(store.machines().len(), 4);
        assert_eq!(store.load().expect("current").environment_id, "one");
    }

    #[test]
    fn save_again_brings_back_no_server_that_is_being_removed() {
        let home = tempfile::tempdir().unwrap();
        let keychain = Arc::new(Keychain::default());
        let store = Store::new(home.path()).kept_in(keychain.clone());
        let mut app = App::new(store.clone(), || 0);
        app.take_session(elsewhere("elsewhere", "https://box.example"));
        app.signed_in_here(session(1));
        app.hear_all_kept();
        assert_eq!(app.machines.known.len(), 2);
        keychain.open.store(true, Ordering::SeqCst);
        app.remove_machine("elsewhere", &mut Tx::default());
        app.save_again();
        app.hear_all_kept();
        let saved = { store.machines().into_iter() }.map(|one| one.environment_id);
        assert_eq!(saved.collect::<Vec<_>>(), ["here"]);
        let entries = keychain.entries.lock().unwrap();
        assert!(
            !entries
                .values()
                .any(|token| token == "of the one elsewhere")
        );
        assert!(!app.machines.unsaved());
    }

    #[test]
    fn of_two_sign_ins_to_a_server_that_were_not_saved_the_later_is_held() {
        let home = tempfile::tempdir().unwrap();
        let keychain = Arc::new(Keychain::default());
        let store = Store::new(home.path()).kept_in(keychain.clone());
        let mut app = App::new(store.clone(), || 0);
        for token in ["the earlier", "the later"] {
            app.save(Session {
                token: token.into(),
                ..session(1)
            });
        }
        app.hear_all_kept();
        keychain.open.store(true, Ordering::SeqCst);
        app.save_again();
        app.hear_all_kept();
        let kept = store.open("here").expect("kept").expect("its token");
        assert_eq!(kept.token, "the later".into());
        assert!(!app.machines.unsaved());
    }

    /// The Keychain is open, and "Save again" is pressed.
    fn saved_again(app: &mut App, keychain: &Keychain) {
        keychain.open.store(true, Ordering::SeqCst);
        app.save_again();
        app.hear_all_kept();
        assert!(!app.machines.unsaved());
    }

    /// The one that was not saved was for an address that the file has: it takes no place.
    #[test]
    fn after_a_way_was_paired_again_and_not_saved_the_one_that_the_question_names_goes() {
        let home = tempfile::tempdir().unwrap();
        let [one, two] = ONE_TWO;
        let three = "https://three.example";
        let (keychain, store, mut app) = two_ways_and_locked(home.path(), "elsewhere", ONE_TWO);
        assert_eq!(paired_again(&mut app, "elsewhere", one, one), None);
        app.hear_all_kept();
        assert!(app.machines.unsaved());
        let was = paired_again(&mut app, "elsewhere", one, three);
        assert_eq!(was.as_deref(), Some(one));
        app.hear_all_kept();
        saved_again(&mut app, &keychain);
        assert_eq!(ways(&store), [three, two]);
    }

    /// The way at this address was to come first, so nothing was asked, and nobody named another.
    #[test]
    fn a_pairing_behind_a_route_that_could_not_be_added_takes_no_other_ways_place() {
        let home = tempfile::tempdir().unwrap();
        let [one, two] = ONE_TWO;
        let keychain = Arc::new(Keychain::default());
        keychain.open.store(true, Ordering::SeqCst);
        let store = Store::new(home.path()).kept_in(keychain.clone());
        store.save(&elsewhere("elsewhere", two)).unwrap();
        let mut app = App::new(store.clone(), || 0);
        keychain.open.store(false, Ordering::SeqCst);
        app.take_way(elsewhere("elsewhere", one), None, (true, 0));
        // It was refused, and the app has not heard of it.
        app.store_is_through();
        keychain.open.store(true, Ordering::SeqCst);
        let session = elsewhere("elsewhere", one);
        assert_eq!(app.gives_way(&session, None), None);
        app.take_session(session);
        app.hear_all_kept();
        assert_eq!(ways(&store), [one, two]);
        assert_eq!(keychain.entries.lock().unwrap().len(), 2);
    }

    #[test]
    fn save_again_brings_back_no_way_that_was_removed() {
        for heard in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let [one, two] = ONE_TWO;
            let (keychain, store, mut app) = two_ways_and_locked(home.path(), "elsewhere", ONE_TWO);
            assert_eq!(paired_again(&mut app, "elsewhere", one, one), None);
            app.hear_all_kept();
            assert!(app.machines.unsaved());
            app.remove_way("elsewhere", one, &mut Tx::default());
            if heard {
                app.hear_all_kept();
            }
            assert!(!app.machines.unsaved(), "heard: {heard}");
            saved_again(&mut app, &keychain);
            assert_eq!(ways(&store), [two], "heard: {heard}");
            assert_eq!(keychain.entries.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn of_two_ways_that_were_not_saved_both_are_held() {
        for heard in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let [one, two] = ONE_TWO;
            let (keychain, store, mut app) = two_ways_and_locked(home.path(), "elsewhere", ONE_TWO);
            let [three, four] = ["https://three.example", "https://four.example"];
            for (way, origin) in [(one, three), (two, four)] {
                let was = paired_again(&mut app, "elsewhere", way, origin);
                assert_eq!(was.as_deref(), Some(way));
                if heard {
                    app.hear_all_kept();
                }
            }
            app.hear_all_kept();
            saved_again(&mut app, &keychain);
            assert_eq!(ways(&store), [four, three], "heard: {heard}");
            // Each with its token, and none of those that went.
            assert_eq!(keychain.entries.lock().unwrap().len(), 2);
        }
    }

    #[test]
    fn this_computers_sign_in_at_a_new_port_leaves_another_way_that_is_held() {
        let home = tempfile::tempdir().unwrap();
        let [_, two] = ONE_TWO;
        let three = "https://three.example";
        let here = session(1).origin;
        let (keychain, store, mut app) = two_ways_and_locked(home.path(), "here", [&here, two]);
        let was = paired_again(&mut app, "here", two, three);
        assert_eq!(was.as_deref(), Some(two));
        app.hear_all_kept();
        app.signed_in_here(session(2));
        assert_eq!(question(&app), None);
        app.hear_all_kept();
        saved_again(&mut app, &keychain);
        assert_eq!(ways_of(&store, "here"), ["http://127.0.0.1:2", three]);
    }

    /// The list still shows the way that was paired again, as it goes by the file.
    #[test]
    fn a_way_paired_again_once_more_names_the_one_that_has_its_place() {
        for heard in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let [lan, public] = ["http://192.168.1.5:3773", "https://one.example"];
            let [three, four] = ["https://three.example", "https://four.example"];
            let (keychain, store, mut app) =
                two_ways_and_locked(home.path(), "elsewhere", [lan, public]);
            let was = paired_again(&mut app, "elsewhere", public, three);
            assert_eq!(was.as_deref(), Some(public));
            if heard {
                app.hear_all_kept();
            }
            let was = paired_again(&mut app, "elsewhere", public, four);
            assert_eq!(was.as_deref(), Some(three), "heard: {heard}");
            app.hear_all_kept();
            // The first was never saved: what it was to replace goes for the second.
            saved_again(&mut app, &keychain);
            assert_eq!(ways(&store), [lan, four], "heard: {heard}");
        }
    }

    #[test]
    fn a_removal_that_fails_leaves_what_was_held() {
        let home = tempfile::tempdir().unwrap();
        let [one, two] = ONE_TWO;
        let (keychain, store, mut app) = two_ways_and_locked(home.path(), "elsewhere", ONE_TWO);
        let three = "https://three.example";
        paired_again(&mut app, "elsewhere", one, three);
        app.hear_all_kept();
        keychain.keeps.store(true, Ordering::SeqCst);
        app.remove_machine("elsewhere", &mut Tx::default());
        assert!(!app.machines.unsaved() && app.machines.unsaved_words().is_none());
        app.hear_all_kept();
        assert!(app.machines.unsaved() && app.machines.unsaved_words().is_some());
        keychain.keeps.store(false, Ordering::SeqCst);
        saved_again(&mut app, &keychain);
        assert_eq!(ways(&store), [three, two]);
    }

    #[test]
    fn a_way_that_is_being_added_or_taken_away_counts_already() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let [one, two] = ONE_TWO;
        let mut app = two_ways(&store, "elsewhere", ONE_TWO);
        let three = "https://three.example";
        let asks = |app: &App, origin| app.gives_way(&elsewhere("elsewhere", origin), None);
        assert_eq!(asks(&app, three).as_deref(), Some(two));
        let held = hold(&store);
        app.remove_way("elsewhere", two, &mut Tx::default());
        assert_eq!(asks(&app, three).as_deref(), Some(one));
        app.take_way(elsewhere("elsewhere", three), None, (true, 0));
        assert_eq!(asks(&app, three), None);
        assert_eq!(ways(&store), [one, two]);
        drop(held);
        app.hear_all_kept();
        assert_eq!(ways(&store), [one, three]);
    }

    #[test]
    fn the_pairing_page_names_every_server_that_was_not_saved() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path()).kept_in(Arc::new(Keychain::default()));
        let mut app = App::new(store, || 0);
        app.take_session(elsewhere("elsewhere", "https://box.example"));
        app.hear_all_kept();
        let one = "“Elsewhere” was not saved: ";
        assert!(app.machines.unsaved_words().expect("one").starts_with(one));
        app.signed_in_here(session(1));
        app.hear_all_kept();
        let words = app.machines.unsaved_words().expect("two");
        let both = "“Elsewhere” and “This computer” were not saved: ";
        assert!(words.starts_with(both), "{words}");
    }

    #[test]
    fn the_pairing_page_gives_each_server_its_own_reason() {
        let home = tempfile::tempdir().unwrap();
        let keychain = Arc::new(Keychain::default());
        let mut app = App::new(Store::new(home.path()).kept_in(keychain.clone()), || 0);
        let named = |name: &str, token: &str| Session {
            label: name.into(),
            token: token.into(),
            ..elsewhere(name, &format!("https://{name}.example"))
        };
        for (name, why) in [("one", "locked"), ("two", "full"), ("three", "locked")] {
            *keychain.why.lock().unwrap() = Some(why);
            app.save(named(name, "a secret"));
            app.hear_all_kept();
        }
        let words = app.machines.unsaved_words().expect("three");
        let (locked, full) = words.split_once("“two” was not saved: ").expect("its own");
        assert!(locked.starts_with("“one” and “three” were not saved: "));
        assert!(
            locked.contains("locked") && !locked.contains("full"),
            "{words}"
        );
        assert!(full.contains("full") && !full.contains("locked"), "{words}");
        let end = "Save them again, or you will have to pair them again.";
        assert!(full.ends_with(end), "{words}");
        assert!(!words.contains("secret"), "{words}");
    }

    const THREE: &str = "https://three.example";

    /// A sign-in at [`THREE`] that took the place of the second way could not be saved.
    fn held_at_three(home: &std::path::Path) -> (Arc<Keychain>, Store, App) {
        let (keychain, store, mut app) = two_ways_and_locked(home, "elsewhere", ONE_TWO);
        paired_again(&mut app, "elsewhere", ONE_TWO[1], THREE);
        app.hear_all_kept();
        assert!(app.machines.unsaved());
        (keychain, store, app)
    }

    fn newer(session: Session) -> Session {
        Session {
            token: "the newer".into(),
            ..session
        }
    }

    fn tokens(keychain: &Keychain) -> Vec<String> {
        let entries = keychain.entries.lock().unwrap();
        let mut tokens: Vec<_> = entries.values().cloned().collect();
        tokens.sort();
        tokens
    }

    #[test]
    fn save_again_does_not_put_an_older_sign_in_over_a_route_that_is_being_added() {
        let home = tempfile::tempdir().unwrap();
        let [one, two] = ONE_TWO;
        let (keychain, store, mut app) = held_at_three(home.path());
        keychain.open.store(true, Ordering::SeqCst);
        app.take_way(newer(elsewhere("elsewhere", THREE)), None, (true, 0));
        app.save_again();
        app.save_again();
        app.hear_all_kept();
        let old = "of the one elsewhere";
        assert_eq!(tokens(&keychain), [old, old, "the newer"]);
        assert_eq!(ways(&store), [one, THREE, two]);
        assert!(!app.machines.unsaved());
    }

    #[test]
    fn save_again_over_a_route_that_is_not_added_saves_what_was_held() {
        let home = tempfile::tempdir().unwrap();
        let (keychain, store, mut app) = held_at_three(home.path());
        app.take_way(newer(elsewhere("elsewhere", THREE)), None, (true, 0));
        app.store_is_through();
        keychain.open.store(true, Ordering::SeqCst);
        app.save_again();
        app.hear_all_kept();
        let old = "of the one elsewhere";
        assert_eq!(tokens(&keychain), [old, old]);
        assert_eq!(ways(&store), [ONE_TWO[0], THREE]);
        assert!(!app.machines.unsaved());
    }

    /// The second way gets a new pairing at [`THREE`] that is not saved, is removed, and is added again
    /// by another code: the yes to the question was about what was there before.
    #[test]
    fn save_again_takes_no_place_of_a_route_that_was_added_since() {
        for (heard, pressed_before) in [(true, false), (false, true), (false, false)] {
            let home = tempfile::tempdir().unwrap();
            let [one, two] = ONE_TWO;
            let (keychain, store, mut app) = held_at_three(home.path());
            app.remove_way("elsewhere", two, &mut Tx::default());
            app.hear_all_kept();
            assert_eq!(ways(&store), [one]);
            keychain.open.store(true, Ordering::SeqCst);
            app.take_way(newer(elsewhere("elsewhere", two)), None, (true, 0));
            if heard {
                app.hear_all_kept();
            }
            if pressed_before {
                app.save_again();
            }
            let case = format!("heard: {heard}, pressed before: {pressed_before}");
            // Neither is it named by a question, nor taken by yet another pairing at that address.
            let named = app.gives_way(&elsewhere("elsewhere", two), None);
            assert_eq!(named, None, "{case}");
            if !heard && !pressed_before {
                app.save(elsewhere("elsewhere", THREE));
            }
            app.hear_all_kept();
            saved_again(&mut app, &keychain);
            assert_eq!(ways(&store), [one, THREE, two], "{case}");
            assert!(
                tokens(&keychain).contains(&"the newer".to_owned()),
                "{case}"
            );
        }
    }

    /// The app closes before the store has answered: what it did decides, as nobody hears it.
    #[test]
    fn save_again_that_waits_is_not_lost_when_the_app_closes() {
        for added in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let [one, two] = ONE_TWO;
            let (keychain, store, mut app) = held_at_three(home.path());
            keychain.open.store(added, Ordering::SeqCst);
            app.take_way(newer(elsewhere("elsewhere", THREE)), None, (true, 0));
            app.store_is_through();
            keychain.open.store(true, Ordering::SeqCst);
            app.save_again();
            app.finish_keeping();
            // However long the machine takes for it: an app that closes waits two seconds.
            app.store_is_through();
            let old = "of the one elsewhere";
            if added {
                assert_eq!(ways(&store), [one, THREE, two]);
                assert_eq!(tokens(&keychain), [old, old, "the newer"]);
            } else {
                assert_eq!(ways(&store), [one, THREE]);
                assert_eq!(tokens(&keychain), [old, old]);
            }
        }
    }

    #[test]
    fn save_again_says_that_it_is_saving_while_it_waits() {
        let home = tempfile::tempdir().unwrap();
        let (_, _, mut app) = held_at_three(home.path());
        assert_eq!(app.machines.save_again_words(), ("Save again", false));
        app.take_way(newer(elsewhere("elsewhere", THREE)), None, (true, 0));
        assert_eq!(app.machines.save_again_words(), ("Save again", false));
        app.save_again();
        assert_eq!(app.machines.save_again_words(), ("Saving…", true));
        // Neither was saved.
        app.hear_all_kept();
        assert_eq!(app.machines.save_again_words(), ("Save again", false));
    }

    /// "Pair again" of the second way was answered at [`THREE`] and not saved. Then "Pair again" of
    /// the first is answered at the address of the second, whose new token is the newest there.
    fn paired_at_two_since(app: &mut App) {
        let [one, two] = ONE_TWO;
        let was = paired_again_by(app, one, newer(elsewhere("elsewhere", two)));
        assert_eq!(was.as_deref(), Some(one));
    }

    #[test]
    fn save_again_takes_no_place_of_a_way_that_was_paired_since() {
        for (heard, pressed_before) in [(true, false), (false, true), (false, false)] {
            let home = tempfile::tempdir().unwrap();
            let [_, two] = ONE_TWO;
            let (keychain, store, mut app) = held_at_three(home.path());
            keychain.open.store(true, Ordering::SeqCst);
            paired_at_two_since(&mut app);
            if heard {
                app.hear_all_kept();
            }
            if pressed_before {
                app.save_again();
                assert!(app.machines.save_again_words().1);
            }
            let case = format!("heard: {heard}, pressed before: {pressed_before}");
            let named = app.gives_way(&elsewhere("elsewhere", two), None);
            assert_eq!(named, None, "{case}");
            app.hear_all_kept();
            saved_again(&mut app, &keychain);
            let saved = ways(&store);
            let both = [THREE, two]
                .iter()
                .all(|way| saved.iter().any(|one| one == way));
            assert!(both, "{case}: {saved:?}");
            assert!(
                tokens(&keychain).contains(&"the newer".to_owned()),
                "{case}"
            );
        }
    }

    /// The newer one is held too: saving the older one is not to push it out.
    #[test]
    fn save_again_saves_a_way_that_was_paired_since_and_is_held_as_well() {
        for pressed_before in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let [_, two] = ONE_TWO;
            let (keychain, store, mut app) = held_at_three(home.path());
            paired_at_two_since(&mut app);
            app.store_is_through();
            keychain.open.store(true, Ordering::SeqCst);
            if pressed_before {
                app.save_again();
            }
            app.hear_all_kept();
            assert!(app.machines.unsaved());
            saved_again(&mut app, &keychain);
            let saved = ways(&store);
            let both = [THREE, two]
                .iter()
                .all(|way| saved.iter().any(|one| one == way));
            assert!(both, "pressed before: {pressed_before}: {saved:?}");
            let tokens = tokens(&keychain);
            assert!(tokens.contains(&"the newer".to_owned()), "{pressed_before}");
        }
    }

    /// The app closes while the way whose place the held one was to take gets a newer token.
    #[test]
    fn save_again_at_closing_takes_no_place_of_a_newer_way() {
        for is_paired in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let [_, two] = ONE_TWO;
            let (keychain, store, mut app) = held_at_three(home.path());
            keychain.open.store(true, Ordering::SeqCst);
            if is_paired {
                paired_at_two_since(&mut app);
            } else {
                app.remove_way("elsewhere", two, &mut Tx::default());
                app.hear_all_kept();
                app.take_way(newer(elsewhere("elsewhere", two)), None, (true, 0));
            }
            app.save_again();
            app.finish_keeping();
            app.store_is_through();
            let saved = ways(&store);
            let both = [THREE, two]
                .iter()
                .all(|way| saved.iter().any(|one| one == way));
            assert!(both, "paired: {is_paired}: {saved:?}");
            let tokens = tokens(&keychain);
            assert!(tokens.contains(&"the newer".to_owned()), "{is_paired}");
        }
    }

    /// Paired again and then once more, and only then is the first asked for by another pairing.
    #[test]
    fn a_way_that_was_paired_before_it_was_replaced_still_gives_its_place() {
        let home = tempfile::tempdir().unwrap();
        let [one, two] = ONE_TWO;
        let (keychain, store, mut app) = two_ways_and_locked(home.path(), "elsewhere", ONE_TWO);
        for (way, origin) in [(two, two), (two, THREE), (THREE, "https://four.example")] {
            paired_again(&mut app, "elsewhere", way, origin);
        }
        app.store_is_through();
        app.hear_all_kept();
        saved_again(&mut app, &keychain);
        assert_eq!(ways(&store), ["https://four.example", one]);
    }

    #[test]
    fn save_again_counts_no_more_for_a_way_that_was_gone_when_it_was_removed() {
        let home = tempfile::tempdir().unwrap();
        let (keychain, store, mut app) = held_at_three(home.path());
        app.take_way(newer(elsewhere("elsewhere", THREE)), None, (true, 0));
        app.save_again();
        app.remove_way("elsewhere", THREE, &mut Tx::default());
        app.store_is_through();
        keychain.open.store(true, Ordering::SeqCst);
        app.hear_all_kept();
        assert_eq!(ways(&store), ONE_TWO);
        assert!(app.machines.unsaved());
        assert_eq!(app.machines.save_again_words(), ("Save again", false));
    }

    #[test]
    fn save_again_counts_after_a_way_could_not_be_removed() {
        let home = tempfile::tempdir().unwrap();
        let [one, _] = ONE_TWO;
        let (keychain, store, mut app) = two_ways_and_locked(home.path(), "elsewhere", ONE_TWO);
        paired_again(&mut app, "elsewhere", one, one);
        app.hear_all_kept();
        assert!(app.machines.unsaved());
        // The store says that it has a way there, and the press waits for that.
        app.take_way(newer(elsewhere("elsewhere", one)), None, (true, 0));
        app.save_again();
        app.store_is_through();
        let file = home.path().join("sessions.json");
        let whole = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        app.remove_way("elsewhere", one, &mut Tx::default());
        app.store_is_through();
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, whole).unwrap();
        keychain.open.store(true, Ordering::SeqCst);
        app.hear_all_kept();
        assert!(!app.machines.unsaved());
        assert_eq!(ways(&store), ONE_TWO);
    }

    /// The route is in the store, whatever comes of the switch.
    #[test]
    fn a_route_is_added_also_where_the_server_cannot_be_switched_on() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut app = two_ways(&store, "elsewhere", ONE_TWO);
        store.save(&session(1)).unwrap();
        for id in ["elsewhere", "here"] {
            assert!(store.switch_off(id, true).unwrap());
        }
        std::fs::create_dir(home.path().join("switched-off.json.new")).unwrap();
        app.read_machines();
        app.take_way(elsewhere("elsewhere", THREE), None, (true, 0));
        app.hear_all_kept();
        let [one, two] = ONE_TWO;
        assert_eq!(ways(&store), [one, THREE, two]);
        let said = all_said(&app);
        assert!(said.contains("could not be switched on"), "{said}");
        assert!(!said.contains("was not added"), "{said}");
    }

    const SSH: [&str; 3] = [
        "http://one.ssh.invalid",
        "http://two.ssh.invalid",
        "http://three.ssh.invalid",
    ];

    /// The second route over SSH could not be saved in the place of the first, which was removed.
    fn held_over_ssh(home: &std::path::Path) -> (Arc<Keychain>, Store, App) {
        let ways = [ONE_TWO[0], SSH[0]];
        let (keychain, store, mut app) = two_ways_and_locked(home, "elsewhere", ways);
        let was = paired_again(&mut app, "elsewhere", SSH[0], SSH[1]);
        assert_eq!(was.as_deref(), Some(SSH[0]));
        app.hear_all_kept();
        // As what is added over SSH notes it, before the session is saved.
        Saved::change(&store, |all| {
            all.machines.insert("elsewhere".into(), target());
        })
        .unwrap();
        app.remove_way("elsewhere", SSH[0], &mut Tx::default());
        app.hear_all_kept();
        assert!(app.machines.unsaved());
        keychain.open.store(true, Ordering::SeqCst);
        (keychain, store, app)
    }

    #[test]
    fn save_again_gives_no_second_route_over_ssh() {
        for (heard, pressed_before) in [(true, false), (false, true), (false, false)] {
            let home = tempfile::tempdir().unwrap();
            let (keychain, store, mut app) = held_over_ssh(home.path());
            app.take_way(newer(elsewhere("elsewhere", SSH[2])), None, (true, 0));
            if heard {
                app.hear_all_kept();
                assert!(!app.machines.unsaved());
            }
            if pressed_before {
                app.save_again();
            }
            let case = format!("heard: {heard}, pressed before: {pressed_before}");
            // A question names the one that stays.
            let named = app.gives_way(&elsewhere("elsewhere", SSH[0]), None);
            assert_eq!(named.as_deref(), Some(SSH[2]), "{case}");
            app.hear_all_kept();
            saved_again(&mut app, &keychain);
            assert_eq!(ways(&store), [SSH[2], ONE_TWO[0]], "{case}");
            assert_eq!(tokens(&keychain), ["of the one elsewhere", "the newer"]);
        }
    }

    #[test]
    fn save_again_at_closing_gives_no_second_route_over_ssh() {
        let home = tempfile::tempdir().unwrap();
        let (_, store, mut app) = held_over_ssh(home.path());
        let newest = Target {
            alias: "harbor.invalid".into(),
            ..Target::default()
        };
        let added = newer(elsewhere("elsewhere", SSH[2]));
        app.take_way_to(added, Some(newest.clone()), None, (true, 0));
        app.save_again();
        app.finish_keeping();
        app.store_is_through();
        assert_eq!(ways(&store), [SSH[2], ONE_TWO[0]]);
        // The next start finds its way there.
        assert_eq!(noted(&store), Some(newest));
    }

    /// The route in the file goes, and the one that is held needs to know how the server is reached.
    #[test]
    fn how_a_server_is_reached_over_ssh_stays_for_a_route_that_is_held() {
        for paired in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let (keychain, store, mut app) = held_over_ssh(home.path());
            assert_eq!(noted(&store), Some(target()), "paired: {paired}");
            if paired {
                // At its own address, which takes the place of none.
                let was = paired_again(&mut app, "elsewhere", ONE_TWO[0], ONE_TWO[0]);
                assert_eq!(was, None);
                app.hear_all_kept();
            }
            saved_again(&mut app, &keychain);
            assert_eq!(ways(&store), [SSH[1], ONE_TWO[0]], "paired: {paired}");
            assert_eq!(noted(&store), Some(target()), "paired: {paired}");
        }
    }

    #[test]
    fn how_a_server_is_reached_over_ssh_goes_with_the_held_route_that_is_replaced() {
        let home = tempfile::tempdir().unwrap();
        let (_, store, mut app) = held_over_ssh(home.path());
        let was = paired_again(&mut app, "elsewhere", SSH[1], THREE);
        assert_eq!(was.as_deref(), Some(SSH[1]));
        app.hear_all_kept();
        assert_eq!(noted(&store), None);
    }

    /// A file from before can have two routes over SSH.
    #[test]
    fn of_two_routes_over_ssh_the_one_that_was_meant_goes() {
        for meant in [0, 1] {
            let home = tempfile::tempdir().unwrap();
            let store = Store::new(home.path());
            store.save(&elsewhere("elsewhere", SSH[0])).unwrap();
            let one_more = elsewhere("elsewhere", SSH[1]);
            store.save_for(&one_more, Some(SSH[1])).unwrap();
            assert_eq!(ways(&store), [SSH[0], SSH[1]]);
            let mut app = App::new(store.clone(), || 0);
            let was = paired_again(&mut app, "elsewhere", SSH[meant], SSH[2]);
            assert_eq!(was.as_deref(), Some(SSH[meant]));
            app.hear_all_kept();
            let mut left = [SSH[1 - meant], SSH[2]];
            left.sort_unstable();
            assert_eq!(ways(&store), left);
        }
    }

    /// Another running app adds a route over SSH while the question stands.
    #[test]
    fn a_route_over_ssh_that_came_after_the_question_goes_and_the_one_it_named_stays() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let [one, _] = ONE_TWO;
        store.save(&elsewhere("elsewhere", one)).unwrap();
        let mut app = App::new(store.clone(), || 0);
        let session = elsewhere("elsewhere", SSH[1]);
        assert_eq!(app.gives_way(&session, None).as_deref(), Some(one));
        let phase = Phase::Replace {
            was: one.to_owned(),
            session: Box::new(session),
            asked: -60_000,
        };
        app.screen = Screen::Pairing(Box::new(Pairing {
            phase,
            ..Pairing::default()
        }));
        let more = store.add_way(&elsewhere("elsewhere", SSH[0]));
        assert_eq!(more.unwrap(), talia_native_client::Added::Saved);
        app.answer_replace(true);
        app.hear_all_kept();
        assert_eq!(ways(&store), [SSH[1], one]);
        // Nobody named the one that went, so that is said.
        let said = all_said(&app);
        assert!(said.contains("keeps one route over SSH"), "{said}");
        assert!(said.contains(&format!("{one} stays")), "{said}");
    }

    #[test]
    fn the_question_names_where_both_routes_over_ssh_lead_and_what_stays() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let [old, new] = ["harbor", "workshop"].map(|alias| Target {
            alias: alias.into(),
            username: Some("keeper".into()),
            ..Target::default()
        });
        let [one, _] = ONE_TWO;
        let (was, now) = (old.saved_origin(), new.saved_origin());
        for (pressed, is_noted) in [(one, true), (&*was, true), (one, false)] {
            let mut app = App::new(store.clone(), || 0);
            Saved::change(&store, |all| {
                all.machines.clear();
                let noted = if is_noted { &old } else { &new };
                all.machines.insert("elsewhere".into(), noted.clone());
            })
            .unwrap();
            app.screen = Screen::Pairing(Box::default());
            if let Screen::Pairing(pairing) = &mut app.screen {
                pairing.again = Some(("elsewhere".into(), pressed.to_owned()));
            }
            app.ssh_asks(&new, was.clone(), elsewhere("elsewhere", &now));
            let Screen::Pairing(pairing) = &app.screen else {
                panic!("the question");
            };
            let (words, _, yes) = crate::pairing::replace_words(pairing, &was, &now);
            assert_eq!(yes, "Replace SSH");
            let names = ["keeper@harbor", "keeper@workshop"].map(|name| words.contains(name));
            assert_eq!(names, [is_noted; 2], "{words}");
            let stays = words.contains(&format!("{one} stays"));
            assert_eq!(stays, is_noted && pressed == one, "{words}");
        }
    }

    /// The file cannot be read once the session is in it, and is there again later.
    #[test]
    fn a_server_that_was_never_off_is_not_said_to_go_off() {
        let home = tempfile::tempdir().unwrap();
        let [one, _] = ONE_TWO;
        let keychain = Arc::new(Keychain::default());
        keychain.open.store(true, Ordering::SeqCst);
        let store = Store::new(home.path()).kept_in(keychain.clone());
        store.save(&elsewhere("elsewhere", one)).unwrap();
        let mut app = App::new(store.clone(), || 0);
        app.take_session(session(1));
        app.hear_all_kept();
        let files = ["sessions.json", "aside"].map(|name| home.path().join(name));
        *keychain.moves.lock().unwrap() = Some(files.clone());
        app.is_on_again("elsewhere");
        app.save(elsewhere("elsewhere", THREE));
        app.store_is_through();
        let [file, aside] = files;
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(aside, file).unwrap();
        app.hear_all_kept();
        assert_eq!(ways(&store), [THREE]);
        let said = all_said(&app);
        assert!(!said.contains("switched off"), "{said}");
        // That one is true, and is said.
        assert!(said.contains("may show “Elsewhere” first"), "{said}");
    }

    /// "Pair again" at an address, and over SSH on the page it leads to.
    #[test]
    fn a_pairing_over_ssh_takes_the_place_of_the_route_over_ssh() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut app = two_ways(&store, "elsewhere", [ONE_TWO[0], SSH[0]]);
        let was = paired_again(&mut app, "elsewhere", ONE_TWO[0], SSH[1]);
        assert_eq!(was.as_deref(), Some(SSH[0]));
        app.hear_all_kept();
        assert_eq!(ways(&store), [SSH[1], ONE_TWO[0]]);
    }

    fn all_said(app: &App) -> String {
        match &app.screen {
            Screen::Main(main) => format!("{:?}", main.notices_said()),
            Screen::Pairing(_) => app.machines.said.clone().unwrap_or_default(),
        }
    }

    #[test]
    fn a_pairing_is_saved_also_where_the_server_cannot_be_switched_on() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        for one in [elsewhere("elsewhere", THREE), session(1)] {
            store.save(&one).unwrap();
            assert!(store.switch_off(&one.environment_id, true).unwrap());
        }
        let mut app = App::new(store.clone(), || 0);
        std::fs::create_dir(home.path().join("switched-off.json.new")).unwrap();
        app.take_session(newer(elsewhere("elsewhere", THREE)));
        app.hear_all_kept();
        assert!(!app.machines.unsaved() && !app.is_switched_off("elsewhere"));
        let kept = store.open("elsewhere").expect("kept").expect("its token");
        assert_eq!(kept.token, "the newer".into());
        let said = all_said(&app);
        assert!(said.contains("switched off at the next start"), "{said}");
        assert!(!said.contains("was not saved"), "{said}");
        // It is switched on with the next sign-in that is saved.
        std::fs::remove_dir(home.path().join("switched-off.json.new")).unwrap();
        app.save(newer(elsewhere("elsewhere", THREE)));
        app.hear_all_kept();
        assert!(!store.switched_off().contains("elsewhere"));
    }

    /// The press came first, and the removal hid what it was for.
    #[test]
    fn save_again_counts_after_a_removal_that_fails() {
        let home = tempfile::tempdir().unwrap();
        let [one, _] = ONE_TWO;
        let (keychain, store, mut app) = held_at_three(home.path());
        keychain.keeps.store(true, Ordering::SeqCst);
        app.take_way(newer(elsewhere("elsewhere", THREE)), None, (true, 0));
        app.save_again();
        app.remove_machine("elsewhere", &mut Tx::default());
        app.store_is_through();
        keychain.keeps.store(false, Ordering::SeqCst);
        keychain.open.store(true, Ordering::SeqCst);
        app.hear_all_kept();
        assert_eq!(ways(&store), [one, THREE]);
        assert!(!app.machines.unsaved());
    }

    fn target() -> Target {
        Target {
            alias: "workshop.invalid".into(),
            ..Target::default()
        }
    }

    fn noted(store: &Store) -> Option<Target> {
        Saved::read(store).machines.remove("elsewhere")
    }

    /// A route over SSH whose settings cannot be written is taken out again.
    #[test]
    fn a_route_that_is_taken_back_leaves_what_was_held_at_its_address() {
        let home = tempfile::tempdir().unwrap();
        let [one, two] = ONE_TWO;
        let (keychain, store, mut app) = held_at_three(home.path());
        keychain.open.store(true, Ordering::SeqCst);
        std::fs::create_dir(home.path().join("ssh.json")).unwrap();
        let added = newer(elsewhere("elsewhere", THREE));
        app.take_way_to(added, Some(target()), None, (true, 0));
        app.hear_all_kept();
        let said = all_said(&app);
        assert!(said.contains("Could not save SSH settings"), "{said}");
        assert_eq!(ways(&store), [one, two]);
        assert!(app.machines.unsaved());
        saved_again(&mut app, &keychain);
        assert_eq!(ways(&store), [one, THREE]);
        assert!(!tokens(&keychain).contains(&"the newer".to_owned()));
    }

    /// The server has answered, and the store has not.
    #[test]
    fn add_route_pressed_again_while_the_route_is_being_saved_asks_for_no_second_one() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut app = two_ways(&store, "elsewhere", ONE_TWO);
        app.screen = Screen::Pairing(Box::default());
        if let Screen::Pairing(pairing) = &mut app.screen {
            pairing.expected = Some(("elsewhere".into(), "Elsewhere".into()));
            pairing.adds_route = true;
            pairing.link = TextEdit::new("http://127.0.0.1:9");
            pairing.code = TextEdit::new("ABCDEFGHJKLM");
            pairing.phase = Phase::Asking;
        }
        let held = hold(&store);
        app.take_way(elsewhere("elsewhere", THREE), None, (false, 0));
        app.pair();
        assert!(app.asks_to_pair());
        assert_eq!(app.machines.asking(), 0);
        drop(held);
        app.hear_all_kept();
        // The first answer was heard: the route is there, and its page is left.
        let [one, two] = ONE_TWO;
        assert_eq!(ways(&store), [one, THREE, two]);
        assert!(app.adds_route_to().is_none() && !app.asks_to_pair());
    }

    #[test]
    fn a_renewed_sign_in_of_this_computer_is_kept_and_the_held_one_before_it_goes() {
        for pressed_before in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let keychain = Arc::new(Keychain::default());
            keychain.open.store(true, Ordering::SeqCst);
            let store = Store::new(home.path()).kept_in(keychain.clone());
            let mut app = App::new(store.clone(), || 0);
            app.take_session(session(1));
            app.hear_all_kept();
            keychain.open.store(false, Ordering::SeqCst);
            app.signed_in_here(session(1));
            app.hear_all_kept();
            assert!(app.machines.unsaved());
            keychain.open.store(true, Ordering::SeqCst);
            assert!(app.goes_over_to(&newer(session(1))));
            if pressed_before {
                app.save_again();
            }
            app.hear_all_kept();
            assert!(!app.machines.unsaved(), "pressed before: {pressed_before}");
            app.save_again();
            app.hear_all_kept();
            assert_eq!(tokens(&keychain), ["the newer"]);
        }
    }

    /// What is held is still good then: nothing else has its token.
    #[test]
    fn a_renewed_sign_in_that_is_not_kept_leaves_the_held_one() {
        let home = tempfile::tempdir().unwrap();
        let keychain = Arc::new(Keychain::default());
        let store = Store::new(home.path()).kept_in(keychain.clone());
        let mut app = App::new(store.clone(), || 0);
        app.take_session(session(1));
        app.hear_all_kept();
        assert!(app.goes_over_to(&newer(session(1))));
        app.store_is_through();
        keychain.open.store(true, Ordering::SeqCst);
        app.save_again();
        app.hear_all_kept();
        assert_eq!(tokens(&keychain), ["made up"]);
        assert!(!app.machines.unsaved());
    }

    // ---- Review of 27c763351 ----

    /// The welcome with two folders, both picked, after "Start".
    fn importing(store: Store) -> App {
        let mut app = App::new(store, || 0);
        app.take_session(session(1));
        let main = app.main_mut().expect("a server is shown");
        let folder = |path: &str| serde_json::json!({"path": path, "title": "a", "threadCount": 1});
        main.first_run.decided = true;
        // "Start" imports once an agent is ready.
        main.set_config(&serde_json::json!({"settings": {}, "providers": [{
            "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
        }]}));
        main.first_run.welcome = Some(Welcome {
            scan: Scanned::Found(welcome::scan(
                &serde_json::json!({"candidates": [folder("/a"), folder("/b")]}),
            )),
            ..Welcome::default()
        });
        main.welcome_pick_all(Pick::All, 0);
        app.start_welcome();
        let welcome = app.main().and_then(|main| main.first_run.welcome.as_ref());
        assert!(welcome.is_some_and(|one| one.importing));
        app
    }

    /// How often the screen of this server was told to connect without waiting.
    fn hurried(app: &mut App, server: &str) -> usize {
        let main = app.server_mut(server).expect("its screen");
        let Server::Scripted(actions) = &main.server else {
            unreachable!("a script")
        };
        let retries = actions.iter();
        retries
            .filter(|action| matches!(action, Action::Reach))
            .count()
    }

    /// It waited out its own time, up to four seconds and more, where another server was shown.
    #[test]
    fn a_server_that_can_be_reached_is_connected_at_once_shown_or_not() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        for id in ["aside", "shown"] {
            app.park();
            app.screen = Screen::Main(Box::new(Main::new(Server::Scripted(Vec::new()))));
            app.machines.current = Some(id.into());
        }
        let (tell, heard) = mpsc::channel();
        app.here.heard = Some(heard);
        for id in ["aside", "shown"] {
            assert_eq!(hurried(&mut app, id), 0);
            let ready = Status::Ready {
                origin: "http://127.0.0.1:1".into(),
                environment_id: id.into(),
                session: None,
            };
            tell.send(ready.clone()).unwrap();
            app.hear_here();
            assert_eq!(hurried(&mut app, id), 1);
            // One that is connected is left alone.
            let main = app.server_mut(id).expect("its screen");
            main.view.connection = Connection::Connected { failures: 0 };
            tell.send(ready).unwrap();
            app.hear_here();
            assert_eq!(hurried(&mut app, id), 1);
        }
    }

    /// Its row had the switch until the app knew which one is this computer's.
    #[test]
    fn this_computers_server_is_connected_though_it_was_switched_off_before_it_was_known() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        store.save(&session(1)).unwrap();
        store.switch_off("here", true).unwrap();
        let mut app = App::new(store, || 0);
        app.read_machines();
        app.connect_next(vec!["here".into()], None);
        assert!(app.is_switched_off("here") && !app.has_screen("here"));
        let (tell, heard) = mpsc::channel();
        app.here.heard = Some(heard);
        let ready = Status::Ready {
            origin: "http://127.0.0.1:1".into(),
            environment_id: "here".into(),
            session: None,
        };
        tell.send(ready).unwrap();
        app.hear_here();
        assert!(!app.is_switched_off("here") && app.has_screen("here"));
    }

    /// `WelcomePage.tsx`: what of a history did not come is said until it is closed.
    #[test]
    fn a_history_that_did_not_all_come_is_said_until_it_is_closed() {
        let home = tempfile::tempdir().unwrap();
        let mut app = importing(Store::in_home(home.path()));
        let outcome = Outcome {
            imported: 1,
            skipped: 1,
            done: 1,
            asked: 2,
        };
        let run = Run {
            outcome,
            answered: 2,
            ..Run::default()
        };
        let main = app.main_mut().unwrap();
        main.first_run.welcome.as_mut().unwrap().ended = Some(run);
        app.tend_welcome();
        let main = app.main_mut().unwrap();
        main.notices.stack.tick(0, |_| true);
        main.notices.stack.tick(3_600_000, |_| true);
        let said = main.notices_said();
        let words = "Imported 1 thread. 1 thread could not be imported.";
        assert!(said.iter().any(|one| one.1 == words), "{said:?}");
    }

    fn local(home: &std::path::Path) -> Local {
        Local {
            program: None,
            base_dir: home.join("base"),
            home: home.to_owned(),
            config_home: None,
            env: Some(Vec::new()),
            first_port: Some(0),
            first_delay: std::time::Duration::from_millis(1),
        }
    }

    /// Its folder is never known then, so no browser tab is to wait for that.
    #[test]
    fn a_server_that_is_switched_off_here_is_not_waited_for() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        app.here.config = Some(local(home.path()));
        let state = home.path().join("base/userdata");
        std::fs::create_dir_all(&state).unwrap();
        for (file, text) in [("environment-id", "here"), ("preview-app.sock", "")] {
            std::fs::write(state.join(file), text).unwrap();
        }
        let origin = "http://127.0.0.1:1";
        assert!(app.is_state_here("here", origin));
        assert!(!app.is_state_here("here", "http://tower.example:1"));
        app.store.set_local_off(true).unwrap();
        assert!(!app.is_state_here("here", origin));
    }

    /// What the server has after the first of the two folders was imported.
    fn half_done(app: &mut App, home: &std::path::Path) {
        app.look_after(local(home));
        app.here.environment_id = Some("here".into());
        let main = app.main_mut().expect("a server is shown");
        main.set_config(&serde_json::json!({"providers": [], "settings": {}}));
        main.view.connection = Connection::Connected { failures: 0 };
        let shell = std::sync::Arc::make_mut(&mut main.view.shell);
        shell.loaded = true;
        shell.projects = vec![std::sync::Arc::new(
            serde_json::from_value(
                serde_json::json!({ "id": "p1", "title": "one", "workspaceRoot": "/home/u/one" }),
            )
            .unwrap(),
        )];
    }

    /// The app is closed while it imports: the second folder is still to be had afterwards.
    #[test]
    fn review_an_import_cut_short_by_a_quit_is_not_forgotten() {
        let home = tempfile::tempdir().unwrap();
        drop(importing(Store::in_home(home.path())));
        let mut app = App::new(Store::in_home(home.path()), || 0);
        app.take_session(session(1));
        half_done(&mut app, home.path());
        app.tend_welcome();
        let welcome = app.main().and_then(|main| main.first_run.welcome.as_ref());
        assert!(
            welcome.is_some(),
            "/b was picked, and nothing says that it did not come"
        );
    }

    /// The server came back at another port while it imports.
    #[test]
    fn review_an_import_cut_short_by_a_new_port_is_not_forgotten() {
        let home = tempfile::tempdir().unwrap();
        let mut app = importing(Store::in_home(home.path()));
        app.signed_in_here(session(2));
        half_done(&mut app, home.path());
        app.tend_welcome();
        let main = app.main().expect("a server is shown");
        let said = !main.notices_said().is_empty();
        assert!(
            main.first_run.welcome.is_some() || said,
            "it is gone without a word"
        );
    }

    /// Something else is chosen where an import was cut short: the rest is offered again.
    #[test]
    fn an_import_cut_short_outlives_the_welcome() {
        let home = tempfile::tempdir().unwrap();
        let mut app = importing(Store::in_home(home.path()));
        let main = app.main_mut().unwrap();
        main.first_run.welcome.as_mut().unwrap().importing = false;
        app.end_welcome();
        assert!(app.main().unwrap().first_run.welcome.is_none());
        assert!(!welcome::welcomed(&app.store));
        assert!(welcome::kept(&app.store).is_some_and(|kept| kept.started));
    }

    /// The connection breaks for a moment: whatever is left is not given up for good.
    #[test]
    fn review_a_broken_connection_does_not_end_the_welcome_for_good() {
        let home = tempfile::tempdir().unwrap();
        let mut app = importing(Store::in_home(home.path()));
        let run = Run {
            outcome: Outcome {
                asked: 2,
                ..Outcome::default()
            },
            ..Run::default()
        };
        // As `import_next` leaves it when every call is refused with `NOT_CONNECTED`.
        app.main_mut()
            .unwrap()
            .first_run
            .welcome
            .as_mut()
            .unwrap()
            .ended = Some(run);
        app.tend_welcome();
        assert!(
            !welcome::welcomed(&app.store),
            "nothing came, and it is never offered again"
        );
    }

    /// "Start" while the folders are still looked for does not forget what was ticked before.
    #[test]
    fn what_was_ticked_stays_when_start_comes_before_the_search() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        crate::settings_scenes::limits(&mut app, true, 46);
        app.machines.current = Some("here".into());
        let ticked = welcome::Kept {
            server: "here".to_owned(),
            selection: None,
            started: false,
            sessions: Some(vec!["one".to_owned()]),
        };
        welcome::keep(&app.store, &ticked).unwrap();
        let main = app.main_mut().expect("a server is shown");
        main.set_config(&serde_json::json!({"settings": {}, "providers": [{
            "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
        }]}));
        app.open_welcome();
        app.start_welcome();
        let kept = welcome::kept(&app.store).expect("what was ticked");
        assert_eq!(kept.sessions, ticked.sessions);
    }

    /// What "Start" took by the usual rule is still picked after a restart, projects by then.
    #[test]
    fn what_was_picked_by_itself_is_kept_at_start() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        crate::settings_scenes::limits(&mut app, true, 46);
        app.machines.current = Some("here".into());
        let main = app.main_mut().expect("a server is shown");
        main.set_config(&serde_json::json!({"settings": {}, "providers": [{
            "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
        }]}));
        let folder = serde_json::json!({"path": "/a", "title": "a", "threadCount": 5,
            "lastActiveAt": "1970-01-01T00:00:00Z"});
        main.first_run.decided = true;
        main.first_run.welcome = Some(Welcome {
            scan: Scanned::Found(welcome::scan(&serde_json::json!({"candidates": [folder]}))),
            ..Welcome::default()
        });
        app.start_welcome();
        let kept = welcome::kept(&app.store).expect("it is on its way");
        assert!(kept.started);
        assert_eq!(kept.selection.expect("what it took").picked, ["/a"]);
    }

    /// The connection goes while it imports: the rest is not asked for, and it is not done.
    #[test]
    fn a_lost_connection_empties_the_imports_queue() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::new(Store::in_home(home.path()), || 0);
        crate::settings_scenes::limits(&mut app, true, 46);
        app.machines.current = Some("here".into());
        let main = app.main_mut().expect("a server is shown");
        main.set_config(&serde_json::json!({"settings": {}, "providers": [{
            "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
        }]}));
        let folder = |path: &str| serde_json::json!({"path": path, "title": "a", "threadCount": 1});
        main.first_run.decided = true;
        main.first_run.welcome = Some(Welcome {
            scan: Scanned::Found(welcome::scan(
                &serde_json::json!({"candidates": [folder("/a"), folder("/b")]}),
            )),
            ..Welcome::default()
        });
        app.welcome_pick_all(Pick::All, 0);
        app.start_welcome();
        let asked = |app: &App| -> Vec<u64> {
            let main = app.main().expect("a server is shown");
            let Server::Scripted(actions) = &main.server else {
                panic!("a scene has no server");
            };
            (actions.iter())
                .filter_map(|action| match action {
                    Action::Call { number, call } if call.method == "projects.mutate" => {
                        Some(*number)
                    }
                    _ => None,
                })
                .collect()
        };
        let [create] = asked(&app)[..] else {
            panic!("one folder at a time");
        };
        let main = app.main_mut().expect("a server is shown");
        main.heard(Event::Answered {
            number: create,
            answer: Err(Refusal {
                tag: NOT_REACHED.into(),
                text: NOT_CONNECTED.into(),
            }),
        });
        app.tend_welcome();
        assert_eq!(asked(&app), [create], "the second folder is not asked for");
        assert!(!welcome::welcomed(&app.store));
        assert!(welcome::kept(&app.store).is_some_and(|kept| kept.started));
        let main = app.main().expect("a server is shown");
        let said = format!("{:?}", main.notices_said());
        assert!(said.contains("Settings, Projects"), "{said}");
    }
}
