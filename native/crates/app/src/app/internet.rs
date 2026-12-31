//! What is known of this computer's own network, so that a machine is not blamed for it: the system
//! says whether there is one, and the app's own connections whether the internet answers over it
//! ([`talia_native_client::internet`]). Nothing is asked for this.

use rune::WakeKey;
use talia_native_client::connection::State as Connection;
use talia_native_client::failure::{Cause, Failure};
use talia_native_client::internet::Internet;
use talia_native_client::offline::details::to_try;
use talia_native_client::offline::{headline, meanwhile};
use talia_native_client::routes::Kind;
use talia_native_client::time::Millis;
use talia_native_client::{Action, Wake};

use super::{App, Main, Screen};

pub struct State {
    /// What the connections show. A test and a picture have their own, which hears of none.
    pub heard: Internet,
    /// Whether this computer has a number in a network, also where the system says that there is
    /// none: that goes by the way to the internet.
    pub in_a_network: fn() -> bool,
    /// How often it had come back at the last look.
    returns: u64,
    /// When the machines were last tried for that.
    tried: Option<Millis>,
    /// When the system said that the network went.
    went: Option<Millis>,
    /// What [`State::in_a_network`] said, and when: that reads every interface.
    looked: Option<(Millis, bool)>,
}

pub(super) const WAKE: WakeKey = WakeKey::new(300);

/// After the network went a connection still looks as it did, until the question whether it is one
/// got no answer (`SILENT_AFTER` in the client).
const DOUBTED: Millis = 16_000;
/// An internet that comes and goes has the machines tried no more often than this. Between, each
/// goes by its own waits.
const AGAIN: Millis = 60_000;
/// The numbers are read again after this, too: one can come from a network without a way to the
/// internet, and of that the system says nothing.
const LOOKED: Millis = 5_000;

impl Default for State {
    fn default() -> Self {
        Self {
            heard: Internet::default(),
            in_a_network: || false,
            returns: 0,
            tried: None,
            went: None,
            looked: None,
        }
    }
}

/// What is said once for all machines.
pub(crate) struct Said {
    pub headline: String,
    /// The same where a line is narrow.
    pub brief: String,
    pub advice: Option<String>,
}

/// Over what the machines are reached that are connected now. SSH is neither: its host may be
/// anywhere, this computer too.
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

    /// For how long a connection says nothing yet, as the network has just gone.
    fn doubted_for(&self) -> Option<Millis> {
        let went = self.internet.went.filter(|_| self.is_offline())?;
        Some(went + DOUBTED - self.time()).filter(|left| (1..=DOUBTED).contains(left))
    }

    /// When what is said of the network may be over by itself.
    pub(super) fn internet_due(&self) -> Option<Millis> {
        let gone = { self.internet.heard.gone_for() }
            .map(|left| Millis::try_from(left.as_millis()).unwrap_or(Millis::MAX / 2) + 1);
        let left = gone.into_iter().chain(self.doubted_for()).min()?;
        Some(self.time() + left)
    }

    fn reached(&self) -> Reached {
        let mut reached = Reached::default();
        if self.doubted_for().is_some() {
            return reached;
        }
        for (id, main) in self.screens_by_id() {
            if !matches!(main.standing(), Connection::Connected { .. }) {
                continue;
            }
            match self.kind_in_use(id, main) {
                Some(Kind::Loopback | Kind::Ssh) => {}
                Some(Kind::Lan) => reached.at_home = true,
                _ => reached.farther = true,
            }
        }
        reached
    }

    fn is_in_a_network(&mut self) -> bool {
        let now = self.time();
        let kept = { self.internet.looked }.filter(|(at, _)| (0..LOOKED).contains(&(now - at)));
        let (_, is_in) = kept.unwrap_or_else(|| (now, (self.internet.in_a_network)()));
        if kept.is_none() {
            self.internet.looked = Some((now, is_in));
        }
        is_in
    }

    /// What is wrong with this computer's network. None where nothing is, or nobody can tell: a
    /// machine that is connected from farther away says more than all else.
    fn network_trouble(&mut self) -> Option<Cause> {
        let reached = self.reached();
        if reached.farther {
            return None;
        }
        if self.is_offline() {
            let has_one = reached.at_home || self.is_in_a_network();
            return Some(if has_one {
                Cause::NoInternet
            } else {
                Cause::NoNetwork
            });
        }
        { self.internet.heard.gone_for() }.map(|_| Cause::NoInternet)
    }

    /// Each machine hears what is wrong here, where it is reached over that, and is tried when it is
    /// over. True when that changes what is said.
    pub(crate) fn tend_internet(&mut self) -> bool {
        let trouble = self.network_trouble();
        let explains = |kinds: &[Kind]| match trouble {
            // One at home, on a VPN or over SSH may need no internet.
            Some(Cause::NoInternet) => {
                { kinds.iter() }.any(|kind| matches!(kind, Kind::Public | Kind::Connect))
            }
            Some(_) => !kinds.iter().all(|kind| *kind == Kind::Loopback) || kinds.is_empty(),
            None => false,
        };
        let all: Vec<bool> = { self.screens_by_id() }
            .map(|(id, main)| explains(&self.kinds_of(id, main)))
            .collect();
        let returns = self.internet.heard.returns();
        let is_back = std::mem::replace(&mut self.internet.returns, returns) != returns;
        let now = self.time();
        // The first answer is the news that there is an internet again: the system has none to tell
        // where only the router lost it.
        let again = is_back && self.internet.tried.is_none_or(|at| now - at >= AGAIN);
        if again {
            self.internet.tried = Some(now);
        }
        let mut changed = false;
        for (main, explained) in self.every_screen_mut().zip(all) {
            changed |= main.network_explains(trouble.filter(|_| explained));
            // Never one that the internet was not blamed for, nor one that was given up.
            if again && main.was_cut_off() {
                main.tries_anew();
                main.act(Action::Wake(Wake::Network));
            }
        }
        // Nothing is said of these, but they may have waited for the same. None that was given up.
        if again {
            self.ssh_woke(Wake::Network);
        }
        changed
    }

    /// Every machine is about to be tried on another network, or on none.
    pub(super) fn on_new_network(&mut self) {
        self.forget_internet();
        self.internet.went = self.is_offline().then(|| self.time());
        self.internet.looked = None;
        // At once: a machine is not blamed for what is over, or has just begun.
        self.tend_internet();
        for main in self.every_screen_mut() {
            if main.was_cut_off() {
                main.tries_anew();
            }
        }
    }

    /// What the connections showed on the network of before, or before the computer slept.
    pub(super) fn forget_internet(&self) {
        self.internet.heard.new_network();
    }

    /// For a scene: nothing on the internet answers.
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
            brief: meanwhile("", why).trim_end_matches('.').to_owned(),
            advice,
        })
    }
}
