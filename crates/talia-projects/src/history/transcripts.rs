//! The session files of Claude, Codex and Pi, and the folders they ran in
//! (`discoverClaudeTranscripts` and its siblings, `groupTranscriptsByCwd`).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::{self, FileType, Metadata};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

use regex::Regex;
use talia_contracts_rpc::AgentSessionSource;
use talia_prims::collate::locale_compare;
use talia_prims::js;
use talia_store::rusqlite::{Connection, OpenFlags};

use super::cwd::{self, Budget};
use super::folders::Excluded;
use super::homes::Home;

/// How much of one agent's history is looked through.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    sessions: usize,
    bytes: u64,
    records: usize,
}

impl Limits {
    pub(super) const UPSTREAM: Self = Self {
        sessions: 5_000,
        bytes: 64 * 1024 * 1024,
        records: 100_000,
    };
    /// All of it: only a history that nobody has is cut off.
    pub(super) const ALL: Self = Self {
        sessions: 200_000,
        bytes: 8 * 1024 * 1024 * 1024,
        records: 20_000_000,
    };

    /// Listings and stats, over all the homes.
    fn operations(self) -> usize {
        self.sessions * 4
    }
}

const MAX_CODEX_ROOTS: i64 = 100_000;

/// Original rollouts end in their thread's id, rewound ones in
/// `<thread id>_<rollout id>`.
static ROLLOUT: LazyLock<Regex> = LazyLock::new(|| {
    let id = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
    #[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
    Regex::new(&format!(r"(?i)-({id})(?:_({id}))?\.jsonl(?:\.zst)?$")).unwrap()
});

pub(super) fn codex_thread(path: &Path) -> Option<String> {
    let path = path.to_string_lossy();
    Some(ROLLOUT.captures(&path)?[1].to_owned())
}

#[derive(Clone)]
struct Session {
    path: PathBuf,
    size: u64,
    /// When it was last written.
    modified: i64,
    instance: String,
    /// The folder of the Codex project its chat was moved to.
    root: Option<String>,
}

/// The sessions one account had in one folder.
pub(super) struct Group {
    pub source: AgentSessionSource,
    pub instance: String,
    /// The account's sessions folder.
    pub home: String,
    pub cwd: String,
    pub threads: usize,
    pub last_active: i64,
    pub transcripts: Vec<Transcript>,
}

/// One session file.
pub(super) struct Transcript {
    pub path: PathBuf,
    pub modified: i64,
    /// The folder of the Codex project its chat was moved to.
    pub root: Option<String>,
}

#[derive(Default)]
pub(super) struct Found {
    pub groups: Vec<Group>,
    pub truncated: bool,
}

/// A file's time in whole milliseconds, cut off as Node does.
fn modified(metadata: &Metadata) -> Option<i64> {
    let since = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// Looks through one home for at most `limit` operations.
struct Walk {
    limit: usize,
    used: usize,
    truncated: bool,
    sessions: Vec<Session>,
}

impl Walk {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            used: 0,
            truncated: false,
            sessions: Vec::new(),
        }
    }

    /// Takes one operation; false when there is none left.
    fn step(&mut self) -> bool {
        if self.used >= self.limit {
            self.truncated = true;
            return false;
        }
        self.used += 1;
        true
    }

    /// The names in a folder that are of a `wanted` type.
    fn list(&mut self, folder: &Path, wanted: impl Fn(FileType, &str) -> bool) -> Vec<String> {
        if !self.step() {
            return Vec::new();
        }
        let mut names: Vec<String> = fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                wanted(entry.file_type().ok()?, &name).then_some(name)
            })
            .collect();
        names.sort_unstable();
        names
    }

    fn folders(&mut self, folder: &Path) -> Vec<String> {
        self.list(folder, |kind, _| kind.is_dir() || kind.is_symlink())
    }

    fn files(&mut self, folder: &Path, wanted: impl Fn(&str) -> bool) -> Vec<String> {
        self.list(folder, |kind, name| !kind.is_dir() && wanted(name))
    }

    /// Adds a session; false when nothing more may be looked at.
    fn add(&mut self, path: PathBuf, instance: &str) -> bool {
        if !self.step() {
            return false;
        }
        let Ok(metadata) = fs::metadata(&path) else {
            return true;
        };
        if let Some(modified) = modified(&metadata).filter(|_| metadata.is_file()) {
            self.sessions.push(Session {
                path,
                size: metadata.len(),
                modified,
                instance: instance.to_owned(),
                root: None,
            });
        }
        true
    }

    /// `projects/<folder>/<session>.jsonl`, the folder last written to first:
    /// when the operations run out, the oldest sessions are the ones missing.
    fn claude(&mut self, home: &Home) {
        let projects = Path::new(&home.path).join("projects");
        let names = self.folders(&projects);
        let undated = names.get(self.limit..).unwrap_or_default().to_vec();
        let mut dated: Vec<(i64, String)> = names
            .into_iter()
            .take(self.limit)
            .filter_map(|name| {
                let metadata = fs::metadata(projects.join(&name)).ok()?;
                (metadata.is_dir()).then(|| (modified(&metadata).unwrap_or(0), name))
            })
            .collect();
        dated.sort_by(|left, right| {
            Reverse(left.0)
                .cmp(&Reverse(right.0))
                .then_with(|| locale_compare(&left.1, &right.1))
        });
        for name in dated.into_iter().map(|(_, name)| name).chain(undated) {
            let folder = projects.join(name);
            for file in self.files(&folder, |name| name.ends_with(".jsonl")) {
                if !self.add(folder.join(file), &home.instance) {
                    return;
                }
            }
            if self.truncated {
                return;
            }
        }
    }

    /// `sessions/<year>/<month>/<day>/rollout-….jsonl`, the newest day first.
    /// Upstream lists a month's days when it gets there; here all days are
    /// listed before the first session is looked at.
    fn codex(&mut self, home: &Home) {
        let home_path = Path::new(&home.path);
        let mut days = vec![home_path.join("sessions")];
        for _ in 0..3 {
            let mut below = Vec::new();
            for folder in days {
                let names = self.folders(&folder);
                below.extend(names.iter().rev().map(|name| folder.join(name)));
            }
            days = below;
        }
        let rollout = |name: &str| {
            name.starts_with("rollout-")
                && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
        };
        'days: for day in days {
            for file in self.files(&day, rollout).iter().rev() {
                if !self.add(day.join(file), &home.instance) {
                    break 'days;
                }
            }
        }
        let roots = codex_roots(home_path).unwrap_or_default();
        for session in &mut self.sessions {
            session.root = codex_thread(&session.path).and_then(|id| roots.get(&id).cloned());
        }
    }

    /// A folder for each folder worked in, or, in a folder of the user's
    /// choice, the sessions themselves.
    fn pi(&mut self, home: &Home) {
        let sessions = Path::new(&home.path);
        let names = self.list(sessions, |kind, name| {
            !kind.is_file() || name.ends_with(".jsonl")
        });
        for name in names {
            let path = sessions.join(&name);
            if name.ends_with(".jsonl") {
                if !self.add(path, &home.instance) {
                    return;
                }
                continue;
            }
            for file in self.files(&path, |name| name.ends_with(".jsonl")) {
                if !self.add(path.join(file), &home.instance) {
                    return;
                }
            }
        }
    }
}

fn walk(source: AgentSessionSource, home: &Home, limit: usize) -> Walk {
    let mut walk = Walk::new(limit);
    match source {
        AgentSessionSource::ClaudeAgent => walk.claude(home),
        AgentSessionSource::Codex => walk.codex(home),
        AgentSessionSource::Pi => walk.pi(home),
    }
    walk
}

/// The first folder of the project each Codex chat is in. Only Codex's own
/// database says so: moving a chat leaves its session as it was.
fn codex_roots(home: &Path) -> talia_store::rusqlite::Result<HashMap<String, String>> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let database = Connection::open_with_flags(home.join("state_5.sqlite"), flags)?;
    database.busy_timeout(std::time::Duration::from_millis(100))?;
    let mut roots = HashMap::new();
    let mut rows = database.prepare(
        "SELECT threads.id AS id, project_roots.path AS path
         FROM threads JOIN project_roots ON project_roots.project_id = threads.project_id
         ORDER BY threads.rowid DESC, project_roots.position LIMIT ?",
    )?;
    let mut rows = rows.query([MAX_CODEX_ROOTS])?;
    while let Some(row) = rows.next()? {
        let (Ok(id), Ok(root)) = (row.get::<_, String>(0), row.get::<_, String>(1)) else {
            continue;
        };
        if !js::trim(&root).is_empty() {
            roots.entry(id).or_insert(root);
        }
    }
    Ok(roots)
}

/// Every home's sessions. What small homes leave of their share goes to those
/// that ran out, which are walked again with it.
fn discover(source: AgentSessionSource, homes: &[Home], most: usize) -> (Vec<Session>, bool) {
    let count = homes.len();
    let share = |index: usize| most / count + usize::from(index < most % count);
    let mut walks: Vec<Walk> = homes
        .iter()
        .enumerate()
        .map(|(index, home)| walk(source, home, share(index)))
        .collect();
    let used: usize = walks.iter().map(|walk| walk.used).sum();
    let mut unused = most.saturating_sub(used);
    loop {
        let starved: Vec<usize> = (0..count).filter(|index| walks[*index].truncated).collect();
        if unused == 0 || starved.is_empty() {
            break;
        }
        for (position, index) in starved.iter().enumerate() {
            let extra = unused.div_ceil(starved.len() - position);
            let before = walks[*index].used;
            walks[*index] = walk(source, &homes[*index], before + extra);
            unused = unused.saturating_sub(walks[*index].used.saturating_sub(before));
        }
    }
    let truncated = walks.iter().any(|walk| walk.truncated);
    let sessions = walks.into_iter().flat_map(|walk| walk.sessions).collect();
    (sessions, truncated)
}

/// The newest sessions, an equal number of each account while they last.
fn newest(mut sessions: Vec<Session>, most: usize) -> Vec<Session> {
    sessions.sort_by(|left, right| (right.modified, &right.path).cmp(&(left.modified, &left.path)));
    let mut order: Vec<String> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut turns: Vec<((usize, usize), Session)> = sessions
        .into_iter()
        .map(|session| {
            let account = order
                .iter()
                .position(|instance| *instance == session.instance)
                .unwrap_or_else(|| {
                    order.push(session.instance.clone());
                    order.len() - 1
                });
            let place = places.entry(session.instance.clone()).or_default();
            *place += 1;
            ((*place, account), session)
        })
        .collect();
    turns.sort_by_key(|(turn, _)| *turn);
    turns.truncate(most);
    turns.into_iter().map(|(_, session)| session).collect()
}

/// The folders the sessions of one agent ran in.
pub(super) fn collect(
    source: AgentSessionSource,
    homes: &[Home],
    excluded: &Excluded,
    limits: Limits,
) -> Found {
    if homes.is_empty() {
        return Found::default();
    }
    let (sessions, truncated) = discover(source, homes, limits.operations());
    let truncated = truncated || sessions.len() > limits.sessions;
    let mut budget = Budget {
        bytes: limits.bytes,
        operations: limits.operations(),
        records: limits.records,
        truncated: false,
    };
    let mut found = Found::default();
    let mut places: HashMap<(String, String), usize> = HashMap::new();
    // A rewound Codex thread has several files.
    let mut threads: Vec<HashSet<String>> = Vec::new();
    for session in newest(sessions, limits.sessions) {
        let Some(cwd) = cwd::of(source, &session.path, session.size, &mut budget) else {
            continue;
        };
        let cwd = match &session.root {
            Some(root) if excluded.is_only_scratch(&cwd) => root.clone(),
            _ => cwd,
        };
        let place = *places
            .entry((session.instance.clone(), cwd.clone()))
            .or_insert_with(|| {
                let home = homes.iter().find(|home| home.instance == session.instance);
                found.groups.push(Group {
                    source,
                    instance: session.instance.clone(),
                    home: home.map_or_else(String::new, |home| home.path.clone()),
                    cwd,
                    threads: 0,
                    last_active: session.modified,
                    transcripts: Vec::new(),
                });
                threads.push(HashSet::new());
                found.groups.len() - 1
            });
        let thread = match source {
            AgentSessionSource::Codex => codex_thread(&session.path),
            _ => None,
        };
        threads[place].insert(thread.unwrap_or_else(|| session.path.display().to_string()));
        let group = &mut found.groups[place];
        group.threads = threads[place].len();
        group.last_active = group.last_active.max(session.modified);
        group.transcripts.push(Transcript {
            path: session.path,
            modified: session.modified,
            root: session.root,
        });
    }
    found.truncated = truncated || budget.truncated;
    found
}
