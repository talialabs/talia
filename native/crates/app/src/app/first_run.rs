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
