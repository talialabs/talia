//! Azure DevOps for the branch lookup, for a pull request somebody named and for
//! the git menu (`listPullRequests`, `getPullRequest`, `createPullRequest` and
//! `getDefaultBranch` of `AzureDevOpsCli`, and the checkout of
//! `AzureDevOpsSourceControlProvider`).

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::{GitRefName, NonBlankString};
use talia_contracts_rpc::VcsSwitchRefInput;
use talia_kernel::{ForgeFailure, NamedPullRequest};
use url::Url;

use super::head::Forge;
use super::repo::Repo;
use super::{BranchLookup, HeadPullRequest, Wanted};
use crate::azure::{Az, AzError, MAX_BYTES, option, scope_of, words};
use crate::azure_json::{Record, record, records};
use crate::github::State;
use crate::remote::encode_component;

const FORK: &str = "Checking out an Azure DevOps pull request from a fork is not supported.";

static ID_IN_PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:pullrequest|pull-request|pull|_pulls?)/([0-9]+)(?:[^0-9].*)?$").ok()
});

/// `normalizeChangeRequestId`: `None` for what is no number, as `az` would read
/// `@path` as a file and `-x` as an option.
fn id_of(reference: &str) -> Option<&str> {
    let trimmed = talia_prims::js::trim(reference);
    let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let found = ID_IN_PATH
        .as_ref()
        .and_then(|id| id.captures(trimmed)?.get(1));
    let id = found.map_or(trimmed, |id| id.as_str());
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

/// The host of an address, lowercase.
fn host_of(reference: &str) -> Option<String> {
    let url = Url::parse(talia_prims::js::trim(reference)).ok()?;
    Some(url.host_str()?.to_lowercase())
}

fn azure_host(host: &str) -> bool {
    host == "dev.azure.com" || host.ends_with(".visualstudio.com")
}

fn head_pull_request(record: Record) -> Option<HeadPullRequest> {
    Some(HeadPullRequest {
        number: i64::try_from(record.number).ok()?,
        title: record.title,
        url: record.url,
        base_ref: record.base_ref,
        head_ref: record.head_ref,
        head_sha: record.head_sha,
        state: match record.state {
            "merged" => State::Merged,
            "closed" => State::Closed,
            _ => State::Open,
        },
        is_draft: record.is_draft,
        updated_at: record.updated_at,
        closed_at: record.closed_at,
        merged_at: record.merged_at,
        is_cross_repository: Some(record.is_cross_repository),
        head_repository: None,
        head_owner: None,
    })
}

/// The failure as the provider reports it.
pub(super) fn refused(
    operation: &'static str,
    reference: Option<&str>,
    error: AzError,
) -> ForgeFailure {
    let detail = error.to_string();
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.clone(),
        reason: match error.reason() {
            "failed" => None,
            reason => Some(reason),
        },
        cause: Some(("AzureDevOpsCliError", detail)),
    }
}

/// A git step of a checkout failed. What git said stays in the log.
fn not_checked_out(reference: &str, error: &talia_git::Error) -> ForgeFailure {
    tracing::warn!(%error, "could not check out an Azure DevOps pull request");
    ForgeFailure {
        operation: "checkoutChangeRequest",
        reference: Some(reference.to_owned()),
        detail: "Failed to check out change request.".to_owned(),
        reason: None,
        cause: Some((error.tag(), error.to_string())),
    }
}

async fn show(
    az: &Az,
    cwd: &str,
    remote: Option<&str>,
    reference: &str,
) -> Result<HeadPullRequest, AzError> {
    let id = id_of(reference).ok_or(AzError::NotFound)?;
    let mut args = words(["repos", "pr", "show", "--detect", "true", "--id", id]);
    args.extend(crate::azure::AS_JSON.map(str::to_owned));
    let printed = az.run(cwd, remote, args, None, MAX_BYTES).await?;
    let found = serde_json::from_str(&printed).ok();
    let found = found.and_then(|raw| head_pull_request(record(&raw)?));
    found.ok_or(AzError::Unreadable("getPullRequest"))
}

impl BranchLookup {
    /// The pull requests of one head branch.
    pub(super) async fn azure_list(
        &self,
        repo: &Repo<'_>,
        forge: &Forge,
        selector: &str,
        wanted: Wanted,
        limit: u32,
    ) -> Result<Vec<HeadPullRequest>, AzError> {
        let az = self.az.as_ref().ok_or(AzError::Missing)?;
        // Azure filters by a source branch with no owner.
        if selector.contains(':') {
            return Ok(Vec::new());
        }
        let branch = talia_prims::js::trim(selector);
        // `az` puts this in the query string unescaped; it checks these
        // prefixes before it builds the request.
        let prefix = ["refs/heads/", "refs/pull/", "refs/tags/"]
            .into_iter()
            .find(|prefix| branch.starts_with(prefix))
            .unwrap_or_default();
        let branch = encode_component(branch.strip_prefix(prefix).unwrap_or(branch));
        let status = match wanted {
            Wanted::Open => "active",
            Wanted::All => "all",
        };
        let mut args = words(["repos", "pr", "list", "--detect", "true"]);
        args.push(format!("--source-branch={prefix}{branch}"));
        args.extend(words(["--status", status, "--top"]));
        args.push(limit.to_string());
        args.extend(crate::azure::AS_JSON.map(str::to_owned));
        let cwd = repo.folder().to_string_lossy();
        let remote = Some(forge.remote_url.as_str());
        let printed = az.run(&cwd, remote, args, None, 16 * MAX_BYTES).await?;
        if printed.is_empty() {
            return Ok(Vec::new());
        }
        let found = records(&printed).ok_or(AzError::Unreadable("listPullRequests"))?;
        Ok(found.into_iter().filter_map(head_pull_request).collect())
    }

    /// Whether Azure DevOps is asked about `reference` in the checkout at
    /// `cwd`: a pull request's address there, or else what the checkout is on.
    pub(super) async fn of_an_azure(&self, cwd: &str, repo: &Repo<'_>, reference: &str) -> bool {
        if self.az.is_none() {
            return false;
        }
        match host_of(reference) {
            Some(host) if azure_host(&host) => return true,
            Some(host) if matches!(&*host, "github.com" | "gitlab.com" | "codeberg.org") => {
                return false;
            }
            _ => {}
        }
        let forge = self.forge(cwd, repo, None).await;
        forge.is_some_and(|forge| forge.kind == "azure-devops")
    }

    /// The remote that scopes `az`, and its name.
    async fn azure_remote(&self, cwd: &str, repo: &Repo<'_>) -> (Option<String>, Option<String>) {
        let forge = self.forge(cwd, repo, None).await;
        let Some(forge) = forge.filter(|forge| forge.kind == "azure-devops") else {
            return (None, None);
        };
        let remotes = self.git.list_remotes(Path::new(cwd)).await;
        let name = remotes.ok().and_then(|remotes| {
            let found = remotes.into_iter().find(|r| r.url == forge.remote_url);
            found.map(|remote| remote.name)
        });
        (Some(forge.remote_url), name)
    }

    pub(super) async fn azure_pull_request(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure> {
        let failed = |error| refused("getChangeRequest", Some(reference), error);
        let az = self.az.as_ref().ok_or_else(|| failed(AzError::Missing))?;
        let (remote, _) = self.azure_remote(cwd, repo).await;
        let found = show(az, cwd, remote.as_deref(), reference).await;
        let found = found.map_err(failed)?;
        Ok(NamedPullRequest {
            number: found.number,
            title: found.title,
            url: found.url,
            base: found.base_ref,
            head: found.head_ref,
            state: found.state.text(),
            head_sha: found.head_sha,
            cross_repository: found.is_cross_repository.unwrap_or_default(),
            head_repository: None,
            head_owner: None,
        })
    }

    /// Checks the pull request's branch out in the folder itself. A branch that
    /// is there is only switched to, so that no commit of it is lost.
    pub(super) async fn azure_check_out(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<(), ForgeFailure> {
        const OPERATION: &str = "checkoutChangeRequest";
        let folder = Path::new(cwd);
        let failed = |error| refused(OPERATION, Some(reference), error);
        let failed_git = |error: talia_git::Error| not_checked_out(reference, &error);
        let not_done = |detail: &str| ForgeFailure {
            operation: OPERATION,
            reference: Some(reference.to_owned()),
            detail: detail.to_owned(),
            reason: None,
            cause: None,
        };
        let az = self.az.as_ref().ok_or_else(|| failed(AzError::Missing))?;
        let (url, name) = self.azure_remote(cwd, repo).await;
        let found = show(az, cwd, url.as_deref(), reference).await;
        let found = found.map_err(failed)?;
        // `az repos pr checkout` ignores git failures and can merge the pull
        // request into the current branch, so git does it here.
        if found.is_cross_repository == Some(true) {
            return Err(not_done(FORK));
        }
        let branch = &found.head_ref;
        let remote = name.unwrap_or_else(|| "origin".to_owned());
        let held = self.git.list_local_branch_names(folder).await;
        if held.map_err(failed_git)?.contains(branch) {
            self.git
                .fetch_tracking_branch(folder, &remote, branch)
                .await
                .map_err(failed_git)?;
        } else {
            self.git
                .fetch_into_local_branch(folder, &remote, branch, branch)
                .await
                .map_err(failed_git)?;
        }
        let (Ok(folder_name), Ok(ref_name)) =
            (NonBlankString::new(cwd), GitRefName::new(&**branch))
        else {
            return Err(not_done("Failed to check out change request."));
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
}

/// A pull request to open, of `head` into `base`.
pub(super) struct NewPull<'a> {
    pub head: &'a str,
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

/// A full ref keeps a branch named `@...` from reading as a file; `az` takes
/// either form.
fn branch_ref(name: &str) -> String {
    match name.starts_with('@') {
        true => format!("refs/heads/{name}"),
        false => name.to_owned(),
    }
}

impl BranchLookup {
    pub(super) async fn azure_create(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        new: NewPull<'_>,
    ) -> Result<(), ForgeFailure> {
        // Azure names a branch of the repository alone, without an owner.
        let source = new.head.split_once(':').map_or(new.head, |(_, name)| name);
        let failed = |error| refused("createChangeRequest", Some(new.head), error);
        let az = self.az.as_ref().ok_or_else(|| failed(AzError::Missing))?;
        let (remote, _) = self.azure_remote(cwd, repo).await;
        let unwritten = |error: std::io::Error| {
            tracing::warn!(%error, "could not write a pull request's description");
            failed(AzError::Failed)
        };
        let folder = tempfile::Builder::new().prefix("t3-azure-body-").tempdir();
        let folder = folder.map_err(unwritten)?;
        let body = folder.path().join("body.md");
        tokio::fs::write(&body, new.body).await.map_err(unwritten)?;
        let mut args = words(["repos", "pr", "create", "--only-show-errors"]);
        args.extend(words(["--detect", "true"]));
        args.push(format!("--target-branch={}", branch_ref(new.base)));
        args.push(format!("--source-branch={}", branch_ref(source)));
        let (title, stdin) = option("--title", new.title);
        args.push(title);
        // Joined: `az` expands a separate `@file` value again, so a body of
        // `@path` would read that file.
        args.push(format!("--description=@{}", body.to_string_lossy()));
        if new.draft {
            args.extend(words(["--draft", "true"]));
        }
        let done = az.run(cwd, remote.as_deref(), args, stdin.as_deref(), MAX_BYTES);
        done.await.map(drop).map_err(failed)
    }

    pub(super) async fn azure_default_branch(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
    ) -> Result<Option<String>, ForgeFailure> {
        let failed = |error| refused("getDefaultBranch", None, error);
        let az = self.az.as_ref().ok_or_else(|| failed(AzError::Missing))?;
        let (remote, _) = self.azure_remote(cwd, repo).await;
        let Some(scope) = remote.as_deref().and_then(scope_of) else {
            return Ok(None);
        };
        let mut args = words(["repos", "show", "--detect", "true"]);
        // Read off an address, a name cannot start with `@`.
        args.push(format!("--repository={}", scope.repository));
        args.extend(crate::azure::AS_JSON.map(str::to_owned));
        let printed = az.run(cwd, remote.as_deref(), args, None, MAX_BYTES);
        let printed = printed.await.map_err(failed)?;
        let found: serde_json::Value = serde_json::from_str(&printed)
            .map_err(|_| failed(AzError::Unreadable("getDefaultBranch")))?;
        let branch = found["defaultBranch"].as_str().unwrap_or_default();
        let branch = branch.trim_ascii();
        let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        Ok((!branch.is_empty()).then(|| branch.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::id_of;

    #[test]
    fn what_names_a_pull_request() {
        assert_eq!(id_of(" #12 "), Some("12"));
        let address = "https://dev.azure.com/acme/platform/_git/web/pullrequest/5?_a=files";
        assert_eq!(id_of(address), Some("5"));
        assert_eq!(id_of("feature/4"), None);
        assert_eq!(id_of("--help"), None);
        assert_eq!(id_of("@/etc/passwd"), None);
    }
}
