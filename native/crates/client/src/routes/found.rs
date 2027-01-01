//! The addresses that a machine tells itself ("found automatically"): its home network and Tailscale
//! (`mergeLearnedRoutes` in upstream's `connection/routes.ts`). `tests/upstream/routes_found.mjs`
//! runs that code.
//!
//! They are used with the person's account, each with a session of its own that the account opens or
//! that pairing with the address gave, so they go with the way over it. A server that was paired by
//! its address, with a session that is bound to this device's key, gives a session for each itself
//! ([`Beside`]), as does one that is reached over SSH, and those go with that way. Upstream uses a paired token at other addresses than
//! the one it was given for; here no token goes to another address. None of this is in the saved
//! servers: what is lost is told again.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Host, Url};

use super::{Kind, same_address};
use crate::access::is_account_only;
use crate::connect::over_connect;
use crate::transport::{Over, is_at_home, is_tailscales};

/// So many different addresses of one machine are taken at most: each is one to try.
pub(crate) const MOST: usize = 16;

/// An address the machine told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub origin: String,
    /// It is on the machine's Tailscale: the number alone does not say that.
    #[serde(default)]
    pub tailscale: bool,
    /// It was told where somebody in between could change it. So it is used over Tailscale's own
    /// interface alone, also when it is encrypted: a name of Tailscale's can be open to all, and be
    /// anybody's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// With `held`: nobody in between could change it all the same, as it came over SSH. That is said of
    /// the address alone: what is heard there counts by whether it is encrypted, as anywhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sure: bool,
    /// Only what the machine's account opens gets in there (`accountOnly`, talia's own): it takes no
    /// code, and no session that a pairing gave.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_only: bool,
}

impl Found {
    #[must_use]
    pub fn kind(&self) -> Kind {
        match Kind::of(&self.origin) {
            Kind::Loopback => Kind::Loopback,
            _ if self.tailscale => Kind::Tailnet,
            kind => kind,
        }
    }

    fn is_plain(&self) -> bool {
        !self.origin.starts_with("https:")
    }

    /// Where it lies as far as the address says. Tailscale has names and numbers of its own; the
    /// number of an IPv4 address alone does not say that it is one. Any other name may be one at
    /// home, which its numbers say at each connection. None: a number anywhere else.
    fn lies(&self) -> Option<Over> {
        let url = Url::parse(&self.origin).ok()?;
        let ip: IpAddr = match url.host()? {
            Host::Domain(name) if name.trim_end_matches('.').ends_with(".ts.net") => {
                return Some(Over::Tailscale);
            }
            Host::Domain(_) => return Some(Over::Home),
            Host::Ipv4(ip) => ip.into(),
            Host::Ipv6(ip) => ip.into(),
        };
        let ip = ip.to_canonical();
        if is_tailscales(ip) && (ip.is_ipv6() || self.tailscale) {
            return Some(Over::Tailscale);
        }
        is_at_home(ip).then_some(Over::Home)
    }

    /// Whether the person is asked before it is used. Over plain HTTP whoever is in between reads
    /// all of it, and can change it.
    #[must_use]
    pub fn asks(&self) -> bool {
        self.is_plain() && self.lies() == Some(Over::Home)
    }

    /// Whether it is a name: only its numbers say whether it lies at home.
    #[must_use]
    pub fn is_name(&self) -> bool {
        let url = Url::parse(&self.origin).ok();
        url.is_some_and(|url| matches!(url.host(), Some(Host::Domain(_))))
    }

    /// Whether it is ever used by itself. What nothing encrypts is not, outside of the home network
    /// and Tailscale, and the person is not asked either. They can pair it by hand.
    pub(crate) fn is_used(&self) -> bool {
        !self.is_plain() || self.lies().is_some()
    }

    /// Whether it is one at home that nothing encrypts. An app from before did not write down how an
    /// address was told, and of what it kept only these are used further: the others are told again.
    pub(crate) fn stays_from_before(&self) -> bool {
        self.over() == Some(Over::Home)
    }

    /// Over what alone the connection may really go: another network may answer for the name or have
    /// the number. None: over anything, as it is encrypted.
    pub(crate) fn over(&self) -> Option<Over> {
        if self.held {
            return Some(Over::Tailscale);
        }
        self.is_plain().then(|| self.lies().unwrap_or(Over::Home))
    }

    /// The same where somebody in between could change what was told. None: it is not used at all,
    /// as nothing says whose the address is. The person can add it by hand.
    fn in_doubt(self) -> Option<Self> {
        if self.is_plain() {
            return Some(self);
        }
        let held = self.lies() == Some(Over::Tailscale);
        held.then_some(Self { held, ..self })
    }

    /// The same of one that was told over SSH: one of Tailscale's goes over its own interface alone.
    fn over_ssh(self) -> Self {
        let held = self.lies() == Some(Over::Tailscale);
        Self {
            held,
            sure: held,
            ..self
        }
    }

    /// Whether somebody in between could have changed it, so that it may be of another machine.
    pub(crate) fn is_doubted(&self) -> bool {
        self.held && !self.sure
    }
}

/// An address of a server that was paired by its address, which it told itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Beside {
    pub found: Found,
    /// The saved way that it goes with.
    pub own: String,
}

/// What is known of a machine beside its saved ways.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FoundWays {
    /// The saved way over the account with which they are used. With another one they are nothing.
    pub account: String,
    pub found: Vec<Found>,
    /// Every way as the person put them in order last, saved or not. Empty: they never did.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    /// An app from before kept the `found` ones, and the machine's list was not heard over the account
    /// since.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_before: bool,
    /// Those that this device was paired with directly. They stay ways when the machine does not
    /// tell them any more. The store has them, with what opens them.
    #[serde(skip)]
    pub paired: Vec<Found>,
    /// Those that need no account: this device was given a session for each, or the person is asked
    /// first. The store has them, with what opens them.
    #[serde(skip)]
    pub beside: Vec<Beside>,
    /// Those that the machine tells over SSH and that the person took away. The store knows it.
    #[serde(skip)]
    pub removed: Vec<Found>,
    /// The machine tells an address on Tailscale over SSH, and its server is too old to give this
    /// device a session for it.
    #[serde(skip)]
    pub older: bool,
}

impl FoundWays {
    /// Whether this device was paired with this address directly.
    #[must_use]
    pub fn is_paired(&self, origin: &str) -> bool {
        self.paired.iter().any(|one| one.origin == origin)
    }

    /// Whether the machine tells this address for the devices of its account alone. A pairing from
    /// before opens nothing there while it does.
    #[must_use]
    pub fn is_account_only(&self, origin: &str) -> bool {
        { self.found.iter() }.any(|one| one.origin == origin && one.account_only)
    }

    /// Whether it is used without the account, and without that the person paired it.
    #[must_use]
    pub fn is_beside(&self, origin: &str) -> bool {
        self.beside.iter().any(|one| one.found.origin == origin)
    }

    /// All of them, each once.
    pub fn all(&self) -> impl Iterator<Item = &Found> {
        let beside = self.beside.iter().map(|one| &one.found);
        let told = { self.found.iter() }.filter(|one| !self.is_beside(&one.origin));
        let others = beside
            .chain(told)
            .filter(|one| !self.is_paired(&one.origin));
        self.paired.iter().chain(others)
    }

    /// Those that go with one of the `saved` ways. `account`: the one over the account is there.
    fn with(&self, saved: &[String], account: bool) -> Vec<&Found> {
        let is_there = |found: &Found| {
            let mut beside = self.beside.iter();
            let of_account = |one: &Found| one.origin == found.origin;
            beside.any(|one| one.found.origin == found.origin && saved.contains(&one.own))
                || account
                    && (self.paired.iter().any(of_account) || self.found.iter().any(of_account))
        };
        self.all().filter(|one| is_there(one)).collect()
    }

    /// The machine tells these now. What it does not tell any more goes. `opens`: it is connected
    /// over the account, so that new ones are taken. `all`: to a session of the account. Any other is
    /// not told the addresses for the account alone, so the known ones stay. False when nothing is
    /// different.
    pub(crate) fn hear(
        &mut self,
        endpoints: &Value,
        account: &str,
        opens: bool,
        all: bool,
    ) -> bool {
        let before = self.clone();
        let told = read(endpoints);
        if self.account != account {
            self.found.clear();
            self.paired.clear();
        }
        let known = std::mem::take(&mut self.found);
        let now = |origin: &str| told.iter().find(|one| one.origin == origin).cloned();
        let stays = |one: &Found| (!all && one.account_only).then(|| one.clone());
        let mut found: Vec<Found> = { known.iter() }
            .filter_map(|one| now(&one.origin).or_else(|| stays(one)))
            .collect();
        if opens {
            for one in &told {
                if !found.contains(one) {
                    found.push(one.clone());
                }
            }
        }
        account.clone_into(&mut self.account);
        self.found = found;
        *self != before
    }

    /// The ways to the machine that are not saved, with the place of each in the whole list. One that
    /// the person put in its place stays there, next to what it was put behind. Any other is behind
    /// those of its kind and before what is farther (`insertRoute`). Where the person put Talia
    /// Connect before others, they come behind it, which is different from upstream: there they go
    /// before it all the same. None whose way they go with is not among the `saved` ones.
    #[must_use]
    pub fn among(&self, saved: &[String]) -> Vec<(usize, &Found)> {
        let account = saved.iter().position(|one| *one == self.account);
        let account = account.filter(|_| over_connect(&self.account));
        // The person's own way to an address goes before.
        let own = |one: &Found| saved.iter().any(|way| same_address(way, &one.origin));
        let placed = |one: &Found| self.order.iter().position(|way| *way == one.origin);
        let mut found = self.with(saved, account.is_some());
        found.retain(|one| !own(one));
        // Those without a place last, in the order in which they were told.
        found.sort_by_key(|one| placed(one).unwrap_or(usize::MAX));
        let mut all: Vec<(&str, Kind, Option<&Found>)> = { saved.iter() }
            .map(|way| (way.as_str(), Kind::of(way), None))
            .collect();
        for one in found {
            let at = placed(one)
                .and_then(|place| self.beside(place, &all))
                .unwrap_or_else(|| {
                    // Talia Connect is the farthest, so it stands before another saved way only where
                    // the person wants it so.
                    let before_another = account.is_some_and(|account| account + 1 < saved.len());
                    let first = { all.iter() }.position(|(way, ..)| *way == self.account);
                    let from = first.filter(|_| before_another);
                    let from = from.map_or(0, |at| at + 1);
                    let mut behind = all.iter().skip(from);
                    let farther = behind.position(|(_, kind, _)| kind.rank() > one.kind().rank());
                    farther.map_or(all.len(), |at| from + at)
                });
            all.insert(at, (one.origin.as_str(), one.kind(), Some(one)));
        }
        { all.into_iter().enumerate() }
            .filter_map(|(at, (_, _, found))| Some((at, found?)))
            .collect()
    }

    /// Where in `all` the way with this place in the person's order goes: behind the nearest of those
    /// before it that is there, or before the nearest of those behind it.
    fn beside(&self, place: usize, all: &[(&str, Kind, Option<&Found>)]) -> Option<usize> {
        let there = |way: &String| all.iter().position(|(one, ..)| one == way);
        let (before, behind) = self.order.split_at(place);
        let after = before.iter().rev().find_map(there).map(|at| at + 1);
        after.or_else(|| behind.iter().find_map(there))
    }
}

/// Whether the machine tells any address there that this device ever uses.
pub(crate) fn tells_any(endpoints: &Value) -> bool {
    !read(endpoints).is_empty()
}

/// The addresses in `directEndpoints` that this device ever uses, each once, and [`MOST`] of them.
pub(crate) fn read(endpoints: &Value) -> Vec<Found> {
    let mut told: Vec<Found> = Vec::new();
    for one in endpoints.as_array().into_iter().flatten() {
        let Some(url) = { one["httpBaseUrl"].as_str() }.and_then(|url| Url::parse(url).ok()) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let origin = url.origin().ascii_serialization();
        // One such as 127.0.0.1 is whichever device opens it: it does not lead to the machine from
        // anywhere else.
        if Kind::of(&origin) == Kind::Loopback {
            continue;
        }
        let tailscale = one["kind"] == "tailnet";
        let account_only = is_account_only(one);
        let is_full = told.len() >= MOST;
        match told.iter_mut().find(|known| known.origin == origin) {
            Some(known) => {
                known.tailscale |= tailscale;
                known.account_only &= account_only;
            }
            None if is_full => {}
            None => {
                // The machine may say later on that it is Tailscale's.
                let at_best = Found {
                    origin,
                    tailscale: true,
                    held: false,
                    sure: false,
                    account_only,
                };
                if at_best.is_used() {
                    told.push(Found {
                        tailscale,
                        ..at_best
                    });
                }
            }
        }
    }
    told.retain(Found::is_used);
    told
}

/// The same from a connection on which somebody in between could change them.
pub(crate) fn read_in_doubt(endpoints: &Value) -> Vec<Found> {
    let told = read(endpoints).into_iter();
    told.filter_map(Found::in_doubt).collect()
}

/// The same over SSH: nobody in between can change them.
pub(crate) fn read_over_ssh(endpoints: &Value) -> Vec<Found> {
    { read(endpoints).into_iter() }
        .map(Found::over_ssh)
        .collect()
}

#[cfg(test)]
mod tests;
