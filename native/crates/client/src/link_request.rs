//! A machine the agent asks to be linked to (`linkRequest.ts`, `LinkRequestCard.tsx`): what the
//! card reads, where the address leads and what answers it.
//!
//! A pairing code goes into one request, [`link`], and is not kept or printed.

use serde_json::{Value, json};
use url::Url;

use crate::client::Call;
use crate::handoff_link::Machine;
pub use crate::linking::{ACCESS, ACCESS_LIMIT, DEFAULT_ACCESS, destination};
use crate::wire::TurnItem;

pub const METHOD: &str = "peerLinks.answerRequest";

/// The other machine is reached and asked while the server answers.
const SLOW: std::time::Duration = std::time::Duration::from_secs(120);

fn access_label(access: &str) -> String {
    let named = ACCESS.iter().find(|(id, _, _)| *id == access);
    named.map_or_else(|| access.to_owned(), |(_, label, _)| (*label).to_owned())
}

/// How much an access lets agents do, the least first.
fn step(access: &str) -> Option<usize> {
    ACCESS.iter().position(|(id, _, _)| *id == access)
}

/// Whether the session, as `/api/auth/session` tells it, manages access and so may answer.
#[must_use]
pub fn may_answer(session: &Value) -> bool {
    const SCOPE: &str = "access:write";
    let key = match session["permissions"].is_array() {
        true => "permissions",
        false => "scopes",
    };
    let held = session[key].as_array();
    session["authenticated"] == true && held.is_some_and(|all| all.iter().any(|one| one == SCOPE))
}

/// Why an answer was not taken, in the web app's words (`PEER_LINK_REQUEST_FAILURE_MESSAGES`). The
/// server sends a reason and no sentence. `None` for a reason this app does not know.
#[must_use]
pub fn failure(refusal: &str) -> Option<&'static str> {
    let error: Value = serde_json::from_str(refusal).ok()?;
    Some(match error["reason"].as_str()? {
        "load_failed" => "Could not load the link request.",
        "not_found" => "This link request no longer exists.",
        "already_answered" => "This link request was already answered.",
        "record_failed" => "Could not update the link request.",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    /// Inherited by a fork: only the thread that asked can answer.
    Elsewhere,
    Linked {
        target: Option<String>,
        access: Option<String>,
    },
    Declined,
    Failed(Option<String>),
    Ended,
}

impl State {
    /// The line of a card that cannot be answered. `access` is named by [`ACCESS`].
    #[must_use]
    pub fn outcome(&self) -> String {
        match self {
            Self::Pending => String::new(),
            Self::Elsewhere => "Waiting for an answer in the original thread".to_owned(),
            Self::Linked { target, access } => {
                let linked = match target {
                    Some(target) => format!("Linked {target}"),
                    None => "Linked a machine".to_owned(),
                };
                match access {
                    Some(access) => format!("{linked} · {}", access_label(access)),
                    None => linked,
                }
            }
            Self::Declined => "Declined".to_owned(),
            Self::Failed(None) => "Could not link: the other environment refused".to_owned(),
            Self::Failed(Some(why)) => format!("Could not link: {why}"),
            Self::Ended => "Request ended".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub thread: String,
    pub state: State,
    /// The address the agent gave.
    pub url: Option<String>,
    /// The environment the agent named, which the server holds the answer to.
    pub machine: Option<String>,
    pub reason: String,
    /// The machine or the hint the agent named, for the user to recognise it.
    pub hint: Option<String>,
    /// The access the agent suggests.
    pub access: Option<String>,
}

impl Asked {
    /// What the card calls the other machine: where the address leads, never a name it answers
    /// with.
    #[must_use]
    pub fn target(&self) -> String {
        match &self.url {
            Some(url) => destination(url),
            None => "a machine".to_owned(),
        }
    }

    /// The access the dialog opens with: what the agent asks for, where that is no more than a
    /// link gets by itself. More than that the person picks.
    #[must_use]
    pub fn default_access(&self) -> &str {
        let access = self.access.as_deref();
        { access.filter(|one| step(one).is_some() && step(one) <= step(DEFAULT_ACCESS)) }
            .unwrap_or(DEFAULT_ACCESS)
    }

    /// The access the agent asks for, in words, where the dialog does not open with it.
    #[must_use]
    pub fn wished_access(&self) -> Option<String> {
        let access = self.access.as_deref()?;
        (access != self.default_access()).then(|| access_label(access))
    }

    /// What the agent asked for, in one line. `known`: what this app calls the machine it named.
    #[must_use]
    pub fn wish(&self, known: Option<&str>) -> String {
        let hint = { self.hint.as_deref() }.filter(|hint| !hint.trim().is_empty());
        let what = match (&self.url, known.or(hint)) {
            (None, Some(name)) => name.to_owned(),
            _ => self.target(),
        };
        match &self.access {
            Some(access) => format!("{what}, {}", access_label(access).to_lowercase()),
            None => what,
        }
    }
}

/// What a card's request links, before the machine is looked at (`LinkRequestTarget`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Nothing is picked yet.
    None,
    /// The machine with this id, which this app need not know.
    Machine(String),
    /// Whatever answers at an address.
    Address,
}

/// The http or https origin of an address (`originOf`).
fn origin(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

/// What a request links. `choice`: what stands picked in the list, for a request that names neither
/// a machine nor an address.
///
/// Anything can answer at an address as any machine. So an address the agent gave is a machine only
/// where this app reaches exactly one machine there, and the code then goes to the app's own
/// addresses of it.
#[must_use]
pub fn target(asked: &Asked, machines: &[Machine], choice: Option<&Target>) -> Target {
    let Some(url) = &asked.url else {
        return match (&asked.machine, choice) {
            (Some(id), _) => Target::Machine(id.clone()),
            (None, Some(choice)) => choice.clone(),
            (None, None) => Target::None,
        };
    };
    let Some(wanted) = origin(url) else {
        return Target::Address;
    };
    let mut reached = machines.iter().filter(|one| {
        let mut origins = one.urls.iter().filter_map(|url| origin(url));
        origins.any(|one| one == wanted)
    });
    match (reached.next(), reached.next()) {
        (Some(one), None) => Target::Machine(one.environment_id.clone()),
        _ => Target::Address,
    }
}

/// The words of a name with one space around each.
fn spaced(text: &str) -> String {
    let lower = text.to_lowercase();
    let words: Vec<&str> = { lower.split(|one: char| !one.is_alphanumeric()) }
        .filter(|word| !word.is_empty())
        .collect();
    format!(" {} ", words.join(" "))
}

/// How well a machine's name fits what the agent called it, the best first (`hintRank`): the same,
/// its beginning, a part of it, or named among other words ("the box on the shelf").
fn rank(label: &str, hint: &str) -> Option<u8> {
    let name = label.trim().to_lowercase();
    let hint = hint.trim().to_lowercase();
    let mine = ["my", "our", "the"].iter().find_map(|word| {
        let rest = hint.strip_prefix(word)?;
        rest.starts_with(char::is_whitespace)
            .then(|| rest.trim_start())
    });
    let wanted = mine.unwrap_or(&hint);
    if wanted.is_empty() {
        None
    } else if name == wanted {
        Some(0)
    } else if name.starts_with(wanted) {
        Some(1)
    } else if name.contains(wanted) {
        Some(2)
    } else {
        spaced(wanted).contains(&spaced(&name)).then_some(3)
    }
}

/// Puts the machines that fit the agent's words best first, and leaves the others in their order
/// (`rankMachinesByHint`).
pub fn rank_by_hint<T>(machines: &mut [T], hint: Option<&str>, label: impl Fn(&T) -> &str) {
    if let Some(hint) = hint {
        machines.sort_by_key(|one| rank(label(one), hint).unwrap_or(u8::MAX));
    }
}

/// The one machine that the agent's words name, so that the card opens on it. None where two fit
/// equally well.
#[must_use]
pub fn best<'a, T>(
    machines: &'a [T],
    hint: Option<&str>,
    label: impl Fn(&T) -> &str,
) -> Option<&'a T> {
    let hint = hint?;
    let fits = { machines.iter() }.filter_map(|one| Some((rank(label(one), hint)?, one)));
    let mut fits: Vec<(u8, &T)> = fits.collect();
    fits.sort_by_key(|(rank, _)| *rank);
    match fits.as_slice() {
        [(first, _), (second, _), ..] if first == second => None,
        [(_, one), ..] => Some(*one),
        [] => None,
    }
}

/// Nothing for a status that is newer than this app.
pub(crate) fn read(item: &TurnItem, local: bool) -> Option<Asked> {
    let state = match item.link_status.as_deref()? {
        "pending" if local => State::Pending,
        "pending" => State::Elsewhere,
        "linked" => State::Linked {
            target: (item.linked_label.clone()).or_else(|| item.url.as_deref().map(destination)),
            access: item.linked_access.clone(),
        },
        "declined" => State::Declined,
        "failed" => State::Failed(item.failure.as_str().map(str::to_owned)),
        "cancelled" => State::Ended,
        _ => return None,
    };
    Some(Asked {
        thread: item.thread_id.clone(),
        state,
        url: item.url.clone(),
        machine: item.environment_id.clone(),
        // Neither can build lines of its own on the card.
        reason: crate::one_line(item.reason.as_deref().unwrap_or_default()),
        hint: item.hint.as_deref().map(crate::one_line),
        access: item.requested_access.clone(),
    })
}

/// "Decline".
#[must_use]
pub fn decline(thread: &str, item: &str) -> Call {
    let payload = json!({
        "threadId": thread,
        "turnItemId": item,
        "answer": { "type": "decline" },
    });
    Call::change(METHOD, payload)
}

/// "Link": the server pairs with the machine at `address` with `code`. Nothing without both,
/// since the server refuses it. A `machine` the agent named goes along, so that the server notices
/// an address that leads to another one.
#[must_use]
pub fn link(
    thread: &str,
    item: &str,
    machine: Option<&str>,
    address: &str,
    access: &str,
    code: &str,
) -> Option<Call> {
    let (address, code) = (address.trim(), code.trim());
    if address.is_empty() || code.is_empty() {
        return None;
    }
    let mut answer: Value = json!({
        "type": "link",
        "urls": [address],
        "access": access,
        "pairingCode": code,
    });
    if let Some(machine) = machine {
        answer["environmentId"] = json!(machine);
    }
    let payload = json!({ "threadId": thread, "turnItemId": item, "answer": answer });
    Some(Call::change(METHOD, payload).private().within(SLOW))
}

/// "Link" for a machine this app knows: its own addresses go along, and the server links only the
/// machine that is named.
#[must_use]
pub fn link_machine(
    thread: &str,
    item: &str,
    machine: &Machine,
    access: &str,
    code: &str,
) -> Option<Call> {
    let code = code.trim();
    if machine.urls.is_empty() || code.is_empty() {
        return None;
    }
    let payload = json!({
        "threadId": thread,
        "turnItemId": item,
        "answer": {
            "type": "link",
            "environmentId": machine.environment_id,
            "label": machine.label,
            "urls": machine.urls,
            "access": access,
            "pairingCode": code,
        },
    });
    Some(Call::change(METHOD, payload).private().within(SLOW))
}

/// "Use this link": the machine is linked already, and its link stays as it is.
#[must_use]
pub fn use_existing(thread: &str, item: &str, machine: &str) -> Call {
    let payload = json!({
        "threadId": thread,
        "turnItemId": item,
        "answer": { "type": "use-existing", "environmentId": machine },
    });
    Call::change(METHOD, payload).within(SLOW)
}

#[cfg(test)]
mod tests;
