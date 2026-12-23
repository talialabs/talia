//! Opening a pull request of a branch, for the git actions
//! (`findOpenPr`, `createChangeRequest` and `getDefaultBranch` of the GitHub
//! provider, and its `fromGitHubApiError`).

use async_trait::async_trait;
use serde_json::json;
use talia_kernel::{ForgeFailure, OpenPullRequest, PublishedHead, PullRequestCreation};
use talia_prims::DateTimeUtc;

use super::azure::{NewPull as AzurePull, refused as of_azure};
use super::head::{self, Forge, HeadContext, Query};
use super::origin::refused as of_origin;
use super::repo::Repo;
use super::{BranchLookup, PAGE};
use crate::forgejo::ForgejoError;
use crate::forgejo_branch::NewPull;
use crate::github::{
    Context, CredentialError, GitHubError, HeadPullRequest, Method, RestRequest, Wanted,
};
use crate::gitlab::GlabError;
use crate::repository::Locator;

const STAKES: &str = crate::github::ACCESS_HINT_STAKES;

/// What a repository GitHub does not show is called.
pub(super) fn unreadable(locator: &Locator) -> String {
    format!(
        "GitHub could not find the repository {} on {}, or the credential cannot see it.",
        locator.name_with_owner(),
        locator.host
    )
}

/// `rateLimitReset`
fn reset(retry_at: Option<i64>) -> String {
    match retry_at.and_then(DateTimeUtc::from_millis) {
        Some(time) => {
            let iso = time.format_iso();
            let seconds = iso.get(..19).unwrap_or(&iso).replacen('T', " ", 1);
            format!("at {seconds} UTC")
        }
        None => "when the limit resets".to_owned(),
    }
}

/// `fromGitHubApiError` as the provider's error.
pub(super) fn failure(
    operation: &'static str,
    reference: Option<&str>,
    not_found: &str,
    error: &GitHubError,
) -> ForgeFailure {
    let message = error.to_string();
    let said = || match message.trim() {
        "" => "GitHub request failed.".to_owned(),
        said => said.to_owned(),
    };
    let (detail, reason) = match error {
        GitHubError::Credential(CredentialError::CliMissing { .. }) => (
            "No GitHub credential on the server. Set GH_TOKEN, or install the GitHub CLI and run \
             `gh auth login`."
                .to_owned(),
            Some("missing-tool"),
        ),
        GitHubError::Credential(
            CredentialError::NotSignedIn { .. }
            | CredentialError::HostDisabled { .. }
            | CredentialError::SecretUnresolved { .. }
            | CredentialError::AppSession { .. },
        ) => (message.clone(), Some("unauthenticated")),
        GitHubError::Credential(
            CredentialError::CliFailed { .. } | CredentialError::CliTimeout { .. },
        ) => (said(), None),
        GitHubError::Authentication { .. } => (
            "GitHub is not authenticated. Run `gh auth login` (or set GH_TOKEN) and retry."
                .to_owned(),
            Some("unauthenticated"),
        ),
        GitHubError::RateLimit { retry_at, .. } => (
            format!(
                "GitHub API rate limit exceeded. Requests resume {}.",
                reset(*retry_at)
            ),
            Some("rate-limited"),
        ),
        GitHubError::Paused { retry_at, .. } => (
            format!(
                "GitHub API rate limit exceeded. Requests resume {}.",
                reset(Some(*retry_at))
            ),
            Some("rate-limited"),
        ),
        GitHubError::NotFound { .. } => (
            match error.access_hint() {
                None => not_found.to_owned(),
                Some(hint) => format!("{not_found} {hint} {STAKES}"),
            },
            Some("not-found"),
        ),
        GitHubError::Response { status, .. } => {
            let reason = if error.is_forbidden() {
                Some("forbidden")
            } else {
                (*status == 422).then_some("invalid")
            };
            (said(), reason)
        }
        GitHubError::Request { .. } => (said(), Some("unreachable")),
    };
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail,
        reason,
        cause: Some((error.tag(), message)),
    }
}

pub(super) fn of_gitlab(
    operation: &'static str,
    reference: Option<&str>,
    error: GlabError,
) -> ForgeFailure {
    let detail = match (error, reference) {
        (GlabError::NotFound, Some(named)) => format!(
            "Merge request {named} was not found. Check the MR number or URL and try again."
        ),
        _ => error.to_string(),
    };
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.clone(),
        reason: match error {
            GlabError::Missing => Some("missing-tool"),
            GlabError::SignedOut => Some("unauthenticated"),
            GlabError::NotFound => Some("not-found"),
            GlabError::Failed | GlabError::Unreadable | GlabError::RateLimited => None,
        },
        cause: Some((error.tag(), detail)),
    }
}

pub(super) fn of_forgejo(
    operation: &'static str,
    reference: Option<&str>,
    error: &ForgejoError,
) -> ForgeFailure {
    let detail = error.to_string();
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.clone(),
        reason: match error {
            ForgejoError::Missing | ForgejoError::WrongCli(_) => Some("missing-tool"),
            ForgejoError::SignedOut | ForgejoError::Unauthenticated(_) | ForgejoError::NoLogin => {
                Some("unauthenticated")
            }
            ForgejoError::NotFound => Some("not-found"),
            _ => None,
        },
        cause: Some(("ForgejoCliError", detail)),
    }
}

/// A failure of our own, before anything was asked.
pub(super) fn nowhere(
    operation: &'static str,
    reference: Option<&str>,
    host: &str,
) -> ForgeFailure {
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: format!(
            "No GitHub repository on {host} was found among this checkout's git remotes."
        ),
        reason: None,
        cause: None,
    }
}

fn context_of(head: &PublishedHead) -> HeadContext {
    HeadContext {
        local_branch: head.local_branch.clone(),
        head_branch: head.head_branch.clone(),
        head_selectors: head.selectors.clone(),
        remote_name: head.remote_name.clone(),
        head_remote_key: None,
        head_repository: head.repository.clone(),
        head_owner: head.owner.clone(),
        is_cross_repository: head.cross_repository,
    }
}

impl BranchLookup {
    /// Whether requests about the folder go to GitLab.
    async fn on_gitlab(&self, cwd: &str, repo: &Repo<'_>, remote: Option<&str>) -> bool {
        let forge = self.forge(cwd, repo, remote).await;
        forge.is_some_and(|forge| forge.kind == "gitlab")
    }

    async fn on_bitbucket(&self, cwd: &str, repo: &Repo<'_>, remote: Option<&str>) -> bool {
        let forge = self.forge(cwd, repo, remote).await;
        forge.is_some_and(|forge| forge.kind == "bitbucket")
    }

    /// The remote's address, when requests about the folder go to GitCafe.
    async fn on_cafe(&self, cwd: &str, repo: &Repo<'_>, remote: Option<&str>) -> Option<String> {
        let forge = self.forge(cwd, repo, remote).await?;
        (forge.kind == super::gitcafe::KIND).then_some(forge.remote_url)
    }

    async fn on_tanstack(&self, cwd: &str, repo: &Repo<'_>, remote: Option<&str>) -> bool {
        let forge = self.forge(cwd, repo, remote).await;
        forge.is_some_and(|forge| forge.kind == "tanstack-source")
    }

    /// The remote's address, when requests about the folder go to Forgejo.
    pub(super) async fn on_forgejo(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        remote: Option<&str>,
    ) -> Option<String> {
        let forge = self.forge(cwd, repo, remote).await?;
        (forge.kind == "forgejo").then_some(forge.remote_url)
    }

    /// The forge, when requests about the folder go to Azure DevOps.
    async fn azure_forge(&self, cwd: &str, repo: &Repo<'_>, remote: Option<&str>) -> Option<Forge> {
        let forge = self.forge(cwd, repo, remote).await?;
        (forge.kind == "azure-devops").then_some(forge)
    }

    /// The forge and repository requests about `head` go to.
    pub(super) async fn destination(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        remote: Option<&str>,
    ) -> Result<(Forge, Locator), String> {
        let Some(forge) = self.forge(cwd, repo, remote).await else {
            return Err("github.com".to_owned());
        };
        match head::listing_repository(repo, &forge).await {
            Some(locator) => Ok((forge, locator)),
            None => Err("github.com".to_owned()),
        }
    }
}

fn opened(found: HeadPullRequest) -> OpenPullRequest {
    OpenPullRequest {
        number: found.number,
        title: found.title,
        url: found.url,
        base: found.base_ref,
        head: found.head_ref,
        draft: found.is_draft,
    }
}

#[async_trait]
impl PullRequestCreation for BranchLookup {
    /// The lookups alone hold no listings to read again.
    async fn pushed(&self, _project: &str) {}

    async fn published_head(
        &self,
        cwd: &str,
        branch: &str,
        upstream_ref: Option<&str>,
        remote_name: Option<&str>,
    ) -> PublishedHead {
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        let query = Query {
            branch,
            upstream_ref,
            default_branch: None,
            remote_name,
        };
        let found = head::resolve_head(&repo, query).await;
        PublishedHead {
            local_branch: found.local_branch,
            head_branch: found.head_branch,
            selectors: found.head_selectors,
            remote_name: found.remote_name,
            repository: found.head_repository,
            owner: found.head_owner,
            cross_repository: found.is_cross_repository,
        }
    }

    async fn open_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: Option<&str>,
    ) -> Result<Option<OpenPullRequest>, ForgeFailure> {
        const OPERATION: &str = "listChangeRequests";
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        let context = context_of(head);
        let gitlab = self
            .on_gitlab(cwd, &repo, head.remote_name.as_deref())
            .await;
        let forgejo = self
            .on_forgejo(cwd, &repo, head.remote_name.as_deref())
            .await;
        let bitbucket = self
            .on_bitbucket(cwd, &repo, head.remote_name.as_deref())
            .await;
        let azure = self
            .azure_forge(cwd, &repo, head.remote_name.as_deref())
            .await;
        let tanstack = self
            .on_tanstack(cwd, &repo, head.remote_name.as_deref())
            .await;
        let cafe = self.on_cafe(cwd, &repo, head.remote_name.as_deref()).await;
        let origin = self
            .origin_forge(cwd, &repo, head.remote_name.as_deref())
            .await;
        for selector in super::selectors(&context, None) {
            if let Some(forge) = &origin {
                let listed = self
                    .origin_list(&repo, forge, &selector, Wanted::Open, PAGE)
                    .await
                    .map_err(|error| of_origin(OPERATION, Some(&selector), &error))?;
                let found = listed.into_iter().find(|pr| {
                    head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
                });
                if let Some(found) = found {
                    return Ok(Some(opened(found)));
                }
                continue;
            }
            if bitbucket {
                let listed = self
                    .bitbucket_list(&repo, &selector, Wanted::Open, PAGE)
                    .await
                    .map_err(|error| super::bitbucket::not_listed(&selector, &error))?;
                let found = listed.into_iter().find(|pr| {
                    head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
                });
                if let Some(found) = found {
                    return Ok(Some(opened(found)));
                }
                continue;
            }
            if let Some(url) = &cafe {
                let listed = self.cafe_list(url, &selector, Wanted::Open, PAGE).await?;
                let found = listed.into_iter().find(|pr| {
                    head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
                });
                if let Some(found) = found {
                    return Ok(Some(opened(found)));
                }
                continue;
            }
            if tanstack {
                let listed = self
                    .tanstack_list(&repo, &selector, Wanted::Open, PAGE)
                    .await?;
                let found = listed.into_iter().find(|pr| {
                    head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
                });
                if let Some(found) = found {
                    return Ok(Some(opened(found)));
                }
                continue;
            }
            if let Some(forge) = &azure {
                let listed = self
                    .azure_list(&repo, forge, &selector, Wanted::Open, PAGE)
                    .await
                    .map_err(|error| of_azure(OPERATION, Some(&selector), error))?;
                let found = listed.into_iter().find(|pr| {
                    head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
                });
                if let Some(found) = found {
                    return Ok(Some(opened(found)));
                }
                continue;
            }
            if let Some(remote) = &forgejo {
                let listed = self
                    .gt
                    .pull_requests(cwd, remote, &selector, true, PAGE as usize)
                    .await
                    .map_err(|error| of_forgejo(OPERATION, Some(&selector), &error))?;
                let found = listed.into_iter().find(|pr| {
                    head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
                });
                if let Some(found) = found {
                    return Ok(Some(opened(found)));
                }
                continue;
            }
            if gitlab {
                // A whole page: GitLab lists a branch's name in every fork, and
                // the head and the base are told apart here.
                let listed = self
                    .glab
                    .merge_requests(cwd, &selector, Wanted::Open, PAGE)
                    .await
                    .map_err(|error| of_gitlab(OPERATION, Some(&selector), error))?;
                let found = listed.into_iter().find(|pr| {
                    head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
                });
                if let Some(found) = found {
                    return Ok(Some(opened(found)));
                }
                continue;
            }
            let (_, locator) = self
                .destination(cwd, &repo, head.remote_name.as_deref())
                .await
                .map_err(|host| nowhere(OPERATION, Some(&selector), &host))?;
            let listed = self
                .github
                .pull_requests_by_head(&locator, &selector, Wanted::Open, PAGE, true)
                .await
                .map_err(|error| {
                    failure(OPERATION, Some(&selector), &unreadable(&locator), &error)
                })?;
            let found = listed.into_iter().find(|pr| {
                head::matches(pr, &context) && base.is_none_or(|base| pr.base_ref == base)
            });
            if let Some(found) = found {
                return Ok(Some(opened(found)));
            }
        }
        Ok(None)
    }

    async fn default_branch(&self, cwd: &str) -> Result<Option<String>, ForgeFailure> {
        const OPERATION: &str = "getDefaultBranch";
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        if self.azure_forge(cwd, &repo, None).await.is_some() {
            return self.azure_default_branch(cwd, &repo).await;
        }
        if self.origin_forge(cwd, &repo, None).await.is_some() {
            return self.origin_default_branch(cwd, &repo).await;
        }
        if self.on_gitlab(cwd, &repo, None).await {
            let found = self.glab.default_branch(cwd).await;
            return found.map_err(|error| of_gitlab(OPERATION, None, error));
        }
        if self.on_bitbucket(cwd, &repo, None).await {
            return self.bitbucket_default_branch(cwd, &repo).await;
        }
        if self.on_tanstack(cwd, &repo, None).await {
            return self.tanstack_default_branch(cwd, &repo).await;
        }
        if self.on_cafe(cwd, &repo, None).await.is_some() {
            return self.cafe_default_branch(cwd, &repo).await;
        }
        if let Some(remote) = self.on_forgejo(cwd, &repo, None).await {
            let found = self.gt.default_branch(cwd, &remote).await;
            return found.map_err(|error| of_forgejo(OPERATION, None, &error));
        }
        let (_, locator) = self
            .destination(cwd, &repo, None)
            .await
            .map_err(|host| nowhere(OPERATION, None, &host))?;
        let name = locator.name_with_owner();
        let context = Context::new(&locator.host, "getRepository")
            .repository(&name)
            .interactive(true);
        let path = format!("repos/{name}");
        let response = self
            .github
            .rest(&context, RestRequest::get(path))
            .await
            .map_err(|error| failure(OPERATION, None, &unreadable(&locator), &error))?;
        let repository = response.json().unwrap_or_default();
        let branch = repository["default_branch"].as_str().unwrap_or_default();
        let branch = branch.trim_ascii();
        Ok((!branch.is_empty()).then(|| branch.to_owned()))
    }

    async fn create_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure> {
        self.open(cwd, head, base, title, body, false).await
    }

    async fn create_draft_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure> {
        self.open(cwd, head, base, title, body, true).await
    }
}

impl BranchLookup {
    async fn open(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<(), ForgeFailure> {
        const OPERATION: &str = "createChangeRequest";
        let selector = match &head.owner {
            Some(owner) if head.cross_repository && !head.head_branch.is_empty() => {
                format!("{owner}:{}", head.head_branch)
            }
            _ => head.head_branch.clone(),
        };
        let repo = Repo::new(&self.git, cwd, &self.environment, &self.ids);
        if self.azure_forge(cwd, &repo, None).await.is_some() {
            let new = AzurePull {
                head: &selector,
                base,
                title,
                body,
                draft,
            };
            return self.azure_create(cwd, &repo, new).await;
        }
        if self.origin_forge(cwd, &repo, None).await.is_some() {
            let new = AzurePull {
                head: &selector,
                base,
                title,
                body,
                draft,
            };
            return self.origin_create(cwd, &repo, new).await;
        }
        if self.on_gitlab(cwd, &repo, None).await {
            let done = self.glab.create(cwd, head, base, title, body, draft).await;
            return done.map_err(|error| of_gitlab(OPERATION, Some(&selector), error));
        }
        if self.on_bitbucket(cwd, &repo, None).await {
            return self
                .bitbucket_create(cwd, &repo, &selector, base, title, body)
                .await;
        }
        if self.on_tanstack(cwd, &repo, None).await {
            let from = head.repository.as_deref().filter(|_| head.cross_repository);
            return self
                .tanstack_create(cwd, &repo, &selector, from, base, title, body, draft)
                .await;
        }
        if self.on_cafe(cwd, &repo, None).await.is_some() {
            let from = head.repository.as_deref().filter(|_| head.cross_repository);
            return self
                .cafe_create(cwd, &repo, &selector, from, base, title, body)
                .await;
        }
        if let Some(remote) = self.on_forgejo(cwd, &repo, None).await {
            let new = NewPull {
                head: &selector,
                base,
                title,
                body,
                draft,
            };
            let done = self.gt.create(cwd, &remote, new).await;
            return done.map_err(|error| of_forgejo(OPERATION, Some(&selector), &error));
        }
        let (_, locator) = self
            .destination(cwd, &repo, None)
            .await
            .map_err(|host| nowhere(OPERATION, Some(&selector), &host))?;
        let name = locator.name_with_owner();
        let context = Context::new(&locator.host, "createPullRequest")
            .repository(&name)
            .interactive(true);
        let mut fields = json!({
            "base": base,
            "head": selector,
            "title": title,
            "body": body,
            // As `gh` does; the API's default is not documented.
            "maintainer_can_modify": true,
        });
        if draft {
            fields["draft"] = true.into();
        }
        let request = RestRequest::new(Method::POST, format!("repos/{name}/pulls")).body(fields);
        self.github
            .rest(&context, request)
            .await
            .map(drop)
            .map_err(|error| failure(OPERATION, Some(&selector), &unreadable(&locator), &error))
    }
}
