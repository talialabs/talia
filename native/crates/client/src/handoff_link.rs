//! "Link and move" of the hand-off card (`HandoffRequestCard.tsx`, `linkableMachines`,
//! `handoffLinkCandidates`, `linkRequestFailureMessage`): which machines this app can link the
//! thread's server to, what links them, and what is said when it fails.
//!
//! The pairing code is made on the other machine, goes into [`link`] once and is kept nowhere.

use std::time::Duration;

use serde_json::{Value, json};
use url::{Host, Url};

use crate::Refusal;
use crate::access;
use crate::client::Call;
use crate::commits::refusal_words;
use crate::handoff::{Link, Target};

/// The other machine is reached and asked while the server answers.
const LINKING: Duration = Duration::from_secs(2 * 60);

/// Of a code that could not be made (`PeerPairingCodeError`).
pub const NOT_ALLOWED: &str =
    "Your session there cannot create pairing codes. Paste a code from there instead.";
pub const UNAVAILABLE: &str =
    "Could not get a pairing code from there. Paste a code from there instead.";

/// Of a link that failed for a reason that is not said, as it could repeat what was sent.
pub const FAILED: &str = "Could not answer the request. Try again.";

/// A server this app is connected to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub environment_id: String,
    pub label: String,
    /// Where another server may reach it, the preferred first.
    pub urls: Vec<String>,
}

/// Where another server may reach a machine: what it reports about itself, then the addresses
/// this app reaches it at. An address of this device names whichever server opens it, and is none.
#[must_use]
pub fn urls(config: &Value, origins: &[&str]) -> Vec<String> {
    let reported = (config["directEndpoints"].as_array().into_iter())
        .flatten()
        // No other server gets in there.
        .filter(|one| !crate::access::is_account_only(one))
        .filter_map(|one| one["httpBaseUrl"].as_str());
    let mut found: Vec<String> = Vec::new();
    for url in reported.chain(origins.iter().copied()) {
        if !this_device(url) && !found.iter().any(|one| one == url) {
            found.push(url.to_owned());
        }
    }
    found
}

/// `isLoopbackUrl`, which is narrower than [`crate::access::loopback`].
fn this_device(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    match url.host() {
        Some(Host::Domain(name)) => name.trim_end_matches('.') == "localhost",
        Some(Host::Ipv4(address)) => address.octets()[0] == 127,
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

/// The machines the card offers to link: connected ones the thread's server has no link to, which
/// the server did not offer either, and which another server can reach. `links` are the thread's
/// server's; one that has expired no longer counts.
#[must_use]
pub fn linkable<'a>(
    machines: &'a [Machine],
    thread_server: &str,
    links: &[Link],
    options: &[Target],
) -> Vec<&'a Machine> {
    (machines.iter())
        .filter(|one| {
            let id = one.environment_id.as_str();
            id != thread_server
                && !one.urls.is_empty()
                && !(links.iter()).any(|link| link.environment_id == id && link.status != "expired")
                && !options.iter().any(|option| option.environment_id == id)
        })
        .collect()
}

/// Links the thread's server to `machine`, with a code made there. The link is made only when the
/// server that answers is that machine. Sent once: the code is used up.
#[must_use]
pub fn link(machine: &Machine, code: &str, access: &str) -> Option<Call> {
    let (first, others) = machine.urls.split_first()?;
    let mut payload = json!({
        "url": first,
        "pairingCode": code,
        "access": access,
        "expectedEnvironmentId": machine.environment_id,
        "expectedLabel": machine.label,
    });
    if !others.is_empty() {
        payload["alternateUrls"] = json!(others);
    }
    Some(
        Call::change("peerLinks.link", payload)
            .within(LINKING)
            .private(),
    )
}

/// What a failed [`link`] says. Only the server's words about the session or the request are
/// passed on: anything else could repeat what was sent.
#[must_use]
pub fn link_failure(refusal: &Refusal) -> String {
    let own = matches!(
        refusal.tag.as_str(),
        "EnvironmentAuthorizationError" | "PeerLinkRequestError"
    );
    match own && !refusal.text.trim().is_empty() {
        true => refusal_words(refusal),
        false => FAILED.to_owned(),
    }
}

/// What a code that was not made says.
#[must_use]
pub fn code_failure(refusal: &Refusal) -> &'static str {
    match refusal.text.as_str() {
        access::NOT_ALLOWED => NOT_ALLOWED,
        _ => UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests;
