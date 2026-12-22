//! The projects nobody has open (`autoPullProjects`,
//! `serverRuntimeStartup.ts`): every one with "Pull automatically" is fetched
//! and fast-forwarded at the start and then at each fetch interval, on the
//! conditions of the pull of an open folder (`Inner::pull_holding`, which has
//! the ones talia adds to upstream's).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

use futures_util::stream::{self, StreamExt as _};
use talia_git::RemoteStatusOptions;
use talia_git::refresh::{DEFAULT_FETCH_INTERVAL, failure_delay};
use tokio_util::sync::CancellationToken;

use crate::error::Result;
use crate::feature::{Services, Shared};
use crate::records;
use crate::settings::auto_pull_enabled;
use crate::workflow::AutoPull;

/// A slow look (a dirty checkout that stays behind) waits this many times its
/// own time, so that a huge checkout does not keep git busy around the clock.
const PACING: u32 = 4;
const MAX_PACING: Duration = Duration::from_secs(15 * 60);
const AT_ONCE: usize = 4;

#[derive(Clone, Copy, Default)]
struct Paced {
    failures: u32,
    /// Not looked at before this.
    retry_at: Duration,
}

/// By the project's folder.
type Pacing = HashMap<String, Paced>;

fn or_default(configured: Duration) -> Duration {
    if configured.is_zero() {
        DEFAULT_FETCH_INTERVAL
    } else {
        configured
    }
}

/// Whether a project that is still there has `cwd` as its folder and automatic
/// pull on.
async fn is_wanted(services: &Services, cwd: &str) -> talia_store::Result<bool> {
    let projects = records::projects(&services.store).await?;
    let settings = services.settings.current();
    Ok(projects.values().any(|project| {
        project.workspace_root == cwd && auto_pull_enabled(&settings, &project.project_id)
    }))
}

/// Why the folder was left as it is; `None` when there was nothing to do.
async fn pull_one(
    services: &Services,
    cwd: &str,
    stop: &CancellationToken,
) -> Result<Option<&'static str>> {
    let options = RemoteStatusOptions {
        refresh_upstream: !services.broadcaster.fetch_interval().is_zero(),
        include_ahead_of_default: false,
        require_divergence: false,
    };
    // Only the reads are stopped with the server, never a checkout.
    let git = services.workflow.git.with_cancel(stop.clone());
    // It asks once, so it waits for the fetch rather than reading old refs.
    let remote = git
        .status_details_remote_fetched(Path::new(cwd), options)
        .await?;
    if !remote.is_repo {
        return Ok(Some("not a repository"));
    }
    let Some(branch) = remote.branch.filter(|_| remote.is_default_branch) else {
        return Ok(Some("not on the default branch"));
    };
    if !remote.has_upstream {
        return Ok(Some("no upstream"));
    }
    if remote.ahead_count > 0 {
        return Ok(Some("local commits"));
    }
    if remote.behind_count == 0 {
        return Ok(None);
    }
    let lease = services.broadcaster.hold_checkout(cwd).await?;
    // The wait can have been long.
    if stop.is_cancelled() {
        return Ok(None);
    }
    if !is_wanted(services, cwd).await.unwrap_or(false) {
        return Ok(Some("no project asks for it any more"));
    }
    Ok(
        match services
            .broadcaster
            .pull_behind(lease, cwd, &branch)
            .await?
        {
            AutoPull::Pulled => {
                tracing::debug!(cwd, %branch, "pulled a project");
                None
            }
            AutoPull::CheckoutChanged => Some("the checkout changed"),
            AutoPull::Refused(reason) => Some(reason),
        },
    )
}

/// Looks at one folder and says when to look at it again.
async fn look(
    services: &Services,
    cwd: &str,
    before: Paced,
    interval: Duration,
    stop: &CancellationToken,
) -> Paced {
    let began = services.env.clock.monotonic();
    let pulled = pull_one(services, cwd, stop).await;
    // What the server's stop ends is no failure.
    if stop.is_cancelled() {
        return before;
    }
    let ended = services.env.clock.monotonic();
    let failures = match &pulled {
        Ok(left) => {
            if let Some(reason) = left {
                tracing::debug!(cwd, reason, "skipped automatic project pull");
            }
            0
        }
        Err(_) => before.failures.saturating_add(1),
    };
    let mut wait = ended
        .saturating_sub(began)
        .saturating_mul(PACING)
        .min(MAX_PACING);
    if let Err(error) = pulled {
        wait = wait.max(failure_delay(failures, interval));
        tracing::warn!(
            %error,
            cwd,
            failures,
            next_seconds = wait.as_secs(),
            "automatic project pull failed"
        );
    }
    Paced {
        failures,
        retry_at: ended.saturating_add(wait),
    }
}

/// Every project with automatic pull, each folder once, those due only.
async fn pass(services: &Services, pacing: &mut Pacing, stop: &CancellationToken) {
    let projects = match records::projects(&services.store).await {
        Ok(projects) => projects,
        Err(error) => {
            tracing::warn!(%error, "could not load projects for automatic pull");
            return;
        }
    };
    let settings = services.settings.current();
    let folders: BTreeSet<String> = projects
        .into_values()
        .filter(|project| auto_pull_enabled(&settings, &project.project_id))
        .map(|project| project.workspace_root)
        .collect();
    let now = services.env.clock.monotonic();
    let interval = or_default(services.broadcaster.fetch_interval());
    let due: Vec<(String, Paced)> = folders
        .into_iter()
        .map(|folder| {
            let paced = pacing.get(&folder).copied().unwrap_or_default();
            (folder, paced)
        })
        .filter(|(_, paced)| paced.retry_at <= now)
        .collect();
    let looked: Vec<(String, Paced)> = stream::iter(due)
        .map(|(folder, before)| async move {
            let after = look(services, &folder, before, interval, stop).await;
            (folder, after)
        })
        .buffer_unordered(AT_ONCE)
        .collect()
        .await;
    pacing.extend(looked);
}

/// Runs until `stop`: a look at once, then one each interval, unless the
/// settings turn fetching off or the host holds such work back.
pub(crate) async fn run(shared: Shared, stop: CancellationToken) {
    let services = shared.get();
    let mut pacing = Pacing::new();
    pass(services, &mut pacing, &stop).await;
    loop {
        let configured = services.broadcaster.fetch_interval();
        tokio::select! {
            () = stop.cancelled() => return,
            () = services.env.clock.sleep(or_default(configured)) => {}
        }
        if !configured.is_zero() && services.broadcaster.may_work() {
            pass(services, &mut pacing, &stop).await;
        }
    }
}
