//! Opening an existing pull request as a thread: what it is, and its branch in
//! the project's folder or in a worktree of its own (`resolvePullRequest` and
//! `preparePullRequestThread`, `GitManager.ts`).
//!
//! What is on this machine only is never dropped: a branch of the user's own is
//! moved by a fast-forward, or from a commit that was published, and a checkout
//! with changes is left as it is.
//!
//! Unlike upstream, this server may run beside the one its data was imported
//! from, whose agents it does not see ([`ImportedWork`]). A worktree of that one
//! is neither moved nor set up again, and a folder that both have is switched
//! only when nothing in it is uncommitted.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use talia_app::{RpcError, Want};
use talia_contracts::{GitRefName, NonBlankString, NonNegativeInt};
use talia_contracts_rpc::{
    GitPreparePullRequestThreadInput, GitPreparePullRequestThreadInputMode as Mode,
    GitPullRequestRefInput, VcsListRefsInput, VcsListRefsInputRefKind, VcsRef,
};
use talia_git::{
    GitDriver, InWorktree, Invoke, LocalStatusOptions, NewWorktree, Refresh, Refreshed, Worktree,
    sanitize_branch_fragment,
};
use talia_kernel::{ForgeFailure, ImportedWork, NamedPullRequest, PullRequestCheckout};
use talia_model::ThreadId;
use talia_vcs::GitActionHost;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::change_request::{ChangeRequests, forge_failed};
use crate::checkout::checkout_root;
use crate::errors;
use crate::failed::{Failed, manager};
use crate::feature::Shared;

const PREPARE: &str = "preparePullRequestThread";
const WORKFLOW: &str = "GitWorkflowService.preparePullRequestThread";
const IN_MAIN_CHECKOUT: &str = "This PR branch is already checked out in the main repo. Use Local, or switch the main repo off that branch before creating a worktree thread.";

type Done<T> = Result<T, Failed>;

/// The two methods.
#[derive(Clone)]
pub(crate) struct PullRequestThreads {
    pub services: Shared,
    pub host: Want<dyn GitActionHost>,
    pub checkout: Want<dyn PullRequestCheckout>,
    pub imported: Want<dyn ImportedWork>,
}

impl PullRequestThreads {
    fn checkouts(&self, cwd: &NonBlankString, git: GitDriver) -> Checkouts {
        Checkouts {
            git,
            gh: self.services.get().has_program("gh"),
            github: self.checkout.get().cloned(),
            cwd: cwd.as_str().to_owned(),
        }
    }

    /// `git.resolvePullRequest`
    pub async fn resolve(
        &self,
        input: GitPullRequestRefInput,
        cancelled: CancellationToken,
    ) -> Result<Value, RpcError> {
        let git = self.services.get().git.with_cancel(cancelled);
        let checkouts = self.checkouts(&input.cwd, git);
        let operation = "GitWorkflowService.resolvePullRequest";
        checkout_root(&checkouts.git, operation, &checkouts.cwd).await?;
        let reference = normalized(input.reference.as_str());
        let found = checkouts.pull_request(reference).await;
        let found = found.map_err(|failed| failed.error)?;
        Ok(json!({ "pullRequest": resolved(&found) }))
    }

    /// `git.preparePullRequestThread`. Once begun it runs to its end, whether
    /// or not the client stays: half a checkout helps nobody.
    pub async fn prepare(
        &self,
        input: GitPreparePullRequestThreadInput,
    ) -> Result<Value, RpcError> {
        let preparation = Preparation {
            checkouts: self.checkouts(&input.cwd, self.services.get().git.clone()),
            host: self.host.get().cloned(),
            imported: self.imported.get().cloned(),
            thread: input.thread_id.flatten(),
            reference: normalized(input.reference.as_str()).to_owned(),
            local: input.mode == Mode::Local,
        };
        tokio::spawn(preparation.run())
            .await
            .unwrap_or_else(|error| Err(RpcError::Die(error.to_string())))
    }
}

/// `normalizePullRequestReference`: `#12` is 12.
fn normalized(reference: &str) -> &str {
    let trimmed = talia_prims::js::trim(reference);
    match trimmed.strip_prefix('#') {
        Some(number) if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => number,
        _ => trimmed,
    }
}

/// `toResolvedPullRequest`
fn resolved(pull: &NamedPullRequest) -> Value {
    json!({
        "number": pull.number,
        "title": pull.title,
        "url": pull.url,
        "baseBranch": pull.base,
        "headBranch": pull.head,
        "state": pull.state,
    })
}

/// The commit a pull request was at when it was read, if GitHub said.
fn recorded_head(pull: &NamedPullRequest) -> Option<&str> {
    let sha = pull.head_sha.as_deref()?;
    let long = (7..=64).contains(&sha.len());
    (long && sha.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sha)
}

/// The same for one that is closed or merged: where it ended.
fn settled_head(pull: &NamedPullRequest) -> Option<&str> {
    recorded_head(pull).filter(|_| pull.state != "open")
}

/// The branch a pull request gets in a worktree. One from a fork gets a name of
/// its own, as its branch may be called like one of ours
/// (`resolvePullRequestWorktreeLocalBranchName`).
fn worktree_branch(pull: &NamedPullRequest, taken: &[String]) -> String {
    if !pull.cross_repository {
        return pull.head.clone();
    }
    // Git has no branch `a/b` beside a branch `a`.
    let fits = |name: &str| {
        !taken.iter().any(|branch| {
            let under = |inner: &str, outer: &str| {
                inner
                    .strip_prefix(outer)
                    .is_some_and(|rest| rest.starts_with('/'))
            };
            under(name, branch) || under(branch, name)
        })
    };
    let number = pull.number;
    let suffix = sanitize_branch_fragment(&pull.head);
    let preferred = format!("t3code/pr-{number}/{suffix}");
    if fits(&preferred) {
        return preferred;
    }
    let flat = format!("t3code-pr-{number}-{}", suffix.replace('/', "-"));
    let mut name = flat.clone();
    let mut attempt = 1;
    while !fits(&name) {
        attempt += 1;
        name = format!("{flat}-{attempt}");
    }
    name
}

async fn canonical(path: &str) -> PathBuf {
    let real = tokio::fs::canonicalize(path).await;
    real.unwrap_or_else(|_| PathBuf::from(path))
}

/// The forge's own ref of a pull request, on the remote that has it.
struct HeadRef {
    name: String,
    /// `None` for the checkout's primary remote.
    remote: Option<String>,
}

/// The project's folder and who knows its pull requests.
struct Checkouts {
    git: GitDriver,
    gh: bool,
    github: Option<Arc<dyn PullRequestCheckout>>,
    cwd: String,
}

impl Checkouts {
    fn requests<'a>(&'a self, cwd: &'a Path) -> ChangeRequests<'a> {
        ChangeRequests {
            git: &self.git,
            cwd,
            gh: self.gh,
            creation: None,
        }
    }

    /// Who answers for `reference` in the checkout at `cwd`.
    async fn provider(&self, cwd: &Path, reference: &str) -> Done<&dyn PullRequestCheckout> {
        let forge = self.requests(cwd).forge_of(reference).await?;
        match &self.github {
            Some(github)
                if forge.is_github()
                    || matches!(
                        forge.kind(),
                        "gitlab"
                            | "forgejo"
                            | "bitbucket"
                            | "azure-devops"
                            | "tanstack-source"
                            | "cursor-origin"
                            | "gitcafe"
                    ) =>
            {
                Ok(github.as_ref())
            }
            _ => Err(forge.no_login(cwd, "getChangeRequest", reference, self.gh)),
        }
    }

    async fn pull_request(&self, reference: &str) -> Done<NamedPullRequest> {
        let cwd = Path::new(&self.cwd);
        let provider = self.provider(cwd, reference).await?;
        let found = provider.pull_request(&self.cwd, reference).await;
        match found {
            Ok(found) => Ok(found),
            Err(failure) => Err(self.refused_by(cwd, reference, failure).await),
        }
    }

    /// A refusal, named after the forge that answers for `reference`.
    async fn refused_by(&self, cwd: &Path, reference: &str, failure: ForgeFailure) -> Failed {
        let forge = self.requests(cwd).forge_of(reference).await;
        let kind = forge.map_or_else(|_| "github".to_owned(), |forge| forge.kind().to_owned());
        forge_failed(cwd, &kind, failure)
    }

    /// The remote of the repository the pull request comes from, added when
    /// there is none (`ensurePullRequestHeadRemote`).
    async fn head_remote(
        &self,
        cwd: &Path,
        pull: &NamedPullRequest,
        repository: &str,
    ) -> Done<String> {
        if let Some(private) = self.private_remote(cwd, pull).await? {
            return Ok(private);
        }
        let folder = cwd.to_string_lossy();
        let provider = self.provider(cwd, &pull.url).await?;
        let urls = provider
            .clone_urls(&folder, &host_of(&pull.url), repository)
            .await;
        let urls = match urls {
            Ok(urls) => urls,
            Err(failure) => return Err(self.refused_by(cwd, &pull.url, failure).await),
        };
        // Like `origin`: whoever fetches over SSH may have no password to give.
        let origin = provider.remote_url(&folder, "origin").await;
        let url = match origin.is_some_and(|url| provider.is_ssh(&url)) {
            true => urls.ssh,
            false => urls.https,
        };
        let owner = pull.head_owner.as_deref().map(talia_prims::js::trim);
        let preferred = owner
            .filter(|owner| !owner.is_empty())
            .or_else(|| repository.split('/').next())
            .unwrap_or("fork");
        let key = |url: &str| provider.repository_key(url);
        Ok(self.git.ensure_remote(cwd, preferred, &url, &key).await?)
    }

    /// The remote of the private repository that holds the commits of a private
    /// pull request of TanStack Source, added when there is none. The host is not
    /// asked where that is: it may not answer.
    async fn private_remote(&self, cwd: &Path, pull: &NamedPullRequest) -> Done<Option<String>> {
        let repository = repository_of(&pull.url);
        let repository = repository.trim_start_matches('@');
        let private = format!("{repository}.private");
        let head = pull.head_repository.as_deref().unwrap_or_default();
        if !head.eq_ignore_ascii_case(&private) {
            return Ok(None);
        }
        let forge = self.requests(cwd).forge_of(&pull.url).await?;
        if forge.kind() != "tanstack-source" {
            return Ok(None);
        }
        let provider = self.provider(cwd, &pull.url).await?;
        let owner = head.split('/').next().unwrap_or("private");
        let url = format!("https://{}/@{head}.git", host_of(&pull.url));
        let key = |url: &str| provider.repository_key(url);
        let remote = self.git.ensure_remote(cwd, owner, &url, &key);
        Ok(Some(remote.await?))
    }

    /// Has a push of `branch`, also by git itself, go to the private repository
    /// of a private pull request and nowhere else, whatever push defaults say.
    /// Upstream does so only for a checkout in the project's folder.
    async fn keep_private(&self, cwd: &Path, pull: &NamedPullRequest, branch: &str) -> Done<()> {
        if let Some(remote) = self.private_remote(cwd, pull).await? {
            let operation = "GitManager.preparePullRequestThread.keepPrivate";
            // The note outlives the remote (`refuse_private_commits`).
            let head = pull.head_repository.as_deref().unwrap_or_default();
            for (key, value) in [("talia-private", head), ("pushRemote", &remote)] {
                let key = format!("branch.{branch}.{key}");
                let set = Invoke::new(operation, cwd, ["config", &key, value]);
                self.git.run(set).await?;
            }
        }
        Ok(())
    }

    /// Has `branch` track the pull request's own, where that still is
    /// (`configurePullRequestHeadUpstream`). The branch does not move.
    async fn follow_head(&self, cwd: &Path, pull: &NamedPullRequest, branch: &str) {
        let configure = async {
            let remote = match &pull.head_repository {
                Some(repository) => self.head_remote(cwd, pull, repository).await?,
                // The fork is gone.
                None if pull.cross_repository => return Ok(()),
                None => self.git.primary_remote_name(cwd).await?,
            };
            self.keep_private(cwd, pull, branch).await?;
            let head = &pull.head;
            self.git.fetch_tracking_branch(cwd, &remote, head).await?;
            self.git
                .set_branch_upstream(cwd, branch, &remote, head)
                .await?;
            Ok::<(), Failed>(())
        };
        if let Err(error) = configure.await {
            tracing::warn!(branch, error = %error.message, "could not track a pull request's branch");
        }
    }

    /// `changeRequestHeadRef`. A pull request of another forge than the
    /// checkout's is fetched from a remote of its own repository: the same
    /// number on ours is another pull request.
    async fn head_ref(&self, cwd: &Path, pull: &NamedPullRequest) -> Done<HeadRef> {
        let requests = self.requests(cwd);
        let own = requests.forge().await?;
        let owner = requests.forge_of(&pull.url).await?;
        if matches!(
            owner.kind(),
            "bitbucket" | "azure-devops" | "cursor-origin" | "gitcafe"
        ) {
            let detail = "This host publishes no ref for a change request's head.";
            let cwd = cwd.to_string_lossy();
            return Err(manager("changeRequestHeadRef", &cwd, detail, None, None));
        }
        let name = if owner.kind() == "gitlab" {
            format!("refs/merge-requests/{}/head", pull.number)
        } else {
            format!("refs/pull/{}/head", pull.number)
        };
        if owner.is_same_kind(&own) {
            return Ok(HeadRef { name, remote: None });
        }
        let provider = self.provider(cwd, &pull.url).await?;
        let folder = cwd.to_string_lossy();
        let repository = repository_of(&pull.url);
        let urls = provider
            .clone_urls(&folder, &host_of(&pull.url), &repository)
            .await;
        let urls = match urls {
            Ok(urls) => urls,
            Err(failure) => return Err(self.refused_by(cwd, &pull.url, failure).await),
        };
        let owner = repository.split('/').next().unwrap_or_default();
        let preferred = if owner.is_empty() {
            "pull-request"
        } else {
            owner
        };
        let key = |url: &str| provider.repository_key(url);
        let remote = self.git.ensure_remote(cwd, preferred, &urls.https, &key);
        Ok(HeadRef {
            name,
            remote: Some(remote.await?),
        })
    }

    /// The commit GitHub's ref is at, fetched. No branch moves.
    async fn fetch_head(&self, cwd: &Path, pull: &NamedPullRequest) -> Done<String> {
        let head = self.head_ref(cwd, pull).await?;
        let fetched = self
            .git
            .fetch_ref_commit(cwd, head.remote.as_deref(), &head.name);
        Ok(fetched.await?)
    }

    async fn fetch_head_into(&self, cwd: &Path, pull: &NamedPullRequest, branch: &str) -> Done<()> {
        let head = self.head_ref(cwd, pull).await?;
        let fetched =
            self.git
                .fetch_ref_into_branch(cwd, head.remote.as_deref(), &head.name, branch);
        Ok(fetched.await?)
    }

    async fn commit(&self, cwd: &Path, revision: &str) -> Option<String> {
        self.git.resolve_commit(cwd, revision).await.ok()
    }

    /// The lines a command printed; none when it failed.
    async fn lines<const N: usize>(&self, cwd: &Path, args: [&str; N]) -> Vec<String> {
        let operation = "GitManager.preparePullRequestThread.publishedHead";
        let invoke = Invoke::new(operation, cwd, args)
            .allow_failure()
            .timeout(std::time::Duration::from_secs(5));
        let lines = |text: &str| {
            let lines = text.split('\n').filter(|line| !line.is_empty());
            lines.map(str::to_owned).collect()
        };
        match self.git.run(invoke).await {
            Ok(done) if done.exit_code == 0 => lines(&done.stdout),
            _ => Vec::new(),
        }
    }
}

fn host_of(url: &str) -> String {
    let Some(url) = Url::parse(url).ok() else {
        return String::new();
    };
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// The URL of the repository a pull request or merge request is in.
fn repository_url_of(url: &str) -> Option<&str> {
    let split = url.rsplit_once("/-/merge_requests/");
    split
        .or_else(|| url.rsplit_once("/pulls/"))
        .or_else(|| url.rsplit_once("/pull-requests/"))
        .or_else(|| url.rsplit_once("/pullrequest/"))
        .or_else(|| url.rsplit_once("/pull/"))
        .map(|(url, _)| url)
}

/// `owner/name` of a pull request's URL, in lower case; a GitLab project can
/// be in groups of groups, and its path ends at `/-/`.
fn repository_of(url: &str) -> String {
    let path = Url::parse(url).map(|url| url.path().to_lowercase());
    let path = path.unwrap_or_default();
    if let Some((project, _)) = path.split_once("/-/") {
        return project.trim_start_matches('/').to_owned();
    }
    let parts: Vec<&str> = path.split('/').skip(1).take(2).collect();
    parts.join("/")
}

/// One `git.preparePullRequestThread`.
struct Preparation {
    checkouts: Checkouts,
    host: Option<Arc<dyn GitActionHost>>,
    imported: Option<Arc<dyn ImportedWork>>,
    /// The thread that will work there, whose setup script is started.
    thread: Option<ThreadId>,
    reference: String,
    local: bool,
}

/// Where the pull request is now.
struct Prepared {
    branch: String,
    worktree: Option<String>,
    on_head: bool,
}

impl Preparation {
    fn cwd(&self) -> &Path {
        Path::new(&self.checkouts.cwd)
    }

    fn git(&self) -> &GitDriver {
        &self.checkouts.git
    }

    fn refused(&self, cwd: &Path, detail: &str, cause: Option<Value>) -> Failed {
        manager(PREPARE, &cwd.to_string_lossy(), detail, None, cause)
    }

    async fn run(self) -> Result<Value, RpcError> {
        let cwd = self.checkouts.cwd.clone();
        let root = checkout_root(self.git(), WORKFLOW, &cwd).await?;
        let done = {
            let mut _lease = None;
            if self.local
                && let Some(host) = &self.host
            {
                _lease = Some(host.hold_checkout(&root).await);
                host.assert_checkout_idle(WORKFLOW, &cwd).await?;
                // Not "commit or stash them first": neither is to be done there.
                if let Some(why) = host.unfinished(&cwd).await {
                    return Err(self.refused(self.cwd(), &why, None).error);
                }
            }
            let done = self.prepare(&root).await;
            if let Some(host) = &self.host {
                host.invalidate_status(&cwd).await;
            }
            done.map_err(|failed| failed.error)?
        };
        if let Some(host) = self.host.clone() {
            tokio::spawn(async move { host.refresh_status(&cwd).await });
        }
        Ok(done)
    }

    async fn prepare(&self, root: &str) -> Done<Value> {
        let pull = self.checkouts.pull_request(&self.reference).await?;
        let prepared = match self.local {
            true => self.in_folder(&pull, Path::new(root)).await?,
            false => self.in_worktree(&pull, Path::new(root)).await?,
        };
        let marked = self
            .git()
            .mark_change_request(self.cwd(), &prepared.branch, &pull.url)
            .await;
        if let Err(error) = marked {
            tracing::warn!(%error, "could not note the pull request of a branch");
        }
        Ok(json!({
            "pullRequest": resolved(&pull),
            "branch": prepared.branch,
            "worktreePath": prepared.worktree,
            "isOnPullRequestHead": prepared.on_head,
        }))
    }

    /// Whether an agent of the server that the data was imported from may be at
    /// work in the checkout at `root`.
    fn is_shared(&self, root: &Path) -> bool {
        let imported = self.imported.as_ref();
        imported.is_some_and(|imported| imported.has_folder(root))
    }

    /// Checks the pull request out in the project's own folder.
    async fn in_folder(&self, pull: &NamedPullRequest, root: &Path) -> Done<Prepared> {
        let cwd = self.cwd();
        if self.git().has_tracked_changes(cwd).await? {
            let number = pull.number;
            let detail = format!(
                "This repository has uncommitted changes. Commit or stash them before checking out pull request #{number} here, or check it out in its own folder."
            );
            return Err(self.refused(cwd, &detail, None));
        }
        // A new file may be what an agent of the other server is writing.
        if self.is_shared(root) && self.has_new_files(root).await? {
            let number = pull.number;
            let detail = format!(
                "This repository is also used by the server that this data was imported from, and it has files that are not committed. Commit or remove them before checking out pull request #{number} here, or check it out in its own folder."
            );
            return Err(self.refused(cwd, &detail, None));
        }
        let provider = self.checkouts.provider(cwd, &self.reference).await?;
        let done = provider
            .check_out(&self.checkouts.cwd, &self.reference)
            .await;
        if let Err(failure) = done {
            let checkouts = &self.checkouts;
            return Err(checkouts.refused_by(cwd, &self.reference, failure).await);
        }
        let options = LocalStatusOptions::default();
        let status = self.git().status_details_local(cwd, options).await?;
        let branch = status.branch.unwrap_or_else(|| pull.head.clone());
        self.checkouts.follow_head(cwd, pull, &branch).await;
        Ok(Prepared {
            on_head: self.move_to_head(cwd, pull).await,
            branch,
            worktree: None,
        })
    }

    /// Files git does not know, whatever the user has it show.
    async fn has_new_files(&self, root: &Path) -> Done<bool> {
        let operation = "GitManager.preparePullRequestThread.newFiles";
        let args = ["status", "--porcelain", "--untracked-files=normal"];
        let status = self.git().run(Invoke::new(operation, root, args)).await?;
        Ok(!status.stdout.trim().is_empty())
    }

    /// `moveToPullRequestHead`: a branch that was behind follows, if that loses
    /// nothing.
    async fn move_to_head(&self, cwd: &Path, pull: &NamedPullRequest) -> bool {
        let Some(recorded) = recorded_head(pull) else {
            return false;
        };
        let Some(target) = self.checkouts.commit(cwd, recorded).await else {
            return false;
        };
        let refresh = Refresh {
            branch: None,
            target: &target,
            reset_from: None,
        };
        let moved = self.git().refresh_checked_out_branch(cwd, refresh).await;
        moved.is_ok_and(|moved| moved.on_target)
    }

    async fn set_up(&self, worktree: &str) {
        if let (Some(host), Some(thread)) = (&self.host, &self.thread) {
            host.set_up_worktree(thread, &self.checkouts.cwd, worktree)
                .await;
        }
    }

    /// Checks the pull request out in a worktree: the one that has its branch,
    /// or a new one.
    async fn in_worktree(&self, pull: &NamedPullRequest, root: &Path) -> Done<Prepared> {
        let cwd = self.cwd();
        let taken = match pull.cross_repository {
            true => self.git().list_local_branch_names(cwd).await?,
            false => Vec::new(),
        };
        let branch = worktree_branch(pull, &taken);
        if let Some(existing) = self.local_branch(&branch).await? {
            if let Some(path) = self.elsewhere(&existing, root).await? {
                return Ok(self.reuse(&path, pull, &branch).await);
            }
            return self.of_existing_branch(pull, &branch).await;
        }

        let ended_at = match settled_head(pull) {
            Some(head) => Some(self.branch_at_end(pull, head, &branch).await?),
            None => {
                self.branch_at_head(pull, &branch).await?;
                None
            }
        };
        // Somebody else may have checked it out meanwhile.
        if let Some(made) = self.local_branch(&branch).await?
            && let Some(path) = self.elsewhere(&made, root).await?
        {
            return Ok(self.reuse(&path, pull, &branch).await);
        }
        let made = self.new_worktree(&branch, None).await?;
        let folder = Path::new(&made.path);
        self.checkouts
            .follow_head(folder, pull, &made.ref_name)
            .await;
        self.set_up(&made.path).await;
        let on_head = match ended_at {
            None => true,
            Some(end) => self.checkouts.commit(folder, "HEAD").await == Some(end),
        };
        Ok(Prepared {
            branch: made.ref_name,
            worktree: Some(made.path),
            on_head,
        })
    }

    /// `findLocalHeadBranch`
    async fn local_branch(&self, name: &str) -> Done<Option<VcsRef>> {
        let (Ok(cwd), Ok(query)) = (
            NonBlankString::new(self.checkouts.cwd.as_str()),
            GitRefName::new(name),
        ) else {
            return Ok(None);
        };
        let mut cursor: Option<NonNegativeInt> = None;
        loop {
            let input = VcsListRefsInput {
                cwd: cwd.clone(),
                query: Some(Some(query.clone())),
                refresh: Some(Some(cursor.is_none())),
                cursor: cursor.map(Some),
                include_matching_remote_refs: None,
                ref_kind: Some(Some(VcsListRefsInputRefKind::Local)),
                limit: None,
            };
            let listed = self.git().list_refs(&input).await?;
            let found = listed.refs.into_iter().find(|it| it.name.as_str() == name);
            if found.is_some() || listed.next_cursor.is_none() {
                return Ok(found);
            }
            cursor = listed.next_cursor;
        }
    }

    /// The other worktree a branch is checked out in, if any. In the main
    /// checkout it cannot be had a second time.
    async fn elsewhere(&self, branch: &VcsRef, root: &Path) -> Done<Option<String>> {
        let Some(path) = &branch.worktree_path else {
            return Ok(None);
        };
        if canonical(path.as_str()).await == root {
            return Err(self.refused(self.cwd(), IN_MAIN_CHECKOUT, None));
        }
        Ok(Some(path.as_str().to_owned()))
    }

    async fn new_worktree(&self, branch: &str, then: Option<InWorktree<'_>>) -> Done<Worktree> {
        let request = NewWorktree {
            cwd: self.cwd().to_owned(),
            ref_name: branch.to_owned(),
            new_ref_name: None,
            base_ref_name: None,
            path: None,
        };
        let Some(host) = &self.host else {
            let detail = "This server makes no worktrees.";
            return Err(self.refused(self.cwd(), detail, None));
        };
        let settings = host.worktree_settings(&self.checkouts.cwd).await;
        let made = self
            .git()
            .create_worktree_and(&request, &settings, None, then);
        Ok(made.await?)
    }

    /// A new worktree for a branch that was there already. The branch moves to
    /// the pull request only where that drops nothing of the user's.
    async fn of_existing_branch(&self, pull: &NamedPullRequest, branch: &str) -> Done<Prepared> {
        let on_head = AtomicBool::new(false);
        let bring_up_to_date: InWorktree<'_> = Box::new(|path: PathBuf| {
            Box::pin(async {
                let path = path;
                match self.refresh_new(&path, pull, branch).await {
                    Ok(on_target) => on_head.store(on_target, Ordering::Relaxed),
                    Err(error) => {
                        let error = error.message;
                        tracing::warn!(branch, error, "could not bring a branch up to date");
                    }
                }
            })
        });
        let made = self.new_worktree(branch, Some(bring_up_to_date)).await?;
        self.set_up(&made.path).await;
        Ok(Prepared {
            branch: made.ref_name,
            worktree: Some(made.path),
            on_head: on_head.load(Ordering::Relaxed),
        })
    }

    /// `refreshNewWorktree`: whether the checkout is at the pull request's head
    /// afterwards.
    async fn refresh_new(&self, cwd: &Path, pull: &NamedPullRequest, branch: &str) -> Done<bool> {
        let of = &self.checkouts;
        // Before the fetch below moves it.
        let upstream_before = of.commit(cwd, "@{upstream}").await;
        of.follow_head(cwd, pull, branch).await;
        let expected = pull.head_sha.as_deref();
        let fetched = of.fetch_head(cwd, pull).await.ok();
        let mut target = fetched.filter(|commit| expected.is_none_or(|it| it == commit));
        if target.is_none() {
            let upstream = of.commit(cwd, "@{upstream}").await;
            target = upstream.filter(|commit| expected == Some(commit.as_str()));
        }
        let head = self.git().resolve_commit(cwd, "HEAD").await?;
        if target.is_none()
            && let Some(end) = settled_head(pull)
        {
            // Only says that the checkout is there already; it is not moved.
            target = of.commit(cwd, end).await.filter(|end| *end == head);
        }
        let Some(target) = target else {
            let detail = "The configured upstream does not match the pull request head.";
            return Err(self.refused(cwd, detail, None));
        };
        // What was ever published loses nothing when the branch leaves it.
        let holding = ["for-each-ref", "--contains", &head, "refs/remotes"];
        let followed = ["log", "--walk-reflogs", "--format=%H", "@{upstream}"];
        let published = !of.lines(cwd, holding).await.is_empty()
            || of.lines(cwd, followed).await.contains(&head);
        let refresh = Refresh {
            branch: Some(branch),
            target: &target,
            reset_from: match published {
                true => Some(&head),
                false => upstream_before.as_deref(),
            },
        };
        let moved = self.git().refresh_checked_out_branch(cwd, refresh).await?;
        Ok(moved.on_target)
    }

    /// The worktree that has the branch, moved to the pull request's head if
    /// that loses nothing (`reuseExistingWorktree`).
    async fn reuse(&self, path: &str, pull: &NamedPullRequest, branch: &str) -> Prepared {
        let cwd = Path::new(path);
        if self.is_shared(cwd) {
            return Prepared {
                branch: branch.to_owned(),
                worktree: Some(path.to_owned()),
                on_head: self.is_at_head(cwd, pull, branch).await,
            };
        }
        // Before the fetch below moves it: tells a rewritten head from commits
        // made here.
        let upstream_before = self.checkouts.commit(cwd, "@{upstream}").await;
        self.checkouts.follow_head(cwd, pull, branch).await;
        let refreshed = async {
            let target = self.reuse_target(cwd, pull, branch).await?;
            let refresh = Refresh {
                branch: Some(branch),
                target: &target,
                reset_from: upstream_before.as_deref(),
            };
            let moved = self.git().refresh_checked_out_branch(cwd, refresh).await?;
            Ok::<Refreshed, Failed>(moved)
        };
        let refreshed = refreshed.await.unwrap_or_else(|error| {
            let error = error.message;
            tracing::warn!(branch, error, "could not bring a worktree up to date");
            Refreshed {
                moved: false,
                on_target: false,
            }
        });
        // Other threads may work here, so the script runs only for new files.
        if refreshed.moved {
            self.set_up(path).await;
        }
        Prepared {
            branch: branch.to_owned(),
            worktree: Some(path.to_owned()),
            on_head: refreshed.on_target,
        }
    }

    /// Whether the worktree is where [`Self::reuse`] would bring it; it stays as
    /// it is. When not, the page warns that its code may differ.
    async fn is_at_head(&self, cwd: &Path, pull: &NamedPullRequest, branch: &str) -> bool {
        let compared = async {
            let target = self.reuse_target(cwd, pull, branch).await?;
            let head = self.git().resolve_commit(cwd, "HEAD").await?;
            let current = self.git().head_ref_branch(cwd).await?;
            Ok::<bool, Failed>(head == target && current.as_deref() == Some(branch))
        };
        compared.await.unwrap_or_else(|error| {
            let error = error.message;
            tracing::warn!(branch, error, "could not compare a worktree");
            false
        })
    }

    /// The pull request's own ref, the only thing that surely names its head;
    /// without it the recorded end of a settled one, or the branch's upstream
    /// where that is the pull request's branch and not what it was cut from.
    async fn reuse_target(
        &self,
        cwd: &Path,
        pull: &NamedPullRequest,
        branch: &str,
    ) -> Done<String> {
        let failed = match self.checkouts.fetch_head(cwd, pull).await {
            Ok(commit) => return Ok(commit),
            Err(failed) => failed,
        };
        let cause = Some(errors::defect("Error", &failed.message));
        if pull.state != "open" {
            return match settled_head(pull) {
                Some(end) => Ok(self.git().resolve_commit(cwd, end).await?),
                None => {
                    let detail = "The settled pull request has no recorded head for this checkout.";
                    Err(self.refused(cwd, detail, cause))
                }
            };
        }
        let full = format!("refs/heads/{branch}");
        let format =
            "--format=%(refname)%00%(upstream)%00%(upstream:remotename)%00%(upstream:remoteref)";
        let listed = self
            .checkouts
            .lines(cwd, ["for-each-ref", format, &full])
            .await;
        let wanted = format!("refs/heads/{}", pull.head);
        let upstream = listed.iter().find_map(|line| {
            let fields: Vec<&str> = line.split('\0').collect();
            let [name, upstream, remote, theirs] = fields.as_slice() else {
                return None;
            };
            // `.` is a branch of this repository.
            let published = !matches!(*remote, "" | ".") && !upstream.is_empty();
            (*name == full && published && *theirs == wanted).then(|| (*upstream).to_owned())
        });
        match upstream {
            Some(upstream) => Ok(self.git().resolve_commit(cwd, &upstream).await?),
            None => {
                let detail = "The pull request head could not be resolved for this checkout.";
                Err(self.refused(cwd, detail, cause))
            }
        }
    }

    /// Makes the branch of a pull request that is closed or merged, at the
    /// commit it ended on: its own branch may have moved on without it
    /// (`materializeSettledPullRequestHead`).
    async fn branch_at_end(
        &self,
        pull: &NamedPullRequest,
        end: &str,
        branch: &str,
    ) -> Done<String> {
        let cwd = self.cwd();
        let of = &self.checkouts;
        let mut failures: Vec<String> = Vec::new();
        let mut found = of.commit(cwd, end).await;
        if found.is_none() {
            if let Err(failed) = of.fetch_head(cwd, pull).await {
                failures.push(failed.message);
            }
            found = of.commit(cwd, end).await;
        }
        if found.is_none() {
            if let Err(failed) = self.fetch_source_branch(pull).await {
                failures.push(failed.message);
            }
            found = of.commit(cwd, end).await;
        }
        let Some(found) = found else {
            let number = pull.number;
            let detail = format!(
                "Pull request #{number} is no longer open, and the commit it ended on is gone from its host, so it can't be checked out."
            );
            let cause = errors::defect("AggregateError", failures.join("\n"));
            return Err(self.refused(cwd, &detail, Some(cause)));
        };
        of.keep_private(cwd, pull, branch).await?;
        self.git().create_branch(cwd, branch, &found).await?;
        Ok(found)
    }

    async fn fetch_source_branch(&self, pull: &NamedPullRequest) -> Done<()> {
        let cwd = self.cwd();
        let remote = match &pull.head_repository {
            Some(repository) => self.checkouts.head_remote(cwd, pull, repository).await?,
            None if pull.cross_repository => return Ok(()),
            None => self.git().primary_remote_name(cwd).await?,
        };
        let fetched = self.git().fetch_tracking_branch(cwd, &remote, &pull.head);
        Ok(fetched.await?)
    }

    /// Makes the branch of an open pull request (`materializePullRequestHeadBranch`).
    async fn branch_at_head(&self, pull: &NamedPullRequest, branch: &str) -> Done<()> {
        let cwd = self.cwd();
        let Err(first) = self.fetch_source_into(pull, branch).await else {
            return self.keep_private_again(pull, branch).await;
        };
        let Err(second) = self.checkouts.fetch_head_into(cwd, pull, branch).await else {
            return self.keep_private_again(pull, branch).await;
        };
        let number = pull.number;
        let message = format!(
            "Failed to materialize pull request #{number} branch {} as {branch}.",
            pull.head
        );
        tracing::warn!(first = first.message, second = second.message, "{message}");
        let cause = errors::defect(
            "AggregateError",
            format!(
                "Repository-head and pull-request-ref fetches both failed for pull request #{number}."
            ),
        );
        Err(Failed {
            message,
            error: RpcError::Fail(json!({
                "_tag": "GitPullRequestMaterializationError",
                "cwd": self.checkouts.cwd,
                "pullRequestNumber": number,
                "headRepository": pull.head_repository,
                "headBranch": pull.head,
                "localBranch": branch,
                "cause": cause,
            })),
        })
    }

    /// Notes a private branch once more, now that it is there: a checkout in
    /// the folder that ran beside this one and failed takes its note back while
    /// it sees no branch.
    async fn keep_private_again(&self, pull: &NamedPullRequest, branch: &str) -> Done<()> {
        self.checkouts.keep_private(self.cwd(), pull, branch).await
    }

    async fn fetch_source_into(&self, pull: &NamedPullRequest, branch: &str) -> Done<()> {
        let cwd = self.cwd();
        let head = &pull.head;
        // Before there is anything to push.
        self.checkouts.keep_private(cwd, pull, branch).await?;
        if let Some(repository) = &pull.head_repository {
            let remote = self.checkouts.head_remote(cwd, pull, repository).await?;
            self.git()
                .fetch_into_local_branch(cwd, &remote, head, branch)
                .await?;
            let followed = self.git().set_branch_upstream(cwd, branch, &remote, head);
            return Ok(followed.await?);
        }
        let Err(failed) = self.checkouts.fetch_head_into(cwd, pull, branch).await else {
            return Ok(());
        };
        // The primary remote's branch of that name is the pull request's only
        // if it is open there and not from a fork.
        if pull.cross_repository || pull.state != "open" {
            return Err(failed);
        }
        let provider = self.checkouts.provider(cwd, &pull.url).await?;
        let remote = self.git().primary_remote_name(cwd).await?;
        let url = provider.remote_url(&self.checkouts.cwd, &remote).await;
        let theirs = repository_url_of(&pull.url);
        let same = match (url, theirs) {
            (Some(ours), Some(theirs)) => {
                provider.repository_key(&ours) == provider.repository_key(theirs)
            }
            _ => false,
        };
        if !same {
            return Err(failed);
        }
        let fetched = self
            .git()
            .fetch_into_local_branch(cwd, &remote, head, branch);
        Ok(fetched.await?)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;

    use talia_git::{GitDriver, GitSettings};
    use talia_kernel::NamedPullRequest;
    use talia_kernel::testing::CountingUuids;

    use super::{Checkouts, normalized, repository_of, repository_url_of, worktree_branch};

    #[test]
    fn a_requests_repository_is_read_off_its_url() {
        for url in [
            "https://gitlab.com/group/sub/app/-/merge_requests/4",
            "https://github.com/group/sub/app/pull/4",
            "https://forgejo.example.test/group/sub/app/pulls/4",
            "https://bitbucket.org/group/sub/app/pull-requests/4",
            "https://dev.azure.com/group/sub/app/pullrequest/4",
            "https://cursor.com/codebase/group/sub/app/pull/4",
        ] {
            let repository = repository_url_of(url).expect("a repository");
            assert!(
                repository.ends_with("/group/sub/app"),
                "{url}: {repository}"
            );
        }
    }

    #[test]
    fn references() {
        for (typed, meant) in [(" #12 ", "12"), ("#", "#"), ("#x", "#x"), ("12", "12")] {
            assert_eq!(normalized(typed), meant);
        }
        let url = "https://github.com/Acme/Site/pull/3/files";
        assert_eq!(repository_of(url), "acme/site");
    }

    #[test]
    fn branches_of_forks() {
        let pull = NamedPullRequest {
            number: 7,
            title: "Fix".to_owned(),
            url: "https://github.com/acme/site/pull/7".to_owned(),
            base: "main".to_owned(),
            head: "Fix/It now".to_owned(),
            state: "open",
            head_sha: None,
            cross_repository: true,
            head_repository: None,
            head_owner: None,
        };
        for (taken, name) in [
            (&[][..], "t3code/pr-7/fix/it-now"),
            (&["t3code/pr-7/fix/it-now"], "t3code/pr-7/fix/it-now"),
            (&["t3code"], "t3code-pr-7-fix-it-now"),
            (&["t3code/pr-7/fix/it-now/more"], "t3code-pr-7-fix-it-now"),
            (
                &["t3code", "t3code-pr-7-fix-it-now/x"],
                "t3code-pr-7-fix-it-now-2",
            ),
        ] {
            let taken: Vec<String> = taken.iter().map(|&name| name.to_owned()).collect();
            assert_eq!(worktree_branch(&pull, &taken), name, "{taken:?}");
        }
        let ours = NamedPullRequest {
            cross_repository: false,
            ..pull
        };
        assert_eq!(worktree_branch(&ours, &[]), "Fix/It now");
    }

    /// Also what git itself pushes from the worktree of a private pull request
    /// stays private.
    #[tokio::test]
    async fn a_private_requests_branch_is_pushed_to_its_own_repository() {
        let folder = tempfile::tempdir().unwrap();
        let cwd = folder.path();
        let git = |args: &[&str]| {
            let ran = Command::new("git").args(args).current_dir(cwd).output();
            String::from_utf8(ran.unwrap().stdout).unwrap()
        };
        git(&["init", "-q"]);
        let origin = "https://source.tanstack.com/@acme/app.git";
        git(&["remote", "add", "origin", origin]);
        let settings = GitSettings::new(std::env::vars_os().collect());
        let checkouts = Checkouts {
            git: GitDriver::new(settings, Arc::new(CountingUuids::default())),
            gh: false,
            github: Some(Arc::new(Silent)),
            cwd: cwd.to_string_lossy().into_owned(),
        };
        for (branch, url, head, private) in [
            (
                "one",
                "https://source.tanstack.com/@acme/app/pull/8",
                "Acme/app.private",
                true,
            ),
            (
                "two",
                "https://source.tanstack.com/@acme/app/pull/8",
                "octo/app",
                false,
            ),
            (
                "three",
                "https://github.com/acme/app/pull/8",
                "acme/app.private",
                false,
            ),
        ] {
            let pull = NamedPullRequest {
                number: 8,
                title: "Fix".to_owned(),
                url: url.to_owned(),
                base: "main".to_owned(),
                head: "feature/8".to_owned(),
                state: "open",
                head_sha: None,
                cross_repository: true,
                head_repository: Some(head.to_owned()),
                head_owner: Some("acme".to_owned()),
            };
            let kept = checkouts.keep_private(Path::new(cwd), &pull, branch);
            assert!(kept.await.is_ok());
            let set = git(&["config", "--get", &format!("branch.{branch}.pushRemote")]);
            let address = git(&["config", "--get", &format!("remote.{}.url", set.trim())]);
            let expected = match private {
                true => "https://source.tanstack.com/@Acme/app.private.git",
                false => "",
            };
            assert_eq!(address.trim(), expected, "{url} from {head}: {set:?}");
        }
    }

    /// A host that does not answer when it is asked where a repository is.
    struct Silent;

    #[async_trait::async_trait]
    impl talia_kernel::PullRequestCheckout for Silent {
        async fn pull_request(
            &self,
            _cwd: &str,
            _reference: &str,
        ) -> Result<NamedPullRequest, talia_kernel::ForgeFailure> {
            unreachable!("it was read")
        }
        async fn check_out(
            &self,
            _cwd: &str,
            _reference: &str,
        ) -> Result<(), talia_kernel::ForgeFailure> {
            unreachable!("not in a worktree")
        }
        async fn clone_urls(
            &self,
            _cwd: &str,
            _host: &str,
            _repository: &str,
        ) -> Result<talia_kernel::CloneUrls, talia_kernel::ForgeFailure> {
            Err(talia_kernel::ForgeFailure {
                operation: "getRepositoryCloneUrls",
                reference: None,
                detail: "Could not reach TanStack Source.".to_owned(),
                reason: None,
                cause: None,
            })
        }
        async fn remote_url(&self, _cwd: &str, _remote: &str) -> Option<String> {
            None
        }
        fn repository_key(&self, url: &str) -> String {
            url.to_owned()
        }
        fn is_ssh(&self, _url: &str) -> bool {
            false
        }
    }

    /// A closed private pull request whose last commit is still here gets its
    /// branch without the host, which may not say where the private repository
    /// is.
    #[tokio::test]
    async fn a_closed_private_request_stays_private_when_its_host_is_silent() {
        let folder = tempfile::tempdir().unwrap();
        let cwd = folder.path();
        let git = |args: &[&str]| {
            let ran = Command::new("git").args(args).current_dir(cwd).output();
            String::from_utf8(ran.unwrap().stdout).unwrap()
        };
        git(&["init", "-q", "-b", "main"]);
        let origin = "https://source.tanstack.com/@acme/app.git";
        git(&["remote", "add", "origin", origin]);
        for name in ["one", "private"] {
            git(&[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                name,
            ]);
        }
        let settings = GitSettings::new(std::env::vars_os().collect());
        let preparation = super::Preparation {
            checkouts: Checkouts {
                git: GitDriver::new(settings, Arc::new(CountingUuids::default())),
                gh: false,
                github: Some(Arc::new(Silent)),
                cwd: cwd.to_string_lossy().into_owned(),
            },
            host: None,
            imported: None,
            thread: None,
            reference: "8".to_owned(),
            local: false,
        };
        let end = git(&["rev-parse", "HEAD"]).trim().to_owned();
        let pull = NamedPullRequest {
            number: 8,
            title: "Fix".to_owned(),
            url: "https://source.tanstack.com/@acme/app/pull/8".to_owned(),
            base: "main".to_owned(),
            head: "feature/8".to_owned(),
            state: "closed",
            head_sha: Some(end.clone()),
            cross_repository: true,
            head_repository: Some("acme/app.private".to_owned()),
            head_owner: Some("acme".to_owned()),
        };
        // As `in_worktree`, but for the worktree itself.
        let branch = worktree_branch(&pull, &[]);
        let made = preparation.branch_at_end(&pull, &end, &branch).await;
        assert!(made.is_ok());
        preparation.checkouts.follow_head(cwd, &pull, &branch).await;
        let target = preparation.git().resolve_push_target(cwd, &branch, false);
        let target = target.await.unwrap().map(|target| target.remote_name);
        assert_ne!(
            target.as_deref(),
            Some("origin"),
            "{branch} would be public"
        );
    }
}
