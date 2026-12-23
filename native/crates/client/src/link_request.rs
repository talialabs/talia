//! A machine the agent asks to be linked to (`linkRequest.ts`, `LinkRequestCard.tsx`): what the
//! card reads, where the address leads and what answers it.
//!
//! A pairing code goes into one request, [`link`], and is not kept or printed.

use serde_json::{Value, json};
use url::Url;

use crate::catalog::MODES;
use crate::client::Call;
use crate::wire::TurnItem;

pub const METHOD: &str = "peerLinks.answerRequest";

/// The other machine is reached and asked while the server answers.
const SLOW: std::time::Duration = std::time::Duration::from_secs(120);

/// What an agent here may do on the linked machine, with the web app's words.
pub const ACCESS: [(&str, &str, &str); 5] = [
    (
        "read-only",
        "Read only",
        "Read projects and threads. Cannot start, message or change anything.",
    ),
    (
        MODES[0].0,
        MODES[0].1,
        "Ask before commands and file changes.",
    ),
    (
        MODES[1].0,
        MODES[1].1,
        "Auto-approve edits, ask before other actions.",
    ),
    (
        MODES[2].0,
        MODES[2].1,
        "Supported providers approve routine actions; others still ask.",
    ),
    (
        MODES[3].0,
        MODES[3].1,
        "Allow commands and edits without prompts.",
    ),
];

/// What the web app says under the access picker, after the line of the level.
pub const ACCESS_NOTE: &str = "An agent never gets more access there than its own mode here. \
    Below full access, it can change only threads this link started, not that machine's own \
    threads, projects or settings.";

fn access_label(access: &str) -> String {
    let named = ACCESS.iter().find(|(id, _, _)| *id == access);
    named.map_or_else(|| access.to_owned(), |(_, label, _)| (*label).to_owned())
}

/// Where a link to `address` sends its pairing code, which a username or path in it can hide.
#[must_use]
pub fn destination(address: &str) -> String {
    match Url::parse(address.trim()) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => url.origin().ascii_serialization(),
        _ => address.trim().to_owned(),
    }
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

    /// The access the dialog opens with.
    #[must_use]
    pub fn default_access(&self) -> &str {
        self.access.as_deref().unwrap_or(MODES[0].0)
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
        reason: item.reason.clone().unwrap_or_default(),
        hint: item.hint.clone(),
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
/// since the server refuses it.
#[must_use]
pub fn link(thread: &str, item: &str, address: &str, access: &str, code: &str) -> Option<Call> {
    let (address, code) = (address.trim(), code.trim());
    if address.is_empty() || code.is_empty() {
        return None;
    }
    let answer: Value = json!({
        "type": "link",
        "urls": [address],
        "access": access,
        "pairingCode": code,
    });
    let payload = json!({ "threadId": thread, "turnItemId": item, "answer": answer });
    Some(Call::change(METHOD, payload).private().within(SLOW))
}

#[cfg(test)]
mod tests;
