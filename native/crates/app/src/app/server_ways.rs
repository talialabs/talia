//! A server that is reached in several ways. Which there are is in the saved servers; which one is
//! used is the client's to say ([`talia_native_client::client::InUse`]), and nothing here chooses.
//!
//! The one way beside a server's own is that over the person's Talia Connect account. It comes only
//! when somebody presses "Add route", as upstream's `CloudEnvironmentConnectRows` has it, and goes
//! with the sign-in and with the link, alone: the server stays, with its own way and its screen.

use std::collections::HashMap;
use std::slice;

use talia_native_client::connect::{Account, over_connect};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::routes::Kind;
use talia_native_client::ssh::over_ssh;
use talia_native_client::{
    Action, Left, Locked, Machine, Route, Session, Shut, Unopened, machines_map, routes,
};

use super::connect::{InAccount, is_of_account};
use super::notices::Notice;
use super::{App, Main};

/// The addresses of the ways to each server, in the order they are tried.
pub(super) type Ways = HashMap<String, Vec<String>>;

/// Why a server's own way is not begun, although it is saved: it is reached over the account, if at
/// all.
pub(crate) struct OwnShut {
    reason: String,
    mends: Mends,
    /// The Keychain is asked for its token.
    asking: bool,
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

/// What the row of a server says about its own way, which is not used.
pub(crate) struct Unused {
    pub(crate) words: String,
    /// Only a new pairing helps.
    pub(crate) pair: bool,
}

/// What a client is told of the server's own way: where the server is then, the way, and why it is
/// none.
type Own = (String, Route, Option<OwnShut>);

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

    /// `environmentTransportLabel`: with one way it is where the server is, and with several the
    /// one in use, or the one that is tried first.
    pub(crate) fn way_words(&self, machine: &Machine) -> String {
        let ways = self.ways_of(machine);
        let used = self.way_in_use(machine).filter(|_| ways.len() > 1);
        match used {
            Some(used) => format!("via {}", self.way_label(machine, used)),
            None => crate::environments::address_of(self, machine),
        }
    }

    fn way_label(&self, machine: &Machine, saved: &str) -> String {
        let over_ssh = Kind::of(saved) == Kind::Ssh;
        let named = self.ssh.name(&machine.environment_id);
        { named.filter(|_| over_ssh) }.unwrap_or_else(|| routes::label(saved))
    }

    /// What the map calls each way, and the one in use.
    pub(super) fn ways_on_map(&self, machine: &Machine) -> (Vec<String>, Option<String>) {
        let own_name = self.ssh.name(&machine.environment_id);
        let name = |saved: &str| {
            let name = match Kind::of(saved) {
                Kind::Connect => "Talia Connect",
                Kind::Ssh => "SSH",
                _ if own_name.is_some() => "SSH",
                _ => machines_map::way(saved),
            };
            name.to_owned()
        };
        let all = { self.ways_of(machine).iter() }.map(|saved| name(saved));
        (all.collect(), self.way_in_use(machine).map(name))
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
    /// account any more. True when there was one.
    pub(super) fn drop_second_ways(&mut self, account: &Account) -> bool {
        let (mut left, mut unlinked) = (Vec::new(), Vec::new());
        for machine in &self.machines.known {
            let id = &machine.environment_id;
            let Some(way) = self.second_way(machine) else {
                continue;
            };
            if self.connect.is_moving(id) {
                continue;
            }
            let way = (id.clone(), way.to_owned());
            if self.is_over(account, &way.1) {
                left.push(way);
            } else if self.in_account(id) == InAccount::No {
                unlinked.push(way);
            }
        }
        let gone = self.connect.still_unlisted(account, unlinked);
        let any = !left.is_empty() || !gone.is_empty();
        for (id, way) in left {
            let (place, ended) = (account.place(), self.connect.ended());
            let (of, at) = (id.clone(), way);
            self.drop_way(id, move |store| store.remove_left(&place, &of, &at, &ended));
        }
        for (id, way) in gone {
            let of = id.clone();
            self.drop_way(id, move |store| store.leave_account(&of, &way));
        }
        any
    }

    fn drop_way(
        &mut self,
        id: String,
        drop: impl FnOnce(&talia_native_client::Store) -> std::io::Result<Left> + Send + 'static,
    ) {
        self.connect.moves(&id);
        self.keep(None, drop, move |app, done, _| {
            match done {
                Ok(Left::Way | Left::Machine) => app.connect.moved(&id),
                // It is of a sign-in that this app has not heard of, or nothing could be read or
                // written: it is looked at again after the next sign-in or start.
                Ok(Left::Nothing) | Err(_) => {}
            }
            app.read_machines();
        });
    }

    /// Tells every client of a server with its own way whether it has the one over the account too.
    pub(super) fn send_second_ways(&mut self) {
        for id in self.all_servers() {
            let wanted = self.wanted_second_way(&id);
            let Some(main) = self.screen_of(&id) else {
                continue;
            };
            if main.over_connect() || main.second_way == wanted {
                continue;
            }
            let way = self.second_route(&id);
            let saved = way.as_ref().map(|way| way.saved().to_owned());
            if let Some(main) = self.screen_of_mut(&id)
                && main.second_way != saved
            {
                main.second_way = saved;
                main.act(Action::Account(way));
            }
        }
    }

    /// The way over the account beside the server's own. None also when nobody is signed in by now.
    pub(super) fn second_route(&self, environment_id: &str) -> Option<Route> {
        let saved = self.wanted_second_way(environment_id)?;
        let machine = self.machine_of_account(environment_id).ok()?;
        Some(Route::over_connect(&saved, machine))
    }

    /// Whether a server is reached over the account beside its own way, or may be once the sign-in
    /// is read: then it is connected although its own way cannot be begun.
    pub(super) fn has_second_way(&self, environment_id: &str) -> bool {
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == environment_id);
        machine
            .and_then(|one| self.second_way(one))
            .is_some_and(|way| {
                let account = self.connect_account();
                account.is_none_or(|account| !self.is_over(account, way))
                    && self.server_of_this_computer().as_deref() != Some(environment_id)
            })
    }

    /// The session of a server whose token was not given, for a client that says so.
    pub(super) fn without_token(&mut self, unopened: Unopened) -> Session {
        let (id, why) = (unopened.environment_id.clone(), unopened.why.clone());
        self.machines.locked.insert(id, why);
        unopened.session()
    }

    /// How the client begins the server's own way.
    pub(super) fn own_way(&mut self, mut session: Session) -> Own {
        let (saved, id) = (session.origin.clone(), session.environment_id.clone());
        let ssh = over_ssh(&saved);
        // The address of a machine over SSH is none (`Target::saved_origin`).
        let address = if ssh { String::new() } else { saved.clone() };
        let shut = |why: Shut, mends: Mends| {
            let reason = why.reason().to_owned();
            let own = OwnShut {
                reason,
                mends,
                asking: false,
            };
            (address, Route::shut(&saved, &id, why), Some(own))
        };
        if ssh {
            self.ssh_know(&id);
        } else {
            self.ssh_unlink(&id);
        }
        if session.token.is_empty() {
            let why = self.machines.locked.get(&id).unwrap_or(&Locked::Gone);
            let (way_out, mends) = match why {
                // It may say yes when it is asked again.
                Locked::Refused(_) => (WayOut::None, Mends::Asking),
                Locked::ElsewhereKept | Locked::Gone => (WayOut::Pair, Mends::Pairing),
            };
            return shut(Shut::Blocked(why.to_string(), way_out), mends);
        }
        if ssh {
            match self.ssh_door(&id) {
                Ok(door) => session.origin = door,
                Err(error) => return shut(Shut::Later(error.to_string()), Mends::Ssh),
            }
        }
        let origin = session.origin.clone();
        (origin, Route::paired(&saved, session), None)
    }

    /// SSH gets to a saved machine again. Its own way is begun if that was all that it lacked. A
    /// Keychain that refused the token is asked again only if the person `asked` for this connection.
    pub(super) fn ssh_mends_own_way(&mut self, environment_id: &str, asked: bool) {
        let shut = { self.screen_of(environment_id) }.and_then(|main| main.own_shut.as_ref());
        if shut.is_some_and(|shut| asked || shut.mends == Mends::Ssh) {
            self.begin_own_way(environment_id);
        }
    }

    /// Begins the server's own way where that could not be done before: SSH is up, or the person
    /// asked. The Keychain is asked for the token once more. The connection over the account stays
    /// until that way works.
    pub(crate) fn begin_own_way(&mut self, environment_id: &str) {
        let main = self.screen_of_mut(environment_id);
        let shut = main.and_then(|main| main.own_shut.as_mut());
        let Some(shut) = shut.filter(|shut| !shut.asking) else {
            return;
        };
        shut.asking = true;
        let id = environment_id.to_owned();
        let made = self.machines.times_paired(&id);
        let asked = id.clone();
        self.keep(
            None,
            move |store| store.open(&asked),
            move |app, opened, _| {
                // Paired or connected anew meanwhile: that has another screen.
                if app.machines.times_paired(&id) != made {
                    return;
                }
                let Some(main) = app.screen_of_mut(&id) else {
                    return;
                };
                let saved = main.sharing.saved.clone();
                if let Some(shut) = &mut main.own_shut {
                    shut.asking = false;
                }
                let session = match opened {
                    Some(Ok(session)) => session,
                    Some(Err(unopened)) => app.without_token(unopened),
                    // Removed, or the file cannot be read now.
                    None => return,
                };
                // Another running app paired it anew.
                if saved.as_ref() != Some(&session.origin) {
                    app.read_machines();
                    app.put_in_place(session);
                    return;
                }
                let (_, way, shut) = app.own_way(session);
                if let Some(main) = app.screen_of_mut(&id) {
                    main.own_shut = shut;
                    main.act(Action::Own(way));
                }
            },
        );
    }

    /// Why the own way of a server is not used, for its row: unless `said` says it already, or the
    /// row says how it is with SSH.
    pub(crate) fn own_way_words(&self, machine: &Machine, said: Option<&str>) -> Option<Unused> {
        let id = &machine.environment_id;
        let shut = self.screen_of(id)?.own_shut.as_ref()?;
        let elsewhere =
            said == Some(&shut.reason) || self.ssh.trouble(id).is_some() || self.ssh.connecting(id);
        let way = self.way_label(machine, &machine.origin);
        (!elsewhere).then(|| Unused {
            words: format!("{way} is not used. {}", shut.reason),
            pair: shut.mends == Mends::Pairing,
        })
    }

    /// The saved way over the account, where it is of who is signed in here. Not to the server of
    /// this computer, which needs none.
    fn wanted_second_way(&self, environment_id: &str) -> Option<String> {
        let account = self.connect_account()?;
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == environment_id)?;
        let way = self.second_way(machine)?;
        let good = !self.is_over(account, way)
            && self.server_of_this_computer().as_deref() != Some(environment_id);
        good.then(|| way.to_owned())
    }

    /// "Add route" went well.
    pub(super) fn say_way_added(&mut self, environment_id: &str) {
        let mut known = self.machines.known.iter();
        let Some(saved) = known.find(|one| one.environment_id == environment_id) else {
            return;
        };
        // A screen hears of a new name before the list is read again.
        let screen = self.screen_of(environment_id);
        let label = screen.map_or(&saved.label, |main| &main.environment);
        let words =
            format!("{label} falls back to Talia Connect when its other routes are unreachable.");
        self.notify_shown(Notice::success("Talia Connect route added").text(words));
    }
}

impl Main {
    /// For a scene.
    pub(crate) fn shuts_own_way(&mut self, reason: &str) {
        self.own_shut = Some(OwnShut {
            reason: reason.to_owned(),
            mends: Mends::Asking,
            asking: false,
        });
    }

    /// Whether there may be a better way than the one the server is reached over.
    pub(super) fn is_on_another_way(&self) -> bool {
        let way = self.view.way.as_ref();
        way.is_some_and(|way| self.sharing.saved.as_ref() != Some(&way.saved))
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
