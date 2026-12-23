//! `pullRequests.summary` and `pullRequests.invalidate`
//! (`PullRequestService.ts`): one pull request as the thread header and the
//! sync of linked ones read it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts_rpc::PullRequestRef;
use talia_git::{GitDriver, Invoke};
use talia_kernel::ProjectFolders;
use talia_prims::{Clock, DateTimeUtc};
use tokio::sync::OnceCell;

use crate::answers::About;
use crate::github::{CredentialError, GitHub, GitHubError};
use crate::kept::Kept;
use crate::list::{Listing, lock};
use crate::readings::Readings;
use crate::repository::{self, Locator};

/// How long an answer stands in for asking again (`PullRequestReadCache`).
const FRESH_FOR: i64 = 60_000;
const HELD: usize = 512;
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Why a pull request could not be read, as far as anyone acts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// No `gh` and no token.
    MissingTool,
    Unauthenticated,
    /// Not before this many milliseconds since the epoch, where GitHub said.
    RateLimited(Option<i64>),
    NotFound,
    /// The project's repository is on no host this server reads.
    Unsupported,
    Failed,
}

#[derive(Debug, Clone)]
pub struct ReadFailure {
    pub reason: Reason,
    pub detail: String,
    /// Upstream's name of the step, for errors that name one.
    pub operation: &'static str,
}

impl ReadFailure {
    fn new(reason: Reason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
            operation: "summary",
        }
    }

    fn unsupported() -> Self {
        Self::new(Reason::Unsupported, "")
    }

    /// Why it failed, for a log line: what was said, else the message upstream's error
    /// of this kind has.
    pub fn why(&self) -> String {
        if !self.detail.is_empty() {
            return self.detail.clone();
        }
        let wire = self.wire();
        match self.reason {
            Reason::Unsupported => {
                "Change requests cannot be browsed for this project's host yet.".to_owned()
            }
            _ => match wire["requirement"].as_str() {
                Some(requirement) => requirement.to_owned(),
                None => format!("Pull request operation {} failed.", self.operation),
            },
        }
    }

    /// What a wire error says of why, as far as it keeps it.
    pub(crate) fn of_wire(error: &Value) -> Self {
        let reason = match (error["_tag"].as_str(), error["reason"].as_str()) {
            (Some("PullRequestUnavailableError"), Some("cli-missing")) => Reason::MissingTool,
            (Some("PullRequestUnavailableError"), Some("cli-unauthenticated")) => {
                Reason::Unauthenticated
            }
            (Some("PullRequestUnavailableError"), _) => Reason::Unsupported,
            (_, Some("not-found")) => Reason::NotFound,
            _ => Reason::Failed,
        };
        Self::new(reason, error["detail"].as_str().unwrap_or_default())
    }

    /// Upstream's `PullRequestError`, as it goes over the wire.
    pub fn wire(&self) -> Value {
        let unavailable = |reason: &str, requirement: Option<&str>| {
            let mut error = json!({ "_tag": "PullRequestUnavailableError", "reason": reason });
            if let Some(requirement) = requirement {
                error["provider"] = json!("github");
                error["requirement"] = json!(requirement);
            }
            error
        };
        match self.reason {
            Reason::MissingTool => unavailable(
                "cli-missing",
                Some(
                    "No GitHub credential on the server. Set GH_TOKEN, or install the GitHub CLI (https://cli.github.com/) and run `gh auth login`.",
                ),
            ),
            Reason::Unauthenticated => unavailable(
                "cli-unauthenticated",
                Some(
                    "GitHub has no working credential for this host. Run `gh auth login`, or check the account and hosts in Settings → Source control & issues.",
                ),
            ),
            Reason::Unsupported => unavailable("provider-unsupported", None),
            _ => {
                let mut error = json!({
                    "_tag": "PullRequestOperationError",
                    "operation": self.operation,
                    "detail": self.detail,
                });
                if self.reason == Reason::NotFound {
                    error["reason"] = json!("not-found");
                }
                error
            }
        }
    }
}

impl From<GitHubError> for ReadFailure {
    fn from(error: GitHubError) -> Self {
        let reason = match &error {
            GitHubError::Credential(credential) => match credential {
                CredentialError::CliMissing { .. } => Reason::MissingTool,
                CredentialError::NotSignedIn { .. }
                | CredentialError::HostDisabled { .. }
                | CredentialError::SecretUnresolved { .. }
                | CredentialError::AppSession { .. } => Reason::Unauthenticated,
                CredentialError::CliFailed { .. } | CredentialError::CliTimeout { .. } => {
                    Reason::Failed
                }
            },
            GitHubError::Authentication { .. } => Reason::Unauthenticated,
            GitHubError::RateLimit { retry_at, .. } => Reason::RateLimited(*retry_at),
            GitHubError::Paused { retry_at, .. } => Reason::RateLimited(Some(*retry_at)),
            GitHubError::NotFound { .. } => Reason::NotFound,
            GitHubError::Request { .. } | GitHubError::Response { .. } => Reason::Failed,
        };
        Self::new(reason, error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    project: String,
    host: Option<String>,
    repository: String,
    number: u64,
}

struct Held {
    value: Value,
    at: i64,
    /// Where it was read and with which login: another one does not see it.
    repository: Locator,
    login: String,
}

type Slot = Arc<tokio::sync::Mutex<Option<Held>>>;

/// The pull requests this server has read, and how it reads them.
pub struct Summaries {
    git: GitDriver,
    github: GitHub,
    projects: Want<dyn ProjectFolders>,
    /// What knows the checkouts of every project, for a reference that names a
    /// host.
    listing: Option<Arc<Listing>>,
    clock: Arc<dyn Clock>,
    held: Mutex<IndexMap<Key, Slot>>,
    /// The repository of each checkout, for the reads of one sweep.
    checkouts: Mutex<HashMap<String, Checkout>>,
    /// What outlives a restart.
    kept: Option<Arc<Kept>>,
    readings: Arc<Readings>,
}

type Checkout = Arc<OnceCell<Option<Locator>>>;

impl Summaries {
    pub fn new(
        git: GitDriver,
        github: GitHub,
        projects: Want<dyn ProjectFolders>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            git,
            github,
            projects,
            listing: None,
            clock,
            held: Mutex::default(),
            checkouts: Mutex::default(),
            kept: None,
            readings: Arc::default(),
        }
    }

    /// Without it only a project's own repository is read.
    #[must_use]
    pub fn with_listing(mut self, listing: Arc<Listing>) -> Self {
        self.listing = Some(listing);
        self
    }

    /// Keeps summaries across a restart.
    #[must_use]
    pub fn with_kept(mut self, kept: Arc<Kept>) -> Self {
        self.kept = Some(kept);
        self
    }

    /// Notes what is read where the diffs look.
    #[must_use]
    pub fn with_readings(mut self, readings: Arc<Readings>) -> Self {
        self.readings = readings;
        self
    }

    /// A sweep of linked pull requests starts: it looks at each checkout once.
    pub(crate) fn sweeping(&self) {
        lock(&self.checkouts).clear();
    }

    /// The pull request. An answer once given is repeated until the sync or a
    /// client reads past it: with `recover` also when the host would fail now.
    pub async fn summary(
        &self,
        reference: &PullRequestRef,
        recover: bool,
    ) -> Result<Value, ReadFailure> {
        self.answer(reference, recover, false).await
    }

    /// The pull request for the sync of linked ones, whose reads share their
    /// requests.
    pub(crate) async fn linked(&self, reference: &PullRequestRef) -> Result<Value, ReadFailure> {
        self.answer(reference, false, true).await
    }

    async fn answer(
        &self,
        reference: &PullRequestRef,
        recover: bool,
        sweep: bool,
    ) -> Result<Value, ReadFailure> {
        let slot = self.slot(reference);
        let mut held = slot.lock().await;
        // An answer of another login is as if there were none.
        let mine = match held.as_ref() {
            Some(held) if held.login == self.read_as(&held.repository).await => Some(held),
            _ => None,
        };
        if let Some(held) = mine {
            let allow_stale = value(&reference.allow_stale) != Some(&false);
            let merged = held.value["state"] == "merged";
            let fresh = self.clock.now_millis().saturating_sub(held.at) < FRESH_FOR;
            if (allow_stale && (recover || merged)) || fresh {
                return Ok(held.value.clone());
            }
        }
        let previous = mine.map(|held| held.value.clone());
        let repository = self.locate(reference, sweep).await?;
        let login = self.read_as(&repository).await;
        let stored = stored_key(reference, &repository, &login);
        let kept = self.kept.as_ref().and_then(|kept| kept.get(&stored));
        let (read, at) = match kept {
            // Read by an earlier run of the server, within the minute.
            Some((value, until)) => (value, until - FRESH_FOR),
            None => {
                let started = self.clock.now_millis();
                let mark = self.kept.as_ref().map(|kept| kept.mark());
                let read = self.read(reference, &repository, sweep).await?;
                if let (Some(kept), Some(mark)) = (&self.kept, mark) {
                    let about = About::new(
                        reference.project_id.as_str(),
                        &repository.host,
                        &repository.name_with_owner(),
                        reference.number,
                    );
                    kept.put(&stored, about, &read, started, mark);
                }
                (read, self.clock.now_millis())
            }
        };
        let about = About::new(
            reference.project_id.as_str(),
            &repository.host,
            &repository.name_with_owner(),
            reference.number,
        );
        self.readings.note(about, &read);
        if supersedes(previous.as_ref(), &read) {
            *held = Some(Held {
                value: read.clone(),
                at,
                repository,
                login,
            });
        }
        Ok(read)
    }

    async fn read_as(&self, repository: &Locator) -> String {
        let name = repository.name_with_owner();
        self.github.credential_scope(&repository.host, &name).await
    }

    /// The next read of this pull request, or of every one, asks the host.
    pub fn invalidate(&self, reference: Option<&PullRequestRef>) {
        let Some(reference) = reference else {
            lock(&self.held).clear();
            if let Some(kept) = &self.kept {
                kept.forget(|_| true);
            }
            return;
        };
        // The pull request, for whichever project it was read.
        let wanted = key(reference);
        lock(&self.held)
            .retain(|key, _| key.repository != wanted.repository || key.number != wanted.number);
        if let Some(kept) = &self.kept {
            kept.forget(|about| {
                about.repository == wanted.repository && about.number == wanted.number
            });
        }
    }

    /// The next read of every pull request of these projects asks the host.
    pub fn invalidate_projects(&self, projects: &[String]) {
        lock(&self.held).retain(|key, _| !projects.contains(&key.project));
        if let Some(kept) = &self.kept {
            kept.forget(|about| projects.contains(&about.project));
        }
    }

    fn slot(&self, reference: &PullRequestRef) -> Slot {
        let mut held = lock(&self.held);
        if held.len() >= HELD {
            held.shift_remove_index(0);
        }
        Arc::clone(held.entry(key(reference)).or_default())
    }

    async fn read(
        &self,
        reference: &PullRequestRef,
        repository: &Locator,
        sweep: bool,
    ) -> Result<Value, ReadFailure> {
        let (github, number) = (&self.github, reference.number);
        let observed = self.clock.now_millis();
        let found = match sweep {
            true => github.batched_summary(repository, number).await?,
            false => {
                let read = github.pull_request_summary(repository, number, false);
                read.await?
            }
        };
        Ok(wire_summary(reference, &found, observed))
    }

    /// The repository to ask, for a reference made from a project
    /// (`requireProject`).
    pub(crate) async fn locate(
        &self,
        reference: &PullRequestRef,
        sweep: bool,
    ) -> Result<Locator, ReadFailure> {
        let Some(projects) = self.projects.get() else {
            return Err(ReadFailure::unsupported());
        };
        let root = projects
            .workspace_root(&reference.project_id)
            .await
            .map_err(|error| ReadFailure::new(Reason::Failed, error.to_string()))?;
        let own = match &root {
            Some(root) if sweep => {
                let checkout = lock(&self.checkouts)
                    .entry(root.clone())
                    .or_default()
                    .clone();
                let read = || self.repository_of(Path::new(root));
                checkout.get_or_init(read).await.clone()
            }
            Some(root) => self.repository_of(Path::new(root)).await,
            None => None,
        };
        let wanted = talia_prims::js::trim(&reference.repository);
        let host = value(&reference.host).map(|host| host.to_lowercase());
        if let Some(own) = &own
            && own.name_with_owner().eq_ignore_ascii_case(wanted)
            && host.as_ref().is_none_or(|host| *host == own.host)
        {
            return Ok(own.clone());
        }
        let Some(host) = host else {
            return Err(match own {
                None => ReadFailure::unsupported(),
                Some(_) => ReadFailure {
                    operation: "resolveRepository",
                    ..ReadFailure::new(
                        Reason::Failed,
                        "The change request does not belong to the selected project.",
                    )
                },
            });
        };
        // Another repository, or a project this machine does not have: the
        // checkouts decide, as for every other call (`Listing::unread`).
        let Some(listing) = &self.listing else {
            return Err(ReadFailure::unsupported());
        };
        let input = json!({
            "projectId": reference.project_id,
            "repository": wanted,
            "host": host,
        });
        let found = listing.unread(&input).await;
        let found = found.map_err(|error| ReadFailure::of_wire(&error))?;
        match found.name.split_once('/') {
            Some((owner, name)) => Ok(Locator {
                host: found.host,
                owner: owner.to_owned(),
                name: name.to_owned(),
            }),
            None => Err(ReadFailure::unsupported()),
        }
    }

    /// The GitHub repository the remotes of a folder name.
    async fn repository_of(&self, root: &Path) -> Option<Locator> {
        let run = async |args: &[&str]| {
            let invoke = Invoke::new("PullRequestService.resolveRepository", root, args)
                .allow_failure()
                .timeout(GIT_TIMEOUT)
                .max_output(1024 * 1024);
            let done = self.git.run(invoke).await.ok()?;
            Some(done.stdout)
        };
        let listing = run(&["remote", "-v"]).await?;
        let resolved = run(&["config", "--get-regexp", r"^remote\..*\.gh-resolved$"])
            .await
            .unwrap_or_default();
        repository::resolve(&listing, &resolved, None, "github.com").1
    }
}

fn key(reference: &PullRequestRef) -> Key {
    Key {
        project: reference.project_id.to_string(),
        host: value(&reference.host).map(|host| host.to_lowercase()),
        repository: reference.repository.to_lowercase(),
        number: reference.number,
    }
}

/// What a summary is kept under: the reference as it was named, and the login.
fn stored_key(reference: &PullRequestRef, repository: &Locator, login: &str) -> String {
    format!(
        "summary {} {} {} {} {login}",
        reference.project_id,
        repository.host,
        talia_prims::js::trim(&reference.repository),
        reference.number,
    )
}

/// Upstream's `PullRequestSummary` (`toSummary`).
fn wire_summary(reference: &PullRequestRef, found: &Value, observed: i64) -> Value {
    let mut summary = json!({
        "provider": "github",
        "projectId": reference.project_id,
        "repository": talia_prims::js::trim(&reference.repository),
    });
    let order = [
        "number",
        "title",
        "url",
        "state",
        "headBranch",
        "baseBranch",
        "closedAt",
        "mergedAt",
        "updatedAt",
        "observedAt",
        "isDraft",
        "author",
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "stack",
    ];
    for name in order {
        if name == "observedAt" {
            summary[name] = json!(observed);
        } else if let Some(field) = found.get(name) {
            summary[name] = field.clone();
        }
    }
    summary
}

/// Whether a reading is at least as new as the held one (`supersedesReading`).
pub(crate) fn supersedes(current: Option<&Value>, next: &Value) -> bool {
    let Some(current) = current else {
        return true;
    };
    if current["state"] == "merged" && next["state"] != "merged" {
        return false;
    }
    let updated = |of: &Value| {
        let text = of["updatedAt"].as_str().unwrap_or_default();
        DateTimeUtc::parse(text).map(DateTimeUtc::millis)
    };
    updated(next) >= updated(current)
}

fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}
