//! What the file of the paired servers will say once everything that was asked of the store is
//! written. The store answers later where the Keychain asks or another running app holds the lock
//! ([`super::keeping`]), and a sign-in that it did not take is held to be saved again. Whoever asks
//! the file alone meanwhile decides by what was: so the changes are kept in their order, without
//! the tokens, and laid over the file by the rules by which the store makes them.
//!
//! What a Talia Connect account changes by itself, and the order of a server's ways, are not among
//! them: neither takes the place of a way that a person paired.

use rune::Tx;
use talia_native_client::routes::{self, place, same_address};
use talia_native_client::ssh::over_ssh;
use talia_native_client::{Machine, Session, Store};

use super::server_ways::Ways;
use super::{App, Screen};

/// What was asked of the store and is not answered yet.
pub(super) enum Change {
    /// [`Store::save_for`], and then `shown` is the current one again.
    Save {
        environment_id: String,
        origin: String,
        meant: Option<String>,
        shown: Option<String>,
    },
    /// [`Store::choose`], also as part of [`Store::switch`].
    Choose(String),
    /// [`Store::remove`].
    Remove(String),
    /// [`Store::add_way`].
    AddWay {
        environment_id: String,
        origin: String,
    },
    /// [`Store::remove_way`].
    RemoveWay {
        environment_id: String,
        origin: String,
    },
}

impl Change {
    /// The server that is on its way into the file.
    pub(super) fn saves(&self) -> Option<&str> {
        match self {
            Self::Save { environment_id, .. } => Some(environment_id),
            _ => None,
        }
    }

    pub(super) fn removes(&self, id: &str) -> bool {
        matches!(self, Self::Remove(removed) if removed == id)
    }
}

/// The saved servers as they will be.
struct Soon {
    /// Each with the addresses of its ways, in the order they are tried.
    servers: Vec<(String, Vec<String>)>,
    current: Option<String>,
}

impl Soon {
    fn ways(&self, id: &str) -> Option<&[String]> {
        let found = self.servers.iter().find(|(of, _)| of == id);
        found.map(|(_, ways)| ways.as_slice())
    }

    fn ways_mut(&mut self, id: &str) -> Option<&mut Vec<String>> {
        let found = self.servers.iter_mut().find(|(of, _)| of == id);
        found.map(|(_, ways)| ways)
    }

    /// A way that was paired, in the place of the one that gives way to it.
    fn pair(&mut self, id: &str, origin: &str, meant: Option<&str>) {
        let Some(ways) = self.ways_mut(id) else {
            let server = (id.to_owned(), vec![origin.to_owned()]);
            return self.servers.push(server);
        };
        if ways.iter().any(|way| way == origin) {
            return;
        }
        let gone = routes::gives_way(ways, origin, meant).map(str::to_owned);
        ways.retain(|way| Some(way) != gone.as_ref());
        add(ways, origin);
    }

    fn choose(&mut self, id: &str) {
        if self.ways(id).is_some() {
            self.current = Some(id.to_owned());
        }
    }

    fn take(&mut self, change: &Change) {
        match change {
            Change::Save {
                environment_id,
                origin,
                meant,
                shown,
            } => {
                self.pair(environment_id, origin, meant.as_deref());
                self.choose(environment_id);
                if let Some(shown) = shown {
                    self.choose(shown);
                }
            }
            Change::Choose(id) => self.choose(id),
            Change::Remove(id) => self.servers.retain(|(of, _)| of != id),
            Change::AddWay {
                environment_id,
                origin,
            } => {
                let refused =
                    |way: &String| same_address(way, origin) || (over_ssh(origin) && over_ssh(way));
                if let Some(ways) = self.ways_mut(environment_id)
                    && !ways.iter().any(refused)
                {
                    add(ways, origin);
                }
            }
            Change::RemoveWay {
                environment_id,
                origin,
            } => {
                // The only one goes with the server.
                if let Some(ways) = self.ways_mut(environment_id).filter(|ways| ways.len() > 1) {
                    ways.retain(|way| way != origin);
                }
            }
        }
    }
}

fn add(ways: &mut Vec<String>, origin: &str) {
    let at = place(ways.iter().map(String::as_str), origin);
    ways.insert(at, origin.to_owned());
}

impl App {
    /// [`App::keep`] for a change of the saved servers.
    pub(super) fn keep_change<T: Send + 'static>(
        &mut self,
        change: Change,
        tx: Option<&mut Tx>,
        work: impl FnOnce(&Store) -> T + Send + 'static,
        then: impl FnOnce(&mut App, T, Option<&mut Tx>) + Send + 'static,
    ) {
        self.machines.unwritten.push_back(change);
        self.keep(tx, work, move |app, result, tx| {
            // The answers come in the order they were asked for.
            app.machines.unwritten.pop_front();
            then(app, result, tx);
        });
    }

    fn soon(&self) -> Soon {
        let (known, ways) = self.store.machines_by_way();
        self.soon_after(&known, &ways)
    }

    fn soon_after(&self, known: &[Machine], ways: &Ways) -> Soon {
        let servers = known.iter().map(|one| {
            let id = one.environment_id.clone();
            let ways = { ways.get(&id).cloned() }.unwrap_or_else(|| vec![one.origin.clone()]);
            (id, ways)
        });
        let current = known.iter().find(|one| one.current);
        let mut soon = Soon {
            servers: servers.collect(),
            current: current.map(|one| one.environment_id.clone()),
        };
        for change in &self.machines.unwritten {
            soon.take(change);
        }
        // As the store has it: another one where the last shown is gone or off.
        let is_on = |id: &String| soon.ways(id).is_some() && !self.is_switched_off(id);
        let mut all = soon.servers.iter().map(|(id, _)| id);
        let current = { soon.current.as_ref().filter(|id| is_on(id)) }
            .or_else(|| all.find(|id| is_on(id)))
            .cloned();
        soon.current = current;
        for (session, replaces) in self.machines.held() {
            soon.pair(&session.environment_id, &session.origin, replaces);
        }
        soon
    }

    /// The server that the file names as the one shown last, once everything is written.
    pub(super) fn current_soon(&self) -> Option<String> {
        self.soon().current
    }

    /// The address of the way that a server's new pairing takes the place of, when none of its ways
    /// is at that address: the one that was `meant`, else as the store chooses. Whoever answers
    /// there can claim any id, so the person is asked first.
    pub(super) fn gives_way(&self, session: &Session, meant: Option<&str>) -> Option<String> {
        let soon = self.soon();
        let ways = soon.ways(&session.environment_id)?;
        if ways.contains(&session.origin) {
            return None;
        }
        let gone = |meant| routes::gives_way(ways, &session.origin, meant);
        { meant.and_then(|meant| gone(Some(meant))) }
            .or_else(|| gone(None))
            .or_else(|| ways.first().map(String::as_str))
            .map(str::to_owned)
    }

    /// [`App::gives_way`] for what was asked on the pairing screen, where "Pair again" of one way may
    /// have led.
    pub(super) fn gives_way_asked(&self, session: &Session) -> Option<String> {
        let again = match &self.screen {
            Screen::Pairing(pairing) => pairing.again.as_ref(),
            Screen::Main(_) => None,
        };
        let meant = again.filter(|(of, _)| *of == session.environment_id);
        self.gives_way(session, meant.map(|(_, way)| way.as_str()))
    }

    /// Whether the pairing screen has somewhere to go back to. Asked for each picture: it goes by
    /// what was read of the file last.
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        let soon = self.soon_after(&self.machines.known, &self.machines.ways);
        let mut all = soon.servers.iter();
        all.any(|(id, _)| !self.is_switched_off(id))
    }
}
