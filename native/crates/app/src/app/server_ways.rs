//! A server that is reached in several ways. Which there are is in the saved servers; which one is
//! used is the client's to say ([`talia_native_client::client::InUse`]), and nothing here chooses.
//!
//! A server has ways of its own, each with a token that pairing gave, and one over the person's Talia
//! Connect account. That comes only when somebody presses "Add route", as upstream's
//! `CloudEnvironmentConnectRows` has it, and goes with the sign-in and with the link, alone: the
//! server stays, with its own ways and its screen. What a person does with them is in `ways_list`.

use std::collections::HashMap;
use std::slice;

use talia_native_client::connect::{Account, over_connect};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::routes::{Found, Kind};
use talia_native_client::ssh::over_ssh;
use talia_native_client::{
    Action, Left, Locked, Machine, Route, Session, Shut, Store, Unopened, machines_map, routes,
};

use super::connect::{InAccount, is_of_account};
use super::machines::Goes;
use super::notices::Notice;
use super::{App, Main, Pairing};

/// The addresses of the ways to each server, in the order they are tried.
pub(super) type Ways = HashMap<String, Vec<String>>;

/// Why a way of a server's own is not begun, although it is saved.
struct OwnShut {
    reason: String,
    mends: Mends,
}

/// What lets a server's own way be begun after all.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mends {
    /// The Keychain is asked once more, which may put a question on the screen: at a press alone.
    Asking,
    /// SSH gets there, and a port is free for it.
    Ssh,
    /// Nothing but a new pairing: there is no token to ask for.
    Pairing,
}

/// What is said about a way of a server's own that is not used.
pub(crate) struct Unused {
    /// The address it is saved under.
    pub(crate) saved: String,
    pub(crate) words: String,
    /// Only a new pairing helps.
    pub(crate) pair: bool,
}

/// A way of a server's own as its client is told of it.
struct Own {
    route: Route,
    shut: Option<OwnShut>,
}

/// What the client of a server was told of the ways to it.
#[derive(Default)]
pub(super) struct Told {
    /// Their addresses, in the order they are tried.
    ways: Vec<String>,
    own: Vec<Own>,
    /// The store is asked for the tokens of further ones, or once more for one.
    reading: bool,
}

impl Told {
    pub(super) fn is_over_account(&self) -> bool {
        self.ways.iter().any(|way| over_connect(way))
    }

    /// Whether one of the server's own ways that is begun is saved at this address.
    pub(super) fn has_own(&self, saved: &str) -> bool {
        self.own(saved).is_some_and(|own| own.shut.is_none())
    }

    /// Another way, or a known one that is begun differently: that is not seen by its address.
    fn learns(&mut self, own: Own) {
        self.own
            .retain(|one| one.route.saved() != own.route.saved());
        self.own.push(own);
        self.ways.clear();
    }

    fn own(&self, saved: &str) -> Option<&Own> {
        self.own.iter().find(|own| own.route.saved() == saved)
    }
}

/// Which of the ways that are not begun are tried once more.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Again {
    None,
    /// Those that waited for SSH alone.
    OverSsh,
    All,
}

impl Again {
    fn takes(self, own: &Own) -> bool {
        let Some(shut) = &own.shut else {
            return false;
        };
        match self {
            Self::None => false,
            Self::OverSsh => shut.mends == Mends::Ssh,
            Self::All => true,
        }
    }
}

/// The address of the way that a server's new pairing takes the place of, when none of its ways is at
/// that address: one that is not in the store yet, the one at which "Pair again" was pressed, else as
/// the store has it.
pub(super) fn gives_way(
    store: &Store,
    machines: &super::machines::State,
    pairing: &Pairing,
    session: &Session,
) -> Option<String> {
    if let Some(unwritten) = machines.unwritten_elsewhere(session) {
        return Some(unwritten.to_owned());
    }
    let was = store.elsewhere(session)?;
    let meant = { pairing.again.as_ref() }.filter(|(of, _)| *of == session.environment_id);
    let (_, ways) = store.machines_by_way();
    let ways = ways.get(&session.environment_id);
    let meant = meant.zip(ways).and_then(|((_, meant), ways)| {
        routes::gives_way(ways, &session.origin, Some(meant)).map(str::to_owned)
    });
    Some(meant.unwrap_or(was))
}

impl App {
    pub(crate) fn ways_of<'a>(&'a self, machine: &'a Machine) -> &'a [String] {
        let known = self.machines.ways.get(&machine.environment_id);
        // One that could not be saved is known by its address alone.
        known.map_or(slice::from_ref(&machine.origin), Vec::as_slice)
    }

    /// The address of the way that a connected server is reached over now.
    pub(crate) fn way_in_use<'a>(&'a self, machine: &'a Machine) -> Option<&'a str> {
        let main = self.screen_of(&machine.environment_id)?;
        if !matches!(main.view.connection, Connection::Connected { .. }) {
            return None;
        }
        let first = self.ways_of(machine).first()?;
        Some({ main.view.way.as_ref() }.map_or(first, |way| &way.saved))
    }

    /// The addresses that the server told itself and that are no ways of the list of the person's, with
    /// the place of each among all.
    pub(super) fn found_ways(&self, machine: &Machine) -> Vec<(usize, Found)> {
        let Some(main) = self.screen_of(&machine.environment_id) else {
            return Vec::new();
        };
        let found = main.view.found.among(self.ways_of(machine));
        { found.into_iter() }
            .map(|(at, one)| (at, one.clone()))
            .collect()
    }

    /// Whether the person said yes to the addresses of this server that nothing encrypts.
    pub(super) fn allows_unencrypted(&self, machine: &Machine) -> bool {
        let screen = self.screen_of(&machine.environment_id);
        screen.is_some_and(|main| main.view.unencrypted.allowed)
    }

    fn found_way(&self, machine: &Machine, address: &str) -> Option<Found> {
        let mut found = self.found_ways(machine).into_iter();
        { found.find(|(_, one)| one.origin == address) }.map(|(_, one)| one)
    }

    pub(crate) fn count_ways(&self, machine: &Machine) -> usize {
        self.ways_of(machine).len() + self.found_ways(machine).len()
    }

    /// `environmentTransportLabel`: with one way it is where the server is, and with several the
    /// one in use, or the one that is tried first.
    pub(crate) fn way_words(&self, machine: &Machine) -> String {
        let several = self.count_ways(machine) > 1;
        let used = self.way_in_use(machine).filter(|_| several);
        match used {
            Some(used) => format!("via {}", self.way_label(machine, used)),
            None => crate::environments::address_of(self, machine),
        }
    }

    pub(super) fn way_label(&self, machine: &Machine, saved: &str) -> String {
        if let Some(found) = self.found_way(machine, saved) {
            return routes::label_as(saved, found.kind());
        }
        let over_ssh = Kind::of(saved) == Kind::Ssh;
        let named = self.ssh.name(&machine.environment_id);
        { named.filter(|_| over_ssh) }.unwrap_or_else(|| routes::label(saved))
    }

    /// What the map calls each way that may be used, and the one in use.
    pub(super) fn ways_on_map(&self, machine: &Machine) -> (Vec<String>, Option<String>) {
        let own_name = self.ssh.name(&machine.environment_id);
        let name = |saved: &str| {
            let name = match Kind::of(saved) {
                Kind::Connect => "Talia Connect",
                Kind::Ssh => "SSH",
                _ if let Some(found) = self.found_way(machine, saved) => match found.kind() {
                    Kind::Tailnet => "Tailscale",
                    _ => machines_map::way(saved),
                },
                _ if own_name.is_some() => "SSH",
                _ => machines_map::way(saved),
            };
            name.to_owned()
        };
        let own = self.ways_of(machine);
        let mut all: Vec<_> = own.iter().map(|saved| Some(name(saved))).collect();
        let allowed = self.allows_unencrypted(machine);
        for (at, found) in self.found_ways(machine) {
            all.insert(at, (allowed || !found.asks()).then(|| name(&found.origin)));
        }
        let all = all.into_iter().flatten().collect();
        (all, self.way_in_use(machine).map(name))
    }

    /// Whether a server can get the way over the account: it is saved with its own ways alone.
    pub(crate) fn lacks_way_over_account(&self, environment_id: &str) -> bool {
        let mut known = self.machines.known.iter();
        known
            .find(|one| one.environment_id == environment_id)
            .is_some_and(|one| !self.ways_of(one).iter().any(|way| over_connect(way)))
    }

    /// The way over the account that is saved beside a server's own.
    fn second_way<'a>(&'a self, machine: &'a Machine) -> Option<&'a str> {
        if is_of_account(machine) {
            return None;
        }
        let mut ways = self.ways_of(machine).iter();
        ways.find(|way| over_connect(way)).map(String::as_str)
    }

    /// Takes away the ways of a sign-in that is over, and those to servers that are not in the
    /// account any more. A server without another way goes with it. True when there was one.
    pub(super) fn drop_second_ways(&mut self, account: &Account) -> bool {
        let (mut left, mut unlinked) = (Vec::new(), Vec::new());
        for machine in &self.machines.known {
            let id = &machine.environment_id;
            if self.connect.is_moving(id) {
                continue;
            }
            if is_of_account(machine) {
                // What is left of a sign-in that is over goes by itself (`App::is_left`).
                if self.in_account(id) == InAccount::No
                    && !self.is_over(account, &machine.origin)
                    && !self.has_own_way(id)
                {
                    unlinked.push((id.clone(), machine.origin.clone()));
                }
                continue;
            }
            let Some(way) = self.second_way(machine) else {
                continue;
            };
            let way = (id.clone(), way.to_owned());
            if self.is_over(account, &way.1) {
                if !self.connect.settled.contains(id) {
                    left.push(way);
                }
            } else if self.in_account(id) == InAccount::No {
                unlinked.push(way);
            }
        }
        let mut gone = self.connect.still_unlisted(account, unlinked);
        gone.retain(|(id, way)| self.goes_unlisted(id, way));
        let any = !left.is_empty() || !gone.is_empty();
        for (id, way) in left {
            let (place, ended) = (account.place(), self.connect.ended());
            let (of, at) = (id.clone(), way);
            let drop = move |store: &Store| store.remove_left(&place, &of, &at, &ended);
            self.drop_way(id, Goes::SignedOut, drop);
        }
        for (id, way) in gone {
            let of = id.clone();
            let drop = move |store: &Store| store.leave_account(&of, &way);
            self.drop_way(id, Goes::Unlisted, drop);
        }
        any
    }

    /// Whether the way of a server that is not in the account any more is taken away now.
    fn goes_unlisted(&mut self, id: &str, way: &str) -> bool {
        if self.connect.settled.contains(id) {
            return false;
        }
        let mut known = self.machines.known.iter();
        let only = known.find(|one| one.environment_id == id && one.origin == way);
        let Some(machine) = only.cloned() else {
            return true;
        };
        // One that was paired directly stays, so nothing is said of it. Only the store knows that.
        if !self.connect.held.contains(id) && self.store.may_have_direct(id, way) {
            self.connect.settled.insert(id.to_owned());
            return false;
        }
        !self.stays(&machine, Goes::Unlisted)
    }

    fn drop_way(
        &mut self,
        id: String,
        goes: Goes,
        drop: impl FnOnce(&Store) -> std::io::Result<Left> + Send + 'static,
    ) {
        self.connect.moves(&id);
        let made = self.machines.times_paired(&id);
        self.keep(None, drop, move |app, done, tx| {
            app.connect.moved(&id);
            match done {
                // It had no other way, or lost those meanwhile, by another running app or before this.
                Ok(Left::Machine) if app.machines.times_paired(&id) == made => {
                    return app.forget_of_account(&id, goes, tx);
                }
                // The person knows of one that they took out themselves.
                Ok(Left::Way | Left::Machine) => {
                    app.connect.took_out(&id);
                }
                // It is of a sign-in that this app has not heard of, or nothing could be read or
                // written.
                Ok(Left::Nothing) | Err(_) => {
                    app.connect.settled.insert(id);
                }
            }
            app.read_machines();
        });
    }

    /// Tells every client of a server with ways of its own which there are, and in which order.
    pub(super) fn send_ways(&mut self) {
        for id in self.all_servers() {
            if self.screen_of(&id).is_some_and(|main| !main.over_connect()) {
                self.follow_saved(&id);
                self.tell_ways(&id);
            }
        }
    }

    /// The way that the screen of a server was entered by was taken away by another running app: it
    /// goes by what is left.
    fn follow_saved(&mut self, environment_id: &str) {
        if self.lost_its_way(environment_id).is_some() {
            // The list may be older than the screen.
            self.read_machines();
        }
        if let Some(way) = self.lost_its_way(environment_id) {
            self.goes_without(environment_id, &way);
        }
    }

    fn lost_its_way(&self, environment_id: &str) -> Option<String> {
        if self.machines.is_being_saved(environment_id) {
            return None;
        }
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == environment_id)?;
        let saved = self.screen_of(environment_id)?.sharing.saved.as_ref()?;
        (!self.ways_of(machine).contains(saved)).then(|| saved.clone())
    }

    /// The ways that the client of a server is to know, in their order.
    fn wanted_ways(&self, environment_id: &str) -> Vec<String> {
        let screen = self.screen_of(environment_id);
        let saved = screen.and_then(|main| main.sharing.saved.as_ref());
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == environment_id);
        let Some((saved, machine)) = saved.zip(machine) else {
            return Vec::new();
        };
        let account = self.wanted_account_way(environment_id);
        let ways = self.ways_of(machine);
        // Paired at another address: the list does not say so yet, or could not be written.
        if !ways.contains(saved) {
            return [saved.clone()].into_iter().chain(account).collect();
        }
        { ways.iter() }
            .filter(|way| !over_connect(way) || Some(*way) == account.as_ref())
            .cloned()
            .collect()
    }

    pub(super) fn tell_ways(&mut self, environment_id: &str) {
        let wanted = self.wanted_ways(environment_id);
        let Some(main) = self.screen_of(environment_id) else {
            return;
        };
        if main.told.ways == wanted {
            return;
        }
        let unread = |way: &String| !over_connect(way) && main.told.own(way).is_none();
        if !main.told.reading && wanted.iter().any(unread) {
            // What is known already is told all the same.
            self.read_ways(environment_id, Again::None);
        }
        self.tell_known_ways(environment_id, &wanted);
    }

    /// Tells the client of a server of those of the ways that can be told of now.
    fn tell_known_ways(&mut self, environment_id: &str, wanted: &[String]) {
        let account = { wanted.iter().any(|way| over_connect(way)) }
            .then(|| self.account_route(environment_id))
            .flatten();
        let Some(main) = self.screen_of_mut(environment_id) else {
            return;
        };
        let route = |way: &String| match over_connect(way) {
            true => account.clone(),
            false => main.told.own(way).map(|own| own.route.clone()),
        };
        let routes: Vec<Route> = wanted.iter().filter_map(route).collect();
        let ways: Vec<String> = routes.iter().map(|way| way.saved().to_owned()).collect();
        if !ways.is_empty() && main.told.ways != ways {
            main.told
                .own
                .retain(|own| wanted.iter().any(|way| way == own.route.saved()));
            main.told.ways = ways;
            main.act(Action::Ways(routes));
        }
    }

    /// A way of a server's own was saved beside the others. Its screen stays, with the connection it
    /// has, and its client is told of the new way with the token that was just given: the vault, which
    /// may ask the person, is not asked for it.
    pub(super) fn begin_added_way(&mut self, session: Session) {
        let id = session.environment_id.clone();
        if !self.has_screen(&id) {
            return self.connect_aside(session);
        }
        let saved = session.origin.clone();
        let (_, own) = self.own_way(session);
        let target = self.ssh.target(&id);
        if let Some(main) = self.screen_of_mut(&id) {
            main.told.learns(own);
            main.open_in.ssh = target;
            // Until now it was reached over the account alone, and it is a server of its own now.
            if main.over_connect() {
                main.sharing.saved = Some(saved);
            }
        }
        self.connect.held.remove(&id);
        self.tell_ways(&id);
    }

    /// The place of the way over SSH among those of a server.
    pub(super) fn place_of_ssh(&self, environment_id: &str) -> Option<usize> {
        let ways = self.machines.ways.get(environment_id)?;
        ways.iter().position(|way| over_ssh(way))
    }

    /// Whether another way to a server comes before the one over SSH.
    pub(super) fn is_ssh_behind(&self, environment_id: &str) -> bool {
        self.place_of_ssh(environment_id).is_some_and(|at| at > 0)
    }

    /// Whether a server may be reached without SSH by a way that needs more time than an address
    /// that comes before SSH: another one after it, which has to be tried first, or the one over the
    /// account wherever that stands, as the sign-in may still have to be read.
    pub(super) fn has_slower_way_than_ssh(&self, environment_id: &str) -> bool {
        let ways = self.machines.ways.get(environment_id);
        let Some((ways, ssh)) = ways.zip(self.place_of_ssh(environment_id)) else {
            return false;
        };
        { ways.iter().enumerate() }.any(|(at, way)| match over_connect(way) {
            true => self.may_use_account_way(environment_id, way),
            false => at > ssh,
        })
    }

    /// Whether this way over the account can be begun, or may be once the sign-in is read.
    fn may_use_account_way(&self, environment_id: &str, way: &str) -> bool {
        let account = self.connect_account();
        account.is_none_or(|account| !self.is_over(account, way))
            && self.server_of_this_computer().as_deref() != Some(environment_id)
    }

    /// Whether a server is connected over another way than SSH, also one that comes after it: what
    /// is connected over the account is not left for a password (`checkBetterRoutes` in upstream's
    /// `supervisor.ts` goes over only to a route that says it is ready, which SSH never does).
    pub(super) fn is_carried_without_ssh(&self, environment_id: &str) -> bool {
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == environment_id);
        let used = machine.and_then(|machine| self.way_in_use(machine));
        used.is_some_and(|used| !over_ssh(used))
    }

    /// Whether a server is saved, and with no way over SSH. Not while one may be on its way to the
    /// file, or when the file could not be read.
    pub(super) fn lost_ssh(&self, environment_id: &str) -> bool {
        let ways = self.machines.ways.get(environment_id);
        ways.is_some_and(|ways| !ways.is_empty())
            && self.place_of_ssh(environment_id).is_none()
            && !self.machines.is_being_saved(environment_id)
    }

    /// The way to a server over the account. None also when nobody is signed in by now.
    fn account_route(&self, environment_id: &str) -> Option<Route> {
        let saved = self.wanted_account_way(environment_id)?;
        let machine = self.machine_of_account(environment_id).ok()?;
        Some(Route::over_connect(&saved, machine))
    }

    /// Whether a server is connected although the first of its own ways cannot be begun: it is
    /// reached over the account, or may be once the sign-in is read, or has another way of its own.
    pub(super) fn has_other_way(&self, unopened: &Unopened) -> bool {
        let id = &unopened.environment_id;
        let mut known = self.machines.known.iter();
        let Some(machine) = known.find(|one| one.environment_id == *id) else {
            return false;
        };
        let good = |way: &str| self.may_use_account_way(id, way);
        // A Keychain that said no is not asked for that of another.
        let asks = unopened.why.refusal().is_none();
        self.second_way(machine).is_some_and(good)
            || asks && { self.ways_of(machine).iter() }
                .any(|way| !over_connect(way) && *way != unopened.origin)
    }

    /// The session of a server whose token was not given, for a client that says so.
    pub(super) fn without_token(&mut self, unopened: Unopened) -> Session {
        let way = (unopened.environment_id.clone(), unopened.origin.clone());
        self.machines.locked.insert(way, unopened.why.clone());
        unopened.session()
    }

    /// The ways that the client of a server begins with: its own one at this address, and before or
    /// behind it the one over the account where that comes first or is all that can be begun. The
    /// others are told of soon ([`App::send_ways`]). Where the server is then, too.
    pub(super) fn first_ways(&mut self, session: Session) -> (String, Route, Vec<Route>, Told) {
        let (saved, id) = (session.origin.clone(), session.environment_id.clone());
        let (origin, own) = self.own_way(session);
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == id);
        let ways = machine.map_or(&[][..], |machine| self.ways_of(machine));
        let place = |good: &dyn Fn(&str) -> bool| ways.iter().position(|way| good(way));
        let before = match (place(&over_connect), place(&|way| way == saved)) {
            (Some(account), Some(own)) => account < own,
            _ => false,
        };
        let account = { before || own.shut.is_some() }
            .then(|| self.account_route(&id))
            .flatten();
        let first = own.route.clone();
        let (first, others) = match account {
            Some(account) if before => (account, vec![first]),
            account => (first, account.into_iter().collect()),
        };
        let ways = [&first].into_iter().chain(&others);
        let told = Told {
            ways: ways.map(|way| way.saved().to_owned()).collect(),
            own: vec![own],
            reading: false,
        };
        (origin, first, others, told)
    }

    /// Whether a server is still reached over SSH in one of its ways once it is paired at this
    /// address, which may take the place of one of them.
    fn keeps_ssh(&self, environment_id: &str, saved: &str) -> bool {
        let mut known = self.machines.known.iter();
        let Some(machine) = known.find(|one| one.environment_id == environment_id) else {
            return false;
        };
        let ways = self.ways_of(machine);
        let gone = routes::gives_way(ways, saved, self.machines.replaced(environment_id));
        let gone = gone.filter(|gone| *gone != saved);
        { ways.iter() }.any(|way| over_ssh(way) && Some(way.as_str()) != gone)
    }

    /// Whether one of the ways to a server that is entered at this address is over SSH.
    pub(super) fn is_over_ssh(&self, environment_id: &str, saved: &str) -> bool {
        over_ssh(saved) || self.keeps_ssh(environment_id, saved)
    }

    /// How the client begins one of the server's own ways, and where the server is then.
    fn own_way(&mut self, mut session: Session) -> (String, Own) {
        let (saved, id) = (session.origin.clone(), session.environment_id.clone());
        let ssh = over_ssh(&saved);
        // The address of a machine over SSH is none (`Target::saved_origin`).
        let address = if ssh { String::new() } else { saved.clone() };
        let shut = |why: Shut, mends: Mends| {
            let reason = why.reason().to_owned();
            let own = Own {
                route: Route::shut(&saved, &id, why),
                shut: Some(OwnShut { reason, mends }),
            };
            (address, own)
        };
        if ssh {
            self.ssh_know(&id);
        } else if !self.keeps_ssh(&id, &saved) {
            self.ssh_unlink(&id);
        }
        let way = (id.clone(), saved.clone());
        if session.token.is_empty() {
            let why = self.machines.locked.get(&way).unwrap_or(&Locked::Gone);
            let (way_out, mends) = match why {
                // It may say yes when it is asked again.
                Locked::Refused(_) => (WayOut::None, Mends::Asking),
                Locked::ElsewhereKept | Locked::Gone => (WayOut::Pair, Mends::Pairing),
            };
            return shut(Shut::Blocked(why.to_string(), way_out), mends);
        }
        self.machines.locked.remove(&way);
        if ssh {
            match self.ssh_door(&id) {
                Ok(door) => session.origin = door,
                Err(error) => return shut(Shut::Later(error.to_string()), Mends::Ssh),
            }
        }
        let origin = session.origin.clone();
        let own = Own {
            route: Route::paired_with(&saved, session, self.device_key().as_ref()),
            shut: None,
        };
        (origin, own)
    }

    /// SSH gets to a saved machine again. Its way over SSH is begun if that was all that it lacked.
    /// A Keychain that refused a token is asked again only if the person `asked` for this
    /// connection.
    pub(super) fn ssh_mends_own_way(&mut self, environment_id: &str, asked: bool) {
        let again = if asked { Again::All } else { Again::OverSsh };
        self.begin_again(environment_id, again);
    }

    /// Begins the server's own ways where that could not be done before: SSH is up, or the person
    /// asked. The Keychain is asked for the tokens once more. The connection over another way stays
    /// until a better one works.
    pub(crate) fn begin_own_ways(&mut self, environment_id: &str) {
        self.begin_again(environment_id, Again::All);
    }

    fn begin_again(&mut self, environment_id: &str, again: Again) {
        let screen = self.screen_of(environment_id);
        if screen.is_some_and(|main| main.told.own.iter().any(|own| again.takes(own))) {
            self.read_ways(environment_id, again);
        }
    }

    /// Reads the tokens of the server's own ways that its client does not know, or cannot begin and
    /// that are to be tried `again`.
    fn read_ways(&mut self, environment_id: &str, again: Again) {
        let id = environment_id.to_owned();
        // Nobody asked for anything: a Keychain that said no to one way is not asked for another.
        let refused = { self.machines.locked.iter() }
            .filter(|((of, _), _)| again == Again::None && *of == id)
            .find_map(|(_, why)| why.refusal());
        let made = self.machines.times_paired(&id);
        let Some(main) = self.screen_of_mut(&id) else {
            return;
        };
        if std::mem::replace(&mut main.told.reading, true) {
            return;
        }
        let known: Vec<String> = { main.told.own.iter() }
            .filter(|own| !again.takes(own))
            .map(|own| own.route.saved().to_owned())
            .collect();
        let saved = main.sharing.saved.clone();
        let asked = (id.clone(), known.clone());
        self.keep(
            None,
            move |store| store.open_ways(&asked.0, &asked.1, refused),
            move |app, opened, _| {
                // Paired or connected anew meanwhile: that has another screen.
                if app.machines.times_paired(&id) != made {
                    return;
                }
                let Some(main) = app.screen_of_mut(&id) else {
                    return;
                };
                main.told.reading = false;
                // Removed, or the file cannot be read now.
                let Some(opened) = opened else {
                    return app.read_machines();
                };
                let mut sessions = Vec::new();
                for one in opened {
                    sessions.push(one.unwrap_or_else(|unopened| app.without_token(unopened)));
                }
                // Another running app paired it anew.
                let gone = |saved: &String| {
                    !known.contains(saved) && sessions.iter().all(|one| one.origin != *saved)
                };
                if saved.as_ref().is_some_and(gone) {
                    app.read_machines();
                    if !sessions.is_empty() {
                        app.put_in_place(sessions.swap_remove(0));
                    }
                    return;
                }
                for session in sessions {
                    let (_, own) = app.own_way(session);
                    if let Some(main) = app.screen_of_mut(&id) {
                        main.told.learns(own);
                    }
                }
                // The list may still name one that is not in the file any more. It is not asked for
                // again from here, which would not end.
                app.read_machines();
                let wanted = app.wanted_ways(&id);
                app.tell_known_ways(&id, &wanted);
            },
        );
    }

    /// The way at this session's address has another token now, which is saved: the client goes over
    /// to it beside the connection that it has.
    pub(super) fn renew_own_way(&mut self, session: Session) {
        let id = session.environment_id.clone();
        let (_, own) = self.own_way(session);
        if let Some(main) = self.screen_of_mut(&id) {
            main.told.learns(own);
        }
        let wanted = self.wanted_ways(&id);
        self.tell_known_ways(&id, &wanted);
    }

    /// Why this way of a server's own is not used, unless how it is with SSH is said elsewhere.
    pub(super) fn unused(&self, machine: &Machine, saved: &str) -> Option<Unused> {
        let id = &machine.environment_id;
        let shut = self.screen_of(id)?.told.own(saved)?.shut.as_ref()?;
        let elsewhere =
            over_ssh(saved) && (self.ssh.trouble(id).is_some() || self.ssh.connecting(id));
        (!elsewhere).then(|| Unused {
            saved: saved.to_owned(),
            words: shut.reason.clone(),
            pair: shut.mends == Mends::Pairing,
        })
    }

    /// Why the first own way of a server that is not used is not, for its row: unless `said` says it
    /// already.
    pub(crate) fn own_way_words(&self, machine: &Machine, said: Option<&str>) -> Option<Unused> {
        let mut unused = { self.ways_of(machine).iter() }
            .filter_map(|way| self.unused(machine, way))
            .find(|unused| said != Some(&unused.words))?;
        let way = self.way_label(machine, &unused.saved);
        unused.words = format!("{way} is not used. {}", unused.words);
        Some(unused)
    }

    /// The saved way over the account, where it is of who is signed in here. Not to the server of
    /// this computer, which needs none.
    fn wanted_account_way(&self, environment_id: &str) -> Option<String> {
        let account = self.connect_account()?;
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == environment_id)?;
        let way = { self.ways_of(machine).iter() }.find(|way| over_connect(way))?;
        let good = !self.is_over(account, way)
            && self.server_of_this_computer().as_deref() != Some(environment_id);
        good.then(|| way.to_owned())
    }

    /// "Add route" went well.
    pub(super) fn say_way_added(&mut self, environment_id: &str) {
        let Some(label) = self.name_of(environment_id) else {
            return;
        };
        let words =
            format!("{label} falls back to Talia Connect when its other routes are unreachable.");
        self.notify_shown(Notice::success("Talia Connect route added").text(words));
    }
}

impl Main {
    /// For a scene.
    pub(crate) fn shuts_own_way(&mut self, saved: &str, reason: &str) {
        let why = Shut::Blocked(reason.to_owned(), WayOut::None);
        self.told.own.push(Own {
            route: Route::shut(saved, "", why),
            shut: Some(OwnShut {
                reason: reason.to_owned(),
                mends: Mends::Asking,
            }),
        });
    }

    /// Whether there may be a better way than the one the server is reached over.
    pub(super) fn is_on_another_way(&self) -> bool {
        let way = self.view.way.as_ref();
        way.is_some_and(|way| self.told.ways.first() != Some(&way.saved))
    }

    /// Where the server answers: what is copied as a link to it, and opened from it, goes there.
    pub(super) fn follow_way(&mut self) {
        if let Some(way) = &self.view.way
            && !way.origin.is_empty()
            && way.origin != self.origin
        {
            self.origin.clone_from(&way.origin);
        }
    }
}
