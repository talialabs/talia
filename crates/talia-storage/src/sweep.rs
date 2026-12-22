//! One look at everything that may be cleaned up (`sweep` in
//! `storageCleanup.ts`) and its report.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use talia_contracts::Number;
use talia_contracts_rpc::{
    StorageCleanupReport, StorageCleanupReportCounts, StorageCleanupReportEntry as Entry,
    StorageCleanupReportEntryKind as Kind, StorageCleanupReportEntryOutcome as Outcome,
    StorageCleanupReportTrigger,
};
use talia_git::is_home_in_worktree;
use talia_kernel::{
    Env, Sessions, SettingsReader, TerminalActivity, ThreadShells, WorkspaceHolds, WorktreeCleanup,
};
use talia_store::Store;
use tokio_util::sync::CancellationToken;

use crate::files::{Files, Removed, remove_old};
use crate::rules::DAY_MS;
use crate::snapshots::{Cleaned, Refs, Snapshots};
use crate::worktrees::{Swept, clean, plain_entry};

const MOST_ENTRIES: usize = 200;

/// In one entry of the log, which has a limit.
const NAMES: usize = 100;

pub(crate) struct Ports {
    pub store: Store,
    pub env: Env,
    pub settings: Arc<dyn SettingsReader>,
    /// The server's home, and its state folder in there.
    pub home: PathBuf,
    pub state: PathBuf,
    pub worktrees: Option<Arc<dyn WorktreeCleanup>>,
    pub shells: Option<Arc<dyn ThreadShells>>,
    pub sessions: Option<Arc<dyn Sessions>>,
    pub terminals: Option<Arc<dyn TerminalActivity>>,
    pub holds: Option<Arc<dyn WorkspaceHolds>>,
    pub snapshots: Option<Snapshots>,
    /// Only say what would be deleted.
    pub dry_run: bool,
    /// How many sweeps there were.
    pub sweeps: AtomicU64,
}

/// The undo snapshots of deleted threads. No rule of the user's is about them
/// and the report does not name them, so the log does.
async fn old_snapshots(ports: &Ports, stopping: &CancellationToken) {
    let Some(snapshots) = &ports.snapshots else {
        return;
    };
    if is_home_in_worktree(&ports.home) {
        // The refs are in a repository that the original server uses too, and
        // are those of its threads.
        return;
    }
    let plan = match snapshots.plan().await {
        Ok(plan) => plan,
        Err(error) => {
            tracing::warn!(%error, "could not look for undo snapshots of deleted threads");
            return;
        }
    };
    for doomed in &plan {
        let refs: usize = { doomed.repositories.iter() }
            .map(|repository| repository.names.len())
            .sum();
        let (thread, deleted_at) = (&doomed.thread, &doomed.deleted_at);
        let scopes = doomed.scopes.len();
        if refs + scopes > 0 {
            tracing::info!(
                thread,
                deleted_at,
                refs,
                scopes,
                dry_run = ports.dry_run,
                "undo snapshots go: their thread was deleted"
            );
        }
        for Refs { common, names, .. } in &doomed.repositories {
            for names in names.chunks(NAMES) {
                let names = names.join(" ");
                tracing::info!(thread, repository = %common.display(), names, "undo snapshots that go");
            }
        }
        for scopes in doomed.scopes.chunks(NAMES) {
            let scopes = scopes.join(" ");
            tracing::info!(thread, scopes, "undo snapshots whose rows go");
        }
        for reason in &doomed.kept {
            tracing::debug!(thread, reason, "undo snapshots of a deleted thread stay");
        }
    }
    if !ports.dry_run {
        let cleaned = snapshots.clean(&plan, stopping).await;
        if cleaned != Cleaned::default() {
            tracing::info!(
                refs = cleaned.refs,
                scopes = cleaned.scopes,
                "removed undo snapshots of deleted threads"
            );
        }
    }
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn number(count: u64) -> Number {
    Number::new(count as f64)
}

/// The report, and whether the worktree of a deleted thread waits for something
/// to end.
pub(crate) async fn sweep(
    ports: &Arc<Ports>,
    trigger: StorageCleanupReportTrigger,
    stopping: &CancellationToken,
) -> (StorageCleanupReport, bool) {
    let started_at = ports.env.now();
    old_snapshots(ports, stopping).await;
    let Swept { mut entries, waits } = match clean(ports, stopping).await {
        Ok(swept) => swept,
        Err(error) => {
            tracing::warn!(%error, "cleaning up worktrees failed");
            Swept {
                entries: vec![plain_entry(
                    Outcome::Failed,
                    Kind::Worktree,
                    &error.to_string(),
                )],
                waits: true,
            }
        }
    };
    for kind in [Kind::BrowserArtifacts, Kind::Logs] {
        if !stopping.is_cancelled() {
            entries.extend(old_files(ports, kind).await);
        }
    }

    let count = |outcome: Outcome| {
        let count = entries.iter().filter(|entry| entry.outcome == outcome);
        number(count.count() as u64)
    };
    let counts = StorageCleanupReportCounts {
        removed: count(Outcome::Removed),
        kept: count(Outcome::Kept),
        failed: count(Outcome::Failed),
    };
    let freed = entries
        .iter()
        .filter(|entry| entry.outcome != Outcome::Kept)
        .filter_map(|entry| Some(entry.bytes?.get()))
        .sum::<f64>();
    let omitted = entries.len().saturating_sub(MOST_ENTRIES);
    entries.sort_by_key(|entry| match entry.outcome {
        Outcome::Failed => 0,
        Outcome::Removed => 1,
        Outcome::Kept if entry.kind == Kind::Worktree && entry.thread_id.is_none() => 2,
        Outcome::Kept => 3,
    });
    entries.truncate(MOST_ENTRIES);
    let report = StorageCleanupReport {
        trigger,
        started_at: started_at.to_string(),
        finished_at: ports.env.now().to_string(),
        entries,
        counts,
        omitted_count: number(omitted as u64),
        bytes_freed: Number::new(freed),
    };
    (report, waits)
}

fn days_of(settings: &dyn SettingsReader, kind: Kind) -> Option<u64> {
    let settings = settings.current();
    match kind {
        Kind::BrowserArtifacts => settings.storage_cleanup.browser_artifacts_after_days,
        Kind::Logs => settings.storage_cleanup.logs_after_days,
        Kind::Worktree => None,
    }
}

async fn old_files(ports: &Ports, kind: Kind) -> Option<Entry> {
    let days = days_of(ports.settings.as_ref(), kind)?;
    let (folder, which, one, many) = match kind {
        Kind::Logs => ("logs", Files::RotatedLogs, "rotated log", "rotated logs"),
        _ => (
            "browser-artifacts",
            Files::All,
            "browser artifact",
            "browser artifacts",
        ),
    };
    let age = i64::try_from(days).ok()?.checked_mul(DAY_MS)?;
    let before = ports.env.clock.now_millis().checked_sub(age)?;
    let (home, root) = (ports.home.clone(), ports.state.join(folder));
    let settings = Arc::clone(&ports.settings);
    let dry_run = ports.dry_run;
    let work = tokio::task::spawn_blocking(move || {
        let mut removed = Removed::default();
        let still = || days_of(settings.as_ref(), kind) == Some(days);
        let done = remove_old(&home, &root, which, before, dry_run, &still, &mut removed);
        (done.map_err(|error| error.to_string()), removed)
    });
    let (done, removed) = match work.await {
        Ok(ended) => ended,
        Err(error) => (Err(error.to_string()), Removed::default()),
    };
    let mut entry = match (done, removed.files) {
        (Err(error), _) => {
            tracing::warn!(error, folder, "removing old files failed");
            plain_entry(Outcome::Failed, kind, &error)
        }
        (Ok(()), 0) => plain_entry(Outcome::Kept, kind, "no expired files"),
        (Ok(()), count) => {
            let noun = if count == 1 { one } else { many };
            if dry_run {
                let reason = format!("would remove {count} {noun}");
                return Some(plain_entry(Outcome::Kept, kind, &reason));
            }
            plain_entry(Outcome::Removed, kind, &format!("removed {count} {noun}"))
        }
    };
    if removed.files > 0 {
        entry.bytes = Some(number(removed.bytes));
        entry.files = Some(number(removed.files));
    }
    Some(entry)
}
