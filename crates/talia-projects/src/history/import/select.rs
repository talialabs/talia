//! Which of the sessions on the machine are a project's to bring in
//! (`recentThreads`): those of the last thirty days that ran in its folder or
//! in a linked worktree of it, newest first, within upstream's limits. They
//! are read one at a time. Everything here blocks.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek as _, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;
use talia_contracts::ServerSettingsFullWireProviderInstances;
use talia_contracts_rpc::AgentSessionSource as Source;
use talia_prims::js;

use super::Why;
use super::parse::{self, About, Parsed, Thread};
use super::read::{self, Identity, Most, Snapshot};
use super::record::Record;
use crate::history::folders::{self, Excluded};
use crate::history::transcripts::{self, Limits};
use crate::history::{Places, homes};
use crate::paths::{expand_home, resolve};

const WINDOW_MILLIS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_TRANSCRIPTS: usize = 100;
const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 1024 * 1024;

/// Which of a project's sessions are brought in.
pub(super) enum Choice {
    /// Upstream's: the newest of the last thirty days, their latest messages.
    Recent,
    /// These files, whatever their age, with all that was said.
    These(HashSet<String>),
}

impl Choice {
    pub(super) fn most(&self) -> Most {
        match self {
            Self::Recent => Most::LATEST,
            Self::These(_) => Most::ALL,
        }
    }
}

/// What is written down of a session that was brought in
/// (`AgentSessionImportSource`).
#[derive(Clone, Debug)]
pub(super) struct Recorded {
    pub provider: Source,
    pub instance: String,
    pub session_id: String,
    pub identity: Identity,
}

/// A linked worktree of the project the session ran in.
#[derive(Clone)]
pub(super) struct Worktree {
    pub path: String,
    pub branch: Option<String>,
}

pub(super) enum Outcome {
    Importable {
        thread: Box<Thread>,
        recorded: Recorded,
        worktree: Option<Worktree>,
    },
    Already(Recorded),
    /// Another file of a session that is taken care of.
    Duplicate(Recorded),
    Skipped {
        path: String,
        why: Why,
    },
}

struct Listed {
    source: Source,
    instance: String,
    home: String,
    path: String,
    modified: i64,
    root: Option<String>,
}

/// The thread id a Codex rollout's name starts with, and the id its history is
/// asked for by: the rollout's own when it has one.
pub(super) fn rollout_ids(path: &str) -> Option<(&str, &str)> {
    let name = path.strip_suffix(".zst").unwrap_or(path);
    let name = name.strip_suffix(".jsonl")?;
    let uuid = |text: &str| {
        text.len() == 36
            && text.bytes().enumerate().all(|(at, byte)| match at {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            })
    };
    let ends = |text: &'_ str, mark: u8| {
        let at = text.len().checked_sub(37)?;
        (text.as_bytes()[at] == mark && text.get(at + 1..).is_some_and(uuid)).then_some(at)
    };
    if let Some(at) = ends(name, b'_')
        && let Some(thread) = ends(&name[..at], b'-')
    {
        return Some((&name[thread + 1..at], &name[at + 1..]));
    }
    let at = ends(name, b'-')?;
    Some((&name[at + 1..], &name[at + 1..]))
}

pub(super) struct Sessions {
    excluded: Excluded,
    home: String,
    root: String,
    listed: std::vec::IntoIter<Listed>,
    projects: HashMap<String, Option<String>>,
    completed: Vec<Recorded>,
    /// The chosen files that were not found, to be told of.
    missing: Vec<String>,
    /// Only the files that a person chose are listed.
    chosen: bool,
    most: Most,
    seen: HashSet<(String, String)>,
    bytes: u64,
    decompression: u64,
    transcripts: usize,
    /// Codex's rollouts by the id their history is asked for by.
    rollouts: HashMap<String, HashMap<String, String>>,
    archived: HashMap<String, HashMap<String, String>>,
    names: HashMap<String, HashMap<String, String>>,
}

fn index_rollouts(paths: impl Iterator<Item = String>) -> HashMap<String, String> {
    paths
        .filter_map(|path| Some((rollout_ids(&path)?.1.to_owned(), path)))
        .collect()
}

impl Sessions {
    pub(super) fn prepare(
        places: &Places,
        accounts: &ServerSettingsFullWireProviderInstances,
        workspace_root: &str,
        completed: Vec<Recorded>,
        choice: Choice,
        now: i64,
    ) -> Self {
        let all = matches!(choice, Choice::These(_));
        let most = choice.most();
        let limits = if all { Limits::ALL } else { Limits::UPSTREAM };
        // One session may be as large as ever; all of them together were chosen.
        let bytes = if all { u64::MAX } else { MAX_BYTES };
        let excluded = Excluded::new(places);
        let root = resolve("/", &expand_home(workspace_root, &places.home));
        let real = fs::canonicalize(&root)
            .map_or_else(|_| root.clone(), |real| real.to_string_lossy().into_owned());
        let outside = excluded.excludes(&root) || excluded.excludes(&real);
        let mut this = Self {
            excluded,
            home: places.home.clone(),
            root: folders::identity(&root),
            listed: Vec::new().into_iter(),
            projects: HashMap::new(),
            completed,
            missing: Vec::new(),
            chosen: all,
            most,
            seen: HashSet::new(),
            bytes,
            decompression: bytes,
            transcripts: if all { usize::MAX } else { MAX_TRANSCRIPTS },
            rollouts: HashMap::new(),
            archived: HashMap::new(),
            names: HashMap::new(),
        };
        let mut chosen = match choice {
            Choice::Recent => None,
            Choice::These(files) => Some(files),
        };
        if outside {
            this.missing.extend(chosen.into_iter().flatten());
            return this;
        }
        let mut listed = Vec::new();
        for source in [Source::ClaudeAgent, Source::Codex, Source::Pi] {
            let homes = homes::of(places, accounts, source);
            let found = transcripts::collect(source, &homes, &this.excluded, limits);
            for group in found.groups {
                if source == Source::Codex {
                    let paths = group.transcripts.iter();
                    let paths = paths.filter_map(|file| file.path.to_str().map(str::to_owned));
                    this.rollouts
                        .entry(group.instance.clone())
                        .or_default()
                        .extend(index_rollouts(paths));
                }
                let folder = expand_home(&group.cwd, &places.home);
                if !folder.starts_with('/') || !this.belongs(&resolve("/", &folder)) {
                    continue;
                }
                for file in group.transcripts {
                    let Some(path) = file.path.to_str() else {
                        continue;
                    };
                    let wanted = match &mut chosen {
                        None => file.modified >= now - WINDOW_MILLIS && file.modified <= now,
                        Some(chosen) => chosen.remove(path),
                    };
                    if !wanted {
                        continue;
                    }
                    listed.push(Listed {
                        source,
                        instance: group.instance.clone(),
                        home: group.home.clone(),
                        path: path.to_owned(),
                        modified: file.modified,
                        root: file.root,
                    });
                }
            }
        }
        // On a tie the later path: a rewound rollout sorts after its original.
        listed
            .sort_by(|left, right| (right.modified, &right.path).cmp(&(left.modified, &left.path)));
        this.listed = listed.into_iter();
        this.missing.extend(chosen.into_iter().flatten());
        this
    }

    /// The project a folder counts toward, by its identity.
    fn project(&mut self, folder: &str) -> Option<String> {
        let excluded = &self.excluded;
        self.projects
            .entry(folder.to_owned())
            .or_insert_with(|| {
                folders::project_of(folder, excluded)
                    .ok()
                    .map(|project| project.key)
            })
            .clone()
    }

    fn belongs(&mut self, folder: &str) -> bool {
        folders::identity(folder) == self.root
            || self.project(folder).as_deref() == Some(self.root.as_str())
    }

    fn worktree(&mut self, folder: &str) -> Option<Worktree> {
        if folders::identity(folder) == self.root || self.project(folder).is_none() {
            return None;
        }
        let git_dir = folders::worktree_git_dir(folder)?;
        let head = fs::read_to_string(format!("{git_dir}/HEAD")).unwrap_or_default();
        let named = |text: &str, prefix: &str| {
            let text = text.trim_matches(|char: char| char.is_ascii_whitespace());
            text.strip_prefix(prefix)
                .filter(|name| !name.is_empty() && !name.contains('\n'))
                .map(str::to_owned)
        };
        let mut branch = named(&head, "ref: refs/heads/");
        // Only git knows the branch of a reftable repository.
        if branch.as_deref() == Some(".invalid") {
            let asked = Command::new("git")
                .args(["-C", folder, "symbolic-ref", "--quiet", "HEAD"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|output| output.status.success());
            branch = asked
                .and_then(|output| named(&String::from_utf8_lossy(&output.stdout), "refs/heads/"));
        }
        Some(Worktree {
            path: folder.to_owned(),
            branch,
        })
    }

    fn rollout(&mut self, instance: &str, home: &str, id: &str) -> Option<String> {
        if let Some(found) = self.rollouts.get(instance).and_then(|all| all.get(id)) {
            return Some(found.clone());
        }
        // A rollout that was archived is read as a base, never brought in.
        self.archived
            .entry(home.to_owned())
            .or_insert_with(|| {
                let folder = Path::new(home).join("archived_sessions");
                let files = fs::read_dir(folder).into_iter().flatten().flatten();
                index_rollouts(files.filter_map(|entry| {
                    let name = entry.file_name();
                    let path = entry.path().into_os_string().into_string().ok()?;
                    name.to_str()?.starts_with("rollout-").then_some(path)
                }))
            })
            .get(id)
            .cloned()
    }

    /// The lines a rewound rollout takes over from the ones before it, oldest
    /// first. `None` when it takes over none, or not all of them can be read.
    fn history(
        &mut self,
        listed: &Listed,
        records: &[Record],
        mut history: u64,
    ) -> Option<Vec<Record>> {
        fn base(records: &[Record]) -> Option<(String, u64)> {
            let meta = records
                .iter()
                .find(|record| record.kind.as_deref() == Some("session_meta"))?;
            let base = meta.payload.as_ref()?.history_base.as_ref()?;
            let id = base["thread_id"].as_str()?;
            let end = base["end_byte_offset"]
                .as_u64()
                .filter(|end| *end < 1 << 53)?;
            Some((id.to_owned(), end))
        }
        let mut prefixes: Vec<Vec<Record>> = Vec::new();
        let mut visited = HashSet::new();
        let mut next = base(records);
        while let Some((id, end)) = next {
            if !visited.insert(id.clone()) {
                return None;
            }
            let path = self.rollout(&listed.instance, &listed.home, &id)?;
            let packed = read::compressed(&path);
            if end
                > if packed {
                    self.decompression
                } else {
                    self.bytes
                }
            {
                return None;
            }
            let metadata = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
            if !packed {
                self.bytes -= end;
            }
            let identity = Identity::of(&path, &metadata);
            let inherited = read::read(
                &path,
                &identity,
                Source::Codex,
                self.most,
                &mut self.decompression,
                Some((end, history)),
            )
            .ok()?;
            history = inherited.history;
            next = base(&inherited.records);
            // The rollout's own line names the thread; an inherited one may
            // name the thread it was forked from.
            let kept = inherited.records.into_iter();
            prefixes.push(
                kept.filter(|record| record.kind.as_deref() != Some("session_meta"))
                    .collect(),
            );
        }
        (!prefixes.is_empty()).then(|| prefixes.into_iter().rev().flatten().collect())
    }

    /// The name Codex has for a thread: the last one it was given.
    fn name(&mut self, home: &str, thread: &str) -> Option<String> {
        self.names
            .entry(home.to_owned())
            .or_insert_with(|| codex_names(home))
            .get(thread)
            .cloned()
    }

    fn take(&mut self, listed: &Listed) -> Option<Outcome> {
        let skipped = |why| {
            let path = listed.path.clone();
            Some(Outcome::Skipped { path, why })
        };
        // A rewind leaves the older rollouts on disk.
        if listed.source == Source::Codex
            && let Some((thread, _)) = rollout_ids(&listed.path)
            && self
                .seen
                .contains(&(listed.instance.clone(), thread.to_owned()))
        {
            return None;
        }
        let completed: Vec<&Recorded> = self
            .completed
            .iter()
            .filter(|recorded| {
                recorded.instance == listed.instance && recorded.identity.path == listed.path
            })
            .collect();
        if completed.is_empty() && (self.transcripts == 0 || self.bytes == 0) {
            return skipped(Why::TooMany);
        }
        let Some(metadata) = fs::metadata(&listed.path)
            .ok()
            .filter(fs::Metadata::is_file)
        else {
            return skipped(Why::Gone);
        };
        let identity = Identity::of(&listed.path, &metadata);
        let done = completed
            .into_iter()
            .find(|recorded| recorded.provider == listed.source && recorded.identity == identity)
            .cloned();
        if let Some(done) = done {
            let new = self
                .seen
                .insert((done.instance.clone(), done.session_id.clone()));
            return new.then_some(Outcome::Already(done));
        }
        let packed = read::compressed(&listed.path);
        if self.transcripts == 0
            || identity.size > read::MAX_TRANSCRIPT_BYTES
            || identity.size > self.bytes
            || (packed && self.decompression == 0)
        {
            return skipped(Why::TooLarge);
        }
        self.bytes -= identity.size;
        let snapshot = read::read(
            &listed.path,
            &identity,
            listed.source,
            self.most,
            &mut self.decompression,
            None,
        );
        match snapshot {
            Ok(snapshot) => self.parsed(listed, identity, snapshot),
            Err(why) => skipped(why),
        }
    }

    fn parsed(
        &mut self,
        listed: &Listed,
        identity: Identity,
        snapshot: Snapshot,
    ) -> Option<Outcome> {
        let skipped = |why| {
            let path = listed.path.clone();
            Some(Outcome::Skipped { path, why })
        };
        let Some(cwd) = &snapshot.cwd else {
            return skipped(Why::Unreadable);
        };
        let cwd = match &listed.root {
            Some(root) if self.excluded.is_only_scratch(cwd) => root,
            _ => cwd,
        };
        let folder = expand_home(cwd, &self.home);
        if !folder.starts_with('/') {
            return skipped(Why::Unreadable);
        }
        let folder = resolve("/", &folder);
        if !self.belongs(&folder) {
            return skipped(Why::Elsewhere);
        }
        let worktree = self.worktree(&folder);
        let inherited = (listed.source == Source::Codex)
            .then(|| self.history(listed, &snapshot.records, snapshot.history))
            .flatten();
        let whole = inherited.is_some();
        let records = match inherited {
            Some(mut records) => {
                records.extend(snapshot.records);
                records
            }
            None => snapshot.records,
        };
        let name = Path::new(&listed.path).file_name()?.to_str()?;
        let ending = if read::compressed(name) {
            ".jsonl.zst"
        } else {
            ".jsonl"
        };
        let about = About {
            source: listed.source,
            file_name: name.strip_suffix(ending).unwrap_or(name),
            last_active: listed.modified,
            most: self.most.messages,
            only_said: self.chosen,
        };
        let mut thread = match parse::records(&about, &records, &snapshot.claude, snapshot.dropped)
        {
            Parsed::Thread(thread) => thread,
            // A history that could not be read may hold the conversation.
            Parsed::Empty if listed.source == Source::Codex && !whole => {
                return skipped(Why::PartMissing);
            }
            // Only one that was asked for is told of.
            Parsed::Empty if self.chosen => return skipped(Why::Nothing),
            Parsed::Empty => return None,
            Parsed::Unusable => return skipped(Why::Nothing),
        };
        // Only a session that is taken uses up a place.
        self.transcripts -= 1;
        if listed.source == Source::Codex
            && let Some(name) = self.name(&listed.home, &thread.session_id)
        {
            thread.title = name;
        }
        let recorded = Recorded {
            provider: listed.source,
            instance: listed.instance.clone(),
            session_id: thread.session_id.clone(),
            identity,
        };
        if !self
            .seen
            .insert((recorded.instance.clone(), recorded.session_id.clone()))
        {
            return Some(Outcome::Duplicate(recorded));
        }
        Some(Outcome::Importable {
            thread,
            recorded,
            worktree,
        })
    }
}

/// The names Codex has for its threads, in one of its homes.
pub(in crate::history) fn codex_names(home: &str) -> HashMap<String, String> {
    thread_names(&Path::new(home).join("session_index.jsonl")).unwrap_or_default()
}

fn thread_names(path: &Path) -> Option<HashMap<String, String>> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok().filter(fs::Metadata::is_file)?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(MAX_INDEX_BYTES + 1)))
        .ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_INDEX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut names = HashMap::new();
    for line in String::from_utf8_lossy(&bytes).split('\n') {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let (Some(id), Some(name)) = (entry["id"].as_str(), entry["thread_name"].as_str())
            && !js::trim(name).is_empty()
        {
            names.insert(id.to_owned(), js::trim(name).to_owned());
        }
    }
    Some(names)
}

impl Iterator for Sessions {
    type Item = Outcome;

    fn next(&mut self) -> Option<Outcome> {
        if let Some(path) = self.missing.pop() {
            let why = Why::Gone;
            return Some(Outcome::Skipped { path, why });
        }
        loop {
            let listed = self.listed.next()?;
            if let Some(outcome) = self.take(&listed) {
                return Some(outcome);
            }
        }
    }
}
