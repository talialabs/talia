//! Which worktrees are due (`cleanWorktrees` of `storageCleanup.ts`). Whether
//! one can go is then for [`WorktreeCleanup`] to say.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship, WorktreeCleanupRules,
    WorktreeKeepWhen,
};
use talia_contracts_rpc::{
    StorageCleanupReportEntry as Entry, StorageCleanupReportEntryKind as Kind,
    StorageCleanupReportEntryOutcome as Outcome,
};
use talia_kernel::{
    Cause, FinishedRemoval, Finishing, RemovedCheckout, UnneededWorktree, WorktreeCleanup,
    WorktreePlace, WorktreeRemoval, cause,
};
use talia_model::{ProjectId, ProviderSessionId, ThreadId, ThreadShell};
use talia_store::rusqlite::{OptionalExtension as _, params};
use tokio_util::sync::CancellationToken;

use crate::rules::{self, Due, Facts};
use crate::sweep::{Ports, number};
use crate::threads::{Settlement, activity_at, is_idle, owner, settlement};

/// A settle script gets time to open the terminal that protects the worktree.
const SETTLE_SCRIPT_GRACE_MS: i64 = 60_000;

/// A thread that has a worktree, as it is stored.
#[derive(Clone, Debug)]
struct Bound {
    thread: ThreadId,
    project: ProjectId,
    title: String,
    path: String,
    branch: Option<String>,
    deleted: bool,
    /// Of the project, deleted ones included.
    root: Option<String>,
}

const BOUND: &str = "\
SELECT t.thread_id, t.project_id, json_extract(t.payload_json, '$.title'),
       json_extract(t.payload_json, '$.worktreePath'), json_extract(t.payload_json, '$.branch'),
       t.deleted_at IS NOT NULL, p.workspace_root
FROM orchestration_v2_projection_threads t
LEFT JOIN projection_projects p ON p.project_id = t.project_id
WHERE CASE WHEN json_valid(t.payload_json)
  THEN json_extract(t.payload_json, '$.worktreePath') END IS NOT NULL
ORDER BY t.created_at, t.thread_id";

/// The threads in one folder: its live ones, or else one that was deleted.
#[derive(Clone, Debug)]
struct Candidate {
    /// As the first thread names it.
    path: String,
    place: WorktreePlace,
    threads: Vec<Bound>,
    /// Threads in a folder inside or around it.
    elsewhere: usize,
}

/// What the threads and the rules say about a worktree.
enum Verdict {
    /// `waits` when the end of a session can change it.
    Keep { reason: String, waits: bool },
    Due {
        branch: String,
        root: String,
        keep_when: WorktreeKeepWhen,
        due: Due,
        /// See [`UnneededWorktree::finished_for`].
        finished_for: Option<Vec<String>>,
    },
}

fn keep(reason: impl Into<String>) -> Verdict {
    Verdict::Keep {
        reason: reason.into(),
        waits: false,
    }
}

fn wait_for(reason: &str) -> Verdict {
    Verdict::Keep {
        reason: reason.to_owned(),
        waits: true,
    }
}

pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + chars.as_str()
}

pub(crate) fn plain_entry(outcome: Outcome, kind: Kind, reason: &str) -> Entry {
    Entry {
        kind,
        outcome,
        reason: sentence(reason),
        path: None,
        project_path: None,
        thread_id: None,
        thread_title: None,
        bytes: None,
        files: None,
    }
}

async fn real_path(path: &str) -> PathBuf {
    let real = tokio::fs::canonicalize(path).await;
    real.unwrap_or_else(|_| path.into())
}

/// What the sweep did, and whether a deleted thread's worktree still waits.
#[derive(Default)]
pub(crate) struct Swept {
    pub entries: Vec<Entry>,
    pub waits: bool,
}

pub(crate) async fn clean(
    ports: &Arc<Ports>,
    stopping: &CancellationToken,
) -> Result<Swept, Cause> {
    let mut swept = Swept::default();
    let Some(cleanup) = ports.worktrees.clone() else {
        return Ok(swept);
    };
    // Those were decided when their rules were on.
    finish(ports, cleanup.as_ref(), &mut swept).await;
    if !rules::any(&ports.settings.current(), rules::is_on) {
        return Ok(swept);
    }
    let sweep = ports.sweeps.fetch_add(1, Ordering::Relaxed) + 1;
    for candidate in candidates(ports, cleanup.as_ref()).await? {
        if stopping.is_cancelled() {
            break;
        }
        clean_one(ports, &cleanup, candidate, sweep, &mut swept).await?;
    }
    for folder in cleanup.unused().await? {
        swept.entries.push(Entry {
            path: Some(folder.path),
            bytes: folder.bytes.map(number),
            ..plain_entry(Outcome::Kept, Kind::Worktree, &folder.reason)
        });
    }
    Ok(swept)
}

async fn finish(ports: &Ports, cleanup: &dyn WorktreeCleanup, swept: &mut Swept) {
    let dry_run = ports.dry_run;
    let finished = match cleanup.finish(dry_run).await {
        Ok(finished) => finished,
        Err(error) => {
            tracing::warn!(%error, "could not finish earlier removals");
            let reason = format!("could not read the record of leftover git metadata: {error}");
            let entry = plain_entry(Outcome::Failed, Kind::Worktree, &reason);
            swept.entries.push(entry);
            return;
        }
    };
    for FinishedRemoval {
        entry,
        outcome,
        reason,
    } in finished
    {
        tracing::info!(path = %entry["path"], ?outcome, reason, dry_run, "an earlier removal");
        let entry = serde_json::from_value(entry);
        let entry = entry.unwrap_or_else(|_| plain_entry(Outcome::Kept, Kind::Worktree, ""));
        let (outcome, reason) = match outcome {
            Finishing::Removed if dry_run => (Outcome::Kept, format!("Would be removed: {reason}")),
            Finishing::Removed => (Outcome::Removed, sentence(&reason)),
            Finishing::Kept => (Outcome::Kept, sentence(&reason)),
            Finishing::Failed => (Outcome::Failed, sentence(&reason)),
        };
        swept.entries.push(Entry {
            outcome,
            reason,
            ..entry
        });
    }
}

async fn candidates(ports: &Ports, cleanup: &dyn WorktreeCleanup) -> Result<Vec<Candidate>, Cause> {
    let read = ports.store.read(|conn| {
        let mut statement = conn.prepare(BOUND)?;
        let rows = statement.query_map([], |row| {
            let ids = (row.get::<_, String>(0)?, row.get::<_, String>(1)?);
            Ok((
                ids,
                row.get::<_, Option<String>>(2)?,
                (row.get::<_, String>(3)?, row.get::<_, Option<String>>(4)?),
                (row.get::<_, bool>(5)?, row.get::<_, Option<String>>(6)?),
            ))
        })?;
        Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
    });
    let mut folders: BTreeMap<PathBuf, (WorktreePlace, Vec<Bound>)> = BTreeMap::new();
    for ((thread, project), title, (path, branch), (deleted, root)) in read.await.map_err(cause)? {
        let bound = Bound {
            thread: ThreadId::try_from(thread).map_err(cause)?,
            project: ProjectId::try_from(project).map_err(cause)?,
            title: title.unwrap_or_default(),
            path,
            branch,
            deleted,
            root,
        };
        let place = cleanup.place(&bound.path).await;
        let key = match &place {
            WorktreePlace::Missing => continue,
            WorktreePlace::OffLimits(_) => PathBuf::from(&bound.path),
            WorktreePlace::Ours(real) | WorktreePlace::Scratch(real) => real.clone(),
            WorktreePlace::Task { worktree, .. } => worktree.clone(),
        };
        // A deleted thread without a branch has at most a folder of its own.
        if deleted && bound.branch.is_none() && !matches!(place, WorktreePlace::Scratch(_)) {
            continue;
        }
        let (_, threads) = folders.entry(key).or_insert_with(|| (place, Vec::new()));
        threads.push(bound);
    }
    let lives = |threads: &[Bound]| threads.iter().filter(|bound| !bound.deleted).count();
    let used: Vec<(PathBuf, usize)> = folders
        .iter()
        .map(|(folder, (_, threads))| (folder.clone(), lives(threads)))
        .collect();
    let mut found = Vec::new();
    for (folder, (place, mut threads)) in folders {
        // In a task folder every thread shares the whole of it.
        let whole = match &place {
            WorktreePlace::Task { root, .. } => root,
            _ => &folder,
        };
        let around = |other: &Path| {
            other != folder && (other.starts_with(whole) || whole.starts_with(other))
        };
        let elsewhere = used.iter().filter(|(other, _)| around(other));
        let elsewhere = elsewhere.map(|(_, count)| count).sum();
        if lives(&threads) > 0 {
            threads.retain(|bound| !bound.deleted);
        } else {
            // The last one that had it says which branch was left there.
            threads.drain(..threads.len().saturating_sub(1));
        }
        let Some(first) = threads.first() else {
            continue;
        };
        found.push(Candidate {
            path: first.path.clone(),
            place,
            elsewhere,
            threads,
        });
    }
    Ok(found)
}

async fn clean_one(
    ports: &Arc<Ports>,
    cleanup: &Arc<dyn WorktreeCleanup>,
    candidate: Candidate,
    sweep: u64,
    swept: &mut Swept,
) -> Result<(), Cause> {
    let Some(first) = candidate.threads.first().cloned() else {
        return Ok(());
    };
    let rules = rules::rules_for(&ports.settings.current(), Some(&first.project));
    if !rules::is_on(&rules) {
        return Ok(());
    }
    let mut entry = Entry {
        path: Some(candidate.path.clone()),
        project_path: first.root.clone(),
        thread_id: Some(first.thread.clone()),
        thread_title: Some(first.title.clone()),
        ..plain_entry(Outcome::Kept, Kind::Worktree, "")
    };
    let (branch, root, keep_when, due, finished_for) = match judge(ports, &candidate).await? {
        Verdict::Keep { reason, waits } => {
            swept.waits |= waits || first.deleted;
            entry.reason = sentence(&reason);
            swept.entries.push(entry);
            return Ok(());
        }
        Verdict::Due {
            branch,
            root,
            keep_when,
            due,
            finished_for,
        } => (branch, root, keep_when, due, finished_for),
    };
    let (only_if, reason) = match due {
        Due::Now(reason) => (None, reason),
        Due::IfShipped { rule, otherwise } => (Some(rule), otherwise),
        // `judge` keeps those.
        Due::NotYet(_) => return Ok(()),
    };
    let (again, asked) = (Arc::clone(ports), Arc::new(candidate.clone()));
    let threads = candidate.threads.iter().filter(|bound| !bound.deleted);
    let request = UnneededWorktree {
        path: candidate.path.clone(),
        project_root: root.clone(),
        branch: branch.clone(),
        threads: threads.map(|bound| bound.thread.clone()).collect(),
        keep_ignored_files: keep_when == WorktreeKeepWhen::AnyLocalFiles,
        only_if,
        finished_for: finished_for.clone(),
        sweep,
        dry_run: ports.dry_run,
        entry: serde_json::to_value(&entry).map_err(cause)?,
        // Everything is judged anew, by the settings and the threads as they are then.
        kept_since: Arc::new(move || {
            let (ports, candidate) = (Arc::clone(&again), Arc::clone(&asked));
            let (branch, root) = (branch.clone(), root.clone());
            let finished_for = finished_for.clone();
            Box::pin(async move {
                match judge(&ports, &candidate).await {
                    Err(error) => Some(error.to_string()),
                    Ok(Verdict::Keep { reason, .. }) => Some(reason),
                    Ok(Verdict::Due {
                        branch: on,
                        root: of,
                        keep_when: now,
                        due,
                        finished_for: finished,
                    }) => {
                        let rule = match due {
                            Due::Now(_) => None,
                            Due::IfShipped { rule, .. } => Some(rule),
                            Due::NotYet(reason) => return Some(reason),
                        };
                        let is_same = on == branch
                            && of == root
                            && now == keep_when
                            && (rule.is_none() || rule == only_if)
                            && (rule.is_none() || finished == finished_for);
                        (!is_same).then(|| "thread or cleanup settings changed since check".into())
                    }
                }
            })
        }),
    };
    match cleanup.remove(request).await {
        WorktreeRemoval::Missing => return Ok(()),
        WorktreeRemoval::NotShipped(why) => entry.reason = sentence(&why.unwrap_or(reason)),
        WorktreeRemoval::Kept(reason) => {
            swept.waits |= first.deleted;
            entry.reason = sentence(&reason);
        }
        WorktreeRemoval::Failed(reason) => {
            swept.waits |= first.deleted;
            entry.outcome = Outcome::Failed;
            entry.reason = sentence(&reason);
        }
        WorktreeRemoval::WouldRemove { shipped } => {
            let why = shipped.unwrap_or(reason);
            tracing::info!(
                path = candidate.path,
                reason = why,
                "would remove a folder nobody needs"
            );
            entry.reason = format!("Would be removed: {why}");
        }
        WorktreeRemoval::Removed { bytes, shipped } => {
            let why = shipped.unwrap_or(reason);
            tracing::info!(
                path = candidate.path,
                reason = why,
                "removed a folder nobody needs"
            );
            entry.outcome = Outcome::Removed;
            entry.bytes = bytes.map(number);
            entry.reason = sentence(&why);
        }
        WorktreeRemoval::Checkouts {
            removed,
            kept,
            shipped,
        } => {
            let why = shipped.unwrap_or(reason);
            let dry_run = ports.dry_run;
            swept.waits |= first.deleted && !kept.is_empty();
            for RemovedCheckout { path, bytes } in removed {
                tracing::info!(path, reason = why, dry_run, "a task's checkout goes");
                let (outcome, reason) = match dry_run {
                    true => (Outcome::Kept, format!("Would be removed: {why}")),
                    false => (Outcome::Removed, sentence(&why)),
                };
                swept.entries.push(Entry {
                    path: Some(path),
                    outcome,
                    reason,
                    bytes: bytes.map(number),
                    ..entry.clone()
                });
            }
            for (path, reason) in kept {
                swept.entries.push(Entry {
                    path: Some(path),
                    reason: sentence(&reason),
                    ..entry.clone()
                });
            }
            return Ok(());
        }
    }
    swept.entries.push(entry);
    Ok(())
}

/// Reads everything about the threads and the rules as it is now.
async fn judge(ports: &Ports, candidate: &Candidate) -> Result<Verdict, Cause> {
    let settings = ports.settings.current();
    let Some(first) = candidate.threads.first() else {
        return Ok(keep("thread is unavailable"));
    };
    let rules = rules::rules_for(&settings, Some(&first.project));
    let now = ports.env.clock.now_millis();
    if first.deleted && !rules.worktree_on_delete {
        return Ok(keep("no rules apply"));
    }
    let is_scratch = matches!(candidate.place, WorktreePlace::Scratch(_));
    if first.branch.is_none() && !is_scratch {
        return Ok(keep("thread has no branch"));
    }
    if first.branch.is_some() && is_scratch {
        return Ok(keep("outside the managed worktree folder"));
    }
    let real = match &candidate.place {
        WorktreePlace::Ours(real) | WorktreePlace::Scratch(real) => real,
        WorktreePlace::Task { root, .. } => root,
        WorktreePlace::OffLimits(reason) => return Ok(keep(reason.clone())),
        WorktreePlace::Missing => return Ok(keep("worktree is missing")),
    };
    if candidate.elsewhere > 0 {
        let count = candidate.threads.len() + candidate.elsewhere;
        return Ok(keep(format!("shared by {count} threads")));
    }
    if first.deleted {
        return judge_deleted(ports, first, real, &rules).await;
    }

    let ids: Vec<ThreadId> = candidate
        .threads
        .iter()
        .map(|bound| bound.thread.clone())
        .collect();
    let shells = shells(ports, &ids).await?;
    // One it gets no answer for may still work.
    if shells.len() != ids.len() || !shells.iter().all(|thread| is_idle(thread, now)) {
        return Ok(wait_for("thread is running or has pending work"));
    }
    let Some(thread) = owner(&shells) else {
        return Ok(keep(format!("shared by {} threads", ids.len())));
    };
    let Some(root) = project_root(ports, &thread.project_id).await? else {
        return Ok(keep("project is unavailable"));
    };
    let branch = match &thread.branch {
        Some(branch) => branch.to_string(),
        None if is_scratch => String::new(),
        None => return Ok(keep("thread has no branch")),
    };
    if shells.iter().any(|it| it.branch != thread.branch) {
        return Ok(keep(
            "a subagent thread's branch differs from this worktree's branch",
        ));
    }
    if let Some(verdict) = held(ports, &ids, &candidate.path, real).await? {
        return Ok(verdict);
    }
    let activity_at = shells
        .iter()
        .map(activity_at)
        .fold(i64::MIN, |last, at| last.max(at));
    let (settled_at, parents) = settled_since(ports, thread, now).await?;
    let just_settled = shells.iter().chain(&parents).any(|it| {
        it.settled_at.is_some()
            && now - it.updated_at.epoch_millis().max(activity_at) < SETTLE_SCRIPT_GRACE_MS
    });
    if just_settled {
        return Ok(wait_for("settled moments ago"));
    }
    // The rules of the thread that has the worktree, which may not be the first.
    let rules = rules::rules_for(&settings, Some(&thread.project_id));
    let facts = Facts {
        now,
        deleted: false,
        archived: thread.archived_at.is_some(),
        activity_at,
        settled_at,
    };
    let due = rules::due(&rules, &facts);
    match &due {
        Due::NotYet(reason) => return Ok(keep(reason.clone())),
        // Those rules ask git, which knows nothing of such a folder.
        Due::IfShipped { otherwise, .. } if is_scratch => {
            let is_timed =
                rules.worktree_after_days.is_some() || rules.worktree_settled_after_days.is_some();
            return Ok(keep(match is_timed {
                true => otherwise,
                false => "no rules apply",
            }));
        }
        Due::Now(_) | Due::IfShipped { .. } => {}
    }
    if is_scratch && has_schedule(ports, &ids).await? {
        return Ok(keep("thread has a scheduled task"));
    }
    if let Some(verdict) = session_in(ports, real).await? {
        return Ok(verdict);
    }
    let is_finished = is_subagent(thread) && settled_at.is_some();
    let asks_forge = matches!(due, Due::IfShipped { rule, .. } if rule.merged);
    let finished_for = match is_finished && asks_forge {
        true => Some(works_for(ports, thread).await?),
        false => None,
    };
    Ok(Verdict::Due {
        branch,
        root,
        keep_when: rules.worktree_keep_when,
        due,
        finished_for,
    })
}

async fn judge_deleted(
    ports: &Ports,
    thread: &Bound,
    worktree: &Path,
    rules: &WorktreeCleanupRules,
) -> Result<Verdict, Cause> {
    let id = thread.thread.to_string();
    let read = ports.store.read(move |conn| {
        let sql = "SELECT
             EXISTS (SELECT 1 FROM orchestration_v2_projection_threads
               WHERE thread_id = ?1 AND deleted_at IS NOT NULL),
             EXISTS (SELECT 1 FROM orchestration_v2_effect_outbox
               WHERE thread_id = ?1 AND status NOT IN ('succeeded', 'cancelled'))";
        let row = conn.query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok::<(bool, bool), talia_store::Error>(row)
    });
    let (is_deleted, is_pending) = read.await.map_err(cause)?;
    if !is_deleted {
        return Ok(keep("thread is no longer deleted"));
    }
    if is_pending {
        return Ok(wait_for("thread deletion is still pending"));
    }
    if let Some(verdict) = held(
        ports,
        std::slice::from_ref(&thread.thread),
        &thread.path,
        worktree,
    )
    .await?
    {
        return Ok(verdict);
    }
    if let Some(verdict) = session_in(ports, worktree).await? {
        return Ok(verdict);
    }
    let Some(root) = thread.root.clone() else {
        return Ok(keep("project is unavailable"));
    };
    let branch = thread.branch.clone().unwrap_or_default();
    Ok(Verdict::Due {
        branch,
        root,
        keep_when: rules.worktree_keep_when,
        due: Due::Now("thread was deleted".to_owned()),
        finished_for: None,
    })
}

/// Terminals, scripts and a worktree that is still being made.
async fn held(
    ports: &Ports,
    threads: &[ThreadId],
    path: &str,
    real: &Path,
) -> Result<Option<Verdict>, Cause> {
    // Of whatever thread, and also if its shell went elsewhere.
    if let Some(terminals) = &ports.terminals
        && terminals.is_open_in(&[path.into(), real.to_owned()]).await
    {
        return Ok(Some(wait_for("open terminal")));
    }
    for thread in threads {
        if ports.holds.as_ref().is_some_and(|it| it.is_held(thread)) {
            return Ok(Some(wait_for("worktree is being prepared")));
        }
        if let Some(terminals) = &ports.terminals
            && terminals.has_active_subprocess(thread).await
        {
            return Ok(Some(wait_for("open terminal")));
        }
        let id = thread.to_string();
        let read = ports.store.read(move |conn| {
            let sql = "SELECT 1 FROM pending_settle_scripts WHERE thread_id = ?1";
            let row = conn.query_row(sql, [id], |_| Ok(())).optional()?;
            Ok::<_, talia_store::Error>(row.is_some())
        });
        if read.await.map_err(cause)? {
            return Ok(Some(wait_for("settle script is queued")));
        }
    }
    Ok(None)
}

/// Each run of a schedule works on what the ones before left in the folder.
async fn has_schedule(ports: &Ports, threads: &[ThreadId]) -> Result<bool, Cause> {
    let read = ports.store.read(|conn| {
        let sql = "SELECT thread_id FROM scheduled_tasks
                   WHERE enabled = 1 AND thread_id IS NOT NULL";
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
    });
    let scheduled = read.await.map_err(cause)?;
    Ok(threads
        .iter()
        .any(|id| scheduled.iter().any(|it| it == id.as_str())))
}

/// An agent can outlive its run and work for several threads.
async fn session_in(ports: &Ports, worktree: &Path) -> Result<Option<Verdict>, Cause> {
    let Some(sessions) = &ports.sessions else {
        return Ok(None);
    };
    let read = ports.store.read(|conn| {
        let sql = "SELECT provider_session_id, json_extract(payload_json, '$.cwd')
                   FROM orchestration_v2_projection_provider_sessions WHERE status <> 'stopped'";
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
    });
    for (id, cwd) in read.await.map_err(cause)? {
        let Some(cwd) = cwd else { continue };
        let id = ProviderSessionId::try_from(id).map_err(cause)?;
        if real_path(&cwd).await.starts_with(worktree) && sessions.is_live(&id).await {
            return Ok(Some(wait_for("provider session is still open")));
        }
    }
    Ok(None)
}

async fn shells(ports: &Ports, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
    match &ports.shells {
        Some(shells) => shells.thread_shells(ids).await,
        None => Ok(Vec::new()),
    }
}

/// Since when the thread or the parent it is settled with is settled, and those
/// parents. Not at all while one of them works.
async fn settled_since(
    ports: &Ports,
    thread: &ThreadShell,
    now: i64,
) -> Result<(Option<i64>, Vec<ThreadShell>), Cause> {
    let mut parents: Vec<ThreadShell> = Vec::new();
    loop {
        let parent = match settlement(parents.last().unwrap_or(thread)) {
            Settlement::Since(at) => return Ok((Some(at), parents)),
            Settlement::No => return Ok((None, parents)),
            Settlement::AsParent(parent) => parent,
        };
        let is_known = parent == thread.id || parents.iter().any(|it| it.id == parent);
        let found = shells(ports, &[parent]).await?.pop();
        match found {
            Some(parent)
                if !is_known
                    && parent.project_id == thread.project_id
                    && parent.lineage.root_thread_id == thread.lineage.root_thread_id
                    && is_idle(&parent, now) =>
            {
                parents.push(parent);
            }
            _ => return Ok((None, parents)),
        }
    }
}

fn is_subagent(thread: &ThreadShell) -> bool {
    thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
}

/// The other branches of the threads that a subagent's thread works for,
/// nearest first.
async fn works_for(ports: &Ports, thread: &ThreadShell) -> Result<Vec<String>, Cause> {
    let mut branches = Vec::new();
    let mut seen = vec![thread.id.clone()];
    let mut next = thread.lineage.parent_thread_id.clone();
    while let Some(id) = next.take().filter(|id| !seen.contains(id)) {
        let Some(parent) = shells(ports, std::slice::from_ref(&id)).await?.pop() else {
            break;
        };
        seen.push(id);
        if parent.branch.is_some() && parent.branch != thread.branch {
            branches.extend(parent.branch.as_ref().map(ToString::to_string));
        }
        if is_subagent(&parent) {
            next.clone_from(&parent.lineage.parent_thread_id);
        }
    }
    Ok(branches)
}

async fn project_root(ports: &Ports, project: &ProjectId) -> Result<Option<String>, Cause> {
    let id = project.to_string();
    let read = ports.store.read(move |conn| {
        let sql = "SELECT workspace_root FROM projection_projects
                   WHERE project_id = ?1 AND deleted_at IS NULL";
        let root = conn.query_row(sql, params![id], |row| row.get(0));
        Ok::<Option<String>, talia_store::Error>(root.optional()?)
    });
    read.await.map_err(cause)
}
