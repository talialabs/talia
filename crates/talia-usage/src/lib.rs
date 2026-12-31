//! The Usage page (`usage/UsageService.ts`): what the accounts of Claude,
//! Codex, Pi, OpenCode, Muse, Antigravity and Grok used, read from the
//! transcripts and databases
//! they keep, by day or hour and by model, with what it would cost on the API.
//! An account is only read once the user allowed it.

mod antigravity;
mod codex;
mod grok;
mod muse;
mod opencode;
mod physical;
mod pi;
mod prices;
mod rates;
mod records;
mod scan;
mod speeds;
mod store;
mod summaries;
mod summary;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::{
    EnvironmentCapabilities, Feature, Need, Registry, RpcError, RpcRequest, ServerOptions, Want,
};
use talia_claude::{launch, settings as claude};
use talia_codex::settings as codex_settings;
use talia_contracts::{
    NonBlankString, ProviderDriverKind, ProviderInstanceConfig, ProviderInstanceId,
    ProviderUsageAccess, ServerSettings, ServerSettingsFullWireUsageHistoryRetentionDays as Kept,
    TrimmedNonEmptyString, lit,
};
use talia_contracts_rpc::{
    UsageAccessRequest, UsageProviderKind, UsageReadError, UsageReadErrorReason, UsageResolution,
    UsageSource, UsageSourceFingerprint, UsageSourceStatus, UsageSummaryInput,
};
use talia_kernel::{Env, SettingsReader};
use talia_prims::{Clock, DateTimeUtc, Zone, js, timeout};
use talia_store::Store;
use tokio::sync::OnceCell;

pub use prices::PriceSource;
use prices::{Age, Prices};
use rates::Table;
use records::{Provider, Record};
use scan::Library;
use summaries::Summaries;
use summary::{Held, Rules, Sum, Window};

const VERSION: u64 = 6;
/// The drivers whose transcripts are read, in upstream's order.
const DRIVERS: [(&str, Provider); 6] = [
    ("claudeAgent", Provider::Claude),
    ("codex", Provider::Codex),
    ("pi", Provider::Pi),
    ("opencode", Provider::OpenCode),
    ("muse", Provider::Muse),
    ("antigravity", Provider::Antigravity),
];
/// Upstream no longer runs Grok, but reads what it left.
const GROK: &str = "grok";
const DAY: i64 = 24 * 60 * 60 * 1000;
/// A transcript can have been written just before the first day began
/// somewhere.
const SLACK: i64 = DAY + DAY / 2;

/// Where the server runs.
pub struct Machine {
    /// The user's home, where `~` points.
    pub home: PathBuf,
    /// The variables an agent inherits.
    pub env: BTreeMap<OsString, OsString>,
    pub hostname: String,
}

impl Machine {
    fn real() -> Self {
        let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .or_else(|_| std::fs::read_to_string("/etc/hostname"));
        #[cfg(target_os = "macos")]
        let hostname = hostname.or_else(|_| talia_mac::host_name());
        let hostname = hostname.unwrap_or_default();
        Self {
            home: std::env::var_os("HOME").unwrap_or_default().into(),
            env: std::env::vars_os().collect(),
            hostname: match hostname.trim() {
                "" => "localhost".to_owned(),
                name => name.to_owned(),
            },
        }
    }
}

/// An account whose transcripts could be read.
struct Account {
    id: String,
    driver: &'static str,
    provider: Provider,
    folders: Vec<Source>,
    access: Option<ProviderUsageAccess>,
}

/// Where one account's transcripts are.
#[derive(Clone)]
struct Source {
    provider: Provider,
    /// The folder it goes by.
    dir: PathBuf,
    /// Which volume that is, once found.
    volume: String,
    /// Every folder that is read for it, `dir` among them.
    roots: Vec<PathBuf>,
}

impl Source {
    fn of(provider: Provider, dir: PathBuf) -> Self {
        Self {
            provider,
            roots: vec![dir.clone()],
            dir,
            volume: String::new(),
        }
    }

    /// Whether its usage is in transcripts, not in databases.
    fn transcripts(&self) -> bool {
        !matches!(self.provider, Provider::OpenCode | Provider::Antigravity)
    }

    /// What it goes by among the windows read.
    fn coverage_key(&self) -> String {
        let mut key = format!("{}\0{}", self.provider.name(), self.dir.display());
        if self.roots != [self.dir.clone()] {
            for root in &self.roots {
                key.push('\0');
                key.push_str(&root.to_string_lossy());
            }
        }
        key
    }
}

fn kind(provider: Provider) -> UsageProviderKind {
    match provider {
        Provider::Claude => UsageProviderKind::Claude,
        Provider::Codex => UsageProviderKind::Codex,
        Provider::Pi => UsageProviderKind::Pi,
        Provider::Grok => UsageProviderKind::Grok,
        Provider::Muse => UsageProviderKind::Muse,
        Provider::OpenCode => UsageProviderKind::Opencode,
        Provider::Antigravity => UsageProviderKind::Antigravity,
    }
}

/// What a window adds up to.
struct Summed {
    buckets: Vec<Value>,
    sources: Vec<UsageSource>,
    pricing: Value,
    /// Some of it is as it was saved.
    remembered: bool,
}

pub struct Usage {
    env: Need<Env>,
    options: Need<ServerOptions>,
    settings: Want<dyn SettingsReader>,
    /// The history of turns, for the speeds a rollout does not say.
    store: Want<Store>,
    machine: Machine,
    source: Arc<dyn PriceSource>,
    prices: Arc<OnceCell<Arc<Prices>>>,
    host_id: OnceCell<TrimmedNonEmptyString>,
    library: Arc<Mutex<Library>>,
    saver: Arc<Saver>,
    /// The library's count of changes.
    generation: Arc<AtomicU64>,
    /// The last answers, for `maxStaleMs`; the newest last.
    answers: Mutex<VecDeque<Answered>>,
    muse_homes: Arc<muse::Homes>,
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn refused(detail: String) -> RpcError {
    let failure = TrimmedNonEmptyString::new(detail).map(|detail| UsageReadError {
        tag: lit::UsageReadError,
        reason: UsageReadErrorReason::InvalidWindow,
        detail,
        cause: None,
    });
    match failure.map(serde_json::to_value) {
        Ok(Ok(failure)) => RpcError::Fail(failure),
        _ => die("the refusal cannot be written"),
    }
}

/// The hours or days asked for, and when the first of them starts.
fn window(input: &UsageSummaryInput) -> Result<(Window, i64), RpcError> {
    let (since, until) = (input.since_day.as_str(), input.until_day.as_str());
    if since > until {
        return Err(refused(format!(
            "sinceDay '{since}' is after untilDay '{until}'"
        )));
    }
    let mut hours = None;
    if input.resolution.flatten() == Some(UsageResolution::Hour) {
        let instant = |text: &Option<Option<TrimmedNonEmptyString>>| {
            let text = text.as_ref()?.as_ref()?;
            DateTimeUtc::parse(text.as_str()).map(DateTimeUtc::millis)
        };
        let bounds = instant(&input.since_time).zip(instant(&input.until_time));
        let Some((from, to)) = bounds else {
            return Err(refused(
                "Hourly usage requires valid sinceTime and untilTime instants".to_owned(),
            ));
        };
        if to <= from || to - from > DAY {
            return Err(refused(
                "Hourly usage window must be greater than zero and at most 24 hours".to_owned(),
            ));
        }
        hours = Some((from, to));
    }
    let Some(start) = DateTimeUtc::parse(&format!("{since}T00:00:00Z")) else {
        return Err(refused(format!("sinceDay '{since}' is not a valid date")));
    };
    let window = Window {
        zone: Zone::named(input.time_zone.as_str()).unwrap_or_else(Zone::utc),
        since_day: since.to_owned(),
        until_day: until.to_owned(),
        hours,
    };
    Ok((window, hours.map_or(start.millis(), |(from, _)| from)))
}

/// The real path of a folder, or of the one it would be in.
fn resolved(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| {
        let parent = folder.parent().and_then(|p| std::fs::canonicalize(p).ok());
        match (parent, folder.file_name()) {
            (Some(parent), Some(name)) => parent.join(name),
            _ => folder.to_owned(),
        }
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where Antigravity keeps its data: those named by `ANTIGRAVITY_DATA_DIR`,
/// else those of its programs.
fn antigravity_roots(env: &BTreeMap<OsString, OsString>, home: &Path) -> Vec<PathBuf> {
    let named: Vec<PathBuf> = env
        .get(std::ffi::OsStr::new("ANTIGRAVITY_DATA_DIR"))
        .and_then(|value| value.to_str())
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(js::trim)
        .filter(|value| !value.is_empty())
        .map(|root| launch::resolve(None, &launch::expand_home(root, home)))
        .collect();
    let roots = if named.is_empty() {
        let gemini = [
            "antigravity",
            "antigravity-cli",
            "antigravity-ide",
            "antigravity-backup",
        ];
        gemini
            .iter()
            .map(|name| home.join(".gemini").join(name))
            .chain([home.join(".config/antigravity")])
            .collect()
    } else {
        named
    };
    roots.iter().map(|root| resolved(root)).collect()
}

/// The folder of the databases below a root of Antigravity's data.
fn conversations(root: &Path) -> PathBuf {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    let nested = root.join("conversations");
    let dir = if nested.exists() { nested } else { root };
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

/// Which directory it is, wherever it is mounted.
fn volume(folder: &Path) -> String {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(folder).map_or_else(
        |_| String::new(),
        |metadata| format!("{}:{}", metadata.dev(), metadata.ino()),
    )
}

/// How long after an answer what was read is saved, so that the answers made
/// meanwhile share one write (upstream's `PERSIST_DEBOUNCE_MS`).
const SAVE_DELAY: Duration = Duration::from_secs(2);

/// How long a server that stops waits for the last save. A first reading of
/// many transcripts holds the library for longer, and saves nothing yet.
const LAST_SAVE: Duration = Duration::from_secs(3);

/// The saves of what was read: one a while after an answer, and one as the
/// server stops.
#[derive(Default)]
struct Saver {
    library: Arc<Mutex<Library>>,
    /// The last daily answers, saved after what they were made from.
    summaries: Arc<Mutex<Summaries>>,
    prices: Arc<OnceCell<Arc<Prices>>>,
    /// The library's count of changes when the saved scan had been read.
    loaded_at: Arc<OnceLock<u64>>,
    /// Held while writing: two writes of one file would cross.
    writing: Mutex<()>,
    /// Whether a save is waiting for its time.
    pending: AtomicBool,
}

impl Saver {
    async fn save(self: Arc<Self>, state_dir: PathBuf) {
        // What changes from here on needs a save of its own.
        self.pending.store(false, Ordering::SeqCst);
        let saved = tokio::task::spawn_blocking(move || {
            store::save(&state_dir, &self.writing, &self.library);
            self.save_summaries(&state_dir);
        });
        if let Err(error) = saved.await {
            tracing::warn!(%error, "what was read is not saved");
        }
    }

    /// Saves the answers beside what they were made from, once that is on
    /// the disk. Blocks.
    fn save_summaries(&self, state_dir: &std::path::Path) {
        let lock = || self.library.lock().unwrap_or_else(PoisonError::into_inner);
        let generation = {
            let library = lock();
            if library.changed {
                return;
            }
            library.generation.load(Ordering::SeqCst)
        };
        let Some(prices) = self.prices.get() else {
            return;
        };
        let pricing = serde_json::to_value(prices.describe()).unwrap_or_default();
        let old = self.loaded_at.get() == Some(&generation) && !prices.fetched_here();
        let _one = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        self.summaries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .save(state_dir, generation, &pricing["fetchedAt"], old);
    }

    /// The save of a server that stops.
    async fn save_last(self: Arc<Self>, clock: &dyn Clock, state_dir: PathBuf) {
        timeout(clock, LAST_SAVE, self.save(state_dir)).await;
    }

    fn save_later(self: &Arc<Self>, clock: &dyn Clock, state_dir: PathBuf) {
        if !self.pending.swap(true, Ordering::SeqCst) {
            let wait = clock.sleep(SAVE_DELAY);
            let saver = Arc::clone(self);
            tokio::spawn(async move {
                wait.await;
                saver.save(state_dir).await;
            });
        }
    }
}

/// How many answers are kept to give again (`SUMMARY_CACHE_CAPACITY`).
const ANSWERS: usize = 16;

/// An answer that may be given again: what was asked and what it was read
/// from, the answer, and when its reading started.
struct Answered {
    asked: String,
    answer: Value,
    at: i64,
}

/// An answer with no buckets where the page has them already.
fn unchanged(mut answer: Value, input: &UsageSummaryInput) -> Value {
    let known = input.if_revision.as_ref().and_then(Option::as_ref);
    if known.is_some_and(|known| answer["revision"] == known.as_str()) {
        answer["buckets"] = json!([]);
        answer["notModified"] = json!(true);
    }
    answer
}

/// Whether an answer says all there is: nothing in it is being read, missing or
/// waiting to be allowed.
fn settled(answer: &Value) -> bool {
    let unsettled = |source: &Value| {
        source["refreshing"] == true
            || source["status"] == "partial"
            || source["status"] == "failed"
    };
    let mut sources = answer["sources"].as_array().into_iter().flatten();
    answer["accessRequests"] == json!([]) && !sources.any(unsettled)
}

/// How long the settings say to keep usage history, as they are now.
fn retention(settings: &Want<dyn SettingsReader>) -> Option<Kept> {
    let settings = settings.get()?.current();
    Some(settings.usage_history_retention_days.clone())
}

/// Reads what an earlier run saved, once.
fn load(library: &mut Library, state_dir: &std::path::Path, loaded_at: &OnceLock<u64>) {
    if !library.loaded {
        store::load(state_dir, library);
        library.loaded = true;
        loaded_at.get_or_init(|| library.generation.load(Ordering::SeqCst));
    }
}

/// Forgets what was written before `cutoff`, unless the user has changed how
/// long to keep it since the request `asked`. Compared with the library held,
/// as another request may have held it for a whole scan.
fn forget_unless_changed(
    library: &Mutex<Library>,
    cutoff: i64,
    asked: Option<&Kept>,
    now: impl FnOnce() -> Option<Kept>,
) {
    let mut library = library.lock().unwrap_or_else(PoisonError::into_inner);
    if now().as_ref() == asked {
        library.forget(cutoff);
    }
}

/// Everything a reading needs, off the runtime.
struct Reading {
    window: Window,
    since: i64,
    rules: Rules,
    folders: Vec<Source>,
    /// The programs of Muses that have not said yet where their sessions are.
    pending: Vec<PathBuf>,
    /// Set once the saved scan has been read, with the count of changes then.
    loaded_at: Arc<OnceLock<u64>>,
    host_id: TrimmedNonEmptyString,
    /// Saved usage of deleted transcripts written to before it is not kept.
    cutoff: i64,
    /// How long history was to be kept when the request came.
    kept: Option<Kept>,
    /// Where what was read is saved.
    state_dir: PathBuf,
    /// The desktop app's name for the machine it started the server on.
    scope: Option<String>,
}

struct Read {
    provider: Provider,
    folder: PathBuf,
    volume: String,
    /// The folder's name on both sides of WSL, where it has one.
    physical: Option<TrimmedNonEmptyString>,
    /// Answered from what was saved, without looking at the transcripts.
    remembered: bool,
    found: scan::Folder,
}

impl Reading {
    /// Accounts can share a folder and keep archives of their own: the folder
    /// is one source, and every other one is read once. A folder that is gone
    /// is still where, and on the volume, it was last found.
    fn sources(&self, library: &mut Library) -> Vec<Source> {
        let mut seen = HashSet::new();
        let mut sources: Vec<Source> = Vec::new();
        for source in &self.folders {
            let provider = source.provider;
            let asked = (provider, source.dir.clone());
            let known = library.sources.get(&asked);
            let real = |folder: &Path, last: Option<&PathBuf>| {
                std::fs::canonicalize(folder)
                    .ok()
                    .or_else(|| last.cloned())
                    .unwrap_or_else(|| resolved(folder))
            };
            let dir = real(&source.dir, known.map(|known| &known.dir));
            let all: Vec<(PathBuf, PathBuf)> = source
                .roots
                .iter()
                .map(|root| {
                    let found = match *root == source.dir {
                        true => dir.clone(),
                        false => real(root, known.and_then(|known| known.roots.get(root))),
                    };
                    (root.clone(), found)
                })
                .collect();
            let roots: Vec<PathBuf> = all
                .iter()
                .map(|(_, root)| root)
                .filter(|root| seen.insert((provider, (*root).clone())))
                .cloned()
                .collect();
            let mut found = volume(&dir);
            if source.transcripts() {
                // A folder that was made anew counts as the old one while
                // usage from the old one is kept.
                if let Some(known) = known.filter(|known| known.dir == dir) {
                    let moved = !found.is_empty()
                        && !known.volume.is_empty()
                        && known.volume != found
                        && library.holds(provider, &roots, self.cutoff);
                    if (moved || found.is_empty()) && !known.volume.is_empty() {
                        found.clone_from(&known.volume);
                    }
                }
                let now = store::Known {
                    dir: dir.clone(),
                    volume: found.clone(),
                    roots: all.into_iter().collect(),
                };
                if library.sources.get(&asked) != Some(&now) {
                    library.sources.insert(asked, now);
                    library.touch();
                }
            }
            let shared = sources
                .iter_mut()
                .find(|held| held.provider == provider && held.dir == dir);
            match shared {
                Some(held) => held.roots.extend(roots),
                None if roots.is_empty() => {}
                None => sources.push(Source {
                    provider,
                    dir,
                    volume: found,
                    roots,
                }),
            }
        }
        sources.sort_by_key(|source| source.provider.rank());
        sources
    }

    /// Whether all of every transcript folder was read for this window before,
    /// so that what was saved answers for the moment.
    fn may_remember(&self, sources: &[Source], library: &Library) -> bool {
        let transcripts = || sources.iter().filter(|source| source.transcripts());
        let mut seen = HashSet::new();
        transcripts().next().is_some()
            && transcripts()
                .flat_map(|source| &source.roots)
                .all(|root| seen.insert(root))
            && transcripts().all(|source| {
                let covered = library.covered.get(&source.coverage_key());
                covered.is_some_and(|covered| *covered <= self.since)
            })
    }

    /// `keep_since` is what may be forgotten now; it is `0` once the user has
    /// changed how long to keep it.
    fn read(&self, library: &mut Library, provisional: bool, keep_since: i64) -> Vec<Read> {
        let mounts = self.scope.as_ref().map(|scope| {
            let mounts = std::fs::read_to_string(physical::MOUNTS).unwrap_or_default();
            (scope, mounts)
        });
        load(library, &self.state_dir, &self.loaded_at);
        let sources = self.sources(library);
        let remember = provisional && self.may_remember(&sources, library);
        // What one database says about a model holds for all.
        let conversations: Vec<PathBuf> = sources
            .iter()
            .filter(|source| source.provider == Provider::Antigravity)
            .map(|source| source.dir.clone())
            .collect();
        let remembered_conversations = remember
            .then(|| library.remembered_conversations(&conversations, self.since))
            .flatten();
        let from_memory = remembered_conversations.is_some();
        let mut found = match remembered_conversations {
            Some(found) => found,
            None if conversations.is_empty() => Vec::new(),
            None => library.conversations(&conversations, self.since, keep_since),
        }
        .into_iter();
        sources
            .into_iter()
            .map(|source| {
                // OpenCode's saved databases answer only where the transcripts do.
                let databases = (remember && source.provider == Provider::OpenCode)
                    .then(|| library.databases.remembered(&source.dir, self.since))
                    .flatten();
                let remembered = match source.provider {
                    Provider::Antigravity => from_memory,
                    Provider::OpenCode => databases.is_some(),
                    _ => remember && source.transcripts(),
                };
                let folder = match source.provider {
                    Provider::Antigravity => found.next().unwrap_or_default(),
                    Provider::OpenCode if remembered => databases.unwrap_or_default(),
                    provider if remembered => {
                        library.remembered(provider, &source.roots, self.since.max(self.cutoff))
                    }
                    provider => {
                        let read = library.folder(provider, &source.roots, self.since, self.cutoff);
                        // Only a whole reading answers for the window.
                        let whole = read.unread == 0 && !read.primary_missing;
                        if source.transcripts() && whole {
                            let key = source.coverage_key();
                            let covered = library.covered.get(&key);
                            if covered.is_none_or(|covered| *covered > self.since) {
                                library.covered.insert(key, self.since);
                                library.touch();
                            }
                        }
                        read
                    }
                };
                let physical = mounts.as_ref().and_then(|(scope, mounts)| {
                    let id = physical::source_id(&source.dir, scope, mounts)?;
                    TrimmedNonEmptyString::new(id).ok()
                });
                Read {
                    provider: source.provider,
                    volume: source.volume,
                    physical,
                    remembered,
                    found: folder,
                    folder: source.dir,
                }
            })
            .collect()
    }

    /// Whether the list may be too old to know a model that was used.
    fn lacks(&self, read: &[Read], table: &Table) -> bool {
        let mut asked: HashSet<&str> = HashSet::new();
        read.iter()
            .flat_map(|read| read.found.files.iter())
            .flat_map(|file| file.records.iter())
            .any(|record| {
                let model = record.priced_as.as_deref().unwrap_or(&record.model);
                let model = self
                    .rules
                    .aliases
                    .get(&*record.model)
                    .map_or(model, String::as_str);
                asked.insert(model) && {
                    !self.rules.overrides.contains_key(model.trim()) && table.lacks(model)
                }
            })
    }

    fn sum(&self, read: &[Read], table: &Table) -> Option<(Vec<Value>, Vec<UsageSource>)> {
        let paths: Vec<_> = read
            .iter()
            .map(|read| read.folder.to_string_lossy())
            .collect();
        let files = read.iter().flat_map(|read| &read.found.files);
        let records = files.map(|file| file.records.len()).sum();
        let mut sum = Sum::new(&self.window, &self.rules, table, records);
        let mut sources = Vec::new();
        let moved = moved_sessions(read);
        // After the folders of transcripts, before those of databases.
        let after = read
            .iter()
            .position(|read| matches!(read.provider, Provider::OpenCode | Provider::Antigravity))
            .unwrap_or(read.len());
        let mut after_pending = None;
        for (
            index,
            Read {
                provider,
                folder: _,
                volume,
                physical,
                remembered,
                found,
            },
        ) in read.iter().enumerate()
        {
            if index == after {
                after_pending = Some(sources.len());
            }
            let path: &str = &paths[index];
            let mut scanned = 0;
            let mut malformed = 0;
            let mut sessions: HashSet<&str> = HashSet::new();
            let mut counted = false;
            for file in &found.files {
                // A copy outside the window still tells which message it is.
                let mut any = false;
                let mut within: HashMap<String, u32> = HashMap::new();
                for record in &file.records {
                    any |= record.key.is_some() || self.window.holds(record.at);
                    let copy = moved_copy(record, &moved, &mut within);
                    let held = copy.map_or(Held::Read(record), |copy| Held::Own(Box::new(copy)));
                    if sum.add(held, path) {
                        counted = true;
                        if !record.session.is_empty() {
                            sessions.insert(&record.session);
                        }
                    }
                }
                scanned += u64::from(any);
                let inside = file.malformed.iter();
                malformed += inside.filter(|at| self.window.holds(**at)).count() as u64;
            }
            let note = match (found.missing, found.unread, found.primary_missing) {
                (true, ..) => Some("No transcript directory on this environment.".to_owned()),
                _ if found.note.is_some() => found.note.map(str::to_owned),
                (false, 0, false) => None,
                (false, 0, true) => Some(
                    "Active transcript directory is missing; usage may be incomplete.".to_owned(),
                ),
                (false, unread, _) => Some(format!(
                    "{unread} transcript path(s) could not be read; usage may be incomplete."
                )),
            };
            let incomplete = !found.missing
                && (found.unread > 0 || found.primary_missing || found.note.is_some());
            let skipped = (malformed > 0).then(|| {
                format!(
                    "{malformed} malformed or inconsistent usage record(s) were skipped; \
                     usage may be incomplete."
                )
            });
            let message: Vec<String> = note.into_iter().chain(skipped).collect();
            sources.push(UsageSource {
                fingerprint: UsageSourceFingerprint {
                    host_id: self.host_id.clone(),
                    provider: kind(*provider),
                    resolved_home_path: NonBlankString::new(path).ok()?,
                    volume_id: volume.clone(),
                    physical_source_id: physical.clone(),
                },
                status: if found.missing && scanned == 0 {
                    UsageSourceStatus::Missing
                } else if incomplete || malformed > 0 {
                    UsageSourceStatus::Partial
                } else {
                    UsageSourceStatus::Ok
                },
                scanned_files: scanned,
                skipped_files: 0,
                malformed_records: malformed,
                distinct_sessions: sessions.len() as u64,
                message: TrimmedNonEmptyString::new(message.join(" ")).ok(),
                // Saved usage misses what changed since, so the page is to
                // ask again. An empty source would only flash a loading row.
                refreshing: (*remembered
                    && match provider {
                        // Upstream asks again as soon as one holds anything.
                        Provider::Antigravity => {
                            found.files.iter().any(|file| !file.records.is_empty())
                        }
                        _ => counted,
                    })
                .then_some(lit::True),
            });
        }
        let at = after_pending.unwrap_or(sources.len());
        for (index, binary) in self.pending.iter().enumerate() {
            let path = NonBlankString::new(binary.to_string_lossy()).ok()?;
            sources.insert(
                at + index,
                UsageSource {
                    fingerprint: UsageSourceFingerprint {
                        host_id: self.host_id.clone(),
                        provider: UsageProviderKind::Muse,
                        resolved_home_path: path,
                        volume_id: String::new(),
                        physical_source_id: None,
                    },
                    status: UsageSourceStatus::Ok,
                    scanned_files: 0,
                    skipped_files: 0,
                    malformed_records: 0,
                    distinct_sessions: 0,
                    message: None,
                    refreshing: Some(lit::True),
                },
            );
        }
        Some((sum.finish(), sources))
    }
}

/// The sessions of Codex that are in more than one file: a rollout that was
/// archived after it was read is held twice.
fn moved_sessions(read: &[Read]) -> HashSet<Arc<str>> {
    let mut first: HashMap<Arc<str>, usize> = HashMap::new();
    let mut moved = HashSet::new();
    let codex = read.iter().filter(|read| read.provider == Provider::Codex);
    for (at, file) in codex.flat_map(|read| read.found.files.iter()).enumerate() {
        for record in file.records.iter().filter(|r| !r.session.is_empty()) {
            if *first.entry(Arc::clone(&record.session)).or_insert(at) != at {
                moved.insert(Arc::clone(&record.session));
            }
        }
    }
    moved
}

/// A record of such a session under a key that its other copy gets too. Equal
/// requests within one file stay apart.
fn moved_copy(
    record: &Record,
    moved: &HashSet<Arc<str>>,
    within: &mut HashMap<String, u32>,
) -> Option<Record> {
    if record.provider != Provider::Codex || !moved.contains(&record.session) {
        return None;
    }
    if record.key.is_some() {
        return None;
    }
    let totals = &record.totals;
    let same = format!(
        "{}\0{}\0{}\0{}:{}:{}:{}:{}",
        record.session,
        record.at,
        record.model,
        totals.input,
        totals.cached,
        totals.created,
        totals.output,
        totals.reasoning,
    );
    let nth = within.entry(same.clone()).or_default();
    *nth += 1;
    let key = format!("moved\0{same}\0{nth}");
    let mut copy = record.clone();
    copy.key = Some(key.into());
    Some(copy)
}

/// `computeUsageSummaryRevision`.
fn revision(input: &UsageSummaryInput, buckets: &[Value]) -> Result<String, RpcError> {
    let payload = json!([
        VERSION,
        input.time_zone,
        input.since_day,
        input.until_day,
        input.resolution.flatten().unwrap_or(UsageResolution::Day),
        input.since_time.as_ref().and_then(Option::as_ref),
        input.until_time.as_ref().and_then(Option::as_ref),
        input.model_filter.as_ref().and_then(Option::as_ref),
        buckets,
    ]);
    let text = talia_json::to_string(&payload).map_err(die)?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(text)))
}

impl Usage {
    fn new(app: &mut Registry, machine: Machine, source: Arc<dyn PriceSource>) -> Arc<Self> {
        let saver: Arc<Saver> = Arc::default();
        let generation = {
            let library = saver.library.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(&library.generation)
        };
        Arc::new(Self {
            generation,
            answers: Mutex::default(),
            env: app.needs(),
            options: app.needs(),
            settings: app.wants(),
            store: app.wants(),
            machine,
            source,
            prices: Arc::clone(&saver.prices),
            host_id: OnceCell::new(),
            library: Arc::clone(&saver.library),
            saver,
            muse_homes: Arc::default(),
        })
    }

    async fn prices(&self) -> &Arc<Prices> {
        let make = || async {
            let file = self.options.get().state_dir.join("usage-model-rates.json");
            let clock = Arc::clone(&self.env.get().clock);
            Arc::new(Prices::new(Arc::clone(&self.source), clock, file))
        };
        self.prices.get_or_init(make).await
    }

    /// The desktop app's name for this machine, on a server that it started.
    fn scope(&self) -> Option<String> {
        let scope = self
            .machine
            .env
            .get(std::ffi::OsStr::new(physical::SCOPE))?;
        let scope = js::trim(scope.to_str()?);
        (!scope.is_empty()).then(|| scope.to_owned())
    }

    /// The name this machine's folders go by, the same for every server that
    /// shares the data folder.
    async fn host_id(&self) -> Result<TrimmedNonEmptyString, RpcError> {
        let make = || async {
            let given = self.machine.env.get(std::ffi::OsStr::new("T3CODE_HOST_ID"));
            let given = given.map(|id| id.to_string_lossy().trim().to_owned());
            let file = self.options.get().base_dir.join("usage-host-id");
            let hostname = self.machine.hostname.clone();
            let id = match given.filter(|id| !id.is_empty()) {
                Some(id) => id,
                None => tokio::task::spawn_blocking(move || {
                    if let Ok(mut new) = std::fs::File::create_new(&file) {
                        let written =
                            std::io::Write::write_all(&mut new, format!("{hostname}\n").as_bytes());
                        if let Err(error) = written {
                            tracing::warn!(%error, "the usage host id is not saved");
                        }
                    }
                    let saved = std::fs::read_to_string(&file).unwrap_or_default();
                    match saved.trim() {
                        "" => hostname,
                        id => id.to_owned(),
                    }
                })
                .await
                .unwrap_or_default(),
            };
            TrimmedNonEmptyString::new(id).map_err(die)
        };
        self.host_id.get_or_try_init(make).await.cloned()
    }

    /// Where the sessions of each Muse that is on are, as Muse says; and the
    /// programs of those that have not said yet, unless they are waited for.
    async fn muse_sessions(
        &self,
        settings: Option<&ServerSettings>,
        wait: bool,
    ) -> (HashMap<String, PathBuf>, HashMap<String, PathBuf>) {
        let given = settings.map(|settings| &settings.provider_instances);
        let mut found = HashMap::new();
        let mut asking = HashMap::new();
        for (id, instance) in given.into_iter().flatten() {
            let wanted = instance.driver.as_str() == "muse"
                && instance.usage_access != Some(ProviderUsageAccess::Denied)
                && talia_rules::resolve_provider_instance_enabled(
                    "muse",
                    instance.enabled,
                    instance.config.as_ref(),
                );
            if !wanted {
                continue;
            }
            let entry = serde_json::to_value(instance).unwrap_or_default();
            let env = self.environment(&entry, |_| true);
            let command = muse::binary(&entry["config"], &self.machine.home);
            let clock = &self.env.get().clock;
            let cwd = &self.options.get().cwd;
            let state_dir = &self.options.get().state_dir;
            let home = self
                .muse_homes
                .home(&command, &env, cwd, clock, state_dir, wait)
                .await;
            match home {
                muse::Found::Home(home) => {
                    found.insert(id.as_str().to_owned(), home.join("sessions"));
                }
                muse::Found::Asking => {
                    asking.insert(id.as_str().to_owned(), PathBuf::from(command));
                }
                muse::Found::Nothing => {}
            }
        }
        (found, asking)
    }

    /// The accounts that are on (`usageInstances`), each driver's in the order
    /// of the settings, with its default one.
    fn accounts(
        &self,
        settings: Option<&ServerSettings>,
        muse: &HashMap<String, PathBuf>,
    ) -> Vec<Account> {
        let given = settings.map(|settings| &settings.provider_instances);
        let mut accounts = Vec::new();
        for (driver, provider) in DRIVERS {
            let mut found: Vec<(String, Value, Option<ProviderUsageAccess>)> = given
                .into_iter()
                .flatten()
                .filter(|(_, instance)| instance.driver.as_str() == driver)
                .filter_map(|(id, instance)| {
                    let enabled = talia_rules::resolve_provider_instance_enabled(
                        driver,
                        instance.enabled,
                        instance.config.as_ref(),
                    );
                    let entry = serde_json::to_value(instance).ok()?;
                    enabled.then(|| (id.as_str().to_owned(), entry, instance.usage_access))
                })
                .collect();
            let configured =
                given.is_some_and(|given| given.keys().any(|id| id.as_str() == driver));
            if !configured && talia_rules::resolve_provider_instance_enabled(driver, None, None) {
                found.push((driver.to_owned(), Value::Null, None));
            }
            if provider == Provider::Antigravity {
                accounts.extend(self.antigravity_accounts(found, given));
                continue;
            }
            accounts.extend(found.into_iter().filter_map(|(id, entry, access)| {
                let folders = match provider {
                    Provider::Muse => muse
                        .get(&id)
                        .map(|dir| Source::of(provider, dir.clone()))
                        .into_iter()
                        .collect(),
                    _ => self.folders(provider, &id, &entry)?,
                };
                Some(Account {
                    id,
                    driver,
                    provider,
                    folders,
                    access,
                })
            }));
        }
        accounts.extend(self.grok_accounts(settings));
        accounts
    }

    /// Grok's configured instances whose use was allowed; it is off unless
    /// someone turned it on, and asks for nothing.
    fn grok_accounts(&self, settings: Option<&ServerSettings>) -> Vec<Account> {
        let given = settings.map(|settings| &settings.provider_instances);
        given
            .into_iter()
            .flatten()
            .filter(|(_, instance)| {
                let config = instance.config.as_ref();
                let flag = config.and_then(|config| config.get("enabled")?.as_bool());
                instance.driver.as_str() == GROK
                    && instance.usage_access == Some(ProviderUsageAccess::Allowed)
                    && instance.enabled != Some(false)
                    && flag != Some(false)
                    && (instance.enabled == Some(true) || flag == Some(true))
            })
            .map(|(id, instance)| {
                let entry = serde_json::to_value(instance).unwrap_or_default();
                let env = self.environment(&entry, |name| name.eq_ignore_ascii_case("GROK_HOME"));
                let home = &self.machine.home;
                let grok = env
                    .get(std::ffi::OsStr::new("GROK_HOME"))
                    .and_then(|value| value.to_str())
                    .map(js::trim)
                    .filter(|value| !value.is_empty())
                    .map_or_else(|| home.join(".grok").display().to_string(), str::to_owned);
                let grok = launch::expand_home(&grok, home);
                let folder = launch::resolve(Some(&grok), "sessions");
                Account {
                    id: id.as_str().to_owned(),
                    driver: GROK,
                    provider: Provider::Grok,
                    folders: vec![Source::of(Provider::Grok, folder)],
                    access: instance.usage_access,
                }
            })
            .collect()
    }

    /// Antigravity's conversations are read together, so the first allowed
    /// account holds the folders of all: the data folders of each, their own
    /// profiles, and the profiles of instances that are gone.
    fn antigravity_accounts<'a>(
        &self,
        found: Vec<(String, Value, Option<ProviderUsageAccess>)>,
        configured: impl Into<Option<&'a IndexMap<ProviderInstanceId, ProviderInstanceConfig>>>,
    ) -> Vec<Account> {
        let home = &self.machine.home;
        let profiles = self.options.get().state_dir.join("providers/antigravity");
        let profile = |id: &str| profiles.join(hex(&Sha256::digest(id)));
        let allowed: Vec<_> = found
            .iter()
            .filter(|(_, _, access)| *access == Some(ProviderUsageAccess::Allowed))
            .collect();
        let mut folders = Vec::new();
        if !allowed.is_empty() {
            for (_, entry, _) in &allowed {
                let env = self.environment(entry, |_| true);
                folders.extend(antigravity_roots(&env, home));
            }
            for (id, _, _) in &allowed {
                folders.push(profile(id).join("antigravity-acp"));
            }
            // The profiles of instances that are off or not allowed stay unread.
            let unread: HashSet<PathBuf> = configured
                .into()
                .into_iter()
                .flatten()
                .filter(|(_, instance)| instance.driver.as_str() == "antigravity")
                .filter(|(id, _)| !allowed.iter().any(|(held, _, _)| held == id.as_str()))
                .map(|(id, _)| profile(id.as_str()))
                .collect();
            let mut kept: Vec<PathBuf> = std::fs::read_dir(&profiles)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.path())
                .filter(|path| !unread.contains(path))
                .collect();
            kept.sort_unstable();
            folders.extend(kept.into_iter().map(|path| path.join("antigravity-acp")));
        }
        let mut folders: Vec<Source> = folders
            .into_iter()
            .map(|root| Source::of(Provider::Antigravity, conversations(&root)))
            .collect();
        found
            .into_iter()
            .map(|(id, _, access)| Account {
                id,
                driver: "antigravity",
                provider: Provider::Antigravity,
                folders: match access {
                    Some(ProviderUsageAccess::Allowed) => std::mem::take(&mut folders),
                    _ => Vec::new(),
                },
                access,
            })
            .collect()
    }

    /// The server's variables with the instance's own, of those `takes`.
    fn environment(
        &self,
        entry: &Value,
        takes: impl Fn(&str) -> bool,
    ) -> BTreeMap<OsString, OsString> {
        let own = json!({ "environment": entry["environment"] });
        let variables = claude::parse_instance(&own).map(|(_, variables)| variables);
        let variables: Vec<_> = variables
            .unwrap_or_default()
            .into_iter()
            .filter(|variable| takes(&variable.name))
            .collect();
        claude::agent_env(&self.machine.env, &[], &variables, &self.machine.home)
    }

    /// Where the instance's transcripts are. Only that is of interest, not the
    /// files of the account.
    fn folders(&self, provider: Provider, id: &str, entry: &Value) -> Option<Vec<Source>> {
        let home = &self.machine.home;
        match provider {
            Provider::Claude => {
                let (mut settings, variables) = claude::parse_instance(entry).ok()?;
                settings.enabled = false;
                let places = claude::Places {
                    home: home.clone(),
                    managed: PathBuf::from("/etc/claude-code"),
                };
                let instance =
                    claude::Instance::new(settings, &variables, &self.machine.env, places);
                Some(vec![Source::of(
                    provider,
                    instance.config_dir.join("projects"),
                )])
            }
            Provider::Codex => {
                let (settings, variables) = codex_settings::parse_instance(entry).ok()?;
                let env = &self.machine.env;
                let state_dir = &self.options.get().state_dir;
                let instance = if settings.managed {
                    // Not in the `CODEX_HOME` of the server.
                    let id = ProviderInstanceId::new(id).ok()?;
                    codex_settings::Instance::managed(
                        &id, settings, &variables, env, home, state_dir,
                    )
                } else {
                    codex_settings::Instance::new(settings, &variables, env, home)
                };
                let shared = &instance.home.shared;
                // Upstream keeps what its own short requests used beside them.
                let hex = hex(id.as_bytes());
                let samples = state_dir.join("usage/codex-samples");
                let mut source = Source::of(provider, shared.join("sessions"));
                source.roots.push(shared.join("archived_sessions"));
                source.roots.push(samples.join(hex));
                Some(vec![source])
            }
            Provider::Pi => {
                let (_, variables) = claude::parse_instance(entry).ok()?;
                let env = claude::agent_env(&self.machine.env, &[], &variables, home);
                let args = entry["config"]["launchArgs"].as_str().unwrap_or_default();
                let folders = pi::folders(args, &env, home);
                Some(
                    folders
                        .into_iter()
                        .map(|dir| Source::of(provider, dir))
                        .collect(),
                )
            }
            Provider::OpenCode => {
                let env = self.environment(entry, |_| true);
                let roots = opencode::folders(&env, home);
                Some(
                    roots
                        .into_iter()
                        .map(|root| Source::of(provider, root))
                        .collect(),
                )
            }
            // Found elsewhere.
            Provider::Muse | Provider::Antigravity | Provider::Grok => None,
        }
    }

    fn requests(accounts: &[Account]) -> Vec<UsageAccessRequest> {
        accounts
            .iter()
            .filter(|account| account.access.is_none())
            .filter_map(|account| {
                let folders = account.folders.iter();
                // A database is not a list of transcripts to show.
                let listed =
                    !matches!(account.provider, Provider::OpenCode | Provider::Antigravity);
                Some(UsageAccessRequest {
                    instance_id: ProviderInstanceId::new(account.id.as_str()).ok()?,
                    driver: ProviderDriverKind::new(account.driver).ok()?,
                    provider: kind(account.provider),
                    paths: folders
                        .filter(|_| listed)
                        .flat_map(|source| source.roots.iter())
                        .filter_map(|root| TrimmedNonEmptyString::new(root.to_string_lossy()).ok())
                        .collect(),
                })
            })
            .collect()
    }

    /// `resolveServiceTiers`: the speeds of the requests that do not say
    /// theirs, from the turns this server ran.
    async fn with_speeds(&self, mut read: Vec<Read>) -> Result<Vec<Read>, RpcError> {
        let Some(store) = self.store.get() else {
            return Ok(read);
        };
        let records = read
            .iter()
            .filter(|read| read.provider == Provider::Codex)
            .flat_map(|read| read.found.files.iter())
            .flat_map(|file| file.records.iter());
        let asked: HashSet<speeds::Turn> = records.filter_map(speeds::Turn::of).collect();
        if asked.is_empty() {
            return Ok(read);
        }
        let speeds = speeds::resolve(store, asked).await;
        if speeds.is_empty() {
            return Ok(read);
        }
        let library = Arc::clone(&self.library);
        tokio::task::spawn_blocking(move || {
            let mut library = library.lock().unwrap_or_else(PoisonError::into_inner);
            let replaced = library.resolve(&speeds);
            for file in read.iter_mut().flat_map(|read| read.found.files.iter_mut()) {
                if let Some((_, new)) = replaced.iter().find(|(old, _)| Arc::ptr_eq(old, file)) {
                    *file = Arc::clone(new);
                }
            }
            read
        })
        .await
        .map_err(die)
    }

    /// Reads and adds up. A `provisional` answer is taken from what was saved
    /// where that covers the window.
    async fn sum(&self, reading: &Arc<Reading>, provisional: bool) -> Result<Summed, RpcError> {
        let prices = self.prices().await;
        // Nobody allowed anything yet: there is nothing to price.
        let wanted = !reading.folders.is_empty();
        let read = {
            let (reading, library) = (Arc::clone(reading), Arc::clone(&self.library));
            let settings = self.settings.clone();
            tokio::task::spawn_blocking(move || {
                let mut library = library.lock().unwrap_or_else(PoisonError::into_inner);
                let unchanged = retention(&settings) == reading.kept;
                let keep_since = if unchanged { reading.cutoff } else { 0 };
                reading.read(&mut library, provisional, keep_since)
            })
        };
        let listed = async {
            match wanted && !provisional {
                true => prices.ensure(Age::Day).await,
                false => prices.load().await,
            }
        };
        let (read, ()) = tokio::join!(read, listed);
        let mut read = read.map_err(die)?;
        let remembered = read.iter().any(|read| read.remembered);
        if !remembered {
            read = self.with_speeds(read).await?;
        }
        if wanted && !remembered {
            if provisional {
                prices.ensure(Age::Day).await;
            }
            if reading.lacks(&read, &prices.table()) {
                prices.ensure(Age::New).await;
            }
        }
        let (table, pricing) = (prices.table(), prices.describe());
        let reading = Arc::clone(reading);
        let summed = tokio::task::spawn_blocking(move || reading.sum(&read, &table));
        let (buckets, sources) = summed
            .await
            .map_err(die)?
            .ok_or_else(|| die("a transcript folder has no name"))?;
        Ok(Summed {
            buckets,
            sources,
            pricing: serde_json::to_value(pricing).map_err(die)?,
            remembered,
        })
    }

    /// `server.getUsageSummary`.
    async fn summary(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let mut input: UsageSummaryInput = serde_json::from_value(request.payload).map_err(die)?;
        input.model_filter = summary::canonical(input.model_filter.take().flatten()).map(Some);
        let (window, start) = window(&input)?;
        let started = self.env.get().clock.now_millis();
        let settings = self.settings.get().map(|settings| settings.current());
        let provisional = input.provisional.flatten() == Some(true)
            && input.await_refresh.flatten() != Some(true);
        // Before the saved scan is read, a page that asks for something for
        // the moment gets the last daily answer, and asks again.
        let hourly = input.resolution.flatten() == Some(UsageResolution::Hour);
        if provisional
            && !hourly
            && self.saver.loaded_at.get().is_none()
            && let Some(mut answer) = self.saved_answer(&input, settings.as_deref()).await?
        {
            let now = self.env.get().clock.now_millis();
            answer["scanDurationMs"] = json!((now - started).max(0));
            return Ok(unchanged(answer, &input));
        }
        // A page that may have an answer as old as `maxStaleMs` gets the last
        // one, if it was asked the same and nothing has changed since.
        let max_stale = input.max_stale_ms.flatten().filter(|_| !provisional);
        let max_stale = max_stale.unwrap_or(0);
        if max_stale > 0 {
            self.prices().await.load().await;
            let asked = self.asked(&input, settings.as_deref()).await?;
            let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
            let held = answers.iter().find(|held| {
                held.asked == asked && u64::try_from(started - held.at).unwrap_or(0) <= max_stale
            });
            if let Some(held) = held {
                let mut answer = held.answer.clone();
                answer["scanDurationMs"] = json!(0);
                return Ok(unchanged(answer, &input));
            }
        }
        let wait = input.await_refresh.flatten() == Some(true);
        let (muse, asking) = self.muse_sessions(settings.as_deref(), wait).await;
        let accounts = self.accounts(settings.as_deref(), &muse);
        let folders: Vec<Source> = accounts
            .iter()
            .filter(|account| account.access == Some(ProviderUsageAccess::Allowed))
            .flat_map(|account| account.folders.iter().cloned())
            .collect();
        let mut pending: Vec<PathBuf> = Vec::new();
        for account in &accounts {
            let allowed = account.access == Some(ProviderUsageAccess::Allowed);
            if allowed
                && let Some(binary) = asking.get(&account.id)
                && !pending.contains(binary)
            {
                pending.push(binary.clone());
            }
        }
        let rules = Rules {
            overrides: settings
                .as_deref()
                .map_or_else(Default::default, |settings| {
                    let prices = settings.usage_price_overrides.iter();
                    Table::overrides(prices.map(|(model, price)| (model.as_str(), price)))
                }),
            aliases: settings
                .as_deref()
                .map_or_else(Default::default, |settings| {
                    let aliases = settings.usage_model_aliases.iter();
                    Rules::aliases(aliases.map(|(model, name)| (model.as_str(), name.as_str())))
                }),
            filter: input.model_filter.clone().flatten(),
        };
        let kept = settings
            .as_deref()
            .map(|settings| settings.usage_history_retention_days.clone());
        let cutoff = match &kept {
            Some(Kept::Integer(days)) => {
                let days = i64::try_from(*days).unwrap_or(i64::MAX);
                started.saturating_sub(days.saturating_mul(DAY)).max(0)
            }
            _ => 0,
        };
        let reading = Arc::new(Reading {
            window,
            cutoff,
            kept,
            since: start - SLACK,
            rules,
            host_id: self.host_id().await?,
            folders,
            pending,
            loaded_at: Arc::clone(&self.saver.loaded_at),
            state_dir: self.options.get().state_dir.clone(),
            scope: self.scope(),
        });
        let mut answer = self.sum(&reading, provisional).await?;
        // With nothing to ask again for, a saved answer would pass as final.
        if answer.remembered
            && answer
                .sources
                .iter()
                .all(|source| source.refreshing.is_none())
        {
            answer = self.sum(&reading, false).await?;
        }
        let Summed {
            buckets,
            sources,
            pricing,
            remembered,
        } = answer;

        let library = Arc::clone(&self.library);
        let reader = self.settings.clone();
        let asked = Arc::clone(&reading);
        tokio::task::spawn_blocking(move || {
            let kept = asked.kept.as_ref();
            forget_unless_changed(&library, asked.cutoff, kept, || retention(&reader));
        })
        .await
        .map_err(die)?;
        let clock = self.env.get().clock.as_ref();
        self.saver.save_later(clock, reading.state_dir.clone());

        let revision = revision(&input, &buckets)?;
        let now = self.env.get().clock.now_millis();
        let mut answer = json!({
            "contractVersion": VERSION,
            "readAt": DateTimeUtc::from_millis(now).map(DateTimeUtc::format_iso),
            "timeZone": input.time_zone,
            "sinceDay": input.since_day,
            "untilDay": input.until_day,
            "buckets": buckets,
            "sources": sources,
            "pricing": pricing,
            "scanDurationMs": (now - started).max(0),
        });
        if let Some(Some(filter)) = &input.model_filter {
            answer["modelFilter"] = json!(filter);
        }
        answer["accessRequests"] = json!(Self::requests(&accounts));
        answer["revision"] = json!(revision);
        if !remembered && settled(&answer) && !hourly {
            let key = summaries::key(&input, settings.as_deref());
            if let Some(key) = key {
                let made = self.generation.load(Ordering::SeqCst);
                let summaries = &self.saver.summaries;
                let mut summaries = summaries.lock().unwrap_or_else(PoisonError::into_inner);
                summaries.remember(key, answer.clone(), made);
            }
        }
        if !remembered && settled(&answer) {
            let asked = self.asked(&input, settings.as_deref()).await?;
            let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
            answers.retain(|held| held.asked != asked);
            answers.push_back(Answered {
                asked,
                answer: answer.clone(),
                at: started,
            });
            if answers.len() > ANSWERS {
                answers.pop_front();
            }
        }
        Ok(unchanged(answer, &input))
    }

    /// The answer an earlier run saved for `input`, while the saved scan is
    /// read meanwhile.
    async fn saved_answer(
        &self,
        input: &UsageSummaryInput,
        settings: Option<&ServerSettings>,
    ) -> Result<Option<Value>, RpcError> {
        let Some(key) = summaries::key(input, settings) else {
            return Ok(None);
        };
        let state_dir = self.options.get().state_dir.clone();
        let summaries = Arc::clone(&self.saver.summaries);
        let held = state_dir.clone();
        let answer = tokio::task::spawn_blocking(move || {
            let mut summaries = summaries.lock().unwrap_or_else(PoisonError::into_inner);
            summaries.load(&held);
            summaries.saved(&key, &held)
        })
        .await
        .map_err(die)?;
        if answer.is_some() {
            let library = Arc::clone(&self.library);
            let loaded_at = Arc::clone(&self.saver.loaded_at);
            tokio::task::spawn_blocking(move || {
                let mut library = library.lock().unwrap_or_else(PoisonError::into_inner);
                load(&mut library, &state_dir, &loaded_at);
            });
            let prices = Arc::clone(self.prices().await);
            tokio::spawn(async move { prices.load().await });
        }
        Ok(answer)
    }

    /// What an answer is of: the question, the settings, the prices and what was
    /// read.
    async fn asked(
        &self,
        input: &UsageSummaryInput,
        settings: Option<&ServerSettings>,
    ) -> Result<String, RpcError> {
        let question = (
            &input.time_zone,
            &input.since_day,
            &input.until_day,
            input.resolution.flatten(),
            input.since_time.as_ref().and_then(Option::as_ref),
            input.until_time.as_ref().and_then(Option::as_ref),
            input.model_filter.as_ref().and_then(Option::as_ref),
        );
        let from = (
            settings,
            self.prices().await.describe(),
            self.generation.load(Ordering::SeqCst),
        );
        serde_json::to_string(&(question, from)).map_err(die)
    }

    /// `server.refreshUsageRates`.
    async fn refresh(&self) -> Result<Value, RpcError> {
        let prices = self.prices().await;
        prices.ensure(Age::New).await;
        serde_json::to_value(prices.describe()).map_err(die)
    }
}

/// `server.getUsageSummary` and `server.refreshUsageRates`.
pub struct UsageFeature {
    parts: Mutex<Option<(Machine, Arc<dyn PriceSource>)>>,
}

impl Default for UsageFeature {
    fn default() -> Self {
        Self::new(Machine::real(), Arc::new(prices::Online::default()))
    }
}

impl UsageFeature {
    pub fn new(machine: Machine, source: Arc<dyn PriceSource>) -> Self {
        Self {
            parts: Mutex::new(Some((machine, source))),
        }
    }
}

impl Feature for UsageFeature {
    fn name(&self) -> &'static str {
        "usage"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["usagePriceOverrides", "usageModelAliases"]);
        let parts = self
            .parts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some((machine, source)) = parts else {
            return;
        };
        let usage = Usage::new(app, machine, source);
        // What was read a moment before the server stops is saved too.
        let stopping = Arc::clone(&usage);
        app.on_stop(move || {
            let saver = Arc::clone(&stopping.saver);
            let state_dir = stopping.options.get().state_dir.clone();
            let env = Arc::clone(stopping.env.get());
            async move {
                saver.save_last(&*env.clock, state_dir).await;
                Ok(())
            }
        });
        let service = Arc::clone(&usage);
        app.unary("server.getUsageSummary", move |request| {
            let usage = Arc::clone(&service);
            async move { usage.summary(request).await }
        });
        app.unary("server.refreshUsageRates", move |_| {
            let usage = Arc::clone(&usage);
            async move { usage.refresh().await }
        });
    }
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;

    use super::*;
    use crate::scan::{Saved, Transcript};

    #[tokio::test]
    async fn a_server_that_stops_does_not_wait_for_a_long_reading() {
        let folder = tempfile::tempdir().expect("a folder");
        let (saver, clock) = (Arc::new(Saver::default()), ManualClock::at(0));
        let library = Arc::clone(&saver.library);
        let (held, is_held) = std::sync::mpsc::channel();
        let (end, ends) = std::sync::mpsc::channel::<()>();
        let reading = std::thread::spawn(move || {
            let _library = library.lock();
            held.send(()).expect("told");
            let _ = ends.recv();
        });
        is_held.recv().expect("held");
        let last = tokio::spawn({
            let (clock, state) = (clock.clone(), folder.path().to_owned());
            async move { saver.save_last(&clock, state).await }
        });
        clock.advance(LAST_SAVE).await;
        assert!(last.is_finished());
        drop(end);
        reading.join().expect("ended");
    }

    /// Another request can hold the library for a whole cold scan, so a
    /// setting read before it was to be had is too old to delete by.
    #[test]
    fn the_retention_is_compared_with_the_library_held() {
        let library = Mutex::new(Library::default());
        let file = (Provider::Claude, PathBuf::from("/a.jsonl"));
        let held = Saved {
            size: 1,
            modified: 1,
            read: Arc::new(Transcript {
                records: Vec::new(),
                malformed: Vec::new(),
            }),
            position: None,
        };
        library
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .files
            .insert(file.clone(), held);
        let kept = Kept::Integer(92);
        let now = || {
            assert!(library.try_lock().is_err(), "compared too early");
            Some(Kept::Unlimited(lit::Unlimited))
        };
        forget_unless_changed(&library, 10, Some(&kept), now);
        let library = library.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(library.files.contains_key(&file));
    }
}
