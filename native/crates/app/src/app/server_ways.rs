//! A server that is reached in several ways. Which there are is in the saved servers; which one is
//! used is the client's to say ([`talia_native_client::client::InUse`]), and nothing here chooses.
//!
//! The one way beside a server's own is that over the person's Talia Connect account. It comes only
//! when somebody presses "Add route", as upstream's `CloudEnvironmentConnectRows` has it, and goes
//! with the sign-in and with the link, alone: the server stays, with its own way and its screen.

use std::collections::HashMap;
use std::slice;

use talia_native_client::connect::{Account, over_connect};
use talia_native_client::connection::State as Connection;
use talia_native_client::routes::Kind;
use talia_native_client::{Action, Left, Machine, Route, machines_map, routes};

use super::connect::{InAccount, is_of_account};
use super::notices::Notice;
use super::{App, Main};

/// The addresses of the ways to each server, in the order they are tried.
pub(super) type Ways = HashMap<String, Vec<String>>;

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
            let machine = wanted.as_ref().map(|_| self.machine_of_account(&id));
            // Nobody is signed in by now: there is no way.
            let machine = machine.and_then(Result::ok);
            let way = { wanted.zip(machine) }.map(|(saved, one)| Route::over_connect(&saved, one));
            let saved = way.as_ref().map(|way| way.saved().to_owned());
            if let Some(main) = self.screen_of_mut(&id)
                && main.second_way != saved
            {
                main.second_way = saved;
                main.act(Action::Account(way));
            }
        }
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
