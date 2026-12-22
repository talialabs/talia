//! The servers this app knows: the list at the foot of the sidebar, adding one, switching, removing
//! one. A server that was opened keeps its connection and what was written there, so that going back
//! to it is at once and loses nothing.

use rune::Tx;
use talia_native_client::{Machine, Session};

use super::{App, Main, Screen, Server};
use crate::thread::SCROLL;

#[derive(Default)]
pub struct State {
    /// Every paired server, without its token. Read from the store when it changes.
    pub known: Vec<Machine>,
    /// The list is open.
    pub open: bool,
    /// The environment whose removal waits to be confirmed.
    pub removing: Option<String>,
    /// The environment of the screen that is shown, unless that is the pairing screen.
    pub current: Option<String>,
    /// The other servers that were opened since the start.
    parked: Vec<(String, Box<Main>)>,
}

impl State {
    /// The screen of a server that is not shown, for what the list says of it.
    #[must_use]
    pub fn parked(&self, environment_id: &str) -> Option<&Main> {
        let mut parked = self.parked.iter();
        let found = parked.find(|(id, _)| id == environment_id);
        found.map(|(_, main)| &**main)
    }

    /// What is kept of a server is let go: it was removed, or has another session now.
    pub(super) fn let_go(&mut self, environment_id: &str) {
        self.parked.retain(|(id, _)| id != environment_id);
    }
}

impl App {
    pub(super) fn read_machines(&mut self) {
        self.machines.known = self.store.machines();
    }

    pub fn toggle_machines(&mut self) {
        self.machines.open = !self.machines.open;
        self.machines.removing = None;
        if self.machines.open {
            self.read_machines();
        }
    }

    /// Whether the pairing screen has somewhere to go back to.
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        !self.machines.known.is_empty()
    }

    /// Puts the shown server aside.
    fn park(&mut self) {
        let Some(id) = self.machines.current.take() else {
            return;
        };
        match std::mem::replace(&mut self.screen, Screen::Pairing(Box::default())) {
            Screen::Main(main) => self.machines.parked.push((id, main)),
            screen @ Screen::Pairing(_) => self.screen = screen,
        }
    }

    /// Shows the server of this session, as it was left or connecting anew.
    fn show_machine(&mut self, session: Session, tx: &mut Tx) {
        let id = session.environment_id.clone();
        let kept = self
            .machines
            .parked
            .iter()
            .position(|(parked, _)| *parked == id);
        let Some(at) = kept else {
            self.enter(session);
            return;
        };
        let (id, mut main) = self.machines.parked.remove(at);
        if main.thread_id().is_none()
            && let Some(first) = main.view.shell.threads.first()
        {
            let first = first.id.clone();
            main.open_thread(&first);
        }
        self.screen = Screen::Main(main);
        self.machines.current = Some(id);
        // What came in meanwhile is at the end.
        tx.settle();
        tx.scroll_to_bottom_instant(SCROLL);
        crate::composer::focus(tx);
    }

    pub fn switch_machine(&mut self, environment_id: &str, tx: &mut Tx) {
        self.machines.open = false;
        self.machines.removing = None;
        if self.machines.current.as_deref() == Some(environment_id) {
            return;
        }
        match self.store.switch(environment_id) {
            Ok(Some(session)) => {
                self.park();
                self.show_machine(session, tx);
                self.read_machines();
            }
            Ok(None) => self.read_machines(),
            Err(error) => self.say(format!("Could not switch: {error}")),
        }
    }

    /// The pairing screen, from which one can go back: for another server, or for the shown one
    /// again. Its session stays in the file until a new one is written over it.
    pub fn add_machine(&mut self) {
        self.machines.open = false;
        self.machines.removing = None;
        self.read_machines();
        self.park();
        self.screen = Screen::Pairing(Box::default());
    }

    /// From the pairing screen to the server that was shown before it.
    pub fn leave_pairing(&mut self, tx: &mut Tx) {
        if let Some(session) = self.store.load() {
            self.show_machine(session, tx);
        }
    }

    pub fn ask_to_remove(&mut self, environment_id: Option<&str>) {
        self.machines.removing = environment_id.map(str::to_owned);
    }

    /// Forgets the server and its token on this device.
    pub fn remove_machine(&mut self, environment_id: &str, tx: &mut Tx) {
        self.machines.removing = None;
        if let Err(error) = self.store.remove(environment_id) {
            self.say(format!("Could not remove it: {error}"));
            return;
        }
        self.machines.let_go(environment_id);
        if self.machines.current.as_deref() == Some(environment_id) {
            self.machines.current = None;
            self.screen = Screen::Pairing(Box::default());
            self.leave_pairing(tx);
        }
        self.read_machines();
    }

    fn say(&mut self, notice: String) {
        if let Some(main) = self.main_mut() {
            main.notice = Some(notice);
        }
    }

    /// What the servers that are not shown have said. True when the open list shows other words.
    pub(super) fn hear_parked(&mut self) -> bool {
        let mut changed = false;
        for (_, main) in &mut self.machines.parked {
            changed |= main.hear_while_away();
        }
        changed && self.machines.open
    }
}

impl Main {
    /// [`Main::take_news`] of a server that is not on the screen: nothing scrolls or takes the
    /// keyboard. Without it what it says would pile up.
    fn hear_while_away(&mut self) -> bool {
        let Server::Live(client) = &mut self.server else {
            return false;
        };
        let news = client.news();
        let events: Vec<_> = std::iter::from_fn(|| client.event()).collect();
        let changed = news.is_some() || !events.is_empty();
        if let Some(view) = news {
            self.show_at_once(view);
        }
        for event in events {
            self.heard(event);
        }
        changed
    }
}
