//! The addresses that a machine tells itself ("found automatically"): its home network and Tailscale
//! (`mergeLearnedRoutes` in upstream's `connection/routes.ts`). `tests/upstream/routes_found.mjs`
//! runs that code.
//!
//! They are used with the person's account alone, each with a session of its own that the account
//! opens, so they go with the way over it. Upstream also uses a paired token at other addresses than
//! the one it was given for; here no token goes to another address. None of this is in the saved
//! servers: what is lost is told again.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Host, Url};

use super::{Kind, same_address};
use crate::connect::over_connect;
use crate::transport::is_tailscales;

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

    /// Whether the person is asked before it is used. Over plain HTTP whoever is in between reads
    /// all of it, and can change it. Tailscale encrypts what goes to its own numbers and names; the
    /// number of an IPv4 address alone does not say that it is one.
    #[must_use]
    pub fn asks(&self) -> bool {
        let by_tailscale = || {
            let url = Url::parse(&self.origin).ok()?;
            Some(match url.host()? {
                Host::Domain(name) => name.trim_end_matches('.').ends_with(".ts.net"),
                Host::Ipv4(ip) => self.tailscale && is_tailscales(ip.into()),
                Host::Ipv6(ip) => is_tailscales(ip.into()),
            })
        };
        self.is_plain() && !by_tailscale().unwrap_or(false)
    }

    /// Whether Tailscale is all that encrypts it. Then it is used only while the connection really
    /// goes over that: another network may answer for the name or have the number.
    pub(crate) fn needs_tailscale(&self) -> bool {
        self.is_plain() && !self.asks()
    }
}

/// What is known of a machine beside its saved ways.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FoundWays {
    /// The saved way over the account with which they are used. With another one they are nothing.
    pub account: String,
    pub found: Vec<Found>,
}

impl FoundWays {
    /// The machine tells these now. What it does not tell any more goes. `opens`: it is connected
    /// over the account, so that new ones are taken. False when nothing is different.
    pub(crate) fn hear(&mut self, endpoints: &Value, account: &str, opens: bool) -> bool {
        let before = self.clone();
        let told = read(endpoints);
        let known = match self.account == account {
            true => std::mem::take(&mut self.found),
            false => Vec::new(),
        };
        let now = |origin: &str| told.iter().find(|one| one.origin == origin).cloned();
        let mut found: Vec<Found> = known.iter().filter_map(|one| now(&one.origin)).collect();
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

    /// The ways to the machine that are not saved, with the place of each in the whole list: behind
    /// those of its kind and before what is farther (`insertRoute`). None while the way over the
    /// account they are used with is not among the `saved` ones.
    #[must_use]
    pub fn among(&self, saved: &[String]) -> Vec<(usize, &Found)> {
        if !saved.contains(&self.account) || !over_connect(&self.account) {
            return Vec::new();
        }
        let mut kinds: Vec<Kind> = saved.iter().map(|one| Kind::of(one)).collect();
        let mut among: Vec<(usize, &Found)> = Vec::new();
        for one in &self.found {
            // The person's own way to this address goes before.
            if saved.iter().any(|way| same_address(way, &one.origin)) {
                continue;
            }
            let kind = one.kind();
            let farther = kinds.iter().position(|other| other.rank() > kind.rank());
            let at = farther.unwrap_or(kinds.len());
            kinds.insert(at, kind);
            for (place, _) in &mut among {
                *place += usize::from(*place >= at);
            }
            among.push((at, one));
        }
        among.sort_by_key(|(at, _)| *at);
        among
    }
}

/// The addresses in `directEndpoints` that another device can use, each once, and [`MOST`] of them.
fn read(endpoints: &Value) -> Vec<Found> {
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
        match told.iter_mut().find(|known| known.origin == origin) {
            Some(known) => known.tailscale |= tailscale,
            None if told.len() < MOST => told.push(Found { origin, tailscale }),
            None => {}
        }
    }
    told
}

#[cfg(test)]
mod tests;
