//! The welcome after the first start, as the web app's `WelcomePage.tsx` and the rules beside it
//! (`onboarding/welcomePage.logic.ts`, `providerReadiness.logic.ts`, `projectImport.logic.ts`):
//! which agents are ready, and which folders of their history become projects.

use std::collections::HashSet;
use std::io;
use std::time::Duration;

use serde_json::{Value, json};

use crate::client::Call;
use crate::store::Store;
use crate::time::{Millis, millis};

pub const SCAN: &str = "agentSessions.scan";
pub const IMPORT: &str = "agentSessions.import";

/// Reading a history, and importing the threads of a folder, can take long.
const LONG: Duration = Duration::from_secs(10 * 60);
const RECENT: Millis = 30 * 24 * 60 * 60 * 1000;
/// A folder with fewer threads is not picked by itself.
const RECENT_THREADS: u64 = 3;
/// The agents that head the page, whatever their state.
const FIRST: [&str; 3] = ["claudeAgent", "codex", "antigravity"];

/// Whether the welcome was gone through, or there was nothing to welcome to.
#[must_use]
pub fn welcomed(store: &Store) -> bool {
    store.folder().join("welcomed").exists()
}

/// # Errors
/// When it cannot be written: the welcome comes again at the next start.
pub fn set_welcomed(store: &Store) -> io::Result<()> {
    store.make_folder()?;
    std::fs::write(store.folder().join("welcomed"), "")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Turned off in the settings.
    Off,
    Checking,
    /// Its program is not there.
    Install,
    SignIn,
    Ready,
    /// It says what is wrong.
    Attention,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub instance: String,
    pub driver: String,
    pub name: String,
    pub state: State,
    pub message: Option<String>,
    /// The app can sign it in ("Sign in" opens the dialog).
    pub signs_in: bool,
}

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn state(one: &Value, settings: &Value) -> State {
    let instance = one["instanceId"].as_str().unwrap_or_default();
    let installed = one["installed"] == true;
    let status = one["status"].as_str().unwrap_or_default();
    let auth = one["auth"]["status"].as_str().unwrap_or("unknown");
    if one["availability"] == "unavailable" {
        return State::Attention;
    }
    let turned_off = settings["providerInstances"][instance]["enabled"] == false;
    if turned_off || one["enabled"] != true || status == "disabled" {
        State::Off
    } else if !installed && status == "warning" && auth == "unknown" {
        // An agent of the registry that is not prepared says the same as one being looked at.
        match one["driver"] == "acpRegistry" {
            true => State::Attention,
            false => State::Checking,
        }
    } else if !installed {
        State::Install
    } else if auth == "unauthenticated" {
        State::SignIn
    } else if status == "ready" && one["compatibilityAdvisory"]["status"] != "broken" {
        State::Ready
    } else {
        State::Attention
    }
}

/// The agents of a server's configuration: the first ones, one of each, and the others, those
/// that are there before those that could be added.
#[must_use]
pub fn agents(config: &Value) -> (Vec<Agent>, Vec<Agent>) {
    let settings = &config["settings"];
    let listed = config["providers"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let agent = |one: &Value| {
        let instance = text(&one["instanceId"])?;
        let driver = text(&one["driver"]).unwrap_or_default();
        let name = text(&one["displayName"])
            .unwrap_or_else(|| crate::limits::driver_name(&driver).to_owned());
        let prepared = driver == "acpRegistry" && one["installed"] == true;
        Some(Agent {
            state: state(one, settings),
            signs_in: one["setup"]["canAuthenticate"] == true || prepared,
            message: text(&one["message"]),
            instance,
            driver,
            name,
        })
    };
    let mut others: Vec<Agent> = listed.iter().filter_map(agent).collect();
    let mut first = Vec::new();
    for driver in FIRST {
        let mine = |one: &Agent| one.driver == driver;
        let own = others
            .iter()
            .position(|one| mine(one) && one.instance == driver);
        if let Some(at) = own.or_else(|| others.iter().position(mine)) {
            first.push(others.remove(at));
        }
    }
    others.sort_by_key(|one| {
        let there = match one.state {
            State::Ready => 0,
            State::SignIn => 1,
            State::Attention => 2,
            State::Off => 3,
            State::Checking | State::Install => 4,
        };
        (there, one.name.to_lowercase())
    });
    (first, others)
}

/// The command that signs a first agent in from a terminal, and the one of its vendor that
/// installs it (`vendorCliInstall.ts`).
#[must_use]
pub fn in_a_terminal(agent: &Agent) -> Option<&'static str> {
    let install = agent.state == State::Install;
    Some(match (agent.driver.as_str(), install) {
        ("claudeAgent", true) => "curl -fsSL https://claude.ai/install.sh | bash",
        ("codex", true) => {
            "curl -fsSL https://chatgpt.com/codex/install.sh | CODEX_NON_INTERACTIVE=1 sh"
        }
        ("antigravity", true) => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        ("claudeAgent", false) => "claude auth login",
        ("codex", false) => "codex login",
        _ => return None,
    })
}

/// Whose history is looked through, in words: only agents that are on are read.
#[must_use]
pub fn sources(config: &Value) -> Option<String> {
    let (first, others) = agents(config);
    let on = |driver: &str| {
        let mut all = first.iter().chain(&others);
        all.any(|one| one.driver == driver && one.state != State::Off)
    };
    let names: Vec<&str> = [
        ("claudeAgent", "Claude Code"),
        ("codex", "Codex"),
        ("pi", "Pi"),
    ]
    .into_iter()
    .filter_map(|(driver, name)| on(driver).then_some(name))
    .collect();
    match names.as_slice() {
        [] => None,
        [one] => Some((*one).to_owned()),
        [one, two] => Some(format!("{one} and {two}")),
        [rest @ .., last] => Some(format!("{}, and {last}", rest.join(", "))),
    }
}

/// What the repository of a folder is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Git {
    /// The server does not say: taken for a repository.
    Unsaid,
    /// Not a repository.
    No,
    Yes {
        remote: Option<String>,
        repository: Option<String>,
    },
}

/// A folder that an agent was at work in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: String,
    pub title: String,
    /// The project it is already, as the server knows.
    pub project: Option<String>,
    pub sources: Vec<String>,
    pub threads: u64,
    pub last_active: Option<Millis>,
    pub git: Git,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub candidates: Vec<Candidate>,
    /// There was more than the server reads.
    pub truncated: bool,
}

/// The answer of [`SCAN`].
#[must_use]
pub fn scan(answer: &Value) -> Scan {
    let candidate = |one: &Value| {
        let git = match one.get("git") {
            None => Git::Unsaid,
            Some(Value::Null) => Git::No,
            Some(git) => Git::Yes {
                remote: text(&git["remoteKey"]),
                repository: text(&git["repository"]),
            },
        };
        let sources = one["sources"].as_array().into_iter().flatten();
        Some(Candidate {
            path: text(&one["path"])?,
            title: text(&one["title"]).unwrap_or_default(),
            project: text(&one["projectId"]),
            sources: sources.filter_map(text).collect(),
            threads: one["threadCount"].as_u64().unwrap_or(0),
            last_active: one["lastActiveAt"].as_str().and_then(millis),
            git,
        })
    };
    let listed = answer["candidates"].as_array().into_iter().flatten();
    Scan {
        candidates: listed.filter_map(candidate).collect(),
        truncated: answer["truncated"] == true,
    }
}

#[must_use]
pub fn scan_call() -> Call {
    Call::read(SCAN, json!({})).within(LONG)
}

fn compared(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        path.trim()
    } else {
        trimmed
    }
}

/// The project a candidate is: the server's word goes before the list here, which can lag.
/// `projects` are `(id, folder)`.
#[must_use]
pub fn project_of<'a>(candidate: &'a Candidate, projects: &[(&'a str, &str)]) -> Option<&'a str> {
    candidate.project.as_deref().or_else(|| {
        let mut all = projects.iter();
        let found = all.find(|(_, root)| compared(root) == compared(&candidate.path));
        found.map(|(id, _)| *id)
    })
}

/// The paths that are picked when the list comes: at work lately, and no project yet.
#[must_use]
pub fn recent(scan: &Scan, projects: &[(&str, &str)], now: Millis) -> HashSet<String> {
    let lately = |one: &&Candidate| {
        let at = one.last_active;
        one.git != Git::No
            && one.threads >= RECENT_THREADS
            && at.is_some_and(|at| at >= now - RECENT && at <= now)
            && project_of(one, projects).is_none()
    };
    { scan.candidates.iter() }
        .filter(lately)
        .map(|one| one.path.clone())
        .collect()
}

/// What the box over the list picks: the recent ones, else the new ones, else all.
#[must_use]
pub fn checked(scan: &Scan, projects: &[(&str, &str)], now: Millis) -> HashSet<String> {
    let recent = recent(scan, projects, now);
    if !recent.is_empty() {
        return recent;
    }
    let paths = |new_only: bool| -> HashSet<String> {
        { scan.candidates.iter() }
            .filter(|one| !new_only || project_of(one, projects).is_none())
            .map(|one| one.path.clone())
            .collect()
    };
    let new = paths(true);
    if new.is_empty() { paths(false) } else { new }
}

/// The folders of one repository, or the ones that are none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// None: "Other folders".
    pub label: Option<String>,
    /// Places in the scan.
    pub candidates: Vec<usize>,
}

/// By repository, the one worked on last first; what is no repository at the end.
#[must_use]
pub fn groups(scan: &Scan) -> Vec<Group> {
    let mut groups: Vec<(String, Option<Millis>, Group)> = Vec::new();
    let mut other = Vec::new();
    for (at, one) in scan.candidates.iter().enumerate() {
        let (key, repository) = match &one.git {
            Git::No => {
                other.push(at);
                continue;
            }
            Git::Yes {
                remote: Some(remote),
                repository,
            } => (format!("remote:{remote}"), repository.clone()),
            Git::Yes { repository, .. } => (format!("path:{}", one.path), repository.clone()),
            Git::Unsaid => (format!("path:{}", one.path), None),
        };
        if let Some((_, last, group)) = groups.iter_mut().find(|(known, ..)| *known == key) {
            *last = (*last).max(one.last_active);
            group.candidates.push(at);
            continue;
        }
        let label = Some(repository.unwrap_or_else(|| one.title.clone()));
        let group = Group {
            label,
            candidates: vec![at],
        };
        groups.push((key, one.last_active, group));
    }
    groups.sort_by(|(_, left, one), (_, right, two)| {
        right.cmp(left).then_with(|| one.label.cmp(&two.label))
    });
    let mut all: Vec<Group> = groups.into_iter().map(|(.., group)| group).collect();
    if !other.is_empty() {
        all.push(Group {
            label: None,
            candidates: other,
        });
    }
    all
}

/// `project.create` for a folder that is there.
#[must_use]
pub fn create(command: &str, project: &str, candidate: &Candidate) -> Call {
    let payload = json!({
        "type": "project.create",
        "commandId": command,
        "projectId": project,
        "title": candidate.title,
        "workspaceRoot": candidate.path,
        "createWorkspaceRootIfMissing": false,
        "defaultModelSelection": null,
    });
    Call::change("projects.mutate", payload).within(LONG)
}

/// The threads of a project's folder.
#[must_use]
pub fn import(project: &str, path: &str) -> Call {
    let payload = json!({"projectId": project, "expectedWorkspaceRoot": path});
    Call::change(IMPORT, payload).within(LONG)
}

/// What one run of the import came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub imported: u64,
    pub skipped: u64,
    /// Folders that are projects now, with all their threads.
    pub done: usize,
    pub asked: usize,
}

impl Outcome {
    /// What the answer of [`IMPORT`] adds.
    pub fn add(&mut self, answer: &Value) {
        let imported = answer["importedCount"].as_u64().unwrap_or(0);
        let skipped = answer["skippedCount"].as_u64().unwrap_or(0);
        self.imported += imported;
        self.skipped += skipped;
        self.done += usize::from(skipped == 0);
    }

    /// The web app's words for history that did not all come.
    #[must_use]
    pub fn warning(&self) -> Option<String> {
        if self.done >= self.asked {
            return None;
        }
        let threads = |count: u64| if count == 1 { "thread" } else { "threads" };
        let (imported, skipped) = (self.imported, self.skipped);
        let came = format!("Imported {imported} {}.", threads(imported));
        let lost = format!("{skipped} {} could not be imported.", threads(skipped));
        Some(match (imported > 0, skipped > 0) {
            (true, true) => format!("{came} {lost}"),
            (false, true) => lost,
            (true, false) => format!("{came} Some thread history could not be imported."),
            (false, false) => "Could not import thread history.".to_owned(),
        })
    }
}

/// The words of the button that ends the welcome.
#[must_use]
pub fn start_words(new: usize, selected: usize) -> String {
    match (new, selected) {
        (1, _) => "Import 1 project and start".to_owned(),
        (0, 0) => "Start".to_owned(),
        (0, _) => "Import threads and start".to_owned(),
        (new, _) => format!("Import {new} projects and start"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(driver: &str, more: Value) -> Value {
        let mut provider = json!({
            "instanceId": driver, "driver": driver, "enabled": true, "installed": true,
            "status": "ready", "auth": {"status": "authenticated"},
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            provider[key] = value.clone();
        }
        provider
    }

    #[test]
    fn what_an_agent_is() {
        let of = |more| state(&one("codex", more), &json!({}));
        assert_eq!(of(json!({})), State::Ready);
        assert_eq!(of(json!({"enabled": false})), State::Off);
        assert_eq!(of(json!({"status": "disabled"})), State::Off);
        assert_eq!(of(json!({"availability": "unavailable"})), State::Attention);
        assert_eq!(of(json!({"installed": false})), State::Install);
        let unknown =
            json!({"installed": false, "status": "warning", "auth": {"status": "unknown"}});
        assert_eq!(of(unknown), State::Checking);
        assert_eq!(
            of(json!({"auth": {"status": "unauthenticated"}})),
            State::SignIn
        );
        assert_eq!(of(json!({"status": "error"})), State::Attention);
        let broken = json!({"compatibilityAdvisory": {"status": "broken"}});
        assert_eq!(of(broken), State::Attention);
        let settings = json!({"providerInstances": {"codex": {"enabled": false}}});
        assert_eq!(state(&one("codex", json!({})), &settings), State::Off);
    }

    #[test]
    fn the_first_agents_and_the_others() {
        let config = json!({"settings": {}, "providers": [
            one("pi", json!({"installed": false, "status": "error"})),
            one("antigravity", json!({})),
            one("grok", json!({})),
            one("codex", json!({"instanceId": "codex_work"})),
            one("codex", json!({})),
        ]});
        let (first, others) = agents(&config);
        let ids = |list: &[Agent]| list.iter().map(|a| a.instance.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&first), ["codex", "antigravity"]);
        assert_eq!(ids(&others), ["codex_work", "grok", "pi"]);
        assert_eq!(sources(&config), Some("Codex and Pi".to_owned()));
        assert_eq!(sources(&json!({"providers": []})), None);
    }

    fn found(path: &str, threads: u64, days_ago: Millis, git: Value) -> Value {
        let now = millis("2026-03-01T00:00:00Z").unwrap();
        let at = jiff::Timestamp::from_millisecond(now - days_ago * 86_400_000).unwrap();
        let mut value = json!({
            "path": path, "title": path.trim_start_matches('/'), "sources": ["codex"],
            "threadCount": threads, "lastActiveAt": at.to_string(), "alreadyImported": false,
        });
        if !git.is_string() {
            value["git"] = git;
        }
        value
    }

    fn listed() -> Scan {
        let shared = json!({"remoteKey": "host/a", "repository": "owner/a"});
        scan(&json!({"candidates": [
            found("/a", 5, 1, shared.clone()),
            found("/a-copy", 1, 2, shared),
            found("/b", 9, 0, json!({"remoteKey": null, "repository": null})),
            found("/old", 9, 40, json!("unsaid")),
            found("/plain", 9, 1, Value::Null),
        ], "truncated": true}))
    }

    #[test]
    fn what_is_picked() {
        let scan = listed();
        assert!(scan.truncated);
        let now = millis("2026-03-01T00:00:00Z").unwrap();
        let paths = |set: HashSet<String>| {
            let mut paths: Vec<String> = set.into_iter().collect();
            paths.sort();
            paths
        };
        assert_eq!(paths(recent(&scan, &[], now)), ["/a", "/b"]);
        assert_eq!(paths(checked(&scan, &[("p", "/a/")], now)), ["/b"]);
        let both = [("p", "/a"), ("q", " /b ")];
        assert_eq!(
            paths(checked(&scan, &both, now)),
            ["/a-copy", "/old", "/plain"]
        );
        assert_eq!(project_of(&scan.candidates[0], &both), Some("p"));
        assert_eq!(project_of(&scan.candidates[1], &both), None);
    }

    #[test]
    fn by_repository() {
        let groups = groups(&listed());
        let shown: Vec<(Option<&str>, &[usize])> = { groups.iter() }
            .map(|group| (group.label.as_deref(), group.candidates.as_slice()))
            .collect();
        let expected: [(Option<&str>, &[usize]); 4] = [
            (Some("b"), &[2]),
            (Some("owner/a"), &[0, 1]),
            (Some("old"), &[3]),
            (None, &[4]),
        ];
        assert_eq!(shown, expected);
    }

    #[test]
    fn what_did_not_come() {
        let words = |answers: &[Value], asked| {
            let mut outcome = Outcome {
                asked,
                ..Outcome::default()
            };
            answers.iter().for_each(|answer| outcome.add(answer));
            outcome.warning()
        };
        let answer =
            |imported, skipped| json!({"importedCount": imported, "skippedCount": skipped});
        assert_eq!(words(&[answer(2, 0)], 1), None);
        assert_eq!(
            words(&[answer(1, 2)], 1).as_deref(),
            Some("Imported 1 thread. 2 threads could not be imported.")
        );
        assert_eq!(
            words(&[answer(0, 1)], 1).as_deref(),
            Some("1 thread could not be imported.")
        );
        assert_eq!(
            words(&[answer(3, 0)], 2).as_deref(),
            Some("Imported 3 threads. Some thread history could not be imported.")
        );
        assert_eq!(
            words(&[], 1).as_deref(),
            Some("Could not import thread history.")
        );
    }

    #[test]
    fn the_button() {
        assert_eq!(start_words(0, 0), "Start");
        assert_eq!(start_words(0, 2), "Import threads and start");
        assert_eq!(start_words(1, 2), "Import 1 project and start");
        assert_eq!(start_words(3, 3), "Import 3 projects and start");
    }

    #[test]
    fn gone_through() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("not-yet"));
        assert!(!welcomed(&store));
        set_welcomed(&store).unwrap();
        assert!(welcomed(&store));
    }
}
