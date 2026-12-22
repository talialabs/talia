//! Pi's session tree, and where a rollback or a fork cuts it (`adapter.ts`).
//!
//! A session is a tree of entries, each naming the one before it, written one a
//! line to the session's file and listed by `get_entries`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_contracts::OrchestrationV2NativeRefStrength as Strength;
use talia_model::{ProviderTurn, Timestamp};
use tokio::io::{AsyncBufReadExt, BufReader};

pub struct Entry {
    parent: Option<String>,
    user: bool,
    label: bool,
    /// Epoch milliseconds; `None` when missing or unparsable.
    at: Option<i64>,
}

pub struct Listing {
    entries: HashMap<String, Entry>,
    pub leaf: Option<String>,
}

fn entry(value: &Value) -> Option<(String, Entry)> {
    let id = value["id"].as_str()?;
    let parent = match value.get("parentId") {
        Some(Value::Null) => None,
        Some(Value::String(parent)) => Some(parent.clone()),
        _ => return None,
    };
    Some((
        id.to_owned(),
        Entry {
            parent,
            user: value["type"] == "message" && value["message"]["role"] == "user",
            label: value["type"] == "label",
            at: value["timestamp"]
                .as_str()
                .and_then(|text| Timestamp::parse(text).ok())
                .map(Timestamp::epoch_millis),
        },
    ))
}

/// What a walk from an entry towards the root passed.
pub struct Walk {
    /// The user's messages, newest first.
    pub users: Vec<String>,
    pub reached_stop: bool,
}

impl Listing {
    /// `get_entries`, or `None` if it is not one that can be relied on.
    pub fn from_data(data: &Value) -> Option<Self> {
        let leaf = match data.get("leafId") {
            Some(Value::Null) => None,
            Some(Value::String(leaf)) => Some(leaf.clone()),
            _ => return None,
        };
        let mut entries = HashMap::new();
        for value in data["entries"].as_array()? {
            let (id, read) = entry(value)?;
            if entries.insert(id, read).is_some() {
                return None;
            }
        }
        Some(Self { entries, leaf })
    }

    /// A session file, whose leaf is its last entry. `None` if unreadable.
    pub async fn read(file: &Path) -> Option<Self> {
        let mut lines = BufReader::new(tokio::fs::File::open(file).await.ok()?).lines();
        let mut listing = Self {
            entries: HashMap::new(),
            leaf: None,
        };
        while let Some(line) = lines.next_line().await.ok()? {
            let value: Value = talia_json::parse(&line).unwrap_or_default();
            if let Some((id, read)) = entry(&value) {
                listing.leaf = Some(id.clone());
                listing.entries.insert(id, read);
            }
        }
        Some(listing)
    }

    pub fn has(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }

    pub fn at(&self, id: &str) -> Option<i64> {
        self.entries.get(id).and_then(|it| it.at)
    }

    pub fn user_in_window(&self, id: &str, from: i64, to: i64) -> bool {
        self.entries
            .get(id)
            .is_some_and(|it| it.user && it.at.is_some_and(|at| at >= from && at <= to))
    }

    /// From `from` towards the root, until `stop`. `None` if the tree loops.
    pub fn walk(&self, from: Option<&str>, stop: Option<&str>) -> Option<Walk> {
        let mut visited = HashSet::new();
        let mut users = Vec::new();
        let mut current = from;
        while let Some(id) = current {
            if Some(id) == stop {
                break;
            }
            let Some(entry) = self.entries.get(id) else {
                break;
            };
            if !visited.insert(id) {
                return None;
            }
            if entry.user {
                users.push(id.to_owned());
            }
            current = entry.parent.as_deref();
        }
        Some(Walk {
            users,
            reached_stop: current == stop,
        })
    }

    pub fn reaches(&self, from: Option<&str>, stop: &str) -> bool {
        self.walk(from, Some(stop))
            .is_some_and(|it| it.reached_stop)
    }

    /// The path to `head` without labels, which a fork drops and adds anew.
    fn content_path<'a>(&'a self, head: Option<&'a str>) -> Option<Vec<&'a str>> {
        let mut path = Vec::new();
        let mut visited = HashSet::new();
        let mut current = head;
        while let Some(id) = current {
            let entry = self.entries.get(id)?;
            if !visited.insert(id) {
                return None;
            }
            if !entry.label {
                path.push(id);
            }
            current = entry.parent.as_deref();
        }
        Some(path)
    }

    pub fn same_history(&self, head: Option<&str>, other: &Self, other_head: Option<&str>) -> bool {
        let own = self.content_path(head);
        own.is_some() && own == other.content_path(other_head)
    }

    /// Where the turn that began at `target` and ended at `completed` stops.
    pub fn retained(&self, target: &str, completed: Option<i64>) -> Option<Retained> {
        let leaf = self.leaf.as_deref()?;
        let walk = self.walk(Some(leaf), Some(target))?;
        if !walk.reached_stop || !self.has(target) {
            return None;
        }
        // An extension can leave later prompts in the source. Steers within
        // the turn that stays are kept.
        for id in walk.users.iter().rev() {
            let at = self.at(id)?;
            if at >= completed? {
                return Some(Retained {
                    head: self.entries.get(id)?.parent.clone()?,
                    fork: Some(id.clone()),
                });
            }
        }
        Some(Retained {
            head: leaf.to_owned(),
            fork: None,
        })
    }
}

pub struct Retained {
    pub head: String,
    /// The prompt to fork before.
    pub fork: Option<String>,
}

/// The session file a turn was recorded in.
pub fn turn_file(turn: &ProviderTurn) -> Option<&str> {
    let reference = turn.native_thread_ref.as_ref()?.as_ref()?;
    reference.native_id.as_ref().map(|id| id.as_str())
}

/// The turn's prompt in the tree, once it was read from there.
pub fn turn_entry(turn: &ProviderTurn) -> Option<&str> {
    let reference = turn.native_turn_ref.as_ref()?;
    if reference.strength != Strength::Strong {
        return None;
    }
    reference.native_id.as_ref().map(|id| id.as_str())
}

/// The first turn that goes. Turns without a reference left nothing on the
/// active branch.
pub struct Boundary<'a> {
    pub turn: &'a ProviderTurn,
    /// The last turn that stays, `None` for the start of the thread.
    pub target: Option<&'a ProviderTurn>,
    /// Its prompt, `None` when it was not captured and the tree has to be
    /// searched for it.
    pub entry: Option<&'a str>,
}

/// `piForkBoundary`. Only turns recorded in `file`, if given, can bound a fork
/// from it.
pub fn boundary<'a>(
    target: Option<&'a ProviderTurn>,
    turns: &'a [ProviderTurn],
    file: Option<&str>,
) -> Option<Boundary<'a>> {
    let after = target.map_or(0, |it| it.ordinal);
    let turn = turns
        .iter()
        .filter(|turn| {
            turn.ordinal > after
                && turn.native_turn_ref.is_some()
                && (file.is_none() || turn_file(turn) == file)
        })
        .min_by_key(|turn| turn.ordinal)?;
    Some(Boundary {
        turn,
        target,
        entry: turn_entry(turn),
    })
}

impl Boundary<'_> {
    /// `piUncapturedForkEntry`. Pi shares the server's clock, and a turn still
    /// running has no end, so its window stays open.
    pub fn uncaptured(&self, listing: &Listing, thread_created: i64) -> Option<String> {
        let started = self.turn.started_at?.epoch_millis();
        let from = match self.target {
            None => thread_created.min(started),
            Some(target) => target.completed_at.map_or(started, Timestamp::epoch_millis),
        };
        let to = self
            .turn
            .completed_at
            .map_or(i64::MAX, Timestamp::epoch_millis);
        let stop = self.target.and_then(turn_entry);
        if stop.is_some_and(|stop| !listing.has(stop)) {
            return None;
        }
        let walk = listing.walk(listing.leaf.as_deref(), stop)?;
        if !walk.reached_stop {
            return None;
        }
        let mut earliest = None;
        for id in walk.users {
            let at = listing.at(&id)?;
            if at >= from && at <= to {
                earliest = Some(id);
            }
        }
        earliest
    }
}

/// The session files beside one, newest name first.
pub async fn siblings(file: &Path) -> Vec<PathBuf> {
    let Some(folder) = file.parent() else {
        return Vec::new();
    };
    let Ok(mut listed) = tokio::fs::read_dir(folder).await else {
        return Vec::new();
    };
    let mut files = Vec::new();
    while let Ok(Some(entry)) = listed.next_entry().await {
        let session = entry.file_name().to_string_lossy().ends_with(".jsonl");
        if session && entry.file_type().await.is_ok_and(|it| it.is_file()) {
            files.push(entry.path());
        }
    }
    files.sort();
    files.reverse();
    files
}
