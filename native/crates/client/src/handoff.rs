//! Moving a thread to a linked machine, and the machines this server is linked with: what is
//! sent, and what the answers mean (`threadHandoff.*`, `peerLinks.list`; the web app's
//! `state/peerLinks.ts`).

use std::time::Duration;

use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::Call;
use crate::time::{Millis, millis};

/// Asking the other machines what they have.
const ASKING: Duration = Duration::from_secs(2 * 60);
/// The move itself sends the thread's work over.
const MOVING: Duration = Duration::from_secs(15 * 60);
/// A link that ends within this is said to.
const WARN_DAYS: i64 = 5;

fn text<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(from)?.unwrap_or_default())
}

/// Where a thread's move stands, as its shell says it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Handoff {
    /// `pending`, `departing`, `departed` or `failed`.
    pub state: String,
    pub handoff_id: String,
    pub environment_id: String,
    /// What the server calls the other machine.
    pub label: String,
    /// The thread's id there, once it has arrived.
    pub thread_id: Option<String>,
    #[serde(deserialize_with = "crate::own_words::read")]
    pub last_error: Option<String>,
}

impl Handoff {
    /// The copy here takes no messages (`threadHandoffClosesComposer`).
    #[must_use]
    pub fn closes_composer(&self) -> bool {
        matches!(self.state.as_str(), "departing" | "departed")
    }

    /// A move may be started (`threadCanStartHandoff`).
    #[must_use]
    pub fn may_start(handoff: Option<&Self>) -> bool {
        handoff.is_none_or(|handoff| handoff.state == "failed")
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase", default)]
pub struct Project {
    pub id: String,
    #[serde(deserialize_with = "text")]
    pub title: String,
    #[serde(deserialize_with = "text")]
    pub workspace_root: String,
}

/// Who of a linked machine started a thread here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LinkOrigin {
    #[serde(deserialize_with = "text")]
    pub label: String,
    pub access: Option<String>,
    pub adopted: Option<bool>,
}

impl LinkOrigin {
    /// Its agent may change only what that link started (`linkOriginIsFenced`).
    #[must_use]
    pub fn fenced(&self) -> bool {
        self.access.as_deref() != Some("full-access") && self.adopted != Some(true)
    }
}

/// The machine a thread was moved from over a link below full access, while nobody here has
/// taken it over: its agent may change only what that link started (`threadAwaitsAdoption`).
#[must_use]
pub fn awaits_adoption<'a>(thread: &str, origin: Option<&'a LinkOrigin>) -> Option<&'a str> {
    let origin = origin?;
    (thread.starts_with("thread:import:") && origin.fenced()).then_some(origin.label.as_str())
}

/// The user takes a moved thread over as a normal one of this machine.
#[must_use]
pub fn adopt(thread: &str) -> Call {
    Call::change("threadHandoff.adopt", json!({ "threadId": thread }))
}

/// A linked machine the thread could go to.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Target {
    pub environment_id: String,
    pub label: String,
    /// Why it cannot go there, or what has to be chosen first.
    pub reason: Option<String>,
    /// The project there the server found for itself.
    pub project_id: Option<String>,
    pub project_selection_required: bool,
    pub project_choices: Option<Vec<Project>>,
}

impl Target {
    /// It can be chosen, also where a project there has to be chosen next.
    #[must_use]
    pub fn open(&self) -> bool {
        self.reason.is_none() || self.project_selection_required
    }

    /// The projects there that the thread can go into (`useHandoffProject`, `candidates`): what
    /// the server offers, then the others that this app knows of.
    #[must_use]
    pub fn projects<'a>(&'a self, known: &'a Known) -> Vec<&'a Project> {
        let offered = self.project_choices.as_deref().unwrap_or_default();
        let mut found: Vec<&Project> = offered.iter().collect();
        for (one, _) in known.on(&self.environment_id).unwrap_or_default() {
            if !found.iter().any(|other| other.id == one.id) {
                found.push(one);
            }
        }
        found
    }

    /// The one it goes into (`useHandoffProject`, `project`): the picked one, else the only one
    /// known there with the thread's repository, unless the server found several.
    #[must_use]
    pub fn project<'a>(&'a self, known: &'a Known, picked: Option<&str>) -> Option<&'a Project> {
        let mut all = self.projects(known).into_iter();
        all.find(|one| Some(one.id.as_str()) == picked)
            .or_else(|| match self.project_choices {
                Some(_) => None,
                None => only_of(
                    known.on(&self.environment_id).unwrap_or_default(),
                    known.repository.as_deref(),
                ),
            })
    }
}

/// A project, with the key of its repository.
pub type WithRepository = (Project, Option<String>);

/// What this app itself knows of the machines a thread could go to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Known {
    /// The key of the repository the thread is in.
    pub repository: Option<String>,
    /// The projects of each machine this app is paired with.
    pub machines: Vec<(String, Vec<WithRepository>)>,
}

impl Known {
    /// The projects of a machine. None where this app is not paired with it.
    #[must_use]
    pub fn on(&self, environment: &str) -> Option<&[WithRepository]> {
        let mut machines = self.machines.iter();
        let found = machines.find(|(id, _)| id == environment);
        found.map(|(_, projects)| projects.as_slice())
    }
}

/// The only one of these projects that is of the repository.
#[must_use]
pub fn only_of<'a>(
    projects: &'a [WithRepository],
    repository: Option<&str>,
) -> Option<&'a Project> {
    let repository = repository?;
    let mut same = projects
        .iter()
        .filter(|(_, one)| one.as_deref() == Some(repository));
    let first = same.next().filter(|_| same.next().is_none());
    first.map(|(project, _)| project)
}

/// The answer of [`options`].
///
/// # Errors
/// What to say of an answer that cannot be read: it does not mean that there is no machine.
pub fn targets(answer: &Value) -> Result<Vec<Target>, String> {
    Vec::<Target>::deserialize(&answer["options"])
        .map_err(|_| "The list of machines could not be read.".to_owned())
}

/// The machine a move starts on (`defaultHandoffTarget`): the picked one while it can take the
/// thread, else the only one that can.
#[must_use]
pub fn chosen<'a>(targets: &'a [Target], picked: Option<&str>) -> Option<&'a Target> {
    let mut open = targets.iter().filter(|target| target.open());
    let found = open
        .clone()
        .find(|target| Some(target.environment_id.as_str()) == picked);
    found.or_else(|| {
        let only = open.next();
        only.filter(|_| open.next().is_none())
    })
}

#[must_use]
pub fn options(thread: &str) -> Call {
    Call::read("threadHandoff.options", json!({ "threadId": thread })).within(ASKING)
}

/// Sent once: a move is never asked for again by itself.
#[must_use]
pub fn start(thread: &str, environment: &str, project: Option<&str>) -> Call {
    let mut payload = json!({"threadId": thread, "environmentId": environment});
    if let Some(project) = project {
        payload["projectId"] = project.into();
    }
    Call::change("threadHandoff.start", payload).within(MOVING)
}

/// Keeps a waiting thread here, or clears a move that failed.
#[must_use]
pub fn cancel(thread: &str, handoff: &str) -> Call {
    let payload = json!({"threadId": thread, "handoffId": handoff});
    Call::change("threadHandoff.cancel", payload)
}

/// The state of the folder that goes along.
#[must_use]
pub fn status(cwd: &str) -> Call {
    Call::read("vcs.refreshStatus", json!({"cwd": cwd, "localOnly": true}))
}

/// The branch and what of it is not committed, in words.
#[must_use]
pub fn goes_along(status: &Value) -> Vec<String> {
    if status["isRepo"] == json!(false) {
        return vec!["Not a git repository".to_owned()];
    }
    let mut said = Vec::new();
    if status["refName"].is_null() && status["hasWorkingTreeChanges"].is_null() {
        said.push("No branch to take along".to_owned());
    }
    if let Some(branch) = status["refName"].as_str() {
        said.push(format!("Branch {branch}"));
    }
    if let Some(changes) = status["hasWorkingTreeChanges"].as_bool() {
        let files = status["workingTree"]["files"]
            .as_array()
            .map_or(0, Vec::len);
        said.push(match (changes, files) {
            (false, _) => "No uncommitted changes".to_owned(),
            (true, 1) => "1 file with uncommitted changes".to_owned(),
            (true, 0) => "Uncommitted changes".to_owned(),
            (true, files) => format!("{files} files with uncommitted changes"),
        });
    }
    said
}

/// A machine this server is linked with.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Link {
    pub environment_id: String,
    pub label: String,
    pub urls: Vec<String>,
    pub access: String,
    pub expires_at: String,
    #[serde(deserialize_with = "crate::own_words::read")]
    pub last_error: Option<String>,
    /// `reachable`, `unreachable` or `expired`.
    pub status: String,
}

/// How a link is doing (`peerLinkHealth`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    /// With the days left, when they are few.
    Reachable(Option<i64>),
    Unreachable(Option<String>),
    /// It answers, but the last call over it failed.
    Failing(String),
    Expired,
}

impl Health {
    /// In a sentence (`peerLinkStatusText`).
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Expired => "Expired. Link it again with a new pairing code.".to_owned(),
            Self::Unreachable(detail) => detail
                .clone()
                .unwrap_or_else(|| "Not answering right now.".to_owned()),
            Self::Failing(detail) => detail.clone(),
            Self::Reachable(Some(1)) => "Expires in 1 day. Link it again to renew.".to_owned(),
            Self::Reachable(Some(days)) => {
                format!("Expires in {days} days. Link it again to renew.")
            }
            Self::Reachable(None) => "Reachable".to_owned(),
        }
    }
}

impl Link {
    #[must_use]
    pub fn health(&self, now: Millis) -> Health {
        const DAY: i64 = 24 * 60 * 60 * 1000;
        let left = millis(&self.expires_at).map(|at| at - now);
        if self.status == "expired" || left.is_some_and(|left| left <= 0) {
            return Health::Expired;
        }
        if self.status == "unreachable" {
            return Health::Unreachable(self.last_error.clone());
        }
        if let Some(error) = &self.last_error {
            return Health::Failing(error.clone());
        }
        let days = left.map(|left| (left + DAY - 1) / DAY);
        Health::Reachable(days.filter(|days| *days <= WARN_DAYS))
    }

    /// What the link may do there.
    #[must_use]
    pub fn access_words(&self) -> &'static str {
        match self.access.as_str() {
            "full-access" => "Full access",
            "auto" => "Auto",
            "auto-accept-edits" => "Auto-accept edits",
            "approval-required" => "Supervised",
            "read-only" => "Read only",
            _ => "",
        }
    }
}

#[must_use]
pub fn list() -> Call {
    Call::read("peerLinks.list", json!({})).within(ASKING)
}

/// The answer of [`list`].
///
/// # Errors
/// What to say of an answer that cannot be read: it does not mean that nothing is linked.
pub fn links(answer: &Value) -> Result<Vec<Link>, String> {
    Vec::<Link>::deserialize(&answer["links"])
        .map_err(|_| "The list of linked machines could not be read.".to_owned())
}

#[must_use]
pub fn linked_names() -> Call {
    Call::read("peerLinks.names", json!({})).within(ASKING)
}

/// The answer of [`linked_names`] (`linkedEnvironmentNames`): each machine once, where it first
/// stood, under its last name.
#[must_use]
pub fn names(answer: &Value) -> Vec<(String, String)> {
    let mut names: Vec<(String, String)> = Vec::new();
    for link in answer["links"].as_array().into_iter().flatten() {
        let (Some(id), Some(label)) = (link["environmentId"].as_str(), link["label"].as_str())
        else {
            continue;
        };
        match names.iter_mut().find(|(known, _)| known == id) {
            Some((_, name)) => label.clone_into(name),
            None => names.push((id.to_owned(), label.to_owned())),
        }
    }
    names
}

/// Whether this session may move threads (`canMoveThreadsAtom`), of `/api/auth/session`.
#[must_use]
pub fn may_move(session: &Value) -> bool {
    holds(session, "orchestration:operate")
}

/// Whether this session may link machines and forget them, of the same answer.
#[must_use]
pub fn may_link(session: &Value) -> bool {
    holds(session, "access:write")
}

pub(crate) fn holds(session: &Value, scope: &str) -> bool {
    let held = if session["permissions"].is_array() {
        "permissions"
    } else {
        "scopes"
    };
    let list = session[held].as_array();
    session["authenticated"] == json!(true)
        && list.is_some_and(|list| list.iter().any(|one| one == scope))
}

/// Whether the server says it links to other machines (`offersLinkedEnvironments`).
#[must_use]
pub fn offered(config: &Value) -> bool {
    config["environment"]["capabilities"]["peerLinks"] == json!(true)
        && config["managedPolicy"]["limits"]["linkedEnvironments"] != json!(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: &str, reason: Option<&str>) -> Target {
        Target {
            environment_id: id.into(),
            reason: reason.map(str::to_owned),
            ..Target::default()
        }
    }

    #[test]
    fn only_a_sole_machine_is_chosen_for_the_user() {
        let two = [target("a", None), target("b", None)];
        assert_eq!(chosen(&two, None), None);
        assert_eq!(chosen(&two, Some("b")), Some(&two[1]));
        let one = [target("a", Some("off")), target("b", None)];
        assert_eq!(chosen(&one, Some("a")), Some(&one[1]));
    }

    #[test]
    fn a_machine_where_a_project_has_to_be_chosen_can_be_chosen() {
        let mut one = target("a", Some("Choose the destination project for this thread."));
        assert!(!one.open());
        one.project_selection_required = true;
        assert_eq!(chosen(std::slice::from_ref(&one), None), Some(&one));
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_not_no_machine() {
        assert!(targets(&json!({"options": [{"label": 3}]})).is_err());
        assert!(links(&json!({})).is_err());
        assert_eq!(targets(&json!({"options": []})), Ok(Vec::new()));
    }

    #[test]
    fn only_a_session_that_operates_moves_threads() {
        let session = |key: &str, scope: &str| {
            let mut session = json!({"authenticated": true});
            session[key] = json!([scope]);
            may_move(&session)
        };
        assert!(session("scopes", "orchestration:operate"));
        assert!(session("permissions", "orchestration:operate"));
        assert!(!session("scopes", "orchestration:read"));
    }

    #[test]
    fn only_a_moved_thread_of_a_limited_link_waits_to_be_taken_over() {
        let origin = |access: &str, adopted| LinkOrigin {
            label: "Desk".into(),
            access: Some(access.into()),
            adopted,
        };
        let awaits = |id: &str, origin: &LinkOrigin| awaits_adoption(id, Some(origin)).is_some();
        assert!(awaits("thread:import:a", &origin("auto", None)));
        assert!(!awaits("thread:import:a", &origin("full-access", None)));
        assert!(!awaits("thread:import:a", &origin("auto", Some(true))));
        assert!(!awaits("thread:local", &origin("auto", None)));
        assert!(!adopt("t").asks_again());
    }

    #[test]
    fn a_move_is_sent_once() {
        assert!(!start("t", "e", None).asks_again());
        assert!(!cancel("t", "h").asks_again());
        let with = start("t", "e", Some("p")).payload;
        assert_eq!(
            with,
            json!({"threadId": "t", "environmentId": "e", "projectId": "p"})
        );
    }

    #[test]
    fn a_link_is_as_healthy_as_its_last_call() {
        let link = |status: &str, error: Option<&str>, expires: &str| Link {
            status: status.into(),
            last_error: error.map(str::to_owned),
            expires_at: expires.into(),
            ..Link::default()
        };
        let now = millis("2026-12-20T00:00:00.000Z").expect("a time");
        let far = "2027-03-01T00:00:00.000Z";
        let health = |link: Link| link.health(now);
        assert_eq!(
            health(link("reachable", None, far)),
            Health::Reachable(None)
        );
        assert_eq!(
            health(link("reachable", Some("revoked"), far)),
            Health::Failing("revoked".into())
        );
        assert_eq!(
            health(link("reachable", None, "2026-12-22T00:00:00.000Z")),
            Health::Reachable(Some(2))
        );
        assert_eq!(
            health(link("reachable", None, "2026-12-19T00:00:00.000Z")),
            Health::Expired
        );
    }

    #[test]
    fn the_folder_is_described() {
        let status = json!({"isRepo": true, "refName": "horn", "hasWorkingTreeChanges": true,
            "workingTree": {"files": [{}, {}]}});
        assert_eq!(
            goes_along(&status),
            ["Branch horn", "2 files with uncommitted changes"]
        );
    }
}
