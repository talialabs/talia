//! The ways to a paired server in the file. An entry has the address and token of one, the first of
//! the server's own (one over Talia Connect only where there is no other), as every version of this
//! app wrote them. With more than one there is also the list of all of them, in the order they are
//! tried: an app from before reads the entry as it always did and does not know the others, which
//! are gone once it writes the file.

use serde::Serialize;
use serde_json::Value;

use super::{Session, Token};
use crate::connect::{no_token, over_connect};
use crate::routes::{gives_way, place, same_address};
use crate::ssh::over_ssh;

/// What came of one more way for a server ([`super::Store::add_way`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    Saved,
    /// There is one at this address already, which stays as it is.
    Known,
    /// There is one over SSH already, and this app keeps how to get there once for a machine.
    OverSsh,
    /// The server is not saved any more.
    Gone,
}

/// A way to a server. The token is empty where the entry has it, and for one over Talia Connect.
pub(super) struct Way {
    pub(super) origin: String,
    pub(super) token: Token,
}

/// A paired server in the file.
pub(super) struct Entry {
    pub(super) session: Session,
    /// In the order they are tried. Empty when that of the session is the only one.
    ways: Vec<Way>,
}

impl From<Session> for Entry {
    fn from(session: Session) -> Self {
        Self {
            session,
            ways: Vec::new(),
        }
    }
}

/// An entry as the file has it. Only the store can write one, so that a token is not had by
/// writing a session out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Written<'a> {
    origin: &'a str,
    environment_id: &'a str,
    label: &'a str,
    token: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    routes: Vec<WrittenWay<'a>>,
}

#[derive(Serialize)]
struct WrittenWay<'a> {
    origin: &'a str,
    /// As in the entry, an empty one is in the Keychain. None is that of the entry, or there is
    /// none.
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<&'a str>,
}

impl Serialize for Entry {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let Session {
            origin,
            environment_id,
            label,
            token,
        } = &self.session;
        let routes = { self.ways.iter() }
            .map(|way| WrittenWay {
                origin: &way.origin,
                token: (way.origin != *origin && !over_connect(&way.origin))
                    .then_some(way.token.0.as_str()),
            })
            .collect();
        let written = Written {
            origin,
            environment_id,
            label,
            token: &token.0,
            routes,
        };
        written.serialize(to)
    }
}

impl Entry {
    /// None when the entry cannot be understood. A way that cannot is left out.
    pub(super) fn read(entry: Value) -> Option<Self> {
        let ways = { entry["routes"].as_array().into_iter().flatten() }
            .filter_map(|way| {
                Some(Way {
                    origin: way["origin"].as_str()?.to_owned(),
                    token: way["token"].as_str().unwrap_or_default().into(),
                })
            })
            .collect();
        let session = serde_json::from_value(entry).ok()?;
        let mut entry = Self { session, ways };
        entry.settle();
        Some(entry)
    }

    /// After a change: every way once, that of the session among them, and it is the first of the
    /// server's own, or over the account when there is no other.
    fn settle(&mut self) {
        let mut seen = Vec::new();
        self.ways.retain(|way| {
            let new = !seen.contains(&way.origin);
            seen.push(way.origin.clone());
            new
        });
        if !seen.contains(&self.session.origin) {
            self.insert(self.session.origin.clone(), Token::default());
        }
        let own = self.ways.iter_mut().find(|way| !over_connect(&way.origin));
        if let Some(own) = own.filter(|way| way.origin != self.session.origin) {
            let origin = std::mem::replace(&mut self.session.origin, own.origin.clone());
            let token = std::mem::replace(&mut self.session.token, std::mem::take(&mut own.token));
            let before = self.ways.iter_mut().find(|way| way.origin == origin);
            if let Some(before) = before.filter(|way| !over_connect(&way.origin)) {
                before.token = token;
            }
        }
        if self.ways.len() < 2 {
            self.ways.clear();
        }
    }

    fn insert(&mut self, origin: String, token: Token) {
        let at = place(self.ways.iter().map(|way| way.origin.as_str()), &origin);
        self.ways.insert(at, Way { origin, token });
    }

    /// The addresses of all ways, in the order they are tried.
    pub(super) fn origins(&self) -> Vec<String> {
        if self.ways.is_empty() {
            return vec![self.session.origin.clone()];
        }
        { self.ways.iter() }.map(|way| way.origin.clone()).collect()
    }

    /// The address and token of every way that has a token of its own.
    pub(super) fn tokens(&mut self) -> impl Iterator<Item = (&str, &mut Token)> {
        let first = &self.session.origin;
        let others = { self.ways.iter_mut() }
            .filter(|way| way.origin != *first)
            .map(|way| (way.origin.as_str(), &mut way.token));
        std::iter::once((first.as_str(), &mut self.session.token))
            .chain(others)
            .filter(|(origin, _)| !over_connect(origin))
    }

    /// Takes a way by which the server was paired or given by the account, in the place of
    /// one of those before ([`gives_way`]).
    pub(super) fn take(&mut self, session: Session, meant: Option<&str>) {
        let ways = self.origins();
        let gone = gives_way(&ways, &session.origin, meant).map(str::to_owned);
        self.put(session, gone.as_deref());
    }

    /// Why the server gets no further way at this address. None: it gets one.
    pub(super) fn refuses(&self, origin: &str) -> Option<Added> {
        let ways = self.origins();
        if ways.iter().any(|way| same_address(way, origin)) {
            return Some(Added::Known);
        }
        (over_ssh(origin) && ways.iter().any(|way| over_ssh(way))).then_some(Added::OverSsh)
    }

    /// Takes one more way. The others stay as they are, each with its token.
    pub(super) fn add(&mut self, session: Session) {
        self.put(session, None);
    }

    fn put(&mut self, session: Session, gone: Option<&str>) {
        let Session {
            origin,
            label,
            token,
            ..
        } = session;
        // The name that the machine itself said goes before that in the account.
        if !over_connect(&origin) || over_connect(&self.session.origin) {
            self.session.label = label;
        }
        if self.ways.is_empty() {
            self.insert(self.session.origin.clone(), Token::default());
        }
        if self.session.origin == origin {
            self.session.token = token;
        } else if let Some(known) = self.ways.iter_mut().find(|way| way.origin == origin) {
            known.token = token;
        } else {
            self.ways.retain(|way| Some(way.origin.as_str()) != gone);
            if gone == Some(self.session.origin.as_str()) {
                self.session.origin.clone_from(&origin);
                self.session.token = token;
                self.insert(origin, Token::default());
            } else {
                self.insert(origin, token);
            }
        }
        self.settle();
    }

    /// Takes one way away. False when there is no such one, and when it is the only one.
    pub(super) fn remove(&mut self, origin: &str) -> bool {
        if !self.ways.iter().any(|way| way.origin == origin) {
            return false;
        }
        self.ways.retain(|way| way.origin != origin);
        if self.session.origin == origin {
            let next = { self.ways.iter() }.position(|way| !over_connect(&way.origin));
            let next = &mut self.ways[next.unwrap_or(0)];
            self.session.origin.clone_from(&next.origin);
            self.session.token = match over_connect(&next.origin) {
                true => no_token(),
                false => std::mem::take(&mut next.token),
            };
        }
        self.settle();
        true
    }

    /// The ways in this order. False when that does not name each of them once.
    pub(super) fn order(&mut self, origins: &[String]) -> bool {
        let mut known = self.origins();
        let mut wanted = origins.to_vec();
        known.sort();
        wanted.sort();
        if known != wanted {
            return false;
        }
        let place = |way: &Way| origins.iter().position(|origin| *origin == way.origin);
        self.ways.sort_by_key(place);
        self.settle();
        true
    }

    /// The session of every way of the server's own, in the order they are tried.
    pub(super) fn own(&self) -> Vec<Session> {
        if self.ways.is_empty() {
            let one = Some(self.session.clone()).filter(|one| !over_connect(&one.origin));
            return one.into_iter().collect();
        }
        { self.ways.iter() }
            .filter(|way| !over_connect(&way.origin))
            .map(|way| {
                let mut session = self.session.clone();
                if way.origin != session.origin {
                    session.origin.clone_from(&way.origin);
                    session.token = way.token.clone();
                }
                session
            })
            .collect()
    }

    /// Whether the server is reached over the account at this address.
    pub(super) fn over_account(&self) -> Option<&str> {
        if over_connect(&self.session.origin) {
            return Some(&self.session.origin);
        }
        let mut ways = self.ways.iter().map(|way| way.origin.as_str());
        ways.find(|origin| over_connect(origin))
    }

    /// Takes the way over the account away. False when there is no other one, and it stays.
    pub(super) fn leave_account(&mut self) -> bool {
        self.ways.retain(|way| !over_connect(&way.origin));
        self.settle();
        !over_connect(&self.session.origin)
    }
}

/// Every address of an entry of the file, also of one that cannot be read as a server, with
/// whether its token is said to be in the Keychain. None when a way does not say its address.
pub(super) fn addresses(entry: &Value) -> Option<Vec<(&str, bool)>> {
    let one = |way: &Value| way["token"].as_str() == Some("");
    let first = entry["origin"].as_str()?;
    let mut all = vec![(first, one(entry) && !over_connect(first))];
    for way in entry["routes"].as_array().into_iter().flatten() {
        let origin = way["origin"].as_str()?;
        if origin != first {
            all.push((origin, one(way) && !over_connect(origin)));
        }
    }
    Some(all)
}

#[cfg(test)]
mod tests;
