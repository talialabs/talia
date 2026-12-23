//! The first start: a server on this computer, then agents and projects: the state, and what
//! changes it.

use std::sync::mpsc;

use talia_native_client::Action;
use talia_native_client::Session;
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::{self, Local, Marker, Status, Supervisor};

use super::{App, Phase, Screen};

#[derive(Default)]
pub struct State {}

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
            assert_eq!(token("elsewhere"), "of the one elsewhere".into());
            assert_eq!(token("here"), "made up".into());
            let current = app.store.load().expect("one is current").environment_id;
            assert_eq!(current, "elsewhere", "pairing screen: {paired_screen}");
        }
    }
}
