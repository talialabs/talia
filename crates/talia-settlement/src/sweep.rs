//! One sweep (`ThreadSettlementService.ts`, `sweep`): which stored threads are
//! quiet, what has to be asked about their pull requests, and the
//! `thread.auto-settle` commands that follow.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_util::StreamExt;
use futures_util::stream;
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CommandThreadAutoSettle, PullRequestState, ThreadLinkedPullRequest,
};
use talia_kernel::{
    BranchLookup, Cause, CheckoutPullRequest, DispatchOptions, Dispatcher, Env, ProjectFolders,
    PullRequestMerge, PullRequestOutcome, PullRequestReference, SettingsReader,
    SettlementPullRequests, TerminalActivity, ThreadShells, cause,
};
use talia_model::{ClientCommand, Command, CommandId, ProjectId, RunId, ThreadId, Timestamp};
use talia_store::Store;

use crate::candidate::{self, Candidate, QuietRun};
use crate::links;
use crate::rechecks::{Branch, Rechecks};
use crate::rules::{self, Outcome};

/// `QUIET_SYNC_INTERVAL_MS`: how long a read of a quiet open pull request
/// stands (`PullRequestSyncReactor.ts`).
const QUIET_INTERVAL_MS: i64 = 5 * 60 * 1_000;
/// `QUIET_AFTER_MS`: how long nothing happened on a quiet pull request.
const QUIET_AFTER_MS: i64 = 30 * 60 * 1_000;
const CONCURRENCY: usize = 8;

/// What a sweep reads and acts through.
#[derive(Clone)]
pub struct Ports {
    pub store: Store,
    pub dispatcher: Arc<dyn Dispatcher>,
    pub env: Env,
    pub settings: Arc<dyn SettingsReader>,
    pub projects: Option<Arc<dyn ProjectFolders>>,
    pub terminals: Option<Arc<dyn TerminalActivity>>,
    pub shells: Option<Arc<dyn ThreadShells>>,
    /// Without it every answer about a pull request is unknown.
    pub pull_requests: Option<Arc<dyn SettlementPullRequests>>,
}

#[derive(Default)]
struct Memory {
    /// Threads whose own command closed or merged a pull request: no event
    /// tells, and the branch lookup caches an open one for a minute.
    shell_closed: HashSet<ThreadId>,
    /// When a quiet open pull request was last read.
    quiet_read_at: HashMap<ReadKey, i64>,
    /// A host can finish a merge minutes after the app's merge action, so reads
    /// are not put off for a while after one.
    quiet_paused_at: Option<i64>,
    rechecks: Rechecks,
    /// A run seen completing, kept until its thread's next sweep: a quiet
    /// scheduled run settles its thread then or never.
    completed_runs: HashMap<ThreadId, RunId>,
}

type ReadKey = (ProjectId, String, u64);

pub struct Sweeper {
    ports: Ports,
    memory: Mutex<Memory>,
}

/// What is known of the pull request of a group of threads.
#[derive(Clone, Debug)]
enum Found {
    /// Upstream's `undefined`: only threads that waited for the answer settle
    /// without it.
    Unknown,
    /// There is none.
    None,
    Some(Outcome),
}

/// Threads that one answer about a pull request serves.
struct Group {
    key: String,
    members: Vec<Arc<Candidate>>,
}

/// What one sweep knows besides its candidates.
struct Pass<'a> {
    sweeper: &'a Sweeper,
    merged: Option<&'a PullRequestMerge>,
    now: i64,
    /// Threads that need no timer.
    immediate: HashSet<ThreadId>,
}

fn outcome_of(state: PullRequestOutcome) -> PullRequestState {
    match state {
        PullRequestOutcome::Open => PullRequestState::Open,
        PullRequestOutcome::Closed => PullRequestState::Closed,
        PullRequestOutcome::Merged => PullRequestState::Merged,
    }
}

fn from_branch(found: CheckoutPullRequest) -> Outcome {
    Outcome {
        state: outcome_of(found.state),
        closed_at: found.closed_at,
        merged_at: found.merged_at,
    }
}

fn reference(candidate: &Candidate) -> Option<&ThreadLinkedPullRequest> {
    candidate
        .facts
        .linked_pull_request
        .as_ref()
        .or(candidate.facts.branch_pull_request.as_ref())
}

/// The key under which a link to this pull request would be stored.
fn branch_key(found: &CheckoutPullRequest) -> Option<String> {
    if let Some((host, repository)) = found
        .repository_key
        .as_deref()
        .and_then(|key| key.split_once('/'))
        .filter(|(host, _)| !host.is_empty())
    {
        return Some(links::key(host, repository, found.number));
    }
    let (_, rest) = found.url.split_once("://")?;
    let (path, _) = rest
        .split_once("/-/merge_requests/")
        .or_else(|| rest.split_once("/pull/"))?;
    let (host, repository) = path.split_once('/')?;
    Some(links::key(host, repository, found.number))
}

impl Sweeper {
    #[must_use]
    pub fn new(ports: Ports) -> Self {
        Self {
            ports,
            memory: Mutex::default(),
        }
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// After a merge made through the server, or a refresh by hand.
    pub fn pause_quiet_reads(&self) {
        let now = self.ports.env.clock.now_millis();
        let mut memory = self.memory();
        memory.quiet_paused_at = Some(now);
        memory.quiet_read_at.clear();
    }

    pub fn shell_closed(&self, thread: ThreadId) {
        self.memory().shell_closed.insert(thread);
    }

    pub fn run_completed(&self, thread: ThreadId, run: RunId) {
        self.memory().completed_runs.insert(thread, run);
    }

    /// Sweeps every thread, or `only` one. A failure is logged.
    pub async fn sweep(&self, merged: Option<&PullRequestMerge>, only: Option<&ThreadId>) {
        if let Err(error) = self.try_sweep(merged, only).await {
            tracing::warn!(%error, "automatic thread settlement sweep failed");
        }
    }

    async fn try_sweep(
        &self,
        merged: Option<&PullRequestMerge>,
        only: Option<&ThreadId>,
    ) -> Result<(), Cause> {
        // Taken first: a completion that arrives during this sweep asks for
        // another one.
        let completed = only.and_then(|id| self.memory().completed_runs.remove(id));
        // A thread that is no candidate now must not keep a merged pull
        // request's quiet read.
        if merged.is_some() {
            self.pause_quiet_reads();
        }
        let settings = self.ports.settings.current();
        let configured = rules::configured(&settings);
        let wanted = only.cloned();
        let threads = self
            .ports
            .store
            .read(move |conn| candidate::candidates(conn, wanted.as_ref()))
            .await
            .map_err(cause)?;
        if threads.is_empty() {
            return Ok(());
        }
        let now = self.ports.env.clock.now_millis();
        self.memory()
            .quiet_read_at
            .retain(|_, at| now - *at < QUIET_INTERVAL_MS);

        let mut immediate = HashSet::new();
        for candidate in &threads {
            let thread = &candidate.thread;
            let delegated = thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
                || matches!(thread.delegated_from, Some(Some(_)));
            let ran = completed.is_some() && candidate.facts.latest_run_id == completed;
            if delegated || (ran && self.is_quiet(candidate).await) {
                immediate.insert(thread.id.clone());
            }
        }
        let pass = Pass {
            sweeper: self,
            merged,
            now,
            immediate,
        };
        let candidates: Vec<Arc<Candidate>> = threads
            .into_iter()
            .filter(|candidate| {
                (configured || pass.immediate.contains(&candidate.thread.id))
                    && rules::is_candidate(&candidate.facts, now)
            })
            .map(Arc::new)
            .collect();

        // Settle what needs no look at a pull request.
        let first: Vec<(Arc<Candidate>, bool, bool)> = stream::iter(candidates)
            .map(|candidate| {
                let pass = &pass;
                let settings = &settings;
                async move {
                    let (open, deferred) = pass.first_look(&candidate, settings).await;
                    (candidate, open, deferred)
                }
            })
            .buffered(CONCURRENCY)
            .collect()
            .await;
        let deferred: HashSet<ThreadId> = first
            .iter()
            .filter(|(_, _, deferred)| *deferred)
            .map(|(candidate, _, _)| candidate.thread.id.clone())
            .collect();
        let lookups: Vec<Arc<Candidate>> = first
            .into_iter()
            .filter(|(candidate, open, _)| {
                *open
                    && rules::needs_pull_request_lookup(&candidate.facts)
                    && (candidate.thread.branch.is_some() || reference(candidate).is_some())
            })
            .map(|(candidate, _, _)| candidate)
            .collect();

        let mut roots: HashMap<ProjectId, String> = HashMap::new();
        if let Some(projects) = &self.ports.projects {
            let wanted: HashSet<&ProjectId> = lookups
                .iter()
                .flat_map(|candidate| {
                    let linked = reference(candidate).map(|linked| &linked.project_id);
                    [Some(&candidate.thread.project_id), linked]
                })
                .flatten()
                .collect();
            for project in wanted {
                if let Some(root) = projects.workspace_root(project).await? {
                    roots.insert(project.clone(), root);
                }
            }
        }
        let mut cwds: HashMap<ThreadId, String> = HashMap::new();
        for candidate in &lookups {
            let thread = &candidate.thread;
            let Some(root) = roots.get(&thread.project_id) else {
                continue;
            };
            if thread.branch.is_none() {
                continue;
            }
            // A worktree folder can outlive its `.git`; one that cannot be
            // read keeps the worktree, so git fails there.
            let cwd = match &thread.worktree_path {
                Some(worktree)
                    if tokio::fs::try_exists(Path::new(worktree.as_str()).join(".git"))
                        .await
                        .unwrap_or(true) =>
                {
                    worktree.as_str().to_owned()
                }
                _ => root.clone(),
            };
            cwds.insert(thread.id.clone(), cwd);
        }
        if merged.is_some()
            && let Some(pull_requests) = &self.ports.pull_requests
        {
            // A cached open branch would put settling off beyond this sweep.
            for cwd in cwds.values().collect::<HashSet<_>>() {
                pull_requests.invalidate_status(cwd).await;
            }
        }

        let mut groups: Vec<Group> = Vec::new();
        let mut by_key: HashMap<String, usize> = HashMap::new();
        for candidate in lookups {
            let key = lookup_key(&candidate, cwds.get(&candidate.thread.id));
            let at = *by_key.entry(key.clone()).or_insert_with(|| {
                groups.push(Group {
                    key,
                    members: Vec::new(),
                });
                groups.len() - 1
            });
            groups[at].members.push(candidate);
        }
        let linked: HashSet<String> = if groups.is_empty() {
            HashSet::new()
        } else {
            let all = self
                .ports
                .store
                .read(candidate::linked_links)
                .await
                .map_err(cause)?;
            links::visible(&all)
                .into_iter()
                .map(links::link_key)
                .collect()
        };
        // A merge, a shell close and a thread's own events read at once; only
        // the scheduled sweeps wait.
        let scheduled = (merged.is_none() && only.is_none()).then(|| {
            let branches: Vec<Branch<'_>> = groups
                .iter()
                .filter(|group| {
                    group.key.starts_with("[\"branch\",")
                        && !group
                            .members
                            .iter()
                            .any(|member| deferred.contains(&member.thread.id))
                })
                .map(|group| Branch {
                    key: &group.key,
                    activity_at: group
                        .members
                        .iter()
                        .map(|member| rules::activity_at(&member.facts))
                        .max()
                        .unwrap_or_default(),
                })
                .collect();
            self.memory().rechecks.select(now, &branches)
        });
        let lookup = Lookup {
            pass: &pass,
            roots: &roots,
            cwds: &cwds,
            linked: &linked,
            deferred: &deferred,
            scheduled: scheduled.as_ref(),
        };
        stream::iter(&groups)
            .for_each_concurrent(CONCURRENCY, |group| lookup.settle_group(group))
            .await;
        if only.is_none() {
            let keys = groups.iter().map(|group| group.key.as_str()).collect();
            self.memory().rechecks.retain(&keys);
        }
        Ok(())
    }

    /// `latestRunQuiet`: a scheduled run that completed with nothing to read.
    async fn is_quiet(&self, candidate: &Candidate) -> bool {
        match candidate.quiet {
            QuietRun::No => false,
            QuietRun::Yes => true,
            // Which of its tools were replies the shell knows.
            QuietRun::ByItsTools => {
                let Some(shells) = &self.ports.shells else {
                    return false;
                };
                let ids = std::slice::from_ref(&candidate.thread.id);
                shells.thread_shells(ids).await.is_ok_and(|shells| {
                    shells.iter().any(|shell| {
                        shell.latest_run_quiet == Some(Some(true))
                            && shell.latest_run_id == candidate.facts.latest_run_id
                    })
                })
            }
        }
    }
}

fn lookup_key(candidate: &Candidate, cwd: Option<&String>) -> String {
    let branch = candidate
        .thread
        .branch
        .as_ref()
        .map(|branch| branch.as_str());
    let key = if let Some(linked) = reference(candidate) {
        let kind = if candidate.facts.linked_pull_request.is_some() {
            "linked"
        } else {
            "branch-reference"
        };
        serde_json::json!([
            kind,
            linked.project_id,
            linked.repository,
            linked.number,
            cwd,
            branch
        ])
    } else if branch.is_none() {
        serde_json::json!(["none", candidate.thread.id])
    } else if let Some(cwd) = cwd {
        serde_json::json!(["branch", cwd, branch])
    } else {
        serde_json::json!(["missing-project", candidate.thread.id])
    };
    key.to_string()
}

impl Pass<'_> {
    async fn terminal_busy(&self, thread: &ThreadId) -> bool {
        match &self.sweeper.ports.terminals {
            Some(terminals) => terminals.has_active_subprocess(thread).await,
            None => false,
        }
    }

    async fn dispatch(&self, candidate: &Candidate, settled_at: Option<i64>) {
        let ports = &self.sweeper.ports;
        let thread = &candidate.thread;
        let command_id = CommandId::try_from(format!(
            "server:auto-settle:{}:{}",
            thread.id,
            ports.env.uuids.v4()
        ));
        let Ok(command_id) = command_id else {
            return;
        };
        let command = ClientCommand::ThreadAutoSettle(OrchestrationV2CommandThreadAutoSettle {
            r#type: Default::default(),
            command_id,
            thread_id: thread.id.clone(),
            snapshot_at: thread.updated_at,
            settled_at: settled_at.map(Timestamp::from_epoch_millis),
        });
        let dispatched = ports
            .dispatcher
            .dispatch(Command::from(command), DispatchOptions::default())
            .await;
        if let Err(error) = dispatched {
            // The reason of a refusal is its source.
            let why = std::error::Error::source(&error).map(ToString::to_string);
            tracing::warn!(thread = %thread.id, %error, why, "automatic thread settlement skipped");
        }
    }

    /// Settles the thread if it is quiet with this answer about its pull
    /// request. Returns whether it is still open for want of an answer.
    async fn settle(&self, candidate: &Candidate, pull_request: Option<&Outcome>) -> bool {
        if self.immediate.contains(&candidate.thread.id) {
            // The statement returns a subagent once its parent is done, or once
            // its own run ended and the parent holds its result.
            if !rules::is_snoozed(&candidate.facts, self.now)
                && !self.terminal_busy(&candidate.thread.id).await
            {
                self.dispatch(candidate, None).await;
            }
            return false;
        }
        // The command does not check settings again, so read them per decision.
        let settings = self.sweeper.ports.settings.current();
        let policy = rules::policy(&settings, &candidate.thread.project_id);
        let now = self.sweeper.ports.env.clock.now_millis();
        let Some(settled_at) = rules::settlement_at(&candidate.facts, pull_request, now, policy)
        else {
            return true;
        };
        // A terminal still running a program keeps its thread open.
        if !self.terminal_busy(&candidate.thread.id).await {
            self.dispatch(candidate, Some(settled_at)).await;
        }
        false
    }

    /// Whether the thread still needs a look, and whether that is only to see
    /// if an open pull request keeps it.
    async fn first_look(
        &self,
        candidate: &Candidate,
        settings: &talia_model::ServerSettings,
    ) -> (bool, bool) {
        if self.immediate.contains(&candidate.thread.id) {
            return (self.settle(candidate, None).await, false);
        }
        let policy = rules::policy(settings, &candidate.thread.project_id);
        if rules::settlement_at(&candidate.facts, None, self.now, policy).is_none() {
            return (true, false);
        }
        if policy.keep_pull_requests
            && candidate.thread.branch.is_some()
            && links::visible(&candidate.facts.pull_requests).is_empty()
        {
            return (true, true);
        }
        (self.settle(candidate, None).await, false)
    }
}

/// The reads about pull requests of one sweep.
struct Lookup<'a> {
    pass: &'a Pass<'a>,
    roots: &'a HashMap<ProjectId, String>,
    cwds: &'a HashMap<ThreadId, String>,
    /// The pull requests some thread links, archived threads included.
    linked: &'a HashSet<String>,
    deferred: &'a HashSet<ThreadId>,
    /// The branches a scheduled sweep reads; `None` reads every one.
    scheduled: Option<&'a HashSet<String>>,
}

impl Lookup<'_> {
    async fn settle_group(&self, group: &Group) {
        let found = match &self.pass.sweeper.ports.pull_requests {
            None => Ok(Found::Unknown),
            Some(pull_requests) => self.pull_request_for(group, pull_requests.as_ref()).await,
        };
        let found = found.unwrap_or_else(|error| {
            let threads: Vec<&str> = group
                .members
                .iter()
                .map(|member| member.thread.id.as_str())
                .collect();
            tracing::warn!(?threads, %error, "automatic thread settlement skipped");
            Found::Unknown
        });
        for member in &group.members {
            let deferred = self.deferred.contains(&member.thread.id);
            let pull_request = match &found {
                // Only the threads that waited for the answer settle without it.
                Found::Unknown if !deferred => continue,
                Found::Some(outcome) if !(deferred && outcome.state != PullRequestState::Open) => {
                    Some(outcome)
                }
                Found::Unknown | Found::None | Found::Some(_) => None,
            };
            self.pass.settle(member, pull_request).await;
        }
    }

    /// Another thread's pull request does not finish this one.
    fn owned_elsewhere(&self, found: Option<&CheckoutPullRequest>) -> bool {
        found
            .filter(|found| found.state != PullRequestOutcome::Open)
            .and_then(branch_key)
            .is_some_and(|key| self.linked.contains(&key))
    }

    fn would_settle(&self, group: &Group, outcome: &Outcome) -> bool {
        let ports = &self.pass.sweeper.ports;
        let settings = ports.settings.current();
        let now = ports.env.clock.now_millis();
        group.members.iter().any(|member| {
            let policy = rules::policy(&settings, &member.thread.project_id);
            rules::settlement_at(&member.facts, Some(outcome), now, policy).is_some()
        })
    }

    fn answer(&self, found: Option<CheckoutPullRequest>) -> Found {
        if self.owned_elsewhere(found.as_ref()) {
            return Found::Unknown;
        }
        found.map_or(Found::None, |found| Found::Some(from_branch(found)))
    }

    /// Whether a command of one of the threads closed a pull request since the
    /// last read.
    fn take_shell_closed(&self, group: &Group) -> bool {
        let mut memory = self.pass.sweeper.memory();
        let mut closed = false;
        for member in &group.members {
            closed |= memory.shell_closed.remove(&member.thread.id);
        }
        closed
    }

    async fn pull_request_for(
        &self,
        group: &Group,
        pull_requests: &dyn SettlementPullRequests,
    ) -> Result<Found, Cause> {
        let Some(candidate) = group.members.first() else {
            return Ok(Found::Unknown);
        };
        let thread = &candidate.thread;
        if candidate.facts.linked_pull_request.is_none()
            && let Some(linked) = &candidate.facts.branch_pull_request
            && self.linked.contains(&links::linked_key(linked))
        {
            return Ok(Found::Unknown);
        }
        if let Some(linked) = reference(candidate) {
            return self.linked_outcome(group, linked, pull_requests).await;
        }
        let Some(branch) = &thread.branch else {
            return Ok(Found::None);
        };
        let Some(cwd) = self.cwds.get(&thread.id) else {
            return Err(cause("thread project not found"));
        };
        let refresh = self.take_shell_closed(group);
        let has_deferred = group
            .members
            .iter()
            .any(|member| self.deferred.contains(&member.thread.id));
        if let Some(scheduled) = self.scheduled
            && !refresh
            && !has_deferred
            && !scheduled.contains(&group.key)
        {
            return Ok(Found::Unknown);
        }
        // What git remembers is enough to rule a thread out; only an answer
        // that would settle it is confirmed against fresh git state.
        let remembered = pull_requests
            .branch_pull_request(
                cwd,
                branch.as_str(),
                BranchLookup {
                    refresh,
                    confirm_terminal: false,
                    ..BranchLookup::default()
                },
            )
            .await?;
        self.pass
            .sweeper
            .memory()
            .rechecks
            .record(&group.key, self.pass.now, remembered.is_some());
        let Some(found) = &remembered else {
            return Ok(Found::None);
        };
        if refresh || found.state == PullRequestOutcome::Open {
            return Ok(self.answer(remembered));
        }
        // A deferred thread confirms first: a reused branch can have a new one.
        if !has_deferred
            && (self.owned_elsewhere(Some(found))
                || !self.would_settle(group, &from_branch(found.clone())))
        {
            return Ok(Found::Unknown);
        }
        let fresh = pull_requests
            .branch_pull_request(
                cwd,
                branch.as_str(),
                BranchLookup {
                    fresh_git_state: true,
                    ..BranchLookup::default()
                },
            )
            .await?;
        Ok(self.answer(fresh))
    }

    /// The answer for threads that name their pull request.
    async fn linked_outcome(
        &self,
        group: &Group,
        linked: &ThreadLinkedPullRequest,
        pull_requests: &dyn SettlementPullRequests,
    ) -> Result<Found, Cause> {
        let thread = &group.members[0].thread;
        let merged = self.pass.merged.filter(|merged| {
            linked.project_id == merged.project_id
                && linked.repository.to_lowercase() == merged.repository.to_lowercase()
                && linked.number == merged.number
        });
        if merged.is_none() && !self.roots.contains_key(&linked.project_id) {
            return Err(cause("linked pull request project not found"));
        }
        let read_key: ReadKey = (
            linked.project_id.clone(),
            linked.repository.to_lowercase(),
            linked.number,
        );
        let shell_closed = self.take_shell_closed(group);
        {
            let mut memory = self.pass.sweeper.memory();
            if shell_closed {
                memory.quiet_read_at.remove(&read_key);
            } else if merged.is_none() && memory.quiet_read_at.contains_key(&read_key) {
                return Ok(Found::Some(Outcome {
                    state: PullRequestState::Open,
                    closed_at: None,
                    merged_at: None,
                }));
            }
        }
        let outcome = match merged {
            Some(merged) => Outcome {
                state: PullRequestState::Merged,
                closed_at: None,
                merged_at: Some(merged.merged_at.clone()),
            },
            None => {
                let reference = PullRequestReference {
                    project_id: linked.project_id.clone(),
                    repository: linked.repository.to_string(),
                    number: linked.number,
                };
                let summary = pull_requests.summary(&reference, shell_closed).await?;
                let quiet = summary.state == PullRequestOutcome::Open
                    && links::parse_ms(&summary.updated_at)
                        .is_some_and(|updated| self.pass.now - updated >= QUIET_AFTER_MS);
                if quiet {
                    let mut memory = self.pass.sweeper.memory();
                    let paused = memory
                        .quiet_paused_at
                        .is_some_and(|paused| self.pass.now - paused < QUIET_INTERVAL_MS);
                    if !paused {
                        memory.quiet_read_at.insert(read_key, self.pass.now);
                    }
                }
                Outcome {
                    state: outcome_of(summary.state),
                    closed_at: summary.closed_at,
                    merged_at: summary.merged_at,
                }
            }
        };
        let cwd = self.cwds.get(&thread.id);
        if outcome.state != PullRequestState::Open
            && let Some(branch) = &thread.branch
            && let Some(cwd) = cwd
        {
            if !self.would_settle(group, &outcome) {
                return Ok(Found::Unknown);
            }
            // The branch may have a new open pull request since.
            let lookup = BranchLookup {
                refresh: true,
                ..BranchLookup::default()
            };
            let current = pull_requests
                .branch_pull_request(cwd, branch.as_str(), lookup)
                .await?;
            if let Some(current) = current
                && current.state == PullRequestOutcome::Open
                && let Some(root) = self.roots.get(&thread.project_id)
            {
                let Some(repository) = pull_requests.repository_key(root).await else {
                    return Ok(Found::Unknown);
                };
                if current
                    .repository_key
                    .as_deref()
                    .is_some_and(|key| key.eq_ignore_ascii_case(&repository))
                {
                    return Ok(Found::Some(from_branch(current)));
                }
            }
        }
        Ok(Found::Some(outcome))
    }
}
