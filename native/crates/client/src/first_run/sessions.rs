//! What the agents did on this computer before talia, session by session, and what of it is
//! imported. talia's own (`agentSessions.list` and `agentSessions.importChosen`): the web app has
//! only whole folders, which `welcome` keeps for a server that does not have these two.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use serde_json::{Value, json};

use super::welcome::{self, Candidate};
use crate::client::{Call, Follow};
use crate::time::{Millis, millis};

pub const LIST: &str = "agentSessions.list";
pub const IMPORT: &str = "agentSessions.importChosen";
/// What a server that has the two says of itself.
pub const CAPABILITY: &str = "agentSessionList";

/// The first look at a long history.
const LONG: Duration = Duration::from_secs(10 * 60);
const RECENT: Millis = 30 * 24 * 60 * 60 * 1000;

#[must_use]
pub fn offered(config: &Value) -> bool {
    config["environment"]["capabilities"][CAPABILITY] == true
}

/// How a session stands to what talia has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    New,
    /// Its thread is here, and it went on since.
    Changed,
    /// All of it is here.
    Here,
    /// Its thread was here and was deleted.
    Deleted,
    /// T3 Code has it: it comes with more when that is imported.
    Elsewhere,
}

impl State {
    /// What the row says of it. A new one needs no word.
    #[must_use]
    pub fn words(self) -> Option<&'static str> {
        match self {
            Self::New => None,
            Self::Changed => Some("New messages"),
            Self::Here => Some("Already here"),
            Self::Deleted => Some("Deleted in talia"),
            Self::Elsewhere => Some("Comes with T3 Code"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    /// The driver of the agent.
    pub source: String,
    pub title: String,
    /// The first words said in it, where the title is not those.
    pub first: Option<String>,
    pub last_active: Option<Millis>,
    pub state: State,
}

impl Session {
    #[must_use]
    pub fn pickable(&self) -> bool {
        self.state != State::Here
    }

    fn usual(&self, now: Millis) -> bool {
        matches!(self.state, State::New | State::Changed)
            && self.last_active.is_some_and(|at| at >= now - RECENT)
    }
}

/// A folder that is a project, or can be one, with its sessions, the last one first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub project: Candidate,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    pub folders: Vec<Folder>,
    /// Sessions whose folder is not there any more.
    pub gone: u64,
    /// Sessions that ran in no project, such as in the home folder.
    pub no_project: u64,
    /// There was more than the server reads.
    pub truncated: bool,
    /// When it was made.
    pub at: Millis,
}

/// The answer of [`LIST`].
#[must_use]
pub fn list(answer: &Value) -> List {
    let session = |one: &Value| {
        let words = |name: &str| {
            let words = one[name].as_str()?.split_whitespace();
            let words = words.collect::<Vec<_>>().join(" ");
            (!words.is_empty()).then_some(words)
        };
        let title = words("title").or_else(|| words("firstMessage"));
        let title = title.unwrap_or_else(|| "Untitled".to_owned());
        Some(Session {
            id: one["id"].as_str()?.to_owned(),
            source: one["source"].as_str().unwrap_or_default().to_owned(),
            first: words("firstMessage").filter(|first| *first != title),
            title,
            last_active: one["lastActiveAt"].as_str().and_then(millis),
            state: match one["state"].as_str() {
                Some("changed") => State::Changed,
                Some("here") => State::Here,
                Some("deleted") => State::Deleted,
                Some("elsewhere") => State::Elsewhere,
                _ => State::New,
            },
        })
    };
    let folder = |one: &Value| {
        let sessions = one["sessions"].as_array().into_iter().flatten();
        let sessions: Vec<Session> = sessions.filter_map(session).collect();
        let mut project = welcome::candidate(one)?;
        let sources: BTreeSet<&str> = sessions.iter().map(|one| one.source.as_str()).collect();
        project.sources = sources.into_iter().map(str::to_owned).collect();
        project.threads = sessions.len() as u64;
        project.last_active = sessions.iter().filter_map(|one| one.last_active).max();
        (!sessions.is_empty()).then_some(Folder { project, sessions })
    };
    let folders = answer["projects"].as_array().into_iter().flatten();
    let at = answer["scannedAt"].as_str().and_then(millis);
    List {
        folders: folders.filter_map(folder).collect(),
        gone: answer["folderGone"].as_u64().unwrap_or(0),
        no_project: answer["noProject"].as_u64().unwrap_or(0),
        truncated: answer["truncated"] == true,
        at: at.unwrap_or_default(),
    }
}

#[must_use]
pub fn list_call() -> Call {
    Call::read(LIST, json!({})).within(LONG)
}

/// What a press beside the search picks, of what the search leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Recent,
    All,
    None,
}

impl List {
    fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.folders.iter().flat_map(|folder| &folder.sessions)
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.folders
            .iter()
            .map(|folder| folder.sessions.len())
            .sum()
    }

    /// What is ticked when the list comes: the last 30 days, without what is here, was deleted
    /// here, or comes with T3 Code.
    #[must_use]
    pub fn usual(&self) -> HashSet<String> {
        let recent = self.sessions().filter(|one| one.usual(self.at));
        recent.map(|one| one.id.clone()).collect()
    }

    /// What of `ids` can still be picked.
    #[must_use]
    pub fn still(&self, ids: &HashSet<String>) -> HashSet<String> {
        { self.sessions() }
            .filter(|one| one.pickable() && ids.contains(&one.id))
            .map(|one| one.id.clone())
            .collect()
    }

    /// The picks of `before` in this newer list: what `before` did not have is picked as usual.
    #[must_use]
    pub fn carried(&self, before: &Self, picked: &HashSet<String>) -> HashSet<String> {
        let known: HashSet<&str> = before.sessions().map(|one| one.id.as_str()).collect();
        let mut ids = self.still(picked);
        let mut new = self.usual();
        new.retain(|id| !known.contains(id.as_str()));
        ids.extend(new);
        ids
    }

    /// The folders with the sessions that `search` leaves, by their places. A folder whose own
    /// name fits keeps all of its.
    #[must_use]
    pub fn found(&self, search: &str) -> Vec<(usize, Vec<usize>)> {
        let search = search.to_lowercase();
        let words: Vec<&str> = search.split_whitespace().collect();
        let fits = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        { self.folders.iter().enumerate() }
            .filter_map(|(at, folder)| {
                let project = &folder.project;
                let name = format!("{} {}", project.title, project.path);
                let whole = fits(&name);
                let sessions: Vec<usize> = { folder.sessions.iter().enumerate() }
                    .filter(|(_, one)| {
                        whole || {
                            let first = one.first.as_deref().unwrap_or_default();
                            fits(&format!("{name} {} {first}", one.title))
                        }
                    })
                    .map(|(at, _)| at)
                    .collect();
                (!sessions.is_empty()).then_some((at, sessions))
            })
            .collect()
    }

    /// `picked` after a press of `which` while `search` is what the list is searched for.
    pub fn pick(&self, picked: &mut HashSet<String>, which: Which, search: &str) {
        for (folder, sessions) in self.found(search) {
            for at in sessions {
                let one = &self.folders[folder].sessions[at];
                let on = match which {
                    Which::Recent => one.usual(self.at),
                    Which::All => one.pickable(),
                    Which::None => false,
                };
                if on {
                    picked.insert(one.id.clone());
                } else {
                    picked.remove(&one.id);
                }
            }
        }
    }

    /// What is to be imported, folder by folder, in the order of the list.
    #[must_use]
    pub fn chosen(&self, picked: &HashSet<String>) -> Vec<Folder> {
        { self.folders.iter() }
            .filter_map(|folder| {
                let wanted = folder.sessions.iter();
                let wanted = wanted.filter(|one| one.pickable() && picked.contains(&one.id));
                let sessions: Vec<Session> = wanted.cloned().collect();
                let project = folder.project.clone();
                (!sessions.is_empty()).then_some(Folder { project, sessions })
            })
            .collect()
    }

    /// What cannot be picked, and why.
    #[must_use]
    pub fn left_out(&self) -> Option<String> {
        let sessions = |count: u64| match count {
            1 => "1 more session".to_owned(),
            many => format!("{many} more sessions"),
        };
        let gone = "in folders that are not there any more";
        let none = "in no project";
        Some(match (self.gone, self.no_project) {
            (0, 0) => return None,
            (count, 0) => format!("{} ran {gone}.", sessions(count)),
            (0, count) => format!("{} ran {none}.", sessions(count)),
            (one, two) => format!("{} ran {gone}, and {two} {none}.", sessions(one)),
        })
    }
}

/// The import of `folder` into its project: it says how far it is and never asks twice, and
/// what is here already is left alone, so the person may ask again.
#[must_use]
pub fn import(project: &str, folder: &Folder) -> Follow {
    let sessions: Vec<&str> = folder.sessions.iter().map(|one| one.id.as_str()).collect();
    let payload = json!({"projectId": project, "expectedWorkspaceRoot": folder.project.path,
        "sessions": sessions});
    Follow::once(IMPORT, payload)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub title: String,
    pub why: String,
}

/// What one run of the import came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Came {
    pub asked: usize,
    pub imported: u64,
    /// Threads that were here and got what was said since.
    pub continued: u64,
    pub here: u64,
    pub skipped: Vec<Skipped>,
    /// The server went away: what was not asked for or not answered.
    pub unanswered: usize,
}

impl Came {
    /// What a folder's import ended with.
    pub fn add(&mut self, folder: &Folder, result: &Value) {
        let count = |name: &str| result[name].as_u64().unwrap_or(0);
        self.imported += count("importedCount");
        self.continued += count("continuedCount");
        self.here += count("hereCount");
        let titles: HashMap<&str, &str> = { folder.sessions.iter() }
            .map(|one| (one.id.as_str(), one.title.as_str()))
            .collect();
        for one in result["skipped"].as_array().into_iter().flatten() {
            let listed = one["id"].as_str().and_then(|id| titles.get(id).copied());
            let title = listed.or(one["title"].as_str()).unwrap_or("Untitled");
            self.skipped.push(Skipped {
                title: title.to_owned(),
                why: one["why"].as_str().unwrap_or_default().to_owned(),
            });
        }
    }

    /// None of the folder came.
    pub fn refused(&mut self, folder: &Folder, why: &str) {
        self.skipped
            .extend(folder.sessions.iter().map(|one| Skipped {
                title: one.title.clone(),
                why: why.to_owned(),
            }));
    }

    /// Whether there is nothing to read about it.
    #[must_use]
    pub fn whole(&self) -> bool {
        self.skipped.is_empty() && self.unanswered == 0
    }

    /// "42 threads imported, 3 already here, 1 not imported".
    #[must_use]
    pub fn words(&self) -> String {
        let threads = |count: u64| if count == 1 { "thread" } else { "threads" };
        let mut parts = vec![format!(
            "{} {} imported",
            self.imported,
            threads(self.imported)
        )];
        if self.continued > 0 {
            parts.push(format!("{} brought up to date", self.continued));
        }
        if self.here > 0 {
            parts.push(format!("{} already here", self.here));
        }
        let left = self.skipped.len() + self.unanswered;
        if left > 0 {
            parts.push(format!("{left} not imported"));
        }
        parts.join(", ")
    }

    /// What there is to do about a server that went away.
    #[must_use]
    pub fn lost(&self) -> Option<String> {
        let sessions = match self.unanswered {
            0 => return None,
            1 => "1 session is".to_owned(),
            many => format!("{many} sessions are"),
        };
        Some(format!(
            "The server went away while it imported. {sessions} still to come: \
             import again, and what is here already is left alone."
        ))
    }
}

/// The words of the button that imports. `welcome`: it also ends the welcome.
#[must_use]
pub fn import_words(count: usize, welcome: bool) -> String {
    let threads = match count {
        0 if welcome => return "Start".to_owned(),
        0 => return "Import".to_owned(),
        1 => "Import 1 thread".to_owned(),
        many => format!("Import {many} threads"),
    };
    if welcome {
        threads + " and start"
    } else {
        threads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, title: &str, at: &str, state: &str) -> Value {
        json!({"id": id, "source": "codex", "providerInstanceId": "codex", "title": title,
            "firstMessage": format!("{title}\n first"), "lastActiveAt": at, "bytes": 10,
            "state": state})
    }

    fn listed() -> List {
        list(&json!({
            "projects": [
                {"path": "/work/harbour", "title": "harbour", "projectId": "p", "git": null,
                 "sessions": [
                    session("a", "Paint the crane", "2026-02-27T00:00:00Z", "new"),
                    session("b", "Count the buoys", "2026-02-20T00:00:00Z", "changed"),
                    session("c", "Sort the ropes", "2026-02-19T00:00:00Z", "here"),
                    session("d", "Old plan", "2025-02-19T00:00:00Z", "new"),
                 ]},
                {"path": "/work/notes", "title": "notes", "projectId": null, "git": null,
                 "sessions": [
                    session("e", "Letters", "2026-02-27T00:00:00Z", "elsewhere"),
                    session("f", "Lists", "2026-02-27T00:00:00Z", "deleted"),
                 ]},
                {"path": "/work/empty", "title": "empty", "sessions": []},
            ],
            "folderGone": 2, "noProject": 1, "truncated": false,
            "scannedAt": "2026-03-01T00:00:00Z",
        }))
    }

    fn sorted(ids: &HashSet<String>) -> Vec<&str> {
        let mut ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn the_last_thirty_days_are_ticked_and_what_is_here_cannot_be() {
        let list = listed();
        assert_eq!((list.folders.len(), list.count()), (2, 6));
        assert_eq!(sorted(&list.usual()), ["a", "b"]);
        let mut picked = list.usual();
        list.pick(&mut picked, Which::All, "");
        assert_eq!(sorted(&picked), ["a", "b", "d", "e", "f"]);
        list.pick(&mut picked, Which::None, "notes");
        assert_eq!(sorted(&picked), ["a", "b", "d"]);
        list.pick(&mut picked, Which::Recent, "");
        assert_eq!(sorted(&picked), ["a", "b"]);
        let first = list.folders[0].sessions[0].first.as_deref();
        assert_eq!(first, Some("Paint the crane first"));
    }

    #[test]
    fn a_search_looks_at_titles_first_words_and_folders() {
        let list = listed();
        assert_eq!(list.found(""), [(0, vec![0, 1, 2, 3]), (1, vec![0, 1])]);
        assert_eq!(list.found("BUOYS harbour"), [(0, vec![1])]);
        assert_eq!(list.found("notes"), [(1, vec![0, 1])]);
        assert_eq!(list.found("plan first"), [(0, vec![3])]);
        assert_eq!(list.found("submarine"), []);
    }

    #[test]
    fn a_newer_list_keeps_what_was_picked() {
        let before = listed();
        let mut now = listed();
        let mut new = now.folders[0].sessions[0].clone();
        new.id = "g".into();
        now.folders[0].sessions.push(new);
        let picked = HashSet::from(["d".to_owned(), "c".to_owned(), "gone".to_owned()]);
        assert_eq!(sorted(&now.carried(&before, &picked)), ["d", "g"]);
        assert_eq!(sorted(&now.still(&picked)), ["d"]);
    }

    #[test]
    fn what_is_asked_for_and_what_came() {
        let list = listed();
        let chosen = list.chosen(&HashSet::from(["d".into(), "a".into(), "c".into()]));
        assert_eq!(chosen.len(), 1);
        let asked = import("p", &chosen[0]);
        assert_eq!(asked.payload["sessions"], json!(["a", "d"]));
        assert_eq!(asked.payload["expectedWorkspaceRoot"], "/work/harbour");

        let mut came = Came {
            asked: 2,
            ..Came::default()
        };
        assert_eq!(came.words(), "0 threads imported");
        let result = json!({"importedCount": 1, "continuedCount": 0, "hereCount": 0,
            "skipped": [{"id": "d", "title": "d", "why": "It is too large."}]});
        came.add(&chosen[0], &result);
        assert!(!came.whole());
        assert_eq!(came.words(), "1 thread imported, 1 not imported");
        assert_eq!(came.skipped[0].title, "Old plan");
        came.refused(&chosen[0], "No.");
        came.unanswered = 1;
        assert_eq!(came.words(), "1 thread imported, 4 not imported");
        assert!(came.lost().unwrap().contains("1 session is still to come"));
    }

    #[test]
    fn what_cannot_be_picked_is_said() {
        let mut list = listed();
        let said =
            "2 more sessions ran in folders that are not there any more, and 1 in no project.";
        assert_eq!(list.left_out().as_deref(), Some(said));
        list.gone = 0;
        assert_eq!(
            list.left_out().as_deref(),
            Some("1 more session ran in no project.")
        );
        list.no_project = 0;
        assert_eq!(list.left_out(), None);
    }

    #[test]
    fn the_button() {
        assert_eq!(import_words(0, true), "Start");
        assert_eq!(import_words(0, false), "Import");
        assert_eq!(import_words(1, false), "Import 1 thread");
        assert_eq!(import_words(12, true), "Import 12 threads and start");
    }
}
