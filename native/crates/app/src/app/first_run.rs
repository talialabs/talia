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

    fn ask_to_replace(&mut self, was: String, session: Session) {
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

    /// Whether the shown server is the one on this computer, and not one elsewhere with its id.
    fn shows_this_computer(&self) -> bool {
        let shown = self.machines.current.as_ref();
        let mut known = self.machines.known.iter();
        shown.is_some()
            && shown == self.here.environment_id.as_ref()
            && known
                .find(|one| Some(&one.environment_id) == shown)
                .is_none_or(|one| first_run::loopback(&one.origin))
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

    /// A sign-in to the server on this computer was made. It takes nothing from the person:
    /// a screen of that server goes over to the new one as when it is paired again by hand, and
    /// a pairing screen they are at stays.
    fn signed_in_here(&mut self, session: Session) {
        let id = session.environment_id.clone();
        // A server elsewhere with the same id: a data folder was copied. Asked, as by hand.
        if let Some(was) = self.store.elsewhere(&session)
            && !first_run::loopback(&was)
        {
            self.ask_to_replace(was, session);
            return;
        }
        let mut known = self.store.machines().into_iter();
        let chosen = known.find(|machine| machine.current);
        let chosen = chosen.map(|machine| machine.environment_id);
        let shown = self.machines.current.as_ref() == Some(&id);
        let takes = match &self.screen {
            // The last one shown may still be opening, while the system asks for its token.
            // Else only a screen with nothing of the person's on it, and nowhere to go back to.
            Screen::Pairing(pairing) => {
                let opening = chosen.as_ref() == Some(&id) && pairing.phase == Phase::Opening;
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
        self.take_session_aside(session);
        self.read_machines();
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

#[cfg(test)]
mod review {
    //! Review of c3e50d297.
    use rune::TextEdit;
    use talia_native_client::Store;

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
        app.add_machine();
        app.take_session(elsewhere("elsewhere", "https://box.example"));
        app.signed_in_here(session(2));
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
        app.signed_in_here(session(1));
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
            if paired_screen {
                app.add_machine();
            }
            app.signed_in_here(session(1));
            let token = |id: &str| app.store.open(id).expect("kept").expect("a token").token;
            assert_eq!(token("elsewhere"), "of the one elsewhere");
            assert_eq!(token("here"), "made up");
            let current = app.store.load().expect("one is current").environment_id;
            assert_eq!(current, "elsewhere", "pairing screen: {paired_screen}");
        }
    }
}
