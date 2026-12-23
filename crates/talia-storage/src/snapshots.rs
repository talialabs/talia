//! The undo snapshots of deleted threads: git refs in the repositories they
//! worked in, and the rows that name them (`cleanCheckpointRefs` of
//! `storageCleanup.ts:2653-2906`). [`Snapshots::plan`] only looks;
//! [`Snapshots::clean`] deletes what a plan names, after asking again.
//!
//! What keeps a snapshot, line by line upstream's unless marked:
//!
//! - its thread is not deleted (2688);
//! - a live thread, archived or not, was forked from a run of it, also through
//!   other forks (2657-2674, 2689-2691);
//! - an effect of the thread is waiting or running (2692-2695);
//! - stricter: a live thread waits for a merge back from it, or a live parent
//!   for its task;
//! - the thread is unknown here: refs are never judged by being absent from
//!   the database, another server can own them (2715-2716);
//! - stricter: the thread was imported. The server it came from has the same
//!   refs in the same repository; only what this server named itself goes;
//! - its name is not one a capture gives (2832-2840). Stricter: then the rows
//!   stay too, as the only record of where it is. So do the files that an undo
//!   keeps until one has worked ([`pre_rewind_ref`]): they may be nowhere else,
//!   and an undo can still work when its thread is deleted. Its mark that it is
//!   done ([`is_rewound_ref`]) goes, which upstream leaves for good;
//! - the thread was brought back or deleted anew since the look (2701-2709, 2826-2829).
//!
//! Rows go only after all refs they name (2711-2714): the listing was complete
//! (2857-2858), and either refs were found there (2862-2866) or the repository
//! is the checkout at the scope's own folder, or the project's when the
//! thread's worktree is gone (2736-2751, 2794-2807). Stricter: every repository of
//! the thread was listed and cleaned without an error, and listed again then: a
//! ref that came meanwhile keeps the rows of its scope.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use talia_git::{
    CHECKPOINT_REFS_PREFIX, GitDriver, Invoke, checkpoint_ref, is_rewound_ref, pre_rewind_ref,
    resolve_path,
};
use talia_kernel::{Cause, Dispatcher, ImportedWork, cause};
use talia_model::ThreadId;
use talia_store::Store;
use talia_store::rusqlite::params;
use tokio_util::sync::CancellationToken;

/// Refs of threads from before the present server.
const OLD_REFS: &str = "refs/t3/checkpoints";
/// With more prefixes than this all checkpoints of the repository are listed.
const MOST_PATTERNS: usize = 64;
const LISTING_BYTES: usize = 16 * 1024 * 1024;
/// Rows leave in short transactions.
const ROWS: usize = 50;

/// `?1` is one thread, or null for all.
const CANDIDATES: &str = "\
WITH RECURSIVE retained(thread_id) AS MATERIALIZED (
  SELECT CASE WHEN json_valid(payload_json)
    THEN json_extract(payload_json, '$.forkedFrom.threadId') END
  FROM orchestration_v2_projection_threads
  WHERE deleted_at IS NULL
    AND (CASE WHEN json_valid(payload_json)
      THEN json_extract(payload_json, '$.forkedFrom.type') END) = 'run'
  UNION
  SELECT transfer.source_thread_id
  FROM orchestration_v2_projection_context_transfers AS transfer
  JOIN orchestration_v2_projection_threads AS target
    ON target.thread_id = transfer.target_thread_id
  WHERE transfer.type = 'merge_back' AND transfer.status = 'pending'
    AND target.deleted_at IS NULL
  UNION
  SELECT json_extract(t.payload_json, '$.forkedFrom.threadId')
  FROM orchestration_v2_projection_threads t
  JOIN retained ON retained.thread_id = t.thread_id
  WHERE json_extract(t.payload_json, '$.forkedFrom.type') = 'run'
)
SELECT t.thread_id, t.deleted_at, json_extract(t.payload_json, '$.worktreePath'),
  p.workspace_root, s.scope_id, json_extract(s.payload_json, '$.cwd'),
  coalesce(json_type(s.payload_json, '$.repositoryPath') = 'text', 0)
FROM orchestration_v2_projection_threads t
LEFT JOIN projection_projects p ON p.project_id = t.project_id
LEFT JOIN orchestration_v2_projection_checkpoint_scopes s ON s.thread_id = t.thread_id
WHERE t.deleted_at IS NOT NULL
  AND (?1 IS NULL OR t.thread_id = ?1)
  AND t.thread_id NOT IN (SELECT thread_id FROM retained WHERE thread_id IS NOT NULL)
  AND NOT EXISTS (
    SELECT 1 FROM orchestration_v2_effect_outbox e
    WHERE e.thread_id = t.thread_id AND e.status IN ('pending', 'running')
  )
  AND NOT EXISTS (
    SELECT 1 FROM orchestration_v2_projection_subagents task
    JOIN orchestration_v2_projection_threads parent ON parent.thread_id = task.thread_id
    WHERE task.child_thread_id = t.thread_id
      AND task.status IN ('idle', 'pending', 'running', 'waiting')
      AND parent.deleted_at IS NULL
  )
ORDER BY t.thread_id, s.scope_id";

struct Row {
    thread: String,
    deleted_at: String,
    worktree: Option<String>,
    project: Option<String>,
    scope: Option<String>,
    cwd: Option<String>,
    /// The scope is of a further repository of the thread.
    is_further: bool,
}

/// A deleted thread's snapshots that nothing needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doomed {
    pub thread: String,
    pub deleted_at: String,
    pub repositories: Vec<Refs>,
    /// The scopes whose rows go once all of these refs are gone.
    pub scopes: Vec<String>,
    /// What stays although the thread is deleted, and why.
    pub kept: Vec<String>,
}

/// Refs in one repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refs {
    /// A folder from which git finds the repository.
    pub folder: PathBuf,
    /// The repository itself, which is still there when the folder is not.
    pub common: PathBuf,
    pub names: Vec<String>,
}

/// What was deleted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    pub refs: usize,
    pub scopes: usize,
}

pub struct Snapshots {
    pub store: Store,
    pub git: GitDriver,
    pub dispatcher: Arc<dyn Dispatcher>,
    pub imported: Option<Arc<dyn ImportedWork>>,
}

/// The name of a scope's or an old thread's refs up to the number.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Prefix {
    /// Everything below this is listed.
    base: String,
    /// Between `base` and the number.
    middle: &'static str,
    scope: Option<String>,
}

enum Named {
    Snapshot,
    /// What an undo that failed, or has not ended, keeps.
    OfUndo,
    /// Below the prefix, but no capture names it so.
    Strange,
    Other,
}

fn is_number(text: &str) -> bool {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits && (text == "0" || !text.starts_with('0'))
}

impl Prefix {
    fn old(thread: &str) -> Self {
        let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(thread);
        Self {
            base: format!("{OLD_REFS}/{id}/"),
            middle: "turn/",
            scope: None,
        }
    }

    fn of_scope(scope: &str, named: &str) -> Self {
        let first = checkpoint_ref(named, 0);
        let base = first.strip_suffix("ordinal/0").unwrap_or(&first);
        Self {
            base: base.to_owned(),
            middle: "ordinal/",
            scope: Some(scope.to_owned()),
        }
    }

    fn names(&self, name: &str) -> Named {
        let Some(rest) = name.strip_prefix(&self.base) else {
            return Named::Other;
        };
        let number = rest.strip_prefix(self.middle).unwrap_or_default();
        let is_start = self.scope.is_some()
            && number
                .strip_suffix("-start")
                .is_some_and(|number| is_number(number) && number != "0");
        let any = format!("{}ordinal/0", self.base);
        let is_mark = self.scope.is_some() && is_rewound_ref(&any, name);
        if is_number(number) || is_start || is_mark {
            Named::Snapshot
        } else if self.scope.is_some() && name.starts_with(&pre_rewind_ref(&any)) {
            Named::OfUndo
        } else {
            Named::Strange
        }
    }
}

/// One deleted thread with its scopes, and where its refs may be.
struct Thread {
    id: String,
    deleted_at: String,
    is_imported: bool,
    prefixes: Vec<Prefix>,
    folders: BTreeSet<PathBuf>,
    /// The folder whose checkout holds a scope's refs. With a worktree, only
    /// once that is gone.
    checkouts: Vec<(PathBuf, String, Option<PathBuf>)>,
}

/// What git says about a folder.
#[derive(Clone)]
struct Place {
    common: PathBuf,
    /// The folder is the top of its checkout.
    is_top: bool,
}

struct Listing {
    folder: PathBuf,
    names: Vec<String>,
    is_complete: bool,
}

/// By folder, with what is wrong with one.
type Places = HashMap<PathBuf, Result<Option<Place>, String>>;
/// By repository.
type Listings = BTreeMap<PathBuf, Result<Listing, String>>;

fn folder(path: Option<&String>) -> Option<PathBuf> {
    let path = Path::new(path?);
    path.is_absolute().then(|| resolve_path(path, ""))
}

impl Snapshots {
    async fn candidates(&self, only: Option<&str>) -> Result<Vec<Row>, Cause> {
        let only = only.map(str::to_owned);
        let read = self.store.read(move |conn| {
            let mut statement = conn.prepare(CANDIDATES)?;
            let rows = statement.query_map(params![only], |row| {
                Ok(Row {
                    thread: row.get(0)?,
                    deleted_at: row.get(1)?,
                    worktree: row.get(2)?,
                    project: row.get(3)?,
                    scope: row.get(4)?,
                    cwd: row.get(5)?,
                    is_further: row.get(6)?,
                })
            })?;
            Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
        });
        read.await.map_err(cause)
    }

    fn is_imported(&self, thread: &str) -> bool {
        let Some(imported) = &self.imported else {
            return false;
        };
        // One without a proper id cannot be asked for.
        ThreadId::try_from(thread.to_owned()).map_or(true, |id| imported.has_thread(&id))
    }

    fn threads(&self, rows: Vec<Row>) -> Vec<Thread> {
        let mut threads: BTreeMap<String, Thread> = BTreeMap::new();
        for row in rows {
            let thread = threads.entry(row.thread.clone()).or_insert_with(|| {
                let is_imported = self.is_imported(&row.thread);
                Thread {
                    prefixes: { (!is_imported).then(|| Prefix::old(&row.thread)) }
                        .into_iter()
                        .collect(),
                    id: row.thread,
                    deleted_at: row.deleted_at,
                    is_imported,
                    folders: BTreeSet::new(),
                    checkouts: Vec::new(),
                }
            });
            let [cwd, worktree, project] =
                [&row.cwd, &row.worktree, &row.project].map(|path| folder(path.as_ref()));
            if let Some(scope) = row.scope {
                let named = if thread.is_imported {
                    // `imported_ref_of` of `talia-checkpoints`.
                    format!("{scope}:imported")
                } else {
                    scope.clone()
                };
                thread.prefixes.push(Prefix::of_scope(&scope, &named));
                if let Some(cwd) = &cwd {
                    let own = (cwd.clone(), scope.clone(), None);
                    thread.checkouts.push(own);
                    if let Some(project) = &project
                        && !row.is_further
                        && worktree.as_ref() == Some(cwd)
                    {
                        let shared = (project.clone(), scope, Some(cwd.clone()));
                        thread.checkouts.push(shared);
                    }
                }
            }
            // A worktree may be gone already; its refs are in the shared repository.
            let folders = [cwd, worktree, project].into_iter().flatten();
            thread.folders.extend(folders);
        }
        threads.into_values().collect()
    }

    /// `None` when there is no such folder or no repository around it. One that
    /// git does not take for a repository, or refuses to open, may still have
    /// snapshots: an error.
    async fn place(&self, folder: &Path) -> Result<Option<Place>, Cause> {
        if !tokio::fs::try_exists(folder).await.map_err(cause)? {
            return Ok(None);
        }
        let ask = async |what: &str| -> Result<Option<PathBuf>, Cause> {
            let args = ["rev-parse", "--path-format=absolute", what];
            let ask = Invoke::new("StorageCleanup.checkpointRepository", folder, args);
            let done = self.git.run(ask.allow_failure()).await.map_err(cause)?;
            if done.exit_code != 0 || done.stdout_truncated {
                return Ok(None);
            }
            let path = done.stdout.strip_suffix('\n').unwrap_or(&done.stdout);
            let real = tokio::fs::canonicalize(path).await.map_err(cause)?;
            Ok(Some(real))
        };
        let Some(common) = ask("--git-common-dir").await? else {
            let real = tokio::fs::canonicalize(folder).await.map_err(cause)?;
            for around in real.ancestors() {
                if tokio::fs::try_exists(around.join(".git"))
                    .await
                    .map_err(cause)?
                {
                    let folder = around.display();
                    let error = format!("git finds no repository in {folder}");
                    return Err(cause(std::io::Error::other(error)));
                }
            }
            return Ok(None);
        };
        let top = ask("--show-toplevel").await?;
        let real = tokio::fs::canonicalize(folder).await.map_err(cause)?;
        Ok(Some(Place {
            common,
            is_top: top == Some(real),
        }))
    }

    async fn list(&self, folder: PathBuf, prefixes: &BTreeSet<Prefix>) -> Result<Listing, Cause> {
        let mut args = vec!["for-each-ref".to_owned(), "--format=%(refname)".to_owned()];
        if prefixes.len() <= MOST_PATTERNS {
            let bases = prefixes
                .iter()
                .map(|prefix| prefix.base.trim_end_matches('/'));
            args.extend(bases.map(str::to_owned));
        } else {
            args.extend([OLD_REFS, CHECKPOINT_REFS_PREFIX].map(|all| format!("{all}/")));
        }
        let list = Invoke::new("StorageCleanup.listCheckpointRefs", &folder, args);
        let done = self.git.run(list.max_output(LISTING_BYTES)).await;
        let done = done.map_err(cause)?;
        // The last name of a listing that was cut off may be half a name.
        let whole = done.stdout.rfind('\n').map_or(0, |end| end + 1);
        Ok(Listing {
            names: done.stdout[..whole].lines().map(str::to_owned).collect(),
            is_complete: !done.stdout_truncated && whole == done.stdout.len(),
            folder,
        })
    }

    /// The snapshots that would go now, and why others of deleted threads stay.
    /// Deletes nothing.
    pub async fn plan(&self) -> Result<Vec<Doomed>, Cause> {
        let threads = self.threads(self.candidates(None).await?);
        let (places, listings) = self.look(&threads).await;
        let plan = threads.iter();
        let plan = plan.map(|thread| judge(thread, &places, &listings));
        Ok(plan
            .filter(|it| {
                !(it.repositories.is_empty() && it.scopes.is_empty() && it.kept.is_empty())
            })
            .collect())
    }

    /// The repositories of these threads, and their refs in each.
    async fn look(&self, threads: &[Thread]) -> (Places, Listings) {
        let mut places = Places::new();
        let mut wanted: BTreeMap<PathBuf, (PathBuf, BTreeSet<Prefix>)> = BTreeMap::new();
        for thread in threads {
            for folder in &thread.folders {
                if !places.contains_key(folder) {
                    let place = self.place(folder).await;
                    let place = place.map_err(|error| error.to_string());
                    places.insert(folder.clone(), place);
                }
                if let Some(Ok(Some(place))) = places.get(folder) {
                    let new = || (folder.clone(), BTreeSet::new());
                    let (_, prefixes) = wanted.entry(place.common.clone()).or_insert_with(new);
                    prefixes.extend(thread.prefixes.iter().cloned());
                }
            }
        }
        let mut listings = Listings::new();
        for (common, (folder, prefixes)) in wanted {
            let listing = self.list(folder, &prefixes).await;
            listings.insert(common, listing.map_err(|error| error.to_string()));
        }
        (places, listings)
    }

    /// The scopes that still have a ref. `None` if that cannot be told.
    async fn scopes_with_refs(&self, thread: Thread) -> Option<BTreeSet<String>> {
        let threads = [thread];
        let (places, listings) = self.look(&threads).await;
        if places.values().any(Result::is_err) {
            return None;
        }
        let mut found = BTreeSet::new();
        for listing in listings.into_values() {
            let listing = listing.ok().filter(|listing| listing.is_complete)?;
            for prefix in &threads[0].prefixes {
                let is_its = |name: &String| !matches!(prefix.names(name), Named::Other);
                if listing.names.iter().any(is_its) {
                    found.extend(prefix.scope.clone());
                }
            }
        }
        Some(found)
    }

    /// Deletes what the plan names. Each thread is asked for again under its
    /// lock, which a command, a capture and an import of it take too. What
    /// fails stays for the next time.
    pub async fn clean(&self, plan: &[Doomed], stopping: &CancellationToken) -> Cleaned {
        let mut cleaned = Cleaned::default();
        for doomed in plan {
            if stopping.is_cancelled() {
                break;
            }
            if doomed.repositories.is_empty() && doomed.scopes.is_empty() {
                continue;
            }
            if let Err(error) = self.clean_one(doomed, &mut cleaned).await {
                tracing::warn!(thread = doomed.thread, %error,
                    "could not remove a deleted thread's undo snapshots");
            }
        }
        cleaned
    }

    async fn clean_one(&self, doomed: &Doomed, cleaned: &mut Cleaned) -> Result<(), Cause> {
        let id = ThreadId::try_from(doomed.thread.clone()).map_err(cause)?;
        let _lock = self.dispatcher.lock_thread(&id).await;
        let now = self.candidates(Some(&doomed.thread)).await?;
        if !now.iter().any(|row| row.deleted_at == doomed.deleted_at) {
            return Ok(());
        }
        for Refs { folder, names, .. } in &doomed.repositories {
            let input: String = names.iter().map(|it| format!("delete {it}\0\0")).collect();
            // Of a symbolic ref only itself goes, never the branch it names.
            let args = ["update-ref", "--no-deref", "-z", "--stdin"];
            let delete = Invoke::new("StorageCleanup.deleteCheckpointRefs", folder, args);
            let done = self.git.run(delete.stdin(input.as_bytes())).await;
            done.map_err(cause)?;
            cleaned.refs += names.len();
        }
        if doomed.scopes.is_empty() {
            return Ok(());
        }
        // An undo from before the thread was deleted can still work and keep files
        // that the plan does not know of.
        let mut left = BTreeSet::new();
        for thread in self.threads(now) {
            match self.scopes_with_refs(thread).await {
                Some(scopes) => left.extend(scopes),
                None => return Ok(()),
            }
        }
        let scopes = doomed.scopes.iter().filter(|scope| !left.contains(*scope));
        let scopes: Vec<&String> = scopes.collect();
        for scopes in scopes.chunks(ROWS) {
            let scopes = talia_json::to_string(scopes).map_err(cause)?;
            let thread = doomed.thread.clone();
            let write = self.store.write(move |tx| {
                let mut removed = 0;
                for table in ["checkpoints", "checkpoint_scopes"] {
                    removed = tx.execute(
                        &format!(
                            "DELETE FROM orchestration_v2_projection_{table}
                             WHERE scope_id IN (SELECT value FROM json_each(?1))
                               AND thread_id = ?2
                               AND EXISTS (SELECT 1 FROM orchestration_v2_projection_threads
                                 WHERE thread_id = ?2 AND deleted_at IS NOT NULL)"
                        ),
                        params![scopes, thread],
                    )?;
                }
                Ok::<_, talia_store::Error>(removed)
            });
            cleaned.scopes += write.await.map_err(cause)?;
        }
        Ok(())
    }
}

fn judge(thread: &Thread, places: &Places, listings: &Listings) -> Doomed {
    let mut kept = Vec::new();
    let mut commons = BTreeSet::new();
    let mut is_known = true;
    for folder in &thread.folders {
        match places.get(folder) {
            Some(Ok(Some(place))) => {
                commons.insert(&place.common);
            }
            Some(Ok(None)) => {}
            Some(Err(error)) => {
                is_known = false;
                kept.push(format!("{}: {error}", folder.display()));
            }
            None => is_known = false,
        }
    }
    let mut repositories = Vec::new();
    let mut found: BTreeSet<&str> = BTreeSet::new();
    let mut strange: BTreeSet<&str> = BTreeSet::new();
    for common in commons {
        let listing = match listings.get(common) {
            Some(Ok(listing)) => listing,
            Some(Err(error)) => {
                is_known = false;
                kept.push(format!("{}: {error}", common.display()));
                continue;
            }
            None => {
                is_known = false;
                continue;
            }
        };
        if !listing.is_complete {
            is_known = false;
            kept.push(format!("{}: too many refs to list", common.display()));
        }
        let mut names = Vec::new();
        for name in &listing.names {
            for prefix in &thread.prefixes {
                let scope = prefix.scope.as_deref();
                match prefix.names(name) {
                    Named::Other => {}
                    Named::Snapshot => {
                        names.push(name.clone());
                        found.extend(scope);
                    }
                    other => {
                        let why = match other {
                            Named::OfUndo => "files that an undo kept, maybe the only copy",
                            _ => "not the name of a snapshot",
                        };
                        kept.push(format!("{name}: {why}"));
                        strange.extend(scope);
                    }
                }
            }
        }
        if !names.is_empty() {
            repositories.push(Refs {
                folder: listing.folder.clone(),
                common: common.clone(),
                names,
            });
        }
    }
    let is_here = |folder: &PathBuf| {
        let place = places.get(folder);
        matches!(place, Some(Ok(Some(place))) if place.is_top)
    };
    let is_gone = |worktree: &PathBuf| matches!(worktree.try_exists(), Ok(false));
    let held = thread.checkouts.iter();
    let held = held
        .filter(|(folder, _, worktree)| is_here(folder) && worktree.as_ref().is_none_or(is_gone));
    let mut scopes: BTreeSet<&str> = held.map(|(_, scope, _)| scope.as_str()).collect();
    scopes.extend(found);
    if !is_known || thread.is_imported {
        // The server it came from still names its own refs in these rows.
        scopes.clear();
    }
    scopes.retain(|scope| !strange.contains(scope));
    Doomed {
        thread: thread.id.clone(),
        deleted_at: thread.deleted_at.clone(),
        repositories,
        scopes: scopes.into_iter().map(str::to_owned).collect(),
        kept,
    }
}
