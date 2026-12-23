//! A thread the agent asks to move to another machine (`HandoffRequestCard.tsx`,
//! `handoffRequest.ts`): what the card reads, the machines it offers and what answers it.

use serde_json::{Value, json};

use crate::client::Call;
use crate::wire::TurnItem;

pub const OPTIONS: &str = "threadHandoff.options";
pub const START: &str = "threadHandoff.start";
pub const CANCEL: &str = "threadHandoff.cancel";

/// Each linked machine is asked while the server answers.
const SLOW: std::time::Duration = std::time::Duration::from_secs(120);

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
    })
}

/// A linked machine, as `threadHandoff.options` tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub label: String,
    /// Why it cannot take the thread as it is.
    pub reason: Option<String>,
    /// It can once a project is chosen.
    pub needs_project: bool,
    pub projects: Vec<Project>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub root: String,
}

impl Target {
    #[must_use]
    pub fn can_take(&self) -> bool {
        self.reason.is_none() || self.needs_project
    }

    /// Its line in the list.
    #[must_use]
    pub fn line(&self) -> String {
        match &self.reason {
            Some(reason) if !self.can_take() => format!("{}: {reason}", self.label),
            _ => self.label.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub targets: Vec<Target>,
}

impl Options {
    #[must_use]
    pub fn read(answer: &Value) -> Self {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        let targets = list(&answer["options"]).into_iter().filter_map(|option| {
            let projects = list(&option["projectChoices"]).into_iter();
            Some(Target {
                id: text(&option["environmentId"])?,
                label: text(&option["label"]).unwrap_or_default(),
                reason: text(&option["reason"]),
                needs_project: option["projectSelectionRequired"] == true,
                projects: projects
                    .filter_map(|project| {
                        Some(Project {
                            id: text(&project["id"])?,
                            title: text(&project["title"]).unwrap_or_default(),
                            root: text(&project["workspaceRoot"]).unwrap_or_default(),
                        })
                    })
                    .collect(),
            })
        });
        Self {
            targets: targets.collect(),
        }
    }

    /// `handoffRequestTarget`: the machine the card is on, the user's pick or else the agent's
    /// suggestion, while it can take the thread.
    #[must_use]
    pub fn target(&self, wanted: Option<&str>) -> Option<&Target> {
        let wanted = wanted?;
        self.targets
            .iter()
            .find(|target| target.id == wanted && target.can_take())
    }
}

/// Whether the session, as `/api/auth/session` tells it, may move a thread or decline to.
#[must_use]
pub fn may_move(session: &Value) -> bool {
    const SCOPE: &str = "orchestration:operate";
    let key = match session["permissions"].is_array() {
        true => "permissions",
        false => "scopes",
    };
    let held = session[key].as_array();
    session["authenticated"] == true && held.is_some_and(|all| all.iter().any(|one| one == SCOPE))
}

#[must_use]
pub fn options(thread: &str) -> Call {
    Call::read(OPTIONS, json!({ "threadId": thread })).within(SLOW)
}

/// "Move". The thread's work is sent over before the answer comes.
#[must_use]
pub fn start(thread: &str, item: &str, machine: &str, project: Option<&str>) -> Call {
    let mut payload = json!({
        "threadId": thread,
        "environmentId": machine,
        "turnItemId": item,
    });
    if let Some(project) = project {
        payload["projectId"] = project.into();
    }
    Call::change(START, payload).within(SLOW)
}

/// "Not now".
#[must_use]
pub fn cancel(thread: &str, item: &str) -> Call {
    Call::change(CANCEL, json!({ "threadId": thread, "turnItemId": item }))
}

#[cfg(test)]
mod tests;
