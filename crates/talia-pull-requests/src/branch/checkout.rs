//! Reading a pull request somebody named, and checking it out in the folder
//! itself (`readPullRequest` and `checkoutPullRequest`,
//! `GitHubSourceControlProvider.ts`).

use std::path::Path;
use std::sync::LazyLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;
use talia_contracts::{GitRefName, NonBlankString};
use talia_contracts_rpc::VcsSwitchRefInput;
use talia_git::Invoke;
use talia_kernel::{CloneUrls, ForgeFailure, NamedPullRequest, PullRequestCheckout};
use url::Url;

use super::creation::{failure, nowhere, of_forgejo, of_gitlab, unreadable};
use super::repo::Repo;
use super::{BranchLookup, HeadPullRequest, Wanted};
use crate::forgejo_branch::CheckedOut;
use crate::github::{Context, GitHubError, RestRequest};
use crate::remote::{self, encode_component};
use crate::repository::{self, Locator};

const PULL_REQUEST_NOT_FOUND: &str =
    "Pull request not found. Check the PR number or URL and try again.";
const REPOSITORY_NOT_FOUND: &str = "Repository not found. Check the owner and name and try again.";
const INVALID_REPOSITORY: &str = "GitHub returned an invalid repository.";
/// Paths, arguments and what git printed stay in the cause.
const GIT_FAILED: &str = "The pull request could not be checked out with git.";

static NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^#?([1-9][0-9]*)$").ok());
static PULL_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^/([^/]+)/([^/]+)/pull/([1-9][0-9]*)(?:/.*)?$").ok());

/// How a pull request was named (`parsePullRequestReference`).
#[derive(Debug, PartialEq, Eq)]
enum Reference {
    Number(i64),
    Url(Locator, i64),
    Branch(String),
}

fn parse(reference: &str) -> Reference {
    // A number no pull request has; GitHub says so.
    let number = |digits: &str| digits.parse().unwrap_or(i64::from(i32::MAX));
    let trimmed = talia_prims::js::trim(reference);
    if let Some(digits) = NUMBER
        .as_ref()
        .and_then(|regex| regex.captures(trimmed)?.get(1))
    {
        return Reference::Number(number(digits.as_str()));
    }
    let of_url = || {
        let url = Url::parse(trimmed).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let groups = PULL_PATH.as_ref()?.captures(url.path())?;
        let host = url.host_str()?.to_lowercase();
        let locator = Locator {
            host: match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            },
            owner: groups.get(1)?.as_str().to_owned(),
            name: groups.get(2)?.as_str().to_owned(),
        };
        Some(Reference::Url(locator, number(groups.get(3)?.as_str())))
    };
    of_url().unwrap_or_else(|| Reference::Branch(trimmed.to_owned()))
}

/// What GitHub says of a repository.
struct Repository {
    html_url: String,
    ssh_url: String,
    default_branch: Option<String>,
}

fn repository_of(raw: &Value) -> Option<Repository> {
    let text = |key: &str| {
        let text = talia_prims::js::trim(raw.get(key)?.as_str()?);
        (!text.is_empty()).then(|| text.to_owned())
    };
    text("full_name")?;
    Some(Repository {
        html_url: text("html_url")?,
        ssh_url: text("ssh_url")?,
        default_branch: match raw.get("default_branch") {
            None | Some(Value::Null) => None,
            Some(name) => Some(name.as_str()?.to_owned()),
        },
    })
}

/// A failure that GitHub did not report.
fn failed(
    operation: &'static str,
    reference: Option<&str>,
    detail: &str,
    cause: Option<(&'static str, String)>,
) -> ForgeFailure {
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.to_owned(),
        reason: None,
        cause,
    }
}

fn not_found(operation: &'static str, reference: &str, why: &str) -> ForgeFailure {
    let cause = Some(("Error", why.to_owned()));
    failed(operation, Some(reference), PULL_REQUEST_NOT_FOUND, cause)
}

/// The operation and reference a failure of a checkout is reported with.
#[derive(Clone, Copy)]
struct At<'a> {
    operation: &'static str,
    reference: &'a str,
}

impl At<'_> {
    fn git(self, error: &talia_git::Error) -> ForgeFailure {
        let cause = Some((error.tag(), error.to_string()));
        failed(self.operation, Some(self.reference), GIT_FAILED, cause)
    }
}

/// Where the commit to check out was found.
struct Target {
    start: String,
    /// The remote and its branch, unless only GitHub's own ref had it.
    upstream: Option<(String, String)>,
}

impl BranchLookup {
    /// The repository of a pull request named without one.
    async fn named_repository(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        at: At<'_>,
    ) -> Result<Locator, ForgeFailure> {
        let found = self.destination(cwd, repo, None).await;
        found
            .map(|(_, locator)| locator)
            .map_err(|host| nowhere(at.operation, Some(at.reference), &host))
    }

    /// Whether GitLab is asked about `reference` in the checkout at `cwd`: a
    /// merge request's URL, or else what the checkout is on.
    async fn of_a_gitlab(&self, cwd: &str, repo: &Repo<'_>, reference: &str) -> bool {
        if reference.contains("/-/merge_requests/") {
            return true;
        }
        if matches!(parse(reference), Reference::Url(..)) {
            return false;
        }
        let forge = self.forge(cwd, repo, None).await;
        forge.is_some_and(|forge| forge.kind == "gitlab")
    }

    /// The remote Forgejo is asked about `reference` through: any number or
    /// address but one that is GitHub's.
    async fn of_a_forgejo(&self, cwd: &str, repo: &Repo<'_>, reference: &str) -> Option<String> {
        let address = reference.contains("/pulls/");
        if !address && matches!(parse(reference), Reference::Url(..)) {
            return None;
        }
        self.on_forgejo(cwd, repo, None).await
    }

    async fn read_pull_request(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        at: At<'_>,
    ) -> Result<HeadPullRequest, ForgeFailure> {
        let (locator, number) = match parse(at.reference) {
            Reference::Url(locator, number) => (locator, number),
            Reference::Number(number) => (self.named_repository(cwd, repo, at).await?, number),
            Reference::Branch(selector) => {
                let locator = self.named_repository(cwd, repo, at).await?;
                // An open one first, as `gh pr view <branch>`.
                for wanted in [Wanted::Open, Wanted::All] {
                    let listed = self
                        .github
                        .pull_requests_by_head(&locator, &selector, wanted, 1, true)
                        .await
                        .map_err(|error| {
                            let missing = unreadable(&locator);
                            failure(at.operation, Some(at.reference), &missing, &error)
                        })?;
                    if let Some(found) = listed.into_iter().next() {
                        return Ok(found);
                    }
                }
                let why = "No pull request has this head branch.";
                return Err(not_found(at.operation, at.reference, why));
            }
        };
        let read = self.github.pull_request_by_number(&locator, number).await;
        match read {
            Ok(Some(found)) => Ok(found),
            Ok(None) => {
                let why = "The pull request does not exist.";
                Err(not_found(at.operation, at.reference, why))
            }
            Err(error) => Err(failure(
                at.operation,
                Some(at.reference),
                PULL_REQUEST_NOT_FOUND,
                &error,
            )),
        }
    }

    /// `None` for an answer that is no repository.
    async fn read_repository(&self, locator: &Locator) -> Result<Option<Repository>, GitHubError> {
        let name = locator.name_with_owner();
        let context = Context::new(&locator.host, "getRepository")
            .repository(&name)
            .interactive(true);
        let path = format!(
            "repos/{}/{}",
            encode_component(&locator.owner),
            encode_component(&locator.name)
        );
        let response = self.github.rest(&context, RestRequest::get(path)).await?;
        Ok(response.json().as_ref().and_then(repository_of))
    }

    /// A git command of the checkout, which must succeed.
    pub(super) async fn checkout_git(
        &self,
        cwd: &str,
        operation: &'static str,
        args: &[&str],
    ) -> talia_git::Result<String> {
        let invoke = Invoke::new(operation, Path::new(cwd), args);
        Ok(self.git.run(invoke).await?.stdout)
    }

    /// Fetches the branch the pull request comes from. `None` when that cannot
    /// be had, whatever the cause: GitHub keeps the commit itself.
    async fn fetch_head_branch(
        &self,
        cwd: &str,
        pull: &HeadPullRequest,
        base: &Locator,
        base_remote: Option<&str>,
        cross: bool,
        remotes: &str,
    ) -> Option<Target> {
        let folder = Path::new(cwd);
        let remote = match (cross, &pull.head_repository) {
            (false, _) => match base_remote {
                Some(known) => known.to_owned(),
                None => self.git.primary_remote_name(folder).await.ok()?,
            },
            // The fork is gone.
            (true, None) => return None,
            (true, Some(head)) => match remote_for(remotes, base, head) {
                Some(known) => known,
                None => self.add_fork(cwd, pull, base, head).await?,
            },
        };
        let branch = &pull.head_ref;
        self.git
            .fetch_tracking_branch(folder, &remote, branch)
            .await
            .ok()?;
        Some(Target {
            start: format!("refs/remotes/{remote}/{branch}"),
            upstream: Some((remote, branch.clone())),
        })
    }

    async fn add_fork(
        &self,
        cwd: &str,
        pull: &HeadPullRequest,
        base: &Locator,
        head: &str,
    ) -> Option<String> {
        let (owner, name) = head.split_once('/')?;
        let locator = Locator {
            host: base.host.clone(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        };
        let fork = self.read_repository(&locator).await.ok()??;
        // The first URL, before any `insteadOf`: the one git fetches from.
        let origin = self
            .checkout_git(
                cwd,
                "GitHubSourceControlProvider.checkoutPullRequest.readOriginUrl",
                &["config", "--get-all", "remote.origin.url"],
            )
            .await
            .unwrap_or_default();
        let origin = talia_prims::js::trim(origin.split('\n').next().unwrap_or_default());
        let url = match remote::is_ssh(origin) {
            true => fork.ssh_url,
            false => fork.html_url,
        };
        let preferred = pull.head_owner.as_deref().unwrap_or(owner);
        self.git
            .ensure_remote(Path::new(cwd), preferred, &url, &remote::normalize_url)
            .await
            .ok()
    }

    /// GitHub's own ref of the pull request, which outlives its branch.
    async fn fetch_pull_ref(
        &self,
        cwd: &str,
        number: i64,
        base_remote: Option<&str>,
    ) -> talia_git::Result<Target> {
        let folder = Path::new(cwd);
        let remote = match base_remote {
            Some(known) => known.to_owned(),
            None => self.git.primary_remote_name(folder).await?,
        };
        let reference = format!("refs/pull/{number}/head");
        self.checkout_git(
            cwd,
            "GitHubSourceControlProvider.checkoutPullRequest.fetchPullRef",
            &["fetch", "--quiet", "--no-tags", "--", &remote, &reference],
        )
        .await?;
        Ok(Target {
            start: self.git.resolve_commit(folder, "FETCH_HEAD").await?,
            upstream: None,
        })
    }

    /// Fetches `what` and checks it out as `branch`, which is left as it is
    /// when it exists.
    async fn check_out_fetched(
        &self,
        cwd: &str,
        what: &[&str; 2],
        branch: &str,
        at: At<'_>,
    ) -> Result<(), ForgeFailure> {
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| at.git(&error);
        self.checkout_git(
            cwd,
            "ForgejoSourceControlProvider.checkoutChangeRequest",
            &["fetch", "--quiet", "--", what[0], what[1]],
        )
        .await
        .map_err(failed_git)?;
        let held = self.git.list_local_branch_names(folder).await;
        if !held.map_err(failed_git)?.iter().any(|name| name == branch) {
            // In one step: a checkout git refuses leaves no branch behind.
            self.checkout_git(
                cwd,
                "ForgejoSourceControlProvider.checkoutChangeRequest",
                &["checkout", "--quiet", "-b", branch, "FETCH_HEAD"],
            )
            .await
            .map_err(failed_git)?;
            return Ok(());
        }
        let (Ok(folder_name), Ok(ref_name)) = (NonBlankString::new(cwd), GitRefName::new(branch))
        else {
            return Err(failed(at.operation, Some(at.reference), GIT_FAILED, None));
        };
        self.git
            .switch_ref(&VcsSwitchRefInput {
                cwd: folder_name,
                ref_name,
            })
            .await
            .map_err(failed_git)?;
        Ok(())
    }

    async fn switch_to(
        &self,
        cwd: &str,
        branch: &str,
        exists: bool,
        target: &Target,
        at: At<'_>,
    ) -> Result<(), ForgeFailure> {
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| at.git(&error);
        if !exists {
            self.git
                .create_branch(folder, branch, &target.start)
                .await
                .map_err(failed_git)?;
        }
        let (Ok(folder_name), Ok(ref_name)) = (NonBlankString::new(cwd), GitRefName::new(branch))
        else {
            return Err(failed(at.operation, Some(at.reference), GIT_FAILED, None));
        };
        self.git
            .switch_ref(&VcsSwitchRefInput {
                cwd: folder_name,
                ref_name,
            })
            .await
            .map_err(failed_git)?;
        if exists {
            // Never a reset: commits of the branch's own are the user's.
            self.checkout_git(
                cwd,
                "GitHubSourceControlProvider.checkoutPullRequest.sync",
                &["merge", "--ff-only", "--quiet", &target.start],
            )
            .await
            .map_err(failed_git)?;
        }
        // Last, so that a failed checkout leaves the upstream as it was.
        if let Some((remote, head)) = &target.upstream {
            self.git
                .set_branch_upstream(folder, branch, remote, head)
                .await
                .map_err(failed_git)?;
        }
        Ok(())
    }
}

/// The remote whose URL is `name`, a repository on the host of `base`.
fn remote_for(remotes: &str, base: &Locator, name: &str) -> Option<String> {
    let name = name.to_lowercase();
    let found = repository::fetch_remotes(remotes)
        .into_iter()
        .find(|(_, url)| {
            let normalized = remote::normalize_url(url);
            let (host, path) = normalized.split_once('/').unwrap_or((&normalized, ""));
            let api_host = remote::api_host_for_remote(url);
            api_host.as_deref().unwrap_or(host) == base.host && path == name
        });
    found.map(|(remote, _)| remote.to_owned())
}

#[async_trait]
impl PullRequestCheckout for BranchLookup {
    async fn pull_request(
        &self,
        cwd: &str,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure> {
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        let at = At {
            operation: "getChangeRequest",
            reference,
        };
        if self.of_a_tanstack(cwd, &repo, reference).await {
            return self.tanstack_pull_request(cwd, &repo, reference).await;
        }
        if self.of_a_cafe(cwd, &repo, reference).await {
            return self.cafe_pull_request(cwd, &repo, reference).await;
        }
        if self.of_an_origin(cwd, &repo, reference).await {
            return self.origin_pull_request(cwd, &repo, reference).await;
        }
        if self.of_an_azure(cwd, &repo, reference).await {
            return self.azure_pull_request(cwd, &repo, reference).await;
        }
        if self.of_a_bitbucket(cwd, &repo, reference).await {
            return self.bitbucket_pull_request(cwd, &repo, reference).await;
        }
        let found = if let Some(remote) = self.of_a_forgejo(cwd, &repo, reference).await {
            let found = self.gt.pull_request_named(cwd, &remote, reference).await;
            found.map_err(|error| of_forgejo(at.operation, Some(reference), &error))?
        } else if self.of_a_gitlab(cwd, &repo, reference).await {
            let found = self.glab.merge_request_named(cwd, reference).await;
            found.map_err(|error| of_gitlab(at.operation, Some(reference), error))?
        } else {
            self.read_pull_request(cwd, &repo, at).await?
        };
        Ok(NamedPullRequest {
            number: found.number,
            title: found.title,
            url: found.url,
            base: found.base_ref,
            head: found.head_ref,
            state: found.state.text(),
            head_sha: found.head_sha,
            cross_repository: found.is_cross_repository.unwrap_or_default(),
            head_repository: found.head_repository,
            head_owner: found.head_owner,
        })
    }

    async fn check_out(&self, cwd: &str, reference: &str) -> Result<(), ForgeFailure> {
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        let at = At {
            operation: "checkoutChangeRequest",
            reference,
        };
        if self.of_a_tanstack(cwd, &repo, reference).await {
            return self.tanstack_check_out(cwd, &repo, reference).await;
        }
        if self.of_a_cafe(cwd, &repo, reference).await {
            return self.cafe_check_out(cwd, &repo, reference).await;
        }
        if self.of_an_origin(cwd, &repo, reference).await {
            return self.origin_check_out(cwd, &repo, reference).await;
        }
        if self.of_an_azure(cwd, &repo, reference).await {
            return self.azure_check_out(cwd, &repo, reference).await;
        }
        if self.of_a_bitbucket(cwd, &repo, reference).await {
            return self.bitbucket_check_out(cwd, &repo, reference).await;
        }
        if let Some(remote) = self.of_a_forgejo(cwd, &repo, reference).await {
            let done = self.gt.check_out(cwd, &remote, reference).await;
            let done = done.map_err(|error| of_forgejo(at.operation, Some(reference), &error))?;
            return match done {
                CheckedOut::Done => Ok(()),
                CheckedOut::Fetch { url, head, branch } => {
                    self.check_out_fetched(cwd, &[&url, &head], &branch, at)
                        .await
                }
            };
        }
        if self.of_a_gitlab(cwd, &repo, reference).await {
            let done = self.glab.check_out(cwd, reference).await;
            return done.map_err(|error| of_gitlab(at.operation, Some(reference), error));
        }
        let pull = self.read_pull_request(cwd, &repo, at).await?;
        let base = match parse(reference) {
            Reference::Url(locator, _) => locator,
            _ => self.named_repository(cwd, &repo, at).await?,
        };
        let base_name = base.name_with_owner();
        let cross = pull.is_cross_repository.unwrap_or_else(|| {
            let head = pull.head_repository.as_deref();
            head.is_some_and(|head| head.to_lowercase() != base_name.to_lowercase())
        });
        let remotes = repo.output(["remote", "-v"]).await.unwrap_or_default();
        let base_remote = remote_for(&remotes, &base, &base_name);
        // A fork's `main` must not become this repository's.
        let default_branch = match cross {
            false => None,
            true => match self.read_repository(&base).await {
                Ok(Some(repository)) => repository.default_branch,
                Ok(None) => {
                    return Err(failed(
                        at.operation,
                        Some(reference),
                        INVALID_REPOSITORY,
                        None,
                    ));
                }
                Err(error) => {
                    let of = Some(reference);
                    return Err(failure(at.operation, of, REPOSITORY_NOT_FOUND, &error));
                }
            },
        };
        let branch = match &pull.head_owner {
            Some(owner) if default_branch.as_ref() == Some(&pull.head_ref) => {
                format!("{owner}/{}", pull.head_ref)
            }
            _ => pull.head_ref.clone(),
        };
        let exists = self
            .git
            .list_local_branch_names(Path::new(cwd))
            .await
            .map_err(|error| at.git(&error))?
            .contains(&branch);
        let of_branch = self
            .fetch_head_branch(cwd, &pull, &base, base_remote.as_deref(), cross, &remotes)
            .await;
        let target = match of_branch {
            Some(target) => target,
            None => self
                .fetch_pull_ref(cwd, pull.number, base_remote.as_deref())
                .await
                .map_err(|error| at.git(&error))?,
        };
        self.switch_to(cwd, &branch, exists, &target, at).await
    }

    async fn clone_urls(
        &self,
        cwd: &str,
        host: &str,
        repository: &str,
    ) -> Result<CloneUrls, ForgeFailure> {
        const OPERATION: &str = "getRepositoryCloneUrls";
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        // A URL of another forge's public host names that forge's repository,
        // whatever the checkout is on.
        if host.eq_ignore_ascii_case(crate::tanstack::HOST) && self.hosted.is_some() {
            return self.tanstack_clone_urls(repository).await;
        }
        if crate::gitcafe_repository::host(host).is_some() && self.hosted.is_some() {
            return self.cafe_clone_urls(host, repository).await;
        }
        if host.eq_ignore_ascii_case("gitlab.com")
            || (!remote::is_github_name(host) && self.of_a_gitlab(cwd, &repo, "").await)
        {
            let found = self.glab.clone_urls(cwd, repository).await;
            return found.map_err(|error| of_gitlab(OPERATION, None, error));
        }
        // Likewise for a repository on bitbucket.org, or one the checkout's
        // Bitbucket has.
        let bitbucket = format!("https://{host}/{repository}/pull-requests/1");
        if !remote::is_github_name(host) && self.of_a_bitbucket(cwd, &repo, &bitbucket).await {
            return self.bitbucket_clone_urls(cwd, &repo, repository).await;
        }
        if !remote::is_github_name(host) && self.on_forgejo(cwd, &repo, None).await.is_some() {
            let found = self.gt.clone_urls(cwd, host, repository).await;
            return found.map_err(|error| of_forgejo(OPERATION, None, &error));
        }
        let Some(locator) = repository::parse_selector(repository, &host.to_lowercase()) else {
            let detail = "Repositories are named owner/name.";
            return Err(failed(OPERATION, None, detail, None));
        };
        match self.read_repository(&locator).await {
            Ok(Some(found)) => Ok(CloneUrls {
                https: found.html_url,
                ssh: found.ssh_url,
            }),
            Ok(None) => Err(failed(OPERATION, None, INVALID_REPOSITORY, None)),
            Err(error) => {
                let missing = format!(
                    "Repository {} was not found. Check the owner and name and try again.",
                    locator.name_with_owner()
                );
                Err(failure(OPERATION, None, &missing, &error))
            }
        }
    }

    async fn remote_url(&self, cwd: &str, remote: &str) -> Option<String> {
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        repo.remote_url(remote).await
    }

    fn repository_key(&self, url: &str) -> String {
        let key = crate::origin::on_git_host(remote::normalize_url(url));
        // Azure DevOps spells one repository in several ways.
        talia_fold::azure_key(&key.to_lowercase()).unwrap_or(key)
    }

    fn is_ssh(&self, url: &str) -> bool {
        remote::is_ssh(url)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Arc;

    use talia_git::{GitDriver, GitSettings};
    use talia_prims::{SystemClock, SystemRandom, Uuids};

    use super::{At, BranchLookup, Locator, Reference, parse, remote_for};
    use crate::github::{Endpoints, GhProcess, GitHub, GitHubConfig, NoSettings};

    fn git(folder: &Path, args: &[&str]) -> String {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(folder)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "A")
            .env("GIT_AUTHOR_EMAIL", "a@example.test")
            .env("GIT_COMMITTER_NAME", "A")
            .env("GIT_COMMITTER_EMAIL", "a@example.test")
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    }

    /// Fetching a pull request's head and switching to it: what git refuses
    /// leaves no branch behind.
    #[tokio::test]
    async fn a_refused_checkout_of_a_fetched_head_leaves_no_branch() {
        let home = tempfile::tempdir().unwrap();
        let (source, folder) = (home.path().join("source"), home.path().join("app"));
        for one in [&source, &folder] {
            std::fs::create_dir(one).unwrap();
            git(one, &["init", "-q", "-b", "trunk"]);
            git(one, &["commit", "-q", "--allow-empty", "-m", "one"]);
        }
        std::fs::write(source.join("added"), "theirs").unwrap();
        git(&source, &["add", "added"]);
        git(&source, &["commit", "-q", "-m", "two"]);
        git(&source, &["update-ref", "refs/pull/4/head", "HEAD"]);
        std::fs::write(folder.join("added"), "mine").unwrap();

        let env = HashMap::from([
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            (
                "HOME".to_owned(),
                home.path().to_string_lossy().into_owned(),
            ),
            ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ]);
        let vars = env
            .iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect::<Vec<(std::ffi::OsString, _)>>();
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
        let settings = GitSettings::new(vars.iter().cloned().collect());
        let driver = GitDriver::new(settings, Arc::new(uuids));
        let github = GitHub::new(GitHubConfig {
            gh: GhProcess {
                program: "gh".into(),
                env: vars,
                cwd: home.path().to_owned(),
            },
            clock: Arc::new(SystemClock::new()),
            settings: Arc::new(NoSettings),
            endpoints: Arc::new(|_| Endpoints {
                rest: "http://127.0.0.1:9".to_owned(),
                graphql: "http://127.0.0.1:9".to_owned(),
            }),
        });
        let lookup = BranchLookup::new(driver, github, env);
        let cwd = folder.to_string_lossy().into_owned();
        let from = source.to_string_lossy().into_owned();
        let what = [from.as_str(), "refs/pull/4/head"];
        let at = || At {
            operation: "checkoutChangeRequest",
            reference: "4",
        };
        let refused = lookup.check_out_fetched(&cwd, &what, "pulls/4", at()).await;
        assert!(refused.is_err());
        assert_eq!(git(&folder, &["branch", "--list", "pulls/4"]), "");

        std::fs::remove_file(folder.join("added")).unwrap();
        let done = lookup.check_out_fetched(&cwd, &what, "pulls/4", at());
        done.await.unwrap();
        assert_eq!(git(&folder, &["branch", "--show-current"]), "pulls/4");
        assert_eq!(
            std::fs::read_to_string(folder.join("added")).unwrap(),
            "theirs"
        );
    }

    fn acme(name: &str) -> Locator {
        Locator {
            host: "github.com".to_owned(),
            owner: "acme".to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn references() {
        assert_eq!(parse(" #12 "), Reference::Number(12));
        assert_eq!(parse("012"), Reference::Branch("012".to_owned()));
        assert_eq!(
            parse("https://GitHub.com/acme/site/pull/7/files?w=1"),
            Reference::Url(acme("site"), 7)
        );
        let issue = "https://github.com/acme/site/issues/7";
        assert_eq!(parse(issue), Reference::Branch(issue.to_owned()));
        assert_eq!(parse("feat/x"), Reference::Branch("feat/x".to_owned()));
    }

    #[test]
    fn remotes_of_a_repository() {
        let listing = "work\tgit@github.com-work:Acme/site.git (fetch)\n\
                       other\thttps://example.com/acme/site (fetch)\n";
        let found = remote_for(listing, &acme("site"), "acme/Site");
        assert_eq!(found.as_deref(), Some("work"));
        assert_eq!(remote_for(listing, &acme("site"), "octo/site"), None);
    }
}
