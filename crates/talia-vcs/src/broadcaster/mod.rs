//! The status of folders as clients follow it
//! (`vcs/VcsStatusBroadcaster.ts`): read once for all subscribers of a folder,
//! in a local part (branch and working tree) and a remote part (how far the
//! branch is from its upstream), and sent when it changes.
//!
//! What reads it again: a client's refresh, a checkout or pull of ours, the
//! end of a run, `HEAD` or the index moving on disk ([`head`]), and a poll that
//! fetches the upstream ([`poll`]). A file saved in the working tree does not.

mod head;
mod poll;
mod state;
mod stream;
mod sync;
#[cfg(test)]
mod watch_tests;

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use talia_contracts_rpc::{VcsRefreshStatusResult, VcsStatusRemoteResult};
use talia_kernel::{CheckedOut, FolderLease};
use talia_prims::Clock;
use tokio::sync::{mpsc, watch};

use crate::error::Result;
use crate::leases::Leases;
use crate::locks::Locks;
use crate::watch::Folders;
use crate::workflow::{AutoPull, Workflow};

pub(crate) use state::{Branch, BranchChange, LocalStatus};
use state::{CachedLocal, CachedRemote, Folder, LocalRefresh, State, StatusParts};
pub(crate) use sync::follow_branches;

/// What the settings say about reading in the background.
#[async_trait]
pub trait Policy: Send + Sync {
    /// How often the upstream is fetched; zero for never.
    fn fetch_interval(&self) -> Duration;

    /// Whether the project in this folder, named as a client did, is pulled
    /// when its default branch falls behind.
    async fn auto_pull(&self, folder: &str) -> bool;

    /// Whether a run works in the checkout of `cwd` now. A pull nobody asked
    /// for changes no files under an agent (upstream pulls there all the same).
    async fn run_works_in(&self, cwd: &str) -> bool;

    /// Whether the status of this folder, named as a client did, is read again
    /// although nobody asked for it (`shouldRunScopeWork`).
    fn may_poll(&self, folder: &str) -> bool;

    /// Whether work nobody asked for runs on this host now
    /// (`shouldRunHostWork`).
    fn may_work(&self) -> bool;
}

type Refreshed = Result<VcsRefreshStatusResult>;
type Shared = watch::Receiver<Option<Refreshed>>;

struct FollowUp {
    done: watch::Sender<Option<Refreshed>>,
}

pub(crate) struct Inner {
    workflow: Workflow,
    clock: Arc<dyn Clock>,
    policy: Arc<dyn Policy>,
    leases: Arc<Leases>,
    folders: Folders,
    state: Mutex<State>,
    /// Until somebody takes it to follow the branches.
    branch_changes: Mutex<Option<mpsc::UnboundedReceiver<BranchChange>>>,
    /// Around local reads and what they change.
    local_locks: Locks,
    /// Around remote reads that are kept. Without it a slow poll could undo a
    /// newer refresh.
    remote_locks: Locks,
    /// Full refreshes that run, by the folder as clients named it, with the one
    /// that has to follow.
    refreshes: Mutex<HashMap<String, Option<FollowUp>>>,
}

/// Clones share everything.
#[derive(Clone)]
pub struct Broadcaster(Arc<Inner>);

fn or_poisoned<T>(result: std::result::Result<T, PoisonError<T>>) -> T {
    result.unwrap_or_else(PoisonError::into_inner)
}

/// The entry of a folder whose full refreshes run. Dropped by a panic, it
/// takes the entry out: those who wait hear that it failed, and the next to
/// ask is not left waiting behind a task that ended.
struct Running<'a> {
    inner: &'a Inner,
    as_named: &'a str,
    ended: bool,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if !self.ended {
            or_poisoned(self.inner.refreshes.lock()).remove(self.as_named);
        }
    }
}

/// Upstream keys everything by the real path, and by the path as given when
/// there is none.
pub(crate) async fn real_folder(cwd: &str) -> String {
    match tokio::fs::canonicalize(cwd).await {
        Ok(real) => real.to_string_lossy().into_owned(),
        Err(_) => cwd.to_owned(),
    }
}

fn merged(parts: &StatusParts) -> VcsRefreshStatusResult {
    let local = &parts.local.value;
    let remote = parts.remote.as_deref().cloned();
    let remote = remote.unwrap_or(VcsStatusRemoteResult {
        has_upstream: false,
        ahead_count: 0,
        behind_count: 0,
        ahead_of_default_count: Some(Some(0)),
        pr: None,
        refs_revision: None,
    });
    VcsRefreshStatusResult {
        is_repo: local.is_repo,
        source_control_provider: local.source_control_provider.clone(),
        has_primary_remote: local.has_primary_remote,
        is_default_ref: local.is_default_ref,
        ref_name: local.ref_name.clone(),
        head_sha: local.head_sha.clone(),
        has_working_tree_changes: local.has_working_tree_changes,
        working_tree: local.working_tree.clone(),
        branch_changes: local.branch_changes.clone(),
        has_upstream: remote.has_upstream,
        ahead_count: remote.ahead_count,
        behind_count: remote.behind_count,
        ahead_of_default_count: remote.ahead_of_default_count,
        pr: remote.pr,
        refs_revision: remote.refs_revision,
        refs_digest: None,
    }
}

/// Undoes what a subscriber or a read holds, also when it is dropped halfway.
pub(super) struct Hold {
    inner: Arc<Inner>,
    cwd: String,
    release: fn(&mut Folder),
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self.inner.state();
        if let Some(folder) = state.folders.get_mut(&self.cwd) {
            (self.release)(folder);
        }
        state.trim();
    }
}

/// How the remote part is read.
#[derive(Clone, Copy, Default)]
struct Reading {
    fetch: bool,
    /// Reads what the poller compares to tell whether anything moved.
    as_poll: bool,
    /// Asks the forge again where it last said there is no pull request.
    ask_again: bool,
}

const AFTER_RUN: Reading = Reading {
    fetch: false,
    as_poll: false,
    ask_again: true,
};

struct RemoteRead {
    /// `None` when the branch changed while it was read.
    remote: Option<CachedRemote>,
    stamp: Option<String>,
    /// The local part was read again too.
    refreshed_local: bool,
}

#[derive(Default)]
struct RemoteRefresh<'a> {
    refresh_upstream: bool,
    /// The folder as clients name it, for the rule about pulling.
    demand: Vec<String>,
    /// For a poller: the git inputs seen before its last local read. While they
    /// stay the same the working tree is not read again.
    inputs: Option<&'a mut Option<String>>,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        or_poisoned(self.state.lock())
    }

    fn hold(self: &Arc<Self>, cwd: &str, take: fn(&mut Folder), release: fn(&mut Folder)) -> Hold {
        take(self.state().folder(cwd));
        Hold {
            inner: Arc::clone(self),
            cwd: cwd.to_owned(),
            release,
        }
    }

    fn hold_totals(self: &Arc<Self>, cwd: &str) -> Hold {
        self.hold(cwd, |f| f.totals += 1, |f| f.totals -= 1)
    }

    fn hold_remote_read(self: &Arc<Self>, cwd: &str) -> Hold {
        self.hold(cwd, |f| f.remote_reads += 1, |f| f.remote_reads -= 1)
    }

    fn wants_totals(&self, cwd: &str) -> bool {
        self.state().folder(cwd).totals > 0
    }

    async fn read_local(&self, cwd: &str) -> Result<CachedLocal> {
        let mut with_totals = self.wants_totals(cwd);
        let mut value = self.workflow.local_status(cwd, with_totals).await?;
        // A subscriber that shows totals came meanwhile, and must not get a
        // status without them.
        if !with_totals && self.wants_totals(cwd) {
            with_totals = true;
            value = self.workflow.local_status(cwd, true).await?;
        }
        Ok(CachedLocal {
            status: Arc::new(LocalStatus::new(value)),
            with_totals,
        })
    }

    async fn load_local(&self, cwd: &str, publish: bool) -> Result<Arc<LocalStatus>> {
        let observation = self.state().next();
        let local = self.read_local(cwd).await?;
        let status = Arc::clone(&local.status);
        self.state()
            .folder(cwd)
            .set_local(local, observation, publish);
        Ok(status)
    }

    /// The cached local status if the branch is still the one it names. The
    /// caller holds the folder's local lock.
    async fn local_status_locked(&self, cwd: &str, reload: bool) -> Result<Arc<LocalStatus>> {
        let (watch, generation, cached, confirmed) = {
            let mut state = self.state();
            let folder = state.folder(cwd);
            let watch = folder
                .watch
                .as_ref()
                .filter(|watch| watch.watching && !watch.finished)
                .map(|watch| watch.id);
            let usable = |local: &&CachedLocal| local.with_totals || folder.totals == 0;
            (
                watch,
                folder.head_generation,
                folder.local.as_ref().filter(usable).cloned(),
                folder.confirmed_under,
            )
        };
        // A branch read while `HEAD` was watched stays true as long as that
        // watch goes on.
        let confirm = || {
            let mut state = self.state();
            let folder = state.folder(cwd);
            if watch.is_some() && folder.head_generation == generation {
                folder.confirmed_under = watch;
            }
        };
        if reload || self.state().folder(cwd).local.is_none() {
            let status = self.load_local(cwd, false).await?;
            confirm();
            return Ok(status);
        }
        if let Some(cached) = cached {
            if watch.is_some() && confirmed == watch {
                return Ok(cached.status);
            }
            let branch = self.workflow.current_branch(cwd).await?;
            if branch.as_deref() == cached.status.branch() {
                confirm();
                return Ok(cached.status);
            }
        }
        let status = self.load_local(cwd, true).await?;
        confirm();
        Ok(status)
    }

    /// Reads the local part again. Callers that wait for the lock share a read
    /// that began after they asked, instead of each running git.
    async fn refresh_local(&self, cwd: &str) -> Result<Arc<LocalStatus>> {
        let requested = self.state().next();
        let _lock = self.local_locks.lock(cwd).await;
        let (started, observation) = {
            let mut state = self.state();
            let folder = state.folder(cwd);
            if let Some(shared) = &folder.refreshed
                && shared.started >= requested
                && (shared.local.with_totals || folder.totals == 0)
            {
                return Ok(Arc::clone(&shared.local.status));
            }
            (state.now(), state.next())
        };
        let local = self.read_local(cwd).await?;
        let status = Arc::clone(&local.status);
        let mut state = self.state();
        let folder = state.folder(cwd);
        folder.refreshed = Some(LocalRefresh {
            started,
            local: local.clone(),
        });
        folder.set_local(local, observation, true);
        Ok(status)
    }

    fn cached_remote(&self, cwd: &str) -> Option<CachedRemote> {
        self.state().folder(cwd).remote.clone()
    }

    async fn read_remote(&self, cwd: &str, reading: Reading) -> Result<RemoteRead> {
        let Reading {
            fetch,
            as_poll,
            ask_again,
        } = reading;
        let branch = self.workflow.current_branch(cwd).await?;
        let previous = self.cached_remote(cwd);
        let poll = if as_poll {
            self.workflow.status_poll(cwd, fetch).await?
        } else {
            None
        };
        let known = poll
            .as_ref()
            .map(|poll| poll.details.clone())
            .filter(|details| details.branch == branch);
        let mut value = self
            .workflow
            .remote_status(cwd, fetch && !as_poll, known, ask_again)
            .await?;
        if let Some(value) = &mut value {
            let latest = self.cached_remote(cwd);
            // A refresh at the end of a run overlapped this one, and either may
            // have seen the older counts.
            let overtaken = latest.as_ref().map(|remote| remote.read)
                != previous.as_ref().map(|remote| remote.read);
            if value.has_upstream
                && overtaken
                && latest.is_some_and(|remote| remote.branch == branch)
                && let Some(now) = self.workflow.upstream_divergence(cwd).await?
                && Some(&now.ref_name) == branch.as_ref()
            {
                value.ahead_count = now.ahead_count;
                value.behind_count = now.behind_count;
            }
            // Lets an open list of branches reload once a fetch moved refs.
            value.refs_revision = match &poll {
                Some(poll) => Some(Some(poll.refs_generation)),
                None => previous
                    .and_then(|remote| remote.value)
                    .and_then(|value| value.refs_revision),
            };
        }
        let current = self.workflow.current_branch(cwd).await?;
        let known_branch = {
            let mut state = self.state();
            let local = state.folder(cwd).local.as_ref();
            local.map(|local| local.status.branch().map(str::to_owned))
        };
        let same = branch == current;
        let refreshed_local = !same || known_branch != Some(current);
        if refreshed_local {
            self.refresh_local(cwd).await?;
        }
        Ok(RemoteRead {
            stamp: poll.filter(|_| same).and_then(|poll| poll.input_stamp),
            remote: same.then(|| CachedRemote {
                branch,
                value: value.map(Arc::new),
                read: self.state().next(),
            }),
            refreshed_local,
        })
    }

    /// Pulls a project's default branch when the settings ask for it and it is
    /// only behind. The status after it, or `None` when nothing was tried.
    async fn maybe_auto_pull(
        &self,
        cwd: &str,
        read: Option<&CachedRemote>,
        demand: &[String],
    ) -> Result<Option<StatusParts>> {
        let Some(read) = read else {
            return Ok(None);
        };
        let (Some(branch), Some(remote)) = (&read.branch, &read.value) else {
            return Ok(None);
        };
        if !remote.has_upstream || remote.ahead_count > 0 || remote.behind_count == 0 {
            return Ok(None);
        }
        let mut enabled = false;
        for folder in demand {
            enabled = enabled || self.policy.auto_pull(folder).await;
        }
        if !enabled {
            return Ok(None);
        }
        let pulled = self.auto_pull(cwd, branch).await;
        let failed = match pulled {
            Ok(AutoPull::Refused(_)) => return Ok(None),
            Ok(AutoPull::Pulled | AutoPull::CheckoutChanged) => {
                match self.after_auto_pull(cwd).await {
                    Ok(()) => return Ok(self.state().folder(cwd).parts()),
                    Err(error) => error,
                }
            }
            Err(error) => error,
        };
        tracing::warn!(error = %failed, "automatic project pull failed");
        self.refresh_local(cwd).await?;
        let mut state = self.state();
        let folder = state.folder(cwd);
        folder.set_remote(Some(read.clone()));
        Ok(folder.parts())
    }

    async fn auto_pull(&self, cwd: &str, branch: &str) -> Result<AutoPull> {
        let lease = self.hold_checkout(cwd).await?;
        self.pull_holding(lease, cwd, branch).await
    }

    /// The checkout of `cwd`, held for a pull: no turn starts in it meanwhile.
    async fn hold_checkout(&self, cwd: &str) -> Result<FolderLease> {
        const OPERATION: &str = "GitWorkflowService.autoPullDefaultBranch";
        let repository = self.workflow.repository(OPERATION, cwd).await?;
        let checkout = real_folder(&repository.root_path.to_string_lossy()).await;
        Ok(self.leases.checkout(&checkout).await)
    }

    async fn pull_holding(&self, lease: FolderLease, cwd: &str, branch: &str) -> Result<AutoPull> {
        // Asked with the checkout held: a turn may have started while this
        // waited for it.
        if self.policy.run_works_in(cwd).await {
            return Ok(AutoPull::Refused("a run works in the checkout"));
        }
        let (workflow, cwd, branch) = (self.workflow.clone(), cwd.to_owned(), branch.to_owned());
        // On its own: the last subscriber leaving must not kill a checkout.
        let task = tokio::spawn(async move {
            let _lease = lease;
            workflow.auto_pull(&cwd, &branch).await
        });
        task.await.unwrap_or(Err(crate::error::VcsError::Cancelled))
    }

    async fn after_auto_pull(&self, cwd: &str) -> Result<()> {
        self.workflow.git.invalidate_status(Path::new(cwd)).await?;
        self.workflow.forget_pull_request(cwd);
        self.refresh_local(cwd).await?;
        let read = self.read_remote(cwd, Reading::default()).await?;
        self.state().folder(cwd).set_remote(read.remote);
        Ok(())
    }

    /// Reads the remote part again, and the local part if it may have moved.
    async fn refresh_remote(self: &Arc<Self>, cwd: &str, refresh: RemoteRefresh<'_>) -> Result<()> {
        let _hold = self.hold_remote_read(cwd);
        let _lock = self.remote_locks.lock(cwd).await;
        let RemoteRefresh {
            refresh_upstream,
            demand,
            inputs,
        } = refresh;
        let reading = Reading {
            fetch: refresh_upstream,
            as_poll: inputs.is_some(),
            ask_again: false,
        };
        let read = self.read_remote(cwd, reading).await?;
        if refresh_upstream
            && self
                .maybe_auto_pull(cwd, read.remote.as_ref(), &demand)
                .await?
                .is_some()
        {
            if let Some(inputs) = inputs {
                *inputs = None;
            }
            return Ok(());
        }
        // The base of a branch can move without changing how far it is from it.
        match inputs {
            None => {
                if !read.refreshed_local {
                    self.refresh_local(cwd).await?;
                }
            }
            Some(inputs) => {
                if read.stamp.is_none() || read.stamp != *inputs {
                    *inputs = None;
                    if !read.refreshed_local {
                        self.refresh_local(cwd).await?;
                    }
                    *inputs = read.stamp;
                }
            }
        }
        self.state().folder(cwd).set_remote(read.remote);
        Ok(())
    }

    /// The remote part, and the local part again if a fetch moved refs since
    /// `refs_before`. Also returns the refs as they are after it.
    async fn refresh_remote_and_totals(
        self: &Arc<Self>,
        cwd: &str,
        as_named: &str,
        refs_before: Option<String>,
    ) -> Result<(VcsRefreshStatusResult, Option<String>)> {
        let _hold = self.hold_remote_read(cwd);
        let _lock = self.remote_locks.lock(cwd).await;
        let refresh_upstream = !self.policy.fetch_interval().is_zero();
        self.workflow.git.invalidate_status(Path::new(cwd)).await?;
        self.workflow.forget_pull_request(cwd);
        let reading = Reading {
            fetch: refresh_upstream,
            ..Reading::default()
        };
        let read = self.read_remote(cwd, reading).await?;
        if refresh_upstream {
            let demand = [as_named.to_owned()];
            let pulled = self
                .maybe_auto_pull(cwd, read.remote.as_ref(), &demand)
                .await?;
            if let Some(parts) = pulled {
                return Ok((merged(&parts), None));
            }
        }
        self.state().folder(cwd).set_remote(read.remote);
        let refs = match &refs_before {
            Some(_) => {
                self.workflow
                    .git
                    .status_refresh_refs(Path::new(cwd))
                    .await?
            }
            None => None,
        };
        if refs.is_none() || refs != refs_before {
            self.refresh_local(cwd).await?;
        }
        Ok((self.status_now(cwd).await?, refs))
    }

    async fn status_now(&self, cwd: &str) -> Result<VcsRefreshStatusResult> {
        if let Some(parts) = self.state().folder(cwd).parts() {
            return Ok(merged(&parts));
        }
        let _lock = self.local_locks.lock(cwd).await;
        let local = self.local_status_locked(cwd, false).await?;
        Ok(merged(&StatusParts {
            local,
            remote: None,
        }))
    }

    async fn refresh_status(
        self: &Arc<Self>,
        as_named: &str,
        local_only: bool,
    ) -> Result<VcsRefreshStatusResult> {
        let cwd = real_folder(as_named).await;
        let folder = Path::new(&cwd);
        let _totals = self.hold_totals(&cwd);
        let git = &self.workflow.git;
        // Lets a client keep its list of branches when the refs and the
        // worktrees are as they were at its last refresh.
        let digested = |mut status: VcsRefreshStatusResult, refs: Option<String>| {
            status.refs_digest = refs
                .and_then(|refs| talia_git::refs_digest(&refs).try_into().ok())
                .map(Some);
            status
        };
        if local_only {
            let (refs, local) =
                tokio::join!(git.ref_snapshot(folder, None), self.refresh_local(&cwd));
            local?;
            return Ok(digested(self.status_now(&cwd).await?, refs?));
        }
        let before = git.status_refresh_refs(folder).await?;
        self.refresh_local(&cwd).await?;
        let (status, refs) = self
            .refresh_remote_and_totals(&cwd, as_named, before)
            .await?;
        let refs = match refs {
            Some(refs) => git.ref_snapshot(folder, Some(refs)).await?,
            None => None,
        };
        Ok(digested(status, refs))
    }

    /// Runs the refresh asked for, then the one asked for meanwhile, and so on.
    async fn run_refreshes(self: Arc<Self>, as_named: String, mut next: FollowUp) {
        let mut running = Running {
            inner: &self,
            as_named: &as_named,
            ended: false,
        };
        loop {
            let refreshed = self.refresh_status(&as_named, false).await;
            next.done.send_replace(Some(refreshed));
            let mut refreshes = or_poisoned(self.refreshes.lock());
            match refreshes.get_mut(&as_named).and_then(Option::take) {
                Some(follow_up) => next = follow_up,
                None => {
                    refreshes.remove(&as_named);
                    running.ended = true;
                    return;
                }
            }
        }
    }

    /// Asked for during a refresh, it needs one that starts later; all who ask
    /// meanwhile share it.
    fn shared_refresh(self: &Arc<Self>, as_named: &str) -> Shared {
        let mut refreshes = or_poisoned(self.refreshes.lock());
        match refreshes.entry(as_named.to_owned()) {
            Entry::Occupied(mut running) => running
                .get_mut()
                .get_or_insert_with(|| FollowUp {
                    done: watch::Sender::new(None),
                })
                .done
                .subscribe(),
            Entry::Vacant(idle) => {
                let first = FollowUp {
                    done: watch::Sender::new(None),
                };
                let shared = first.done.subscribe();
                idle.insert(None);
                // A client that leaves does not cancel it for the others.
                tokio::spawn(Arc::clone(self).run_refreshes(as_named.to_owned(), first));
                shared
            }
        }
    }

    async fn head_branch(&self, cwd: &str) -> Result<(Branch, u64)> {
        let observation = self.state().next();
        let ref_name = self.workflow.current_branch(cwd).await?;
        // No branch is a detached HEAD, or a checkout that is gone.
        let is_repo = ref_name.is_some()
            || self
                .workflow
                .is_repository("GitWorkflowService.repositoryRoot", cwd)
                .await?;
        Ok((Branch { ref_name, is_repo }, observation))
    }

    fn publish_branch(&self, cwd: &str, branch: Branch, observation: u64) {
        self.state().folder(cwd).publish_branch(branch, observation);
    }

    /// Looks at `HEAD` alone where only the branch is followed.
    async fn refresh_branch(&self, cwd: &str) -> Result<Branch> {
        let _lock = self.local_locks.lock(cwd).await;
        let is_detailed = || self.state().folder(cwd).detailed > 0;
        let known = |local: &LocalStatus| {
            self.state().folder(cwd).branch().unwrap_or(Branch {
                ref_name: local.branch().map(str::to_owned),
                is_repo: local.value.is_repo,
            })
        };
        if is_detailed() {
            return Ok(known(&*self.local_status_locked(cwd, false).await?));
        }
        let (branch, observation) = self.head_branch(cwd).await?;
        {
            // `HEAD` says nothing about the working tree, even if it stayed.
            let mut state = self.state();
            let folder = state.folder(cwd);
            folder.refreshed = None;
            folder.local = None;
        }
        if is_detailed() {
            return Ok(known(&*self.load_local(cwd, true).await?));
        }
        self.publish_branch(cwd, branch.clone(), observation);
        Ok(self.state().folder(cwd).branch().unwrap_or(branch))
    }
}

impl Broadcaster {
    pub fn new(
        workflow: Workflow,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
        leases: Arc<Leases>,
    ) -> Self {
        let (changes, branch_changes) = mpsc::unbounded_channel();
        Self(Arc::new(Inner {
            workflow,
            folders: Folders::new(Arc::clone(&clock)),
            clock,
            policy,
            leases,
            state: Mutex::new(State::followed_by(changes)),
            branch_changes: Mutex::new(Some(branch_changes)),
            local_locks: Locks::default(),
            remote_locks: Locks::default(),
            refreshes: Mutex::default(),
        }))
    }

    pub(crate) fn fetch_interval(&self) -> Duration {
        self.0.policy.fetch_interval()
    }

    pub(crate) fn may_work(&self) -> bool {
        self.0.policy.may_work()
    }

    /// The checkout of `cwd`, held for a pull. Waits for a turn that starts
    /// and for an undo there.
    pub(crate) async fn hold_checkout(&self, cwd: &str) -> Result<FolderLease> {
        self.0.hold_checkout(cwd).await
    }

    /// Fast-forwards `branch` in `cwd` if it can still be, under
    /// [`Self::hold_checkout`].
    pub(crate) async fn pull_behind(
        &self,
        lease: FolderLease,
        cwd: &str,
        branch: &str,
    ) -> Result<AutoPull> {
        self.0.pull_holding(lease, cwd, branch).await
    }

    /// The branch changes of all folders, for the one who records them on the
    /// threads. `None` once taken.
    pub(crate) fn branch_changes(&self) -> Option<mpsc::UnboundedReceiver<BranchChange>> {
        or_poisoned(self.0.branch_changes.lock()).take()
    }

    /// Reads everything again (`refreshStatus`), or with `local_only` nothing
    /// that needs the upstream.
    pub async fn refresh_status(
        &self,
        cwd: &str,
        local_only: bool,
    ) -> Result<VcsRefreshStatusResult> {
        if local_only {
            return self.0.refresh_status(cwd, true).await;
        }
        let mut shared = self.0.shared_refresh(cwd);
        let refreshed = shared.wait_for(Option::is_some).await;
        match refreshed.as_deref() {
            Ok(Some(refreshed)) => refreshed.clone(),
            _ => Err(crate::error::VcsError::Cancelled),
        }
    }

    /// The local part, and how far the branch is from its upstream without a
    /// fetch. Says what is checked out.
    pub async fn refresh_local_status(&self, cwd: &str) -> Result<CheckedOut> {
        let inner = &self.0;
        let cwd = &real_folder(cwd).await;
        let local = inner.refresh_local(cwd).await?;
        let followed = |remote: Option<CachedRemote>| remote.and_then(|remote| remote.value);
        if followed(inner.cached_remote(cwd)).is_some_and(|remote| remote.has_upstream)
            && let Some(now) = inner.workflow.upstream_divergence(cwd).await?
        {
            let mut state = inner.state();
            let read = state.next();
            let folder = state.folder(cwd);
            if let Some(remote) = &folder.remote
                && remote.branch.as_ref() == Some(&now.ref_name)
                && let Some(value) = &remote.value
            {
                let mut value = VcsStatusRemoteResult::clone(value);
                value.ahead_count = now.ahead_count;
                value.behind_count = now.behind_count;
                folder.set_remote(Some(CachedRemote {
                    branch: Some(now.ref_name),
                    value: Some(Arc::new(value)),
                    read,
                }));
            }
        }
        Ok(CheckedOut {
            ref_name: local.branch().map(str::to_owned),
            is_default_ref: local.value.is_default_ref,
        })
    }

    /// The remote part again without a fetch, asking the forge also where it
    /// last said there is no pull request: a run may just have opened one. Only
    /// for a folder whose status was read, and was a repository.
    pub async fn refresh_pull_request_status(&self, cwd: &str) -> Result<()> {
        let inner = &self.0;
        let cwd = &real_folder(cwd).await;
        let _hold = inner.hold_remote_read(cwd);
        let _lock = inner.remote_locks.lock(cwd).await;
        {
            let mut state = inner.state();
            let folder = state.folder(cwd);
            let unread = folder.local.is_none() && folder.remote.is_none();
            let none = folder
                .remote
                .as_ref()
                .is_some_and(|read| read.value.is_none());
            if unread || none {
                return Ok(());
            }
        }
        let read = inner.read_remote(cwd, AFTER_RUN).await?;
        inner.state().folder(cwd).set_remote(read.remote);
        Ok(())
    }

    /// For a checkout somebody waits for. Returns once the new branch is
    /// published, so that the answer does not outrun it; the slower remote part
    /// follows in the background.
    pub async fn refresh_after_checkout(&self, cwd: &str) {
        let inner = Arc::clone(&self.0);
        let as_named = cwd.to_owned();
        let (local_done, done) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let cwd = real_folder(&as_named).await;
            let local = inner.refresh_local(&cwd).await;
            drop(local_done);
            let refreshed = match local {
                Ok(_) => inner
                    .refresh_remote_and_totals(&cwd, &as_named, None)
                    .await
                    .map(drop),
                Err(error) => Err(error),
            };
            if let Err(error) = refreshed {
                tracing::warn!(%error, "could not read the status after a checkout");
            }
        });
        let _ = done.await;
    }

    /// `vcs.refreshBranch`: the branch at once, and the rest of the status in
    /// the background if somebody follows it.
    pub async fn refresh_branch_status(&self, cwd: &str) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let cwd = real_folder(cwd).await;
        if inner.state().folder(&cwd).detailed == 0 {
            return inner.refresh_branch(&cwd).await.map(drop);
        }
        let (branch, observation) = inner.head_branch(&cwd).await?;
        inner.publish_branch(&cwd, branch, observation);
        tokio::spawn(async move {
            if let Err(error) = inner.refresh_branch(&cwd).await {
                tracing::warn!(%error, "could not read the branch");
            }
        });
        Ok(())
    }
}
