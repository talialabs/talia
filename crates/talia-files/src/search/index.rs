//! One folder's search index and what upstream keeps around the engine: the
//! paths git ignores, the symlinks, the watcher and refreshing
//! (`WorkspaceSearchIndex.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use fff_search::{WatchEvent, WatchEventKind};
use talia_git::Invoke;
use talia_prims::Clock;
use talia_prims::clock::timeout;
use tokio::sync::watch;

use super::finder::Finder;
use super::git_grep::Planned;
use super::ignore_file::{Decision, IgnoreFile};
use super::query::{is_lone_fuzzy_path, lowercase_plain_words, merge_symlink_matches, words};
use super::results::{
    Entry, Hit, Kind, Listing, Page, map_directories, map_files, map_mixed, tree,
};
use super::symlinks::{Folders, STAMP_SETTLE_MS, Scan, ScannedDirectory, is_below, read_folders};
use crate::errno::native_realpath;
use crate::git::Git;
use crate::node_path;
use crate::read::joined;

const MAX_ENTRIES: usize = 25_000;
const PAGE_SIZE: usize = MAX_ENTRIES + 2;
const SCAN_TIMEOUT: Duration = Duration::from_secs(15);
const PASSIVE_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
/// fff 0.11 disables filename fallback above this many matches.
const FILENAME_FALLBACK_MAX_MATCHES: usize = 15_000;
const UNWATCHED_SCAN_TTL_MS: i64 = 2_000;
const RESCAN_WAIT: Duration = Duration::from_millis(5);
const DIRECTORY_PAGE_SIZE: usize = 1_000;
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
const GIT_MAX_OUTPUT: usize = 16 * 1024 * 1024;
const ICON_EXTENSIONS: [&str; 16] = [
    ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg", ".png",
    ".svg", ".tif", ".tiff", ".webp", ".icns",
];

/// Runs `run` off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    joined(tokio::task::spawn_blocking(run).await)
}

pub(super) fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `isProjectFaviconPath`.
pub(crate) fn is_icon_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    ICON_EXTENSIONS.iter().any(|e| lower.ends_with(e))
}

/// A glob that keeps the file search to images, whatever the case.
fn image_constraint() -> String {
    let patterns: Vec<String> = ICON_EXTENSIONS
        .iter()
        .map(|extension| {
            extension[1..]
                .chars()
                .map(|c| format!("[{c}{}]", c.to_ascii_uppercase()))
                .collect()
        })
        .collect();
    format!("**/*.{{{}}}", patterns.join(","))
}

fn is_ignore_file(path: &str) -> bool {
    [".ignore", ".gitignore"].iter().any(|name| {
        path.strip_suffix(name)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with(['/', '\\']))
    })
}

/// What the watcher's thread writes and the requests read.
struct Flags {
    cwd: String,
    root: String,
    ignore_generation: AtomicU64,
    links_stale: AtomicBool,
    known_links: RwLock<Arc<HashSet<String>>>,
}

impl Flags {
    fn is_known_link(&self, path: &str) -> bool {
        let known = self
            .known_links
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        [&self.cwd, &self.root]
            .iter()
            .any(|base| known.contains(&node_path::relative(base, path)))
    }

    fn changed(&self, events: &[WatchEvent]) {
        // The engine answers an ignore-file edit by rescanning the folder,
        // reported as one rescan event.
        if events.iter().any(|event| {
            event.kind == WatchEventKind::Rescan || is_ignore_file(&event.path.to_string_lossy())
        }) {
            self.ignore_generation.fetch_add(1, Ordering::AcqRel);
        }
        // A link replaced in place is reported as modified, so edits to known
        // links count too.
        let edits_only = events.iter().all(|event| {
            let path = event.path.to_string_lossy();
            event.kind == WatchEventKind::Modified
                && !is_ignore_file(&path)
                && !self.is_known_link(&path)
        });
        if !edits_only {
            self.links_stale.store(true, Ordering::Release);
        }
    }
}

/// The paths git ignores, and those a `.ignore` file takes back.
#[derive(Default)]
pub(crate) struct Ignored {
    pub paths: HashSet<String>,
    pub reincluded: Vec<String>,
}

impl Ignored {
    /// Whether an entry the engine found stays out of the answers.
    pub(crate) fn hides(&self, path: &str) -> bool {
        let path = path.strip_suffix('/').unwrap_or(path);
        // The engine skips `.git` folders but indexes the `.git` file of a
        // linked worktree or submodule.
        if path.split('/').any(|part| part == ".git") {
            return true;
        }
        if self.paths.is_empty() {
            return false;
        }
        let mut candidate = path;
        while !candidate.is_empty() {
            if self.paths.contains(candidate) {
                return true;
            }
            match candidate.rfind('/') {
                Some(slash) => candidate = &candidate[..slash],
                None => break,
            }
        }
        false
    }
}

/// The nearest `.ignore` with a pattern matching a path decides about it.
pub(super) struct Decider<'a> {
    cwd: &'a str,
    files: HashMap<String, Option<IgnoreFile>>,
}

impl<'a> Decider<'a> {
    pub(super) fn new(cwd: &'a str) -> Self {
        Self {
            cwd,
            files: HashMap::new(),
        }
    }

    pub(super) fn decide(&mut self, path: &str, is_folder: bool) -> Option<Decision> {
        let segments: Vec<&str> = path.split('/').collect();
        for ancestor in (0..segments.len()).rev() {
            let directory = segments[..ancestor].join("/");
            let file = self.files.entry(directory.clone()).or_insert_with(|| {
                let at = node_path::join(self.cwd, &format!("{directory}/.ignore"));
                std::fs::read(at)
                    .ok()
                    .map(|bytes| IgnoreFile::parse(&String::from_utf8_lossy(&bytes)))
            });
            let Some(file) = file else {
                continue;
            };
            let relative = if directory.is_empty() {
                path
            } else {
                &path[directory.len() + 1..]
            };
            if let Some(decision) = file.decide(relative, is_folder) {
                return Some(decision);
            }
        }
        None
    }
}

#[derive(Default)]
struct LinkCache {
    last: Option<Arc<Scan>>,
    expires_at: Option<i64>,
    pending: Option<watch::Receiver<Option<Arc<Scan>>>>,
}

/// Why a request could not be answered from an index.
#[derive(Debug, Clone)]
pub(crate) enum IndexError {
    Create {
        reason: String,
    },
    Search {
        reason: String,
    },
    /// The content index was not built in time.
    ScanTimedOut,
}

pub(crate) struct Index {
    pub(super) cwd: String,
    pub(super) finder: Arc<Finder>,
    pub(super) git: Git,
    pub(super) clock: Arc<dyn Clock>,
    initial_scan_timed_out: bool,
    /// A content index that has not been seen ready yet.
    pub(super) content_pending: AtomicBool,
    pub(super) planned: Mutex<Option<Planned>>,
    flags: Arc<Flags>,
    ignored: Mutex<Arc<Ignored>>,
    reload: tokio::sync::Mutex<()>,
    loaded_generation: AtomicU64,
    watching: tokio::sync::Mutex<bool>,
    links: Mutex<LinkCache>,
    reread_every_folder: AtomicBool,
    last_refresh: tokio::sync::Mutex<Option<Duration>>,
}

impl Index {
    /// Indexes `cwd`. A path index is waited for; a content index is not,
    /// since reading every file can take minutes.
    pub(crate) async fn make(
        cwd: String,
        content: bool,
        git: Git,
        clock: Arc<dyn Clock>,
    ) -> Result<Arc<Self>, IndexError> {
        let base = cwd.clone();
        let (finder, root) = blocking(move || {
            let root = native_realpath(&base).unwrap_or_else(|_| base.clone());
            Finder::create(&base, content).map(|finder| (Arc::new(finder), root))
        })
        .await
        .map_err(|reason| IndexError::Create { reason })?;
        let flags = Arc::new(Flags {
            cwd: cwd.clone(),
            root,
            ignore_generation: AtomicU64::new(0),
            links_stale: AtomicBool::new(false),
            known_links: RwLock::default(),
        });
        let mut index = Self {
            cwd,
            finder,
            git,
            clock,
            initial_scan_timed_out: false,
            content_pending: AtomicBool::new(content),
            planned: Mutex::default(),
            flags,
            ignored: Mutex::default(),
            reload: tokio::sync::Mutex::new(()),
            loaded_generation: AtomicU64::new(0),
            watching: tokio::sync::Mutex::new(false),
            links: Mutex::default(),
            reread_every_folder: AtomicBool::new(false),
            last_refresh: tokio::sync::Mutex::new(None),
        };
        index.ignored = Mutex::new(Arc::new(index.load_ignored().await));
        if !content {
            let finder = Arc::clone(&index.finder);
            index.initial_scan_timed_out =
                !blocking(move || finder.wait_for_scan(SCAN_TIMEOUT)).await;
        }
        Ok(Arc::new(index))
    }

    /// git applies `.git/info/exclude` and the global excludes file too,
    /// which the engine does not.
    async fn git_ignored_paths(&self) -> Vec<String> {
        let invoke = Invoke::new(
            "WorkspaceSearchIndex.listGitIgnoredPaths",
            self.cwd.as_ref(),
            [
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ],
        )
        .allow_failure()
        .timeout(GIT_TIMEOUT)
        .max_output(GIT_MAX_OUTPUT);
        match self.git.attempt(invoke).await {
            Some(done) if done.exit_code == 0 && !done.stdout_truncated => done
                .stdout
                .split('\0')
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        }
    }

    async fn load_ignored(&self) -> Ignored {
        let listed = self.git_ignored_paths().await;
        let cwd = self.cwd.clone();
        blocking(move || {
            let mut decider = Decider::new(&cwd);
            let mut ignored = Ignored::default();
            for entry in listed {
                let path = entry.strip_suffix('/').unwrap_or(&entry);
                if decider.decide(path, entry.ends_with('/')) == Some(Decision::Included) {
                    ignored.reincluded.push(path.to_owned());
                } else {
                    ignored.paths.insert(path.to_owned());
                }
            }
            ignored
        })
        .await
    }

    pub(super) fn ignored(&self) -> Arc<Ignored> {
        Arc::clone(&locked(&self.ignored))
    }

    pub(super) async fn reload_ignored(&self, only_if_stale: bool) {
        let current = || {
            self.loaded_generation.load(Ordering::Acquire)
                == self.flags.ignore_generation.load(Ordering::Acquire)
        };
        if only_if_stale && current() {
            return;
        }
        let _permit = self.reload.lock().await;
        if only_if_stale && current() {
            return;
        }
        let generation = self.flags.ignore_generation.load(Ordering::Acquire);
        let ignored = self.load_ignored().await;
        *locked(&self.ignored) = Arc::new(ignored);
        self.loaded_generation.store(generation, Ordering::Release);
    }

    async fn is_scanning(&self) -> bool {
        let finder = Arc::clone(&self.finder);
        blocking(move || finder.is_scanning()).await
    }

    async fn has_incomplete_initial_scan(&self) -> bool {
        self.initial_scan_timed_out && self.is_scanning().await
    }

    /// Subscribes to the watcher, which is up only some time after the scan,
    /// so each read retries until it is.
    pub(super) async fn ensure_watching(&self) -> bool {
        let mut watching = self.watching.lock().await;
        if !*watching {
            let finder = Arc::clone(&self.finder);
            let flags = Arc::clone(&self.flags);
            *watching = blocking(move || finder.watch(move |events| flags.changed(events))).await;
        }
        *watching
    }

    /// Every folder the engine indexed, the workspace's own first.
    async fn indexed_folders(&self) -> Vec<String> {
        let finder = Arc::clone(&self.finder);
        blocking(move || {
            let mut folders = vec![String::new()];
            for offset in (0..).step_by(DIRECTORY_PAGE_SIZE) {
                let Ok(page) = finder.directories("", offset, DIRECTORY_PAGE_SIZE) else {
                    break;
                };
                folders.extend(page.items.iter().filter_map(|hit| {
                    let path = hit.path.strip_suffix('/').unwrap_or(&hit.path);
                    (!path.is_empty()).then(|| path.to_owned())
                }));
                if page.items.len() < DIRECTORY_PAGE_SIZE {
                    break;
                }
            }
            folders
        })
        .await
    }

    /// The links among `entries` that `repository`'s own ignore rules hide.
    /// The engine applies them to tracked paths too, so git's index is not
    /// consulted.
    async fn git_ignored_links(&self, repository: &str, entries: &[String]) -> Vec<String> {
        let mut input = Vec::new();
        for path in entries {
            let below = if repository.is_empty() {
                path
            } else {
                &path[repository.len() + 1..]
            };
            input.extend_from_slice(b"./");
            input.extend_from_slice(below.as_bytes());
            input.push(0);
        }
        let cwd = node_path::join(&self.cwd, repository);
        const OPERATION: &str = "WorkspaceSearchIndex.listGitIgnored";
        let invoke = Invoke::new(
            OPERATION,
            cwd.as_ref(),
            [
                "-c",
                "core.fsmonitor=false",
                "check-ignore",
                "--no-index",
                "-z",
                "--stdin",
            ],
        )
        .stdin(&input)
        .allow_failure()
        .timeout(GIT_TIMEOUT)
        .max_output(GIT_MAX_OUTPUT);
        match self.git.attempt(invoke).await {
            // Exit 1 means nothing matched.
            Some(done) if done.exit_code == 1 => Vec::new(),
            Some(done) if done.exit_code == 0 && !done.stdout_truncated => done
                .stdout
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(|path| {
                    let path = path.strip_prefix("./").unwrap_or(path);
                    if repository.is_empty() {
                        path.to_owned()
                    } else {
                        format!("{repository}/{path}")
                    }
                })
                .collect(),
            _ => {
                // Outside git no rules apply. Any other failure hides the
                // repository's links rather than leak ones it ignores.
                let probe = Invoke::new(OPERATION, cwd.as_ref(), ["rev-parse", "--git-dir"])
                    .timeout(GIT_TIMEOUT);
                if self.git.attempt(probe).await.is_some() {
                    entries.to_vec()
                } else {
                    Vec::new()
                }
            }
        }
    }

    async fn scan_links(&self, previous: Option<Arc<Folders>>) -> Scan {
        let index_complete = !self.is_scanning().await;
        let directories = self.indexed_folders().await;
        let settled_before = self.clock.now_millis() - STAMP_SETTLE_MS;
        let (cwd, root) = (self.cwd.clone(), self.flags.root.clone());
        let scanned = blocking(move || {
            read_folders(
                &cwd,
                &root,
                &directories,
                previous.as_deref(),
                settled_before,
            )
        })
        .await;
        let link_paths: Arc<HashSet<String>> = Arc::new(
            scanned
                .iter()
                .flat_map(|folder| folder.link_paths.iter().cloned())
                .collect(),
        );
        let entries = self.visible_links(&scanned).await;
        Scan {
            entries,
            link_paths,
            index_complete,
            folders: Arc::new(
                scanned
                    .into_iter()
                    .map(|folder| (folder.directory.clone(), folder))
                    .collect(),
            ),
        }
    }

    /// The links the workspace's ignore rules leave.
    async fn visible_links(&self, scanned: &[Arc<ScannedDirectory>]) -> Vec<Entry> {
        let candidates: Vec<&Entry> = scanned.iter().flat_map(|folder| &folder.links).collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        let mut ignore_files: Vec<(&str, IgnoreFile)> = scanned
            .iter()
            .filter_map(|folder| {
                let file = IgnoreFile::parse(folder.ignore_file.as_ref()?);
                Some((folder.directory.as_str(), file))
            })
            .collect();
        ignore_files.sort_by_key(|(directory, _)| std::cmp::Reverse(directory.len()));
        let decisions: HashMap<&str, Decision> = candidates
            .iter()
            .filter_map(|entry| {
                let decision = ignore_files.iter().find_map(|(directory, file)| {
                    if !is_below(&entry.path, directory) || entry.path == *directory {
                        return None;
                    }
                    let relative = if directory.is_empty() {
                        &entry.path
                    } else {
                        &entry.path[directory.len() + 1..]
                    };
                    // A link is never a folder to a folder-only rule.
                    file.decide(relative, false)
                })?;
                Some((entry.path.as_str(), decision))
            })
            .collect();
        let mut repositories: Vec<&str> = std::iter::once("")
            .chain(
                scanned
                    .iter()
                    .filter(|folder| folder.is_repository && !folder.directory.is_empty())
                    .map(|folder| folder.directory.as_str()),
            )
            .collect();
        repositories.sort_by_key(|directory| std::cmp::Reverse(directory.len()));
        let mut by_repository: HashMap<&str, Vec<String>> = HashMap::new();
        for entry in &candidates {
            if decisions.contains_key(entry.path.as_str()) {
                continue;
            }
            let repository = repositories
                .iter()
                .find(|repository| is_below(&entry.path, repository) && entry.path != **repository)
                .copied()
                .unwrap_or_default();
            by_repository
                .entry(repository)
                .or_default()
                .push(entry.path.clone());
        }
        let mut ignored = HashSet::new();
        for (repository, entries) in by_repository {
            ignored.extend(self.git_ignored_links(repository, &entries).await);
        }
        candidates
            .into_iter()
            .filter(|entry| match decisions.get(entry.path.as_str()) {
                Some(decision) => *decision == Decision::Included,
                None => !ignored.contains(&entry.path),
            })
            .cloned()
            .collect()
    }

    /// Starts a scan that outlives the request that asked for it.
    fn start_scan(self: &Arc<Self>, cache: &mut LinkCache) -> watch::Receiver<Option<Arc<Scan>>> {
        self.flags.links_stale.store(false, Ordering::Release);
        let reread = self.reread_every_folder.swap(false, Ordering::AcqRel);
        let previous = cache.last.as_ref().map(|scan| {
            if reread {
                Arc::default()
            } else {
                Arc::clone(&scan.folders)
            }
        });
        let (done, pending) = watch::channel(None);
        cache.pending = Some(pending.clone());
        let index = Arc::clone(self);
        tokio::spawn(async move {
            let clear = ClearPending(Arc::clone(&index));
            // Subscribing first means no change during the scan goes unseen.
            let watched = index.ensure_watching().await;
            let scan = Arc::new(index.scan_links(previous).await);
            {
                let mut cache = locked(&index.links);
                *index
                    .flags
                    .known_links
                    .write()
                    .unwrap_or_else(PoisonError::into_inner) = Arc::clone(&scan.link_paths);
                // Without a watcher, or before every folder was seen, the
                // result is kept only briefly.
                cache.expires_at = (!(watched && scan.index_complete))
                    .then(|| index.clock.now_millis() + UNWATCHED_SCAN_TTL_MS);
                cache.last = Some(Arc::clone(&scan));
            }
            drop(clear);
            done.send_replace(Some(scan));
        });
        pending
    }

    /// The links as of the last scan. Only the first request waits for a scan
    /// in full; after a change one waits briefly and else takes the last.
    async fn links(self: &Arc<Self>) -> (Vec<Entry>, Arc<HashSet<String>>) {
        self.reload_ignored(true).await;
        let now = self.clock.now_millis();
        let (pending, last) = {
            let mut cache = locked(&self.links);
            if cache.expires_at.is_some_and(|at| now >= at) {
                self.flags.links_stale.store(true, Ordering::Release);
            }
            let stale = cache.last.is_none() || self.flags.links_stale.load(Ordering::Acquire);
            let pending = match &cache.pending {
                Some(pending) => Some(pending.clone()),
                None => stale.then(|| self.start_scan(&mut cache)),
            };
            (pending, cache.last.clone())
        };
        let scan = match pending {
            None => last,
            Some(mut pending) => {
                let finished = async {
                    pending
                        .wait_for(Option::is_some)
                        .await
                        .ok()
                        .and_then(|scan| scan.clone())
                };
                match last {
                    None => finished.await,
                    Some(last) => timeout(self.clock.as_ref(), RESCAN_WAIT, finished)
                        .await
                        .flatten()
                        .or(Some(last)),
                }
            }
        };
        let Some(scan) = scan else {
            return (Vec::new(), Arc::default());
        };
        // Git's ignore rules hide a link as they hide the indexed files.
        let ignored = self.ignored();
        (
            scan.entries
                .iter()
                .filter(|entry| !ignored.hides(&entry.path))
                .cloned()
                .collect(),
            Arc::clone(&scan.link_paths),
        )
    }

    /// Grows the first page until hidden entries can no longer crowd visible
    /// ones out of it.
    async fn visible(
        &self,
        page_size: usize,
        fetch: impl Fn(&Finder, usize) -> Result<Page, String> + Clone + Send + 'static,
    ) -> Result<Page, IndexError> {
        self.reload_ignored(true).await;
        let mut size = page_size;
        loop {
            let page = self.fetch(size, fetch.clone()).await?;
            let ignored = self.ignored();
            let items: Vec<Hit> = page
                .items
                .iter()
                .filter(|hit| !ignored.hides(&hit.path))
                .cloned()
                .collect();
            if ignored.paths.is_empty() && items.len() == page.items.len() {
                return Ok(page);
            }
            if items.len() >= page_size
                || page.items.len() >= page.total_matched
                || size >= PAGE_SIZE
            {
                let removed = page.items.len() - items.len();
                return Ok(Page {
                    items,
                    total_matched: page.total_matched.saturating_sub(removed),
                    total_files: page.total_files,
                });
            }
            size = PAGE_SIZE.min(size.saturating_mul(4));
        }
    }

    async fn fetch(
        &self,
        size: usize,
        fetch: impl FnOnce(&Finder, usize) -> Result<Page, String> + Send + 'static,
    ) -> Result<Page, IndexError> {
        let finder = Arc::clone(&self.finder);
        blocking(move || fetch(&finder, size))
            .await
            .map_err(|reason| IndexError::Search { reason })
    }

    /// Everything in the workspace as a tree sorted by path.
    pub(crate) async fn list(self: &Arc<Self>) -> Result<Listing, IndexError> {
        let incomplete = self.has_incomplete_initial_scan().await;
        let page = self
            .visible(PAGE_SIZE, |finder, size| finder.mixed("", size))
            .await?;
        let mapped = map_mixed(&page, MAX_ENTRIES);
        let (links, link_paths) = self.links().await;
        // The watcher can index a link the scan rejected.
        let entries: Vec<Entry> = mapped
            .entries
            .into_iter()
            .filter(|entry| !link_paths.contains(&entry.path))
            .chain(links)
            .collect();
        let mut entries = blocking(move || tree(entries)).await;
        let truncated = incomplete || mapped.truncated || entries.len() > MAX_ENTRIES;
        entries.truncate(MAX_ENTRIES);
        Ok(Listing { entries, truncated })
    }

    async fn search_names(
        self: &Arc<Self>,
        query: &str,
        limit: usize,
        kind: Option<Kind>,
        image_only: bool,
    ) -> Result<Listing, IndexError> {
        let (mut links, link_paths) = self.links().await;
        links.retain(|entry| {
            if image_only {
                entry.kind == Kind::File && is_icon_path(&entry.path)
            } else {
                kind.is_none_or(|kind| entry.kind == kind)
            }
        });
        // Results that are filtered-out links are dropped in the merge, so
        // fetch past them.
        let index_limit = (limit + link_paths.len()).saturating_sub(links.len());
        let page_size = index_limit.saturating_add(1).max(1);
        let merge =
            |indexed: Listing| merge_symlink_matches(indexed, &link_paths, &links, query, limit);
        let asked = query.to_owned();
        if kind == Some(Kind::File) || image_only {
            let keep = |path: &str| !image_only || is_icon_path(path);
            // Adding a constraint changes how a lone path parses, and offset
            // pages can skip tied matches.
            if image_only && is_lone_fuzzy_path(query) {
                let page = self.visible(PAGE_SIZE, file_search(asked)).await?;
                return Ok(merge(map_files(&page, index_limit, keep)));
            }
            let constrained = if image_only {
                format!("{query} {}", image_constraint())
            } else {
                asked.clone()
            };
            let mut page = self.visible(page_size, file_search(constrained)).await?;
            if image_only
                && words(query).next().is_some()
                && page.total_files > FILENAME_FALLBACK_MAX_MATCHES
                && page.total_matched > 0
            {
                let unfiltered = self.fetch(1, file_search(asked.clone())).await?;
                if unfiltered.total_matched > FILENAME_FALLBACK_MAX_MATCHES {
                    page = self.visible(PAGE_SIZE, file_search(asked)).await?;
                }
            }
            return Ok(merge(map_files(&page, index_limit, keep)));
        }
        if kind == Some(Kind::Directory) {
            let page = self
                .visible(page_size, move |finder, size| {
                    finder.directories(&asked, 0, size)
                })
                .await?;
            return Ok(merge(map_directories(&page, index_limit)));
        }
        let page = self
            .visible(page_size, move |finder, size| finder.mixed(&asked, size))
            .await?;
        Ok(merge(map_mixed(&page, index_limit)))
    }

    /// `projects.searchEntries` on this index.
    pub(crate) async fn search(
        self: &Arc<Self>,
        raw: &str,
        limit: usize,
        kind: Option<Kind>,
        image_only: bool,
    ) -> Result<Listing, IndexError> {
        // The engine reads a word with "[" or "{" as a glob and has no escape
        // for them; fuzzy matching is by subsequence, so dropping them still
        // matches. "{" is dropped only when the glob finds nothing.
        let query = lowercase_plain_words(&raw.replace('[', ""));
        let incomplete = self.has_incomplete_initial_scan().await;
        let mut found = self.search_names(&query, limit, kind, image_only).await?;
        if found.entries.is_empty() && query.contains('{') {
            let fuzzy = lowercase_plain_words(&query.replace('{', ""));
            found = self.search_names(&fuzzy, limit, kind, image_only).await?;
        }
        found.truncated |= incomplete;
        Ok(found)
    }

    /// Rescans the folder. A passive refresh is skipped while another runs,
    /// while the folder is being scanned and within a minute of the last.
    pub(crate) async fn refresh(&self, passive: bool) -> Result<(), String> {
        let mut last = if passive {
            match self.last_refresh.try_lock() {
                Ok(last) => last,
                Err(_) => return Ok(()),
            }
        } else {
            self.last_refresh.lock().await
        };
        let now = self.clock.monotonic();
        if passive {
            if last.is_some_and(|at| now.saturating_sub(at) < PASSIVE_REFRESH_INTERVAL) {
                return Ok(());
            }
            if self.is_scanning().await {
                return Ok(());
            }
        }
        let finder = Arc::clone(&self.finder);
        blocking(move || finder.rescan()).await?;
        *last = Some(now);
        // A rescan that outlasts the wait goes on, and the engine answers
        // from the previous index meanwhile.
        let finder = Arc::clone(&self.finder);
        blocking(move || finder.wait_for_scan(SCAN_TIMEOUT)).await;
        self.reload_ignored(false).await;
        // Bounds how long a filesystem that does not keep folder times can
        // hide a change.
        self.reread_every_folder.store(true, Ordering::Release);
        self.flags.links_stale.store(true, Ordering::Release);
        Ok(())
    }
}

/// Forgets the pending scan when dropped, also when the scan panics.
struct ClearPending(Arc<Index>);

impl Drop for ClearPending {
    fn drop(&mut self) {
        locked(&self.0.links).pending = None;
    }
}

fn file_search(
    query: String,
) -> impl Fn(&Finder, usize) -> Result<Page, String> + Clone + Send + 'static {
    move |finder, size| finder.files(&query, size)
}
