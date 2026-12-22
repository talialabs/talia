//! One look at everything that may be cleaned up (`sweep` in
//! `storageCleanup.ts`) and its report.

use std::path::PathBuf;
use std::sync::Arc;

use talia_contracts::Number;
use talia_contracts_rpc::{
    StorageCleanupReport, StorageCleanupReportCounts, StorageCleanupReportEntry as Entry,
    StorageCleanupReportEntryKind as Kind, StorageCleanupReportEntryOutcome as Outcome,
    StorageCleanupReportTrigger,
};
use talia_kernel::{
    Env, Sessions, SettingsReader, TerminalActivity, ThreadShells, WorkspaceHolds, WorktreeCleanup,
};
use talia_store::Store;
use tokio_util::sync::CancellationToken;

use crate::files::{Files, Removed, remove_old};
use crate::rules::DAY_MS;
use crate::worktrees::{Swept, clean, plain_entry};

const MOST_ENTRIES: usize = 200;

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
    let work = tokio::task::spawn_blocking(move || {
        let mut removed = Removed::default();
        let still = || days_of(settings.as_ref(), kind) == Some(days);
        let done = remove_old(&home, &root, which, before, &still, &mut removed);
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
            plain_entry(Outcome::Removed, kind, &format!("removed {count} {noun}"))
        }
    };
    if removed.files > 0 {
        entry.bytes = Some(number(removed.bytes));
        entry.files = Some(number(removed.files));
    }
    Some(entry)
}
