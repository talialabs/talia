//! The pull request of the branch a checkout is on, as its status shows it
//! (`lookupStatusPr` and `findLatestPrForHeadContext`, `GitManager.ts`).

mod azure;
mod bitbucket;
mod checkout;
mod creation;
pub(crate) mod gitcafe;
mod head;
mod ids;
mod origin;
mod repo;
mod tanstack;
mod words;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use indexmap::IndexMap;
use serde_json::{Map, Value};
use talia_git::GitDriver;
use talia_kernel::{
    BranchHead, BranchPullRequest, BranchPullRequests, Cause, CheckoutPullRequest,
    PullRequestOutcome, cause,
};
use talia_prims::DateTimeUtc;

use self::head::{Forge, HeadContext, Query, forge_of};
use self::ids::RepositoryIds;
use self::repo::Repo;
use crate::azure::Az;
use crate::bitbucket::Bitbucket;
use crate::forgejo::ForgejoCli;
use crate::github::{GitHub, GitHubError, HeadPullRequest, HostSettings, State, Wanted};
use crate::gitlab::Glab;
use crate::hosted::Api;
use crate::origin::OriginHost;
use crate::sync::Notices;

/// An open pull request is read again after this.
const OPEN_TTL: i64 = 60_000;
/// Anything else after this.
const SETTLED_TTL: i64 = 5 * 60_000;
const FAILURE_BASE_TTL: i64 = 20_000;
const FAILURE_MAX_TTL: i64 = 15 * 60_000;
const CAPACITY: usize = 2_048;
/// A whole page, to tell forks that reuse a branch name apart.
const PAGE: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    cwd: String,
    branch: String,
    upstream_ref: Option<String>,
    default_branch: Option<String>,
    /// Counts the changes made to the folder.
    epoch: u64,
}

#[derive(Clone, Debug)]
struct Found {
    latest: Option<HeadPullRequest>,
    context: HeadContext,
}

#[derive(Debug)]
struct Cached {
    /// `Err` for a lookup that failed, with why if upstream has words for it.
    found: Result<Found, Option<String>>,
    expires: i64,
}

/// A listing that failed, and why in upstream's words.
struct Unlisted {
    error: Box<GitHubError>,
    said: Option<String>,
}

/// Held while it is read, so that one reads for all who ask.
type Slot = Arc<tokio::sync::Mutex<Option<Cached>>>;

/// The `pr` of a status and the head it was read at; `failed` when they are
/// what was seen last because the forge did not answer.
struct Status {
    pr: Option<Value>,
    head_sha: Option<String>,
    failed: bool,
    failure: Option<String>,
}

/// The last answer for a branch, to show while it cannot be read.
#[derive(Clone, Debug)]
struct LastKnown {
    pr: Option<Value>,
    head_sha: Option<String>,
    upstream_ref: Option<String>,
    head_branch: String,
    remote_name: Option<String>,
    head_remote_key: Option<String>,
}

#[derive(Default)]
struct Memory {
    slots: IndexMap<Key, Slot>,
    failures: IndexMap<Key, u32>,
    epochs: HashMap<String, u64>,
    last_known: IndexMap<(String, String), LastKnown>,
    /// Counts the changes of the account choices.
    accounts: u64,
}

/// Reads and remembers the pull request of each branch a status is shown for.
pub struct BranchLookup {
    git: GitDriver,
    github: GitHub,
    glab: Glab,
    gt: ForgejoCli,
    bitbucket: Option<Bitbucket>,
    az: Option<Az>,
    /// TanStack Source's API.
    hosted: Option<Arc<Api>>,
    origin: Option<OriginHost>,
    ids: RepositoryIds,
    environment: HashMap<String, String>,
    memory: Mutex<Memory>,
    notices: Arc<Notices>,
}

fn keep_within<K: std::hash::Hash + Eq, V>(map: &mut IndexMap<K, V>, key: &K) {
    if !map.contains_key(key) && map.len() >= CAPACITY {
        map.shift_remove_index(0);
    }
}

/// `toStatusPr`.
fn status_of(found: &HeadPullRequest) -> Value {
    let mut pr = Map::new();
    pr.insert("number".into(), found.number.into());
    pr.insert("title".into(), found.title.clone().into());
    pr.insert("url".into(), found.url.clone().into());
    pr.insert("baseRef".into(), found.base_ref.clone().into());
    pr.insert("headRef".into(), found.head_ref.clone().into());
    pr.insert("state".into(), found.state.text().into());
    if found.is_draft {
        pr.insert("isDraft".into(), true.into());
    }
    let updated = found
        .updated_at
        .and_then(DateTimeUtc::from_millis)
        .map(DateTimeUtc::format_iso);
    pr.insert("updatedAt".into(), updated.map_or(Value::Null, Value::from));
    Value::Object(pr)
}

/// The newest first; those of no date last.
fn newest_first(a: &HeadPullRequest, b: &HeadPullRequest) -> std::cmp::Ordering {
    b.updated_at.cmp(&a.updated_at)
}

impl BranchLookup {
    pub fn new(git: GitDriver, github: GitHub, environment: HashMap<String, String>) -> Self {
        let clock = Arc::clone(github.clock());
        Self {
            gt: ForgejoCli::new(environment.clone(), Arc::clone(&clock)),
            glab: Glab::new(environment.clone(), git.clone(), clock),
            git,
            bitbucket: None,
            az: None,
            hosted: None,
            origin: None,
            ids: RepositoryIds::new(github.clone()),
            github,
            environment,
            memory: Mutex::default(),
            notices: Arc::default(),
        }
    }

    /// Reads Bitbucket too, with the settings' token or `environment`'s.
    #[must_use]
    pub fn with_bitbucket(
        mut self,
        environment: HashMap<String, String>,
        settings: Arc<dyn HostSettings>,
    ) -> Self {
        let clock = Arc::clone(self.github.clock());
        self.bitbucket = Some(Bitbucket::new(environment, settings, clock));
        self
    }

    /// Reads Azure DevOps too, over an `az` run with `environment`.
    #[must_use]
    pub fn with_azure(mut self, environment: HashMap<String, String>) -> Self {
        let clock = Arc::clone(self.github.clock());
        self.az = Some(Az::new(environment, self.git.clone(), clock));
        self
    }

    /// Reads TanStack Source too.
    #[must_use]
    pub fn with_hosted(mut self, api: Arc<Api>) -> Self {
        self.hosted = Some(api);
        self
    }

    /// Reads Cursor Origin too.
    #[must_use]
    pub fn with_origin(mut self, host: OriginHost) -> Self {
        self.origin = Some(host);
        self
    }

    /// Tells the sync of linked pull requests of new states.
    #[must_use]
    pub(crate) fn with_notices(mut self, notices: Arc<Notices>) -> Self {
        self.notices = notices;
        self
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> i64 {
        self.github.clock().now_millis()
    }

    /// Drops every answer, which a change of the account choices makes the
    /// previous account's.
    pub fn forget_accounts(&self) {
        let mut memory = self.memory();
        memory.slots.clear();
        memory.failures.clear();
        memory.last_known.clear();
        memory.accounts += 1;
    }

    /// The forge requests about the folder go to: of the branch's remote if it
    /// is a known one other than the folder's.
    async fn forge(&self, cwd: &str, repo: &Repo<'_>, remote_name: Option<&str>) -> Option<Forge> {
        let remotes = self
            .git
            .list_remotes(std::path::Path::new(cwd))
            .await
            .ok()?;
        let known: Vec<(String, Forge)> = remotes
            .iter()
            .filter_map(|remote| Some((remote.name.clone(), forge_of(&remote.url)?)))
            .collect();
        let folder = known
            .iter()
            .find(|(name, _)| name == "origin")
            .or_else(|| known.iter().find(|(_, forge)| forge.kind != "unknown"))
            .or_else(|| known.first())
            .map(|(_, forge)| forge.clone());
        let of_branch = match remote_name {
            Some(name) => repo.remote_url(name).await.as_deref().and_then(forge_of),
            None => None,
        };
        match of_branch {
            Some(branch)
                if branch.kind != "unknown"
                    && Some(&branch.kind) != folder.as_ref().map(|f| &f.kind) =>
            {
                Some(branch)
            }
            _ => folder,
        }
    }

    /// The listing of one head selector.
    async fn list(
        &self,
        repo: &Repo<'_>,
        forge: &Forge,
        selector: &str,
        wanted: Wanted,
    ) -> Result<Vec<HeadPullRequest>, Unlisted> {
        if forge.kind == "gitlab" {
            let cwd = repo.folder().to_string_lossy();
            let listed = self.glab.merge_requests(&cwd, selector, wanted, PAGE);
            return listed.await.map_err(|error| Unlisted {
                said: Some(words::gitlab(error)),
                error: Box::new(GitHubError::Request {
                    host: "gitlab".to_owned(),
                    operation: "listMergeRequests".to_owned(),
                    cause: error.to_string(),
                }),
            });
        }
        if forge.kind == "bitbucket" {
            let listed = self.bitbucket_list(repo, selector, wanted, PAGE);
            return listed.await.map_err(|error| Unlisted {
                said: None,
                error: Box::new(GitHubError::Request {
                    host: "bitbucket".to_owned(),
                    operation: "listPullRequests".to_owned(),
                    cause: error.to_string(),
                }),
            });
        }
        if forge.kind == "tanstack-source" {
            let listed = self.tanstack_list(repo, selector, wanted, PAGE);
            return listed.await.map_err(|error| Unlisted {
                said: None,
                error: Box::new(GitHubError::Request {
                    host: "tanstack-source".to_owned(),
                    operation: "listPullRequests".to_owned(),
                    cause: error.detail,
                }),
            });
        }
        if forge.kind == gitcafe::KIND {
            let listed = self.cafe_list(&forge.remote_url, selector, wanted, PAGE);
            return listed.await.map_err(|error| Unlisted {
                said: None,
                error: Box::new(GitHubError::Request {
                    host: gitcafe::KIND.to_owned(),
                    operation: "listPullRequests".to_owned(),
                    cause: error.detail,
                }),
            });
        }
        if forge.kind == "azure-devops" {
            let listed = self.azure_list(repo, forge, selector, wanted, PAGE);
            return listed.await.map_err(|error| Unlisted {
                said: None,
                error: Box::new(GitHubError::Request {
                    host: "azure-devops".to_owned(),
                    operation: "listPullRequests".to_owned(),
                    cause: error.to_string(),
                }),
            });
        }
        if forge.kind == "cursor-origin" {
            let listed = self.origin_list(repo, forge, selector, wanted, PAGE);
            return listed.await.map_err(|error| Unlisted {
                said: None,
                error: Box::new(GitHubError::Request {
                    host: "cursor-origin".to_owned(),
                    operation: "listPullRequests".to_owned(),
                    cause: error.to_string(),
                }),
            });
        }
        if forge.kind == "forgejo" {
            let cwd = repo.folder().to_string_lossy();
            let open_only = matches!(wanted, Wanted::Open);
            let listed =
                self.gt
                    .pull_requests(&cwd, &forge.remote_url, selector, open_only, PAGE as usize);
            return listed.await.map_err(|error| Unlisted {
                said: None,
                error: Box::new(GitHubError::Request {
                    host: "forgejo".to_owned(),
                    operation: "listPullRequests".to_owned(),
                    cause: error.to_string(),
                }),
            });
        }
        let Some(repository) = head::listing_repository(repo, forge).await else {
            let error = GitHubError::NotFound {
                host: "github.com".to_owned(),
                operation: "listPullRequestsByHead".to_owned(),
                errors: Vec::new(),
                credential: None,
                account: None,
                repository_visible: false,
            };
            let error = Box::new(error);
            return Err(Unlisted { error, said: None });
        };
        let listed = self
            .github
            .pull_requests_by_head(&repository, selector, wanted, PAGE, false);
        listed.await.map_err(|error| Unlisted {
            said: Some(words::github(&error, &repository)),
            error: Box::new(error),
        })
    }

    /// The first open one of the branch.
    async fn find_open(
        &self,
        repo: &Repo<'_>,
        forge: &Forge,
        context: &HeadContext,
        owner_selector: Option<String>,
    ) -> Result<Option<HeadPullRequest>, Unlisted> {
        for selector in selectors(context, owner_selector) {
            let listed = self.list(repo, forge, &selector, Wanted::Open).await?;
            if let Some(mut found) = listed.into_iter().find(|pr| head::matches(pr, context)) {
                found.state = State::Open;
                found.updated_at = None;
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// The branch's open pull request, else its newest one.
    async fn latest(
        &self,
        repo: &Repo<'_>,
        forge: &Forge,
        context: &HeadContext,
        default_branch: Option<&str>,
    ) -> Result<Option<HeadPullRequest>, Unlisted> {
        let owned = |branch: &str| {
            context
                .head_owner
                .as_ref()
                .map(|owner| format!("{owner}:{branch}"))
        };
        // A default branch collides with most forks, so GitHub filters those by
        // owner.
        let of_default = default_branch
            .filter(|default| *default == context.head_branch)
            .and_then(owned);
        let mut found: Vec<HeadPullRequest> = Vec::new();
        let mut page_was_full = false;
        for selector in selectors(context, of_default) {
            let listed = self.list(repo, forge, &selector, Wanted::All).await?;
            page_was_full |= listed.len() >= PAGE as usize;
            for pr in listed.into_iter().filter(|pr| head::matches(pr, context)) {
                match found.iter_mut().find(|known| known.number == pr.number) {
                    Some(known) => *known = pr,
                    None => found.push(pr),
                }
            }
        }
        found.sort_by(newest_first);
        if let Some(open) = found.iter().find(|pr| pr.state == State::Open) {
            return Ok(Some(open.clone()));
        }
        // Forks reusing the name can fill the page before the branch's own.
        if page_was_full {
            let selector = owned(&context.head_branch);
            if let Some(open) = self.find_open(repo, forge, context, selector).await? {
                return Ok(Some(open));
            }
        }
        Ok(found.into_iter().next())
    }

    async fn read(&self, repo: &Repo<'_>, key: &Key) -> Result<Found, Unlisted> {
        let query = Query {
            branch: &key.branch,
            upstream_ref: key.upstream_ref.as_deref(),
            default_branch: key.default_branch.as_deref(),
            remote_name: None,
        };
        let (context, ask) = head::lookup_head(repo, query).await;
        let none = |context| Found {
            latest: None,
            context,
        };
        if !ask {
            return Ok(none(context));
        }
        let unpublished = key.upstream_ref.is_none() || context.remote_name.is_none();
        if unpublished && head::is_unpublished(repo, &context).await {
            return Ok(none(context));
        }
        let forge = self
            .forge(&key.cwd, repo, context.remote_name.as_deref())
            .await;
        // Other forges have no login here, so they have nothing to say.
        let spoken = [
            "github",
            "gitlab",
            "forgejo",
            "bitbucket",
            "azure-devops",
            "cursor-origin",
        ];
        let hosted = |kind: &str| {
            self.hosted.is_some() && (kind == "tanstack-source" || kind == gitcafe::KIND)
        };
        let Some(forge) =
            forge.filter(|forge| spoken.contains(&forge.kind.as_str()) || hosted(&forge.kind))
        else {
            return Ok(none(context));
        };
        let latest = self
            .latest(repo, &forge, &context, key.default_branch.as_deref())
            .await?;
        Ok(Found { latest, context })
    }

    /// The cached lookup of `key`, read if it is old.
    async fn cached(
        &self,
        repo: &Repo<'_>,
        key: &Key,
        refresh_missing: bool,
    ) -> Result<Found, Option<String>> {
        let slot = {
            let mut memory = self.memory();
            keep_within(&mut memory.slots, key);
            Arc::clone(memory.slots.entry(key.clone()).or_default())
        };
        let mut slot = slot.lock().await;
        if let Some(cached) = slot.as_ref()
            && cached.expires > self.now()
        {
            // A read that failed is tried again too.
            let missing = cached
                .found
                .as_ref()
                .ok()
                .is_none_or(|f| f.latest.is_none());
            if !(refresh_missing && missing) {
                return cached.found.clone();
            }
        }
        let found = self.read(repo, key).await;
        let ttl = match &found {
            Ok(found) => {
                self.memory().failures.shift_remove(key);
                if let Some(latest) = &found.latest {
                    self.notices.lookup(latest);
                }
                match found.latest.as_ref().map(|pr| pr.state) {
                    Some(State::Open) => OPEN_TTL,
                    _ => SETTLED_TTL,
                }
            }
            Err(Unlisted { error, .. }) => {
                tracing::warn!(branch = %key.branch, %error, "pull request lookup failed");
                let mut memory = self.memory();
                keep_within(&mut memory.failures, key);
                let streak = memory.failures.entry(key.clone()).or_default();
                *streak = streak.saturating_add(1);
                let doubled = 1_i64 << (*streak - 1).min(20);
                (FAILURE_BASE_TTL * doubled).min(FAILURE_MAX_TTL)
            }
        };
        let found = found.map_err(|unlisted| unlisted.said);
        *slot = Some(Cached {
            found: found.clone(),
            expires: self.now().saturating_add(ttl),
        });
        found
    }

    /// The `pr` of the status and the head it was read at.
    async fn status(&self, repo: &Repo<'_>, head: BranchHead<'_>, refresh_missing: bool) -> Status {
        let branch_key = (head.cwd.to_owned(), head.branch.to_owned());
        let (accounts, key) = {
            let memory = self.memory();
            let key = Key {
                cwd: head.cwd.to_owned(),
                branch: head.branch.to_owned(),
                upstream_ref: head.upstream_ref.map(str::to_owned),
                default_branch: head.default_branch.map(str::to_owned),
                epoch: memory.epochs.get(head.cwd).copied().unwrap_or_default(),
            };
            (memory.accounts, key)
        };
        let Found { latest, context } = match self.cached(repo, &key, refresh_missing).await {
            Ok(found) => found,
            Err(failure) => {
                let (pr, head_sha) = self.fallback(repo, &branch_key, head).await;
                return Status {
                    pr,
                    head_sha,
                    failed: true,
                    failure,
                };
            }
        };
        // On the default branch a merged or closed match is usually history of
        // a merge the other way, not what the branch is about.
        let shown = latest.filter(|pr| !head.is_default_branch || pr.state == State::Open);
        let pr = shown.as_ref().map(status_of);
        let head_sha = shown.and_then(|pr| pr.head_sha);
        let known = LastKnown {
            pr: pr.clone(),
            head_sha: head_sha.clone(),
            upstream_ref: head.upstream_ref.map(str::to_owned),
            head_branch: context.head_branch,
            remote_name: context.remote_name,
            head_remote_key: context.head_remote_key,
        };
        let mut memory = self.memory();
        // Not what was read while the accounts changed.
        if memory.accounts == accounts {
            keep_within(&mut memory.last_known, &branch_key);
            memory.last_known.insert(branch_key, known);
        }
        Status {
            pr,
            head_sha,
            failed: false,
            failure: None,
        }
    }

    /// The last answer for the branch, if it is still published in the same
    /// place (`resolveLastKnownPr`).
    async fn fallback(
        &self,
        repo: &Repo<'_>,
        branch_key: &(String, String),
        head: BranchHead<'_>,
    ) -> (Option<Value>, Option<String>) {
        let known = self.memory().last_known.get(branch_key).cloned();
        let Some(known) = known.filter(|known| known.pr.is_some()) else {
            return (None, None);
        };
        let query = Query {
            branch: head.branch,
            upstream_ref: head.upstream_ref,
            default_branch: head.default_branch,
            remote_name: None,
        };
        let (current, _) = head::lookup_head(repo, query).await;
        let same = known.head_branch == current.head_branch
            && match (&known.head_remote_key, &current.head_remote_key) {
                (Some(before), Some(now)) => before == now,
                _ => {
                    let both_tracked = known.upstream_ref.is_some() && head.upstream_ref.is_some();
                    match (&known.remote_name, &current.remote_name) {
                        (Some(before), Some(now)) if both_tracked => before == now,
                        _ => true,
                    }
                }
            };
        match same {
            true => (known.pr, known.head_sha),
            false => (None, None),
        }
    }

    /// Whether the checkout's commit is what `pr` merged into the default
    /// branch: squash and rebase merges never make it reachable there.
    async fn shipped(
        &self,
        repo: &Repo<'_>,
        head: BranchHead<'_>,
        pr: Option<&Value>,
        head_sha: Option<&str>,
    ) -> bool {
        let (Some(pr), Some(head_sha)) = (pr, head_sha) else {
            return false;
        };
        if pr.get("state").and_then(Value::as_str) != Some("merged") {
            return false;
        }
        let base = pr
            .get("baseRef")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let default = match head.default_branch {
            Some(default) => Some(default.to_owned()),
            None => repo.default_branch().await,
        };
        let into_default = match default {
            Some(default) => base == default,
            None => base == "main" || base == "master",
        };
        into_default && repo.head_commit().await.as_deref() == Some(head_sha)
    }
}

/// `headBranchProbe`: GitHub matches bare heads, so `owner:branch` is asked only
/// where the branch name alone would not do.
fn selectors(context: &HeadContext, owner_selector: Option<String>) -> Vec<String> {
    match owner_selector {
        Some(selector) => vec![selector],
        None => context
            .head_selectors
            .iter()
            .filter(|selector| !selector.contains(':'))
            .cloned()
            .collect(),
    }
}

/// The host and path of the repository a pull request is in
/// (`pullRequestRepositoryKey`).
fn repository_key_of(url: &str) -> Option<String> {
    let split = url.rsplit_once("/-/merge_requests/");
    let split = split.or_else(|| url.rsplit_once("/pulls/"));
    let split = split.or_else(|| url.rsplit_once("/pull-requests/"));
    let split = split.or_else(|| url.rsplit_once("/pullrequest/"));
    let (repository, number) = split.or_else(|| url.rsplit_once("/pull/"))?;
    number.parse::<u64>().ok()?;
    Some(crate::origin::on_git_host(crate::remote::normalize_url(
        repository,
    )))
}

impl BranchLookup {
    /// The pull request of a branch of a checkout, whichever branch is checked
    /// out (`GitManager.branchPullRequest`). `None` for a branch without one and
    /// for a folder that is no repository.
    ///
    /// Git is read each time, so a closed or merged answer needs no second look.
    pub async fn checkout_pull_request(
        &self,
        cwd: &str,
        branch: &str,
        refresh: bool,
    ) -> Result<Option<CheckoutPullRequest>, Cause> {
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        let remotes = repo.remotes().await;
        if remotes.is_empty() {
            return Ok(None);
        }
        let upstream_ref = self.published_ref(&repo, &remotes, branch).await?;
        let default_branch = repo.default_branch().await;
        let key = Key {
            cwd: cwd.to_owned(),
            branch: branch.to_owned(),
            upstream_ref,
            default_branch: default_branch.clone(),
            epoch: self.memory().epochs.get(cwd).copied().unwrap_or_default(),
        };
        if refresh {
            self.memory().slots.shift_remove(&key);
        }
        let Ok(found) = self.cached(&repo, &key, false).await else {
            return Err(cause(format!(
                "The pull request of {branch} could not be read."
            )));
        };
        let Some(latest) = found.latest else {
            return Ok(None);
        };
        let on_default = match &default_branch {
            Some(default) => branch == default,
            None => branch == "main" || branch == "master",
        };
        if on_default && latest.state != State::Open {
            return Ok(None);
        }
        let (Ok(number), url) = (u64::try_from(latest.number), latest.url) else {
            return Ok(None);
        };
        Ok(Some(CheckoutPullRequest {
            state: match latest.state {
                State::Open => PullRequestOutcome::Open,
                State::Closed => PullRequestOutcome::Closed,
                State::Merged => PullRequestOutcome::Merged,
            },
            number,
            repository_key: repository_key_of(&url),
            url,
            closed_at: latest.closed_at,
            merged_at: latest.merged_at,
        }))
    }

    /// Where the branch was published, as `remote/branch`: its saved upstream,
    /// or for a branch that is gone the one remote that still has it.
    async fn published_ref(
        &self,
        repo: &Repo<'_>,
        remotes: &[String],
        branch: &str,
    ) -> Result<Option<String>, Cause> {
        let expected = format!("refs/heads/{branch}");
        let listed = repo
            .output([
                "for-each-ref",
                "--format=%(refname)%00%(upstream:short)%00%(upstream:remotename)%00%(upstream:remoteref)",
                expected.as_str(),
            ])
            .await
            .ok_or_else(|| cause(format!("Git could not read the branch {branch}.")))?;
        let saved = listed
            .lines()
            .map(|line| line.split('\0').collect::<Vec<_>>())
            .find(|fields| fields.first() == Some(&expected.as_str()));
        let field = |at: usize| {
            saved
                .as_ref()
                .and_then(|f| f.get(at).copied())
                .unwrap_or("")
        };
        if !field(1).is_empty() {
            let (remote, full) = (field(2), field(3));
            if remote.is_empty() || full.is_empty() {
                return Err(cause(format!("Saved upstream for {branch} is incomplete.")));
            }
            // `.` is an upstream in this repository.
            let full = full.strip_prefix("refs/heads/").unwrap_or(full);
            return Ok((remote != ".").then(|| format!("{remote}/{full}")));
        }
        if saved.is_some() {
            return Ok(None);
        }
        let tracked = repo
            .output(["for-each-ref", "--format=%(refname)", "refs/remotes"])
            .await
            .unwrap_or_default();
        let holding: Vec<&String> = remotes
            .iter()
            .filter(|remote| {
                let wanted = format!("refs/remotes/{remote}/{branch}");
                tracked.lines().any(|line| line.trim_ascii() == wanted)
            })
            .collect();
        match holding.as_slice() {
            [] => Ok(None),
            [remote] => Ok(Some(format!("{remote}/{branch}"))),
            _ => Err(cause(format!(
                "Multiple remotes track {branch}. Its pull request is ambiguous."
            ))),
        }
    }
}

#[async_trait]
impl BranchPullRequests for BranchLookup {
    async fn branch_pull_request(
        &self,
        head: BranchHead<'_>,
        refresh_missing: bool,
    ) -> BranchPullRequest {
        let repo = Repo::new(&self.git, head.cwd, &self.environment, &self.ids);
        let Status {
            pr,
            head_sha,
            failed,
            failure,
        } = self.status(&repo, head, refresh_missing).await;
        let shipped = self
            .shipped(&repo, head, pr.as_ref(), head_sha.as_deref())
            .await;
        BranchPullRequest {
            pr,
            shipped,
            head_sha,
            failed,
            failure,
        }
    }

    fn forget(&self, cwd: &str) {
        *self.memory().epochs.entry(cwd.to_owned()).or_default() += 1;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_repository_of_a_request_is_read_off_its_url() {
        for url in [
            "https://GitLab.com/group/app/-/merge_requests/4",
            "https://gitlab.com/group/app/pull/4",
            "https://gitlab.com/group/app/pulls/4",
            "https://gitlab.com/group/app/pull-requests/4",
        ] {
            let key = super::repository_key_of(url);
            assert_eq!(key.as_deref(), Some("gitlab.com/group/app"), "{url}");
        }
        let key = super::repository_key_of("https://cursor.com/codebase/Acme/web/pull/4");
        assert_eq!(key.as_deref(), Some("origin.cursor.com/acme/web"));
    }
}
