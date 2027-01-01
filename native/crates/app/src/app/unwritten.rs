//! What the file of the paired servers will say once everything that was asked of the store is
//! written. The store answers later where the Keychain asks or another running app holds the lock
//! ([`super::keeping`]), and a sign-in that it did not take is held to be saved again. Whoever asks
//! the file alone meanwhile decides by what was: so the changes are kept in their order, without
//! the tokens, and laid over the file by the rules by which the store makes them.
//!
//! What a Talia Connect account changes by itself, and the order of a server's ways, are not among
//! them: neither takes the place of a way that a person paired.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::Tx;
use talia_native_client::routes::{self, place, same_address};
use talia_native_client::ssh::over_ssh;
use talia_native_client::{Machine, Session, Store};

use super::server_ways::Ways;
use super::{App, Screen};

/// The ways whose place a new one takes: the one that was meant, and where that one may never have
/// come into the file, those whose place it was to have itself. The first that is there goes.
/// The address of the new one ends the list ([`App::gone_for`]): where none of the others is there,
/// none goes that nobody named. With an empty list the store would choose.
pub(super) type Gone = Vec<String>;

/// Whether the store took a newer token, as soon as it did: an app that closes hears no answer.
#[derive(Clone, Default)]
pub(super) struct Taken(Arc<AtomicBool>);

impl Taken {
    pub(super) fn note(&self, taken: bool) {
        self.0.store(taken, Ordering::SeqCst);
    }

    pub(super) fn is(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Whether a server has only one of the two ways: both lead to one address, or both over SSH, where
/// this app keeps how to get there once for each server.
pub(super) fn same_place(one: &str, other: &str) -> bool {
    one == other || (over_ssh(one) && over_ssh(other))
}

/// Which one that is. None of them: it is one more, and none goes that nobody named. Only a new way
/// over SSH always takes the place of one over SSH, where there is one: a server has one of those.
fn first_there<'a>(gone: &'a [String], ways: &'a [String], origin: &str) -> Option<&'a str> {
    let there = |way: &&String| ways.contains(way);
    if over_ssh(origin) && !ways.iter().any(|way| way == origin) {
        let named = gone.iter().filter(there).find(|way| over_ssh(way));
        if let Some(way) = named.or_else(|| ways.iter().find(|way| over_ssh(way))) {
            return Some(way);
        }
    }
    gone.iter().find(there).or(gone.first()).map(String::as_str)
}

/// The way that gave its place was there only after the question: nobody named it.
#[derive(Debug)]
pub(super) struct Unnamed {
    /// What was named in its stead, and is still there.
    pub(super) stays: Option<String>,
}

/// Saves a session in the place of the way that goes.
pub(super) fn save_in(
    store: &Store,
    session: &Session,
    gone: &Gone,
) -> std::io::Result<Option<Unnamed>> {
    let (_, mut ways) = store.machines_by_way();
    let ways = ways.remove(&session.environment_id).unwrap_or_default();
    let goes = first_there(gone, &ways, &session.origin);
    store.save_for(session, goes)?;
    let is = |one: &String| goes == Some(one.as_str());
    let unnamed = ways.iter().any(is) && !gone.iter().any(is);
    Ok(unnamed.then(|| Unnamed {
        stays: gone.iter().find(|way| ways.contains(way)).cloned(),
    }))
}

/// What was asked of the store and is not answered yet.
pub(super) enum Change {
    /// [`save_in`], and then `shown` is the current one again.
    Save {
        environment_id: String,
        origin: String,
        gone: Gone,
        shown: Option<String>,
        taken: Taken,
    },
    /// [`Store::choose`], also as part of [`Store::switch`].
    Choose(String),
    /// [`Store::remove`].
    Remove(String),
    /// [`Store::add_way`].
    AddWay {
        environment_id: String,
        origin: String,
        taken: Taken,
    },
    /// [`Store::remove_way`].
    RemoveWay {
        environment_id: String,
        origin: String,
    },
    /// [`Store::renew`]: the way at this address gets another token, and no way comes or goes.
    Renew {
        environment_id: String,
        origin: String,
        taken: Taken,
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

    /// Whether the session that it saves comes instead of that of this way.
    pub(super) fn comes_instead(&self, id: &str, way: &str) -> bool {
        matches!(self, Self::Save { environment_id, origin, gone, .. }
            if environment_id == id && (origin == way || gone.iter().any(|gone| gone == way)))
    }

    /// Where the way at this address gets a newer token by it, or another over SSH comes instead of
    /// one: whether the store took that.
    pub(super) fn newer_at(&self, id: &str, way: &str) -> Option<&Taken> {
        let (origin, taken) = self.writes(id)?;
        same_place(origin, way).then_some(taken)
    }

    /// The way to this server that gets a token by it, and whether the store took that. Every change
    /// that writes a token is here, and its answer goes to [`App::newer_one_has`].
    pub(super) fn writes(&self, id: &str) -> Option<(&str, &Taken)> {
        match self {
            Self::Save {
                environment_id,
                origin,
                taken,
                ..
            }
            | Self::AddWay {
                environment_id,
                origin,
                taken,
            }
            | Self::Renew {
                environment_id,
                origin,
                taken,
            } if environment_id == id => Some((origin.as_str(), taken)),
            Self::Save { .. }
            | Self::AddWay { .. }
            | Self::Renew { .. }
            | Self::Choose(_)
            | Self::Remove(_)
            | Self::RemoveWay { .. } => None,
        }
    }

    /// Whether the server is taken away, or this way to it.
    pub(super) fn removes(&self, id: &str, way: &str) -> bool {
        match self {
            Self::Remove(removed) => removed == id,
            Self::RemoveWay {
                environment_id,
                origin,
            } => environment_id == id && origin == way,
            _ => false,
        }
    }
}

/// The saved servers as they will be.
#[derive(Default)]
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
    fn pair(&mut self, id: &str, origin: &str, gone: &Gone) {
        let Some(ways) = self.ways_mut(id) else {
            let server = (id.to_owned(), vec![origin.to_owned()]);
            return self.servers.push(server);
        };
        if ways.iter().any(|way| way == origin) {
            return;
        }
        let gone =
            routes::gives_way(ways, origin, first_there(gone, ways, origin)).map(str::to_owned);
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
                gone,
                shown,
                ..
            } => {
                self.pair(environment_id, origin, gone);
                self.choose(environment_id);
                if let Some(shown) = shown {
                    self.choose(shown);
                }
            }
            Change::Choose(id) => self.choose(id),
            Change::Remove(id) => {
                self.servers.retain(|(of, _)| of != id);
                if self.current.as_ref() == Some(id) {
                    self.current = self.servers.first().map(|(id, _)| id.clone());
                }
            }
            Change::AddWay {
                environment_id,
                origin,
                ..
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
            Change::Renew { .. } => {}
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
        for (session, gone) in self.machines.held() {
            let (id, own) = (&session.environment_id, &session.origin);
            // Where another way over SSH was asked for since, and comes, that one stays.
            let comes = |way: &String| {
                let mut all = self.machines.unwritten.iter();
                all.any(|change| change.writes(id).is_some_and(|(of, _)| of == way))
            };
            let mut ways = soon.ways(id).unwrap_or_default().iter();
            if ways.any(|way| way != own && same_place(way, own) && comes(way)) {
                continue;
            }
            let gone = self.machines.without_newer(id, own, gone, 0);
            soon.pair(id, own, &gone);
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
        // Its place may have been taken by one that the list of ways does not show yet.
        let taken = |meant: &str| {
            let mut all = self.saves_of(&session.environment_id);
            let by = all
                .rfind(|(way, gone, _)| ways.contains(way) && gone.iter().any(|one| one == meant));
            by.map(|(way, ..)| way.as_str())
        };
        let meant = meant.map(|meant| match ways.iter().any(|way| way == meant) {
            true => meant,
            false => taken(meant).unwrap_or(meant),
        });
        // A way over SSH takes the place of one over SSH, whatever was meant: a file from before may
        // have more than one.
        let mut over_ssh = { ways.iter() }.filter(|way| same_place(way, &session.origin));
        let first = over_ssh.clone().next();
        if let Some(way) = over_ssh.find(|way| meant == Some(way.as_str())).or(first) {
            return Some(way.clone());
        }
        let gone = |meant| routes::gives_way(ways, &session.origin, meant);
        { meant.and_then(|meant| gone(Some(meant))) }
            .or_else(|| gone(None))
            .or_else(|| ways.first().map(String::as_str))
            .map(str::to_owned)
    }

    /// The ways to this server that are not in the file yet, in the order they were paired, each with
    /// those whose place it takes, and how many of [`State::unwritten`] were asked before it: on
    /// their way first, then those that are held, which are older than all that is on its way.
    ///
    /// [`State::unwritten`]: super::machines::State::unwritten
    fn saves_of(&self, id: &str) -> impl DoubleEndedIterator<Item = (&String, &Gone, usize)> {
        let waits =
            self.machines.unwritten.iter().enumerate().filter_map(
                move |(at, change)| match change {
                    Change::Save {
                        environment_id,
                        origin,
                        gone,
                        ..
                    } if environment_id == id => Some((origin, gone, at + 1)),
                    _ => None,
                },
            );
        let held = { self.machines.held() }
            .filter(move |(session, _)| session.environment_id == id)
            .map(|(session, gone)| (&session.origin, gone, 0));
        waits.chain(held)
    }

    /// The ways whose place this session takes once it is saved: what the question named goes,
    /// whatever the file has by then.
    pub(super) fn gone_for(&self, session: &Session) -> Gone {
        let id = &session.environment_id;
        let way = { self.machines.replaced(id).map(str::to_owned) }
            .or_else(|| self.gives_way(session, None));
        let same = way.as_ref().unwrap_or(&session.origin);
        let before = self.saves_of(id).rfind(|(way, ..)| *way == same);
        // Nobody named one that is newer than that.
        let before = before.map(|(way, gone, at)| self.machines.without_newer(id, way, gone, at));
        let before = before.unwrap_or_default();
        let own = session.origin.clone();
        way.into_iter().chain(before).chain([own]).collect()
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

#[cfg(test)]
mod tests {
    use talia_native_client::connect::over_connect;

    use super::*;

    const WAYS: [&str; 8] = [
        "http://127.0.0.1:1",
        "http://127.0.0.1:2",
        "http://192.168.1.5:3773",
        "https://one.example",
        "https://two.example",
        "http://one.ssh.invalid",
        "http://two.ssh.invalid",
        "https://abc.connect.invalid",
    ];

    fn session(id: &str, origin: &str) -> Session {
        Session {
            origin: origin.to_owned(),
            environment_id: id.to_owned(),
            label: id.to_owned(),
            token: if over_connect(origin) { "" } else { "made up" }.into(),
        }
    }

    /// As the jobs do it that the changes stand for.
    fn written(store: &Store, change: &Change) {
        match change {
            Change::Save {
                environment_id,
                origin,
                gone,
                shown,
                ..
            } => {
                save_in(store, &session(environment_id, origin), gone).unwrap();
                if let Some(shown) = shown {
                    store.choose(shown).unwrap();
                }
            }
            Change::Choose(id) => drop(store.choose(id).unwrap()),
            Change::Remove(id) => store.remove(id).unwrap(),
            Change::AddWay {
                environment_id,
                origin,
                ..
            } => drop(store.add_way(&session(environment_id, origin)).unwrap()),
            Change::RemoveWay {
                environment_id,
                origin,
            } => drop(store.remove_way(environment_id, origin).unwrap()),
            Change::Renew {
                environment_id,
                origin,
                ..
            } => drop(store.renew(&session(environment_id, origin)).unwrap()),
        }
    }

    type Seen = (Vec<(String, Vec<String>)>, Option<String>);

    fn seen(store: &Store) -> Seen {
        let (known, mut ways) = store.machines_by_way();
        let current = known.iter().find(|one| one.current);
        let current = current.map(|one| one.environment_id.clone());
        let servers = known.into_iter().map(|one| {
            let ways = ways.remove(&one.environment_id).unwrap_or_default();
            (one.environment_id, ways)
        });
        (servers.collect(), current)
    }

    /// The store and what is laid over the file have rules of their own for the same changes: they
    /// come to the same after each of many, in an order that is the same in every run.
    #[test]
    fn what_waits_is_laid_over_the_file_as_the_store_writes_it() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let mut soon = Soon::default();
        let mut state: u64 = 2027;
        let mut next = |most: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040);
            usize::try_from((state >> 33) % most as u64).unwrap()
        };
        let mut changed = [0; 6];
        for step in 0..600 {
            let id = ["one", "two", "three"][next(3)].to_owned();
            let origin = WAYS[next(WAYS.len())].to_owned();
            let kind = [0, 0, 0, 1, 2, 3, 3, 3, 4, 4, 5][next(11)];
            let change = match kind {
                0 => Change::Save {
                    environment_id: id,
                    origin,
                    gone: (0..next(3))
                        .map(|_| WAYS[next(WAYS.len())].to_owned())
                        .collect(),
                    shown: [None, Some("one"), Some("two")][next(3)].map(str::to_owned),
                    taken: Taken::default(),
                },
                1 => Change::Choose(id),
                2 => Change::Remove(id),
                // One over the account is never paired.
                3 | 5 if over_connect(&origin) => continue,
                3 => Change::AddWay {
                    environment_id: id,
                    origin,
                    taken: Taken::default(),
                },
                4 => Change::RemoveWay {
                    environment_id: id,
                    origin,
                },
                _ => Change::Renew {
                    environment_id: id,
                    origin,
                    taken: Taken::default(),
                },
            };
            let before = seen(&store);
            written(&store, &change);
            soon.take(&change);
            let after = seen(&store);
            assert_eq!(
                (soon.servers.clone(), soon.current.clone()),
                after,
                "step {step}"
            );
            changed[kind] += usize::from(before != after);
        }
        let [changed @ .., renewed] = changed;
        assert!(changed.iter().all(|&times| times > 10), "{changed:?}");
        assert_eq!(renewed, 0, "another token is no other way");
    }
}
