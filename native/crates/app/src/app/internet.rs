//! What is known of this computer's own network, so that a machine is not blamed for it: the system
//! says whether there is one, and the app's own connections whether the internet answers over it
//! ([`talia_native_client::internet`]). Nothing is asked for this.

use talia_native_client::connection::State as Connection;
use talia_native_client::failure::{Cause, Failure};
use talia_native_client::internet::Internet;
use talia_native_client::offline::details::to_try;
use talia_native_client::offline::headline;
use talia_native_client::routes::Kind;
use talia_native_client::{Action, Wake};

use super::{App, Main, Screen};

pub struct State {
    /// What the connections show. A test and a picture have their own, which hears of none.
    pub heard: Internet,
    /// Whether this computer has a number in a network, also where the system says that there is
    /// none: that goes by the way to the internet.
    pub in_a_network: fn() -> bool,
    /// It was gone at the last look.
    was_gone: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            heard: Internet::default(),
            in_a_network: || false,
            was_gone: false,
        }
    }
}

/// What is said once for all machines.
pub(crate) struct Said {
    pub headline: String,
    pub advice: Option<String>,
}

/// Over what the machines are reached that are connected now.
#[derive(Clone, Copy, Default)]
struct Reached {
    at_home: bool,
    /// Over the internet, or over something that may go there.
    farther: bool,
}

impl App {
    /// Every screen with its server, which has no name before it is saved: the shown one first.
    fn screens_by_id(&self) -> impl Iterator<Item = (&str, &Main)> {
        let id = self.machines.current.as_deref().unwrap_or_default();
        let shown = self.front_main().map(|main| (id, main));
        shown.into_iter().chain(self.machines.every_parked_by_id())
    }

    /// The same screens in the same order.
    fn every_screen_mut(&mut self) -> impl Iterator<Item = &mut Main> {
        let shown = match &mut self.screen {
            Screen::Main(main) => Some(&mut **main),
            Screen::Pairing(_) => None,
        };
        shown.into_iter().chain(self.machines.every_parked())
    }

    /// How the server is reached, or can be. Empty where nobody knows.
    fn kinds_of(&self, id: &str, main: &Main) -> Vec<Kind> {
        if self.is_this_computer(id) || main.is_server_here() {
            return vec![Kind::Loopback];
        }
        let machine = { self.machines.known.iter() }.find(|one| one.environment_id == id);
        let Some(machine) = machine else {
            return { main.sharing.saved.iter() }
                .map(|saved| Kind::of(saved))
                .collect();
        };
        let own = self.ways_of(machine).iter().map(|saved| Kind::of(saved));
        let found = self.found_ways(machine);
        own.chain(found.iter().map(|(_, one)| one.kind())).collect()
    }

    fn kind_in_use(&self, id: &str, main: &Main) -> Option<Kind> {
        let kinds = self.kinds_of(id, main);
        let used = main.view.way.as_ref();
        match (kinds.as_slice(), used) {
            ([only], _) => Some(*only),
            (_, Some(way)) => Some(Kind::of(&way.saved)),
            (_, None) => None,
        }
    }

    fn reached(&self) -> Reached {
        let mut reached = Reached::default();
        for (id, main) in self.screens_by_id() {
            if !matches!(main.standing(), Connection::Connected { .. }) {
                continue;
            }
            match self.kind_in_use(id, main) {
                Some(Kind::Loopback) => {}
                Some(Kind::Lan) => reached.at_home = true,
                _ => reached.farther = true,
            }
        }
        reached
    }

    /// What is wrong with this computer's network. None where nothing is, or nobody can tell: a
    /// machine that is connected from farther away says more than all else.
    fn network_trouble(&self) -> Option<Cause> {
        let reached = self.reached();
        if reached.farther {
            return None;
        }
        if self.is_offline() {
            let has_one = reached.at_home || (self.internet.in_a_network)();
            return Some(if has_one {
                Cause::NoInternet
            } else {
                Cause::NoNetwork
            });
        }
        { self.internet.heard.is_gone() }.then_some(Cause::NoInternet)
    }

    /// Each machine hears what is wrong here, where it is reached over that. True when that changes
    /// what is said.
    pub(crate) fn tend_internet(&mut self) -> bool {
        let trouble = self.network_trouble();
        let explains = |kinds: &[Kind]| match trouble {
            // A machine at home needs no internet.
            Some(Cause::NoInternet) => {
                { kinds.iter() }.any(|kind| !matches!(kind, Kind::Loopback | Kind::Lan))
            }
            Some(_) => !kinds.iter().all(|kind| *kind == Kind::Loopback) || kinds.is_empty(),
            None => false,
        };
        let all: Vec<bool> = { self.screens_by_id() }
            .map(|(id, main)| explains(&self.kinds_of(id, main)))
            .collect();
        let mut changed = false;
        for (main, explained) in self.every_screen_mut().zip(all) {
            changed |= main.network_explains(trouble.filter(|_| explained));
        }
        let is_gone = self.internet.heard.is_gone();
        // The first answer is the news that there is an internet again: the system has none to tell
        // where only the router lost it.
        if std::mem::replace(&mut self.internet.was_gone, is_gone) && !is_gone {
            for main in self.every_screen_mut() {
                if !matches!(main.view.connection, Connection::Connected { .. }) {
                    main.act(Action::Wake(Wake::Network));
                }
            }
            self.ssh_woke(Wake::Network);
        }
        changed
    }

    /// What the connections showed on the network of before.
    pub(super) fn forget_internet(&mut self) {
        self.internet.heard.new_network();
        self.internet.was_gone = false;
    }

    /// For a scene: two places on the internet did not answer.
    pub(crate) fn lose_internet(&mut self) {
        self.internet.heard.lose();
        self.tend_internet();
    }

    /// What is wrong with this computer's network, while a machine is not reached for it.
    pub(crate) fn network_said(&self) -> Option<Said> {
        let mut screens = self.screens_by_id().map(|(_, main)| main);
        let why: &Failure = screens
            .find(|main| main.lacks_network())
            .and_then(Main::why_unconnected)?;
        let advice = to_try("", why).into_iter().next();
        // Neither names a machine.
        Some(Said {
            headline: headline("", why),
            advice,
        })
    }
}
