//! A thread the agent asks to move to another machine (`HandoffRequestCard.tsx`,
//! `handoffRequest.ts`): what the card reads, the machines it offers and what answers it.

use serde_json::json;

use crate::client::Call;
use crate::handoff::{self, Target};
pub use crate::handoff::{may_move, options, targets};
use crate::wire::TurnItem;

pub const CANCEL: &str = "threadHandoff.cancel";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    /// Inherited by a fork: only the thread that asked can move.
    Elsewhere,
    Accepted(Option<String>),
    Declined,
    Closed,
}

impl State {
    /// What the line of a card that cannot be answered says after its title.
    #[must_use]
    pub fn outcome(&self) -> String {
        match self {
            Self::Pending => String::new(),
            Self::Elsewhere => "Waiting in the original thread".to_owned(),
            Self::Accepted(Some(machine)) => format!("Accepted for {machine}"),
            Self::Accepted(None) => "Accepted".to_owned(),
            Self::Declined => "Declined".to_owned(),
            Self::Closed => "Closed".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub thread: String,
    pub state: State,
    /// The machine the agent suggests, and a project on it.
    pub machine: Option<String>,
    pub project: Option<String>,
    /// The agent's message, which is sent there first (`continuationPrompt`).
    pub message: Option<String>,
}

/// Nothing for a status that is newer than this app.
pub(crate) fn read(item: &TurnItem, local: bool) -> Option<Asked> {
    let state = match item.handoff_status.as_deref()? {
        "pending" if local => State::Pending,
        "pending" => State::Elsewhere,
        "accepted" => State::Accepted(item.accepted_label.clone()),
        "declined" => State::Declined,
        "cancelled" => State::Closed,
        _ => return None,
    };
    Some(Asked {
        thread: item.thread_id.clone(),
        state,
        machine: item.environment_id.clone(),
        project: item.project_id.clone(),
        message: { item.continuation_prompt.as_str() }
            .filter(|words| !words.trim().is_empty())
            .map(str::to_owned),
    })
}

/// `handoffRequestTarget` and the list's lines: a machine the card can be on. Unlike the move from
/// the thread's menu ([`Target::open`]), one that needs a project is offered without one there.
#[must_use]
pub fn can_take(target: &Target) -> bool {
    target.reason.is_none() || target.project_selection_required
}

/// Its line in the list.
#[must_use]
pub fn line(target: &Target) -> String {
    match &target.reason {
        Some(reason) if !can_take(target) => format!("{}: {reason}", target.label),
        _ => target.label.clone(),
    }
}

/// The machine the card is on, the user's pick or else the agent's suggestion, while it can take
/// the thread.
#[must_use]
pub fn target<'a>(targets: &'a [Target], wanted: Option<&str>) -> Option<&'a Target> {
    let wanted = wanted?;
    let mut all = targets.iter();
    all.find(|target| target.environment_id == wanted && can_take(target))
}

/// "Move": [`handoff::start`], which also says which card it answers.
#[must_use]
pub fn start(thread: &str, item: &str, machine: &str, project: Option<&str>) -> Call {
    let mut call = handoff::start(thread, machine, project);
    call.payload["turnItemId"] = item.into();
    call
}

/// "Not now".
#[must_use]
pub fn cancel(thread: &str, item: &str) -> Call {
    Call::change(CANCEL, json!({ "threadId": thread, "turnItemId": item }))
}

#[cfg(test)]
mod tests;
