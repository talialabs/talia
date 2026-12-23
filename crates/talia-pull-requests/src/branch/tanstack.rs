//! TanStack Source for the branch lookup, a pull request somebody named, its
//! checkout and opening one (`TanStackSourceSourceControlProvider.ts`). It has
//! no CLI for this: the API says what to fetch, and git does.

use std::path::Path;

use futures_util::stream::{self, StreamExt};
use serde_json::{Value, json};
use talia_contracts::{GitRefName, NonBlankString};
use talia_contracts_rpc::VcsSwitchRefInput;
use talia_kernel::{CloneUrls, ForgeFailure, NamedPullRequest};
use url::Url;

use super::repo::Repo;
use super::{BranchLookup, HeadPullRequest, Wanted};
use crate::github::State;
use crate::hosted::{Api, ApiError};
use crate::remote;
use crate::tanstack::{self, Client, HOST, KIND};
use crate::tanstack_json::{self as wire, Pull};
use crate::tanstack_repository;

/// Pull requests from one branch name, across forks, read in full when looking
/// one up.
const MAX_BRANCH_MATCHES: usize = 20;
const NO_REMOTE: &str = "No TanStack Source repository remote was found.";
const NOT_A_PULL: &str =
    "A TanStack Source pull request is a number or a source.tanstack.com pull request URL.";
const NOT_CHECKED_OUT: &str = "Could not check out the TanStack Source pull request.";
const OTHER_REPOSITORY: &str = "TanStack Source opens pull requests from a branch of the same \
     repository. Push the branch there first.";
const CHECKOUT: &str = "checkoutChangeRequest";
const GIT: &str = "TanStackSourceSourceControlProvider.checkoutChangeRequest";

fn refused(operation: &'static str, reference: Option<&str>, detail: &str) -> ForgeFailure {
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.to_owned(),
        reason: None,
        cause: Some(("TanStackSourceApiError", detail.to_owned())),
    }
}

/// A git step of a checkout failed. What git said stays in the log.
fn not_checked_out(reference: &str, error: &talia_git::Error) -> ForgeFailure {
    tracing::warn!(%error, "could not check out a TanStack Source pull request");
    refused(CHECKOUT, Some(reference), NOT_CHECKED_OUT)
}

/// Whether a branch name a host sent can be given to git as one.
pub(super) fn plain(branch: &str) -> bool {
    let odd = |c: char| c.is_whitespace() || c.is_control() || ":?*[\\^~".contains(c);
    !branch.is_empty()
        && !branch.starts_with(['-', '+', '/'])
        && !branch.ends_with('/')
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch.contains(odd)
}

/// A pull request as one of `repository`, the public one.
fn record(pull: &Pull, repository: &str) -> Option<HeadPullRequest> {
    let head_repository = pull.head_repo.as_deref().unwrap_or(repository);
    let head = wire::head_branch(&pull.row.head);
    // One synced from a GitHub fork names its head only by its pull ref.
    let cross = !head_repository.eq_ignore_ascii_case(repository) || head.starts_with("refs/");
    let updated = pull.merged_at.unwrap_or(pull.row.created_at);
    Some(HeadPullRequest {
        number: i64::try_from(pull.row.number).ok()?,
        title: pull.row.title.clone(),
        url: wire::pull_url(HOST, repository, pull.row.number),
        base_ref: pull.base.clone(),
        head_ref: head.to_owned(),
        head_sha: pull.head_sha.clone().filter(|sha| !sha.is_empty()),
        state: match pull.row.state {
            wire::State::Open => State::Open,
            wire::State::Closed => State::Closed,
            wire::State::Merged => State::Merged,
        },
        is_draft: pull.row.draft,
        updated_at: Some(updated as i64),
        closed_at: None,
        merged_at: None,
        is_cross_repository: Some(cross),
        head_repository: Some(head_repository.to_owned()),
        head_owner: head_repository.split('/').next().map(str::to_owned),
    })
}

/// A pull request somebody named.
struct Named {
    pull: Pull,
    /// The public repository it is one of.
    repository: String,
}

impl BranchLookup {
    /// The repository the checkout's TanStack Source remote names, a private
    /// companion as it is named, with that remote's address.
    async fn tanstack_checkout(&self, cwd: &str, repo: &Repo<'_>) -> Option<(String, String)> {
        let forge = self.forge(cwd, repo, None).await?;
        let forge = Some(forge).filter(|forge| forge.kind == KIND)?;
        let repository = tanstack::of_remote(&forge.remote_url)?;
        Some((repository, forge.remote_url))
    }

    /// Where the checkout's pull requests are: the public repository.
    async fn tanstack_target(&self, cwd: &str, repo: &Repo<'_>) -> Option<(&Api, String)> {
        let api = self.hosted.as_deref()?;
        let (repository, _) = self.tanstack_checkout(cwd, repo).await?;
        Some((api, tanstack::public_repository(&repository).to_owned()))
    }

    /// The pull requests of one head branch, the newest first.
    pub(super) async fn tanstack_list(
        &self,
        repo: &Repo<'_>,
        selector: &str,
        wanted: Wanted,
        limit: u32,
    ) -> Result<Vec<HeadPullRequest>, ForgeFailure> {
        let cwd = repo.folder().to_string_lossy();
        let selector = talia_prims::js::trim(selector);
        let failed = |detail: &str| refused("listChangeRequests", Some(selector), detail);
        let target = self.tanstack_target(&cwd, repo).await;
        let (api, repository) = target.ok_or_else(|| failed(NO_REMOTE))?;
        let api_failed = |error: ApiError| failed(&error.detail);
        let client = Client {
            api,
            host: HOST,
            repository: &repository,
        };
        // `owner:branch` names the branch of a fork; TanStack Source takes the
        // name.
        let (owner, branch) = match selector.split_once(':') {
            Some((owner, branch)) if !owner.is_empty() && !owner.contains(['/', ' ']) => {
                (Some(owner), talia_prims::js::trim(branch))
            }
            _ => (None, selector),
        };
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("head", branch);
            if matches!(wanted, Wanted::Open) {
                query.append_pair("state", "open");
            }
            query.finish()
        };
        let path = format!("{}/pulls?{query}", client.base().map_err(api_failed)?);
        let rows: wire::Rows = client.read(&path).await.map_err(api_failed)?;
        // A row names neither the base nor the head's repository.
        let numbers: Vec<u64> = rows
            .items
            .iter()
            .filter(|row| wire::head_branch(&row.head) == branch)
            .take(MAX_BRANCH_MATCHES)
            .map(|row| row.number)
            .collect();
        let pulls: Vec<Result<Pull, ApiError>> = stream::iter(numbers)
            .map(|number| async move { client.pull(number).await })
            .buffered(4)
            .collect()
            .await;
        let mut found = Vec::new();
        for pull in pulls {
            let record = record(&pull.map_err(api_failed)?, &repository);
            let owned = |record: &HeadPullRequest| {
                owner.is_none_or(|owner| {
                    let of = record.head_owner.as_deref();
                    of.is_some_and(|of| of.eq_ignore_ascii_case(owner))
                })
            };
            found.extend(record.filter(owned));
        }
        found.truncate(limit as usize);
        Ok(found)
    }

    async fn tanstack_named(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
        operation: &'static str,
    ) -> Result<Named, ForgeFailure> {
        let failed = |detail: &str| refused(operation, Some(reference), detail);
        let api = self.hosted.as_deref().ok_or_else(|| failed(NO_REMOTE))?;
        let (repository, number) = match tanstack::of_pull_url(reference) {
            Some(linked) => linked,
            None => {
                let target = self.tanstack_target(cwd, repo).await;
                let (_, repository) = target.ok_or_else(|| failed(NO_REMOTE))?;
                let text = talia_prims::js::trim(reference);
                let text = text.strip_prefix('#').unwrap_or(text);
                let number = tanstack::pull_number(text);
                (repository, number.ok_or_else(|| failed(NOT_A_PULL))?)
            }
        };
        let client = Client {
            api,
            host: HOST,
            repository: &repository,
        };
        let pull = client.pull(number).await;
        let pull = pull.map_err(|error| failed(&error.detail))?;
        Ok(Named { pull, repository })
    }

    /// Whether TanStack Source is asked about `reference` in the checkout at
    /// `cwd`: its own page's address, or else what the checkout is on.
    pub(super) async fn of_a_tanstack(&self, cwd: &str, repo: &Repo<'_>, reference: &str) -> bool {
        if self.hosted.is_none() {
            return false;
        }
        let url = Url::parse(talia_prims::js::trim(reference)).ok();
        if let Some(host) = url.as_ref().and_then(Url::host_str) {
            return host.eq_ignore_ascii_case(HOST);
        }
        let forge = self.forge(cwd, repo, None).await;
        forge.is_some_and(|forge| forge.kind == KIND)
    }

    pub(super) async fn tanstack_pull_request(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure> {
        const OPERATION: &str = "getChangeRequest";
        let named = self.tanstack_named(cwd, repo, reference, OPERATION).await?;
        let found = record(&named.pull, &named.repository).ok_or_else(|| {
            let detail = "TanStack Source returned an unreadable response.";
            refused(OPERATION, Some(reference), detail)
        })?;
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

    /// The branch a pull request of the checkout goes into unless another is
    /// named (`getDefaultBranch`).
    pub(super) async fn tanstack_default_branch(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
    ) -> Result<Option<String>, ForgeFailure> {
        let failed = |detail: &str| refused("getDefaultBranch", None, detail);
        let api = self.hosted.as_deref().ok_or_else(|| failed(NO_REMOTE))?;
        let checkout = self.tanstack_checkout(cwd, repo).await;
        let (repository, _) = checkout.ok_or_else(|| failed(NO_REMOTE))?;
        let found = tanstack_repository::read(api, &repository).await;
        let found = found.map_err(|error| failed(&error.detail))?;
        Ok(found.default_branch)
    }

    /// Opens a pull request, with one request that is not sent again.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn tanstack_create(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        selector: &str,
        head_repository: Option<&str>,
        base: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<(), ForgeFailure> {
        let failed = |detail: &str| refused("createChangeRequest", Some(selector), detail);
        let target = self.tanstack_target(cwd, repo).await;
        let (api, repository) = target.ok_or_else(|| failed(NO_REMOTE))?;
        let (owner, branch) = match selector.split_once(':') {
            Some((owner, branch)) => (Some(owner), branch),
            None => (None, selector),
        };
        let own = repository.split('/').next().unwrap_or_default();
        let elsewhere = head_repository.is_some_and(|head| {
            !tanstack::public_repository(head).eq_ignore_ascii_case(&repository)
        }) || owner.is_some_and(|owner| !owner.eq_ignore_ascii_case(own));
        if elsewhere {
            return Err(failed(OTHER_REPOSITORY));
        }
        let mut new = json!({ "title": title, "head": branch, "base": base });
        if !talia_prims::js::trim(body).is_empty() {
            new["body"] = Value::from(body);
        }
        if draft {
            new["draft"] = Value::from(true);
        }
        let client = Client {
            api,
            host: HOST,
            repository: &repository,
        };
        let path = client.base().map_err(|error| failed(&error.detail))?;
        let sent = client
            .send("POST", &format!("{path}/pulls"), Some(&new))
            .await;
        sent.map_err(|error| failed(tanstack::unclear(&error).unwrap_or(&error.detail)))
    }

    /// `getRepositoryCloneUrls` of a repository named on TanStack Source.
    pub(super) async fn tanstack_clone_urls(
        &self,
        repository: &str,
    ) -> Result<CloneUrls, ForgeFailure> {
        let failed = |detail: &str| refused("getRepositoryCloneUrls", None, detail);
        let api = self.hosted.as_deref().ok_or_else(|| failed(NO_REMOTE))?;
        let named = tanstack::named(repository);
        let named = named.ok_or_else(|| failed(tanstack_repository::NAMED))?;
        let found = tanstack_repository::read(api, &named).await;
        let found = found.map_err(|error| failed(&error.detail))?;
        Ok(CloneUrls {
            https: found.url.clone(),
            ssh: found.url,
        })
    }

    /// The checkout's remote of `repository`, added when there is none.
    async fn tanstack_remote(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        repository: &str,
        reference: &str,
    ) -> Result<String, ForgeFailure> {
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| not_checked_out(reference, &error);
        if let Some((found, remote_url)) = self.tanstack_checkout(cwd, repo).await
            && found.eq_ignore_ascii_case(repository)
        {
            let remotes = self.git.list_remotes(folder).await.map_err(failed_git)?;
            let named = remotes.into_iter().find(|remote| remote.url == remote_url);
            if let Some(named) = named {
                return Ok(named.name);
            }
        }
        let url = tanstack_repository::clone_url(repository);
        self.git
            .ensure_remote(folder, "source", &url, &remote::normalize_url)
            .await
            .map_err(failed_git)
    }

    /// What the setting `key` says now, if anything.
    async fn tanstack_setting(&self, cwd: &str, key: &str) -> talia_git::Result<Option<String>> {
        // An empty default: only a config that cannot be read fails.
        let args = ["config", "--default", "", "--get", key];
        let read = self.checkout_git(cwd, GIT, &args).await?;
        let read = talia_prims::js::trim(&read);
        Ok((!read.is_empty()).then(|| read.to_owned()))
    }

    /// Puts a setting of a branch back to what it said before.
    async fn tanstack_put_back(&self, cwd: &str, key: &str, older: Option<&str>) {
        let args = match older {
            Some(older) => vec!["config", key, older],
            None => vec!["config", "--unset", key],
        };
        // Unsetting what is not there fails too.
        if let Err(error) = self.checkout_git(cwd, GIT, &args).await
            && !matches!(self.tanstack_setting(cwd, key).await, Ok(None))
        {
            tracing::warn!(%error, key, "could not put a setting of a branch back");
        }
    }

    /// Puts the note of `branch` back to what it was, after the commits it was
    /// written for did not come. A branch that somebody else made since stays
    /// noted: it may hold them.
    async fn tanstack_unnote(&self, cwd: &str, branch: &str, held: bool, older: Option<&str>) {
        let folder = Path::new(cwd);
        if !held {
            let names = self.git.list_local_branch_names(folder).await;
            if names.map_or(true, |names| names.iter().any(|name| name == branch)) {
                return;
            }
        }
        let key = format!("branch.{branch}.talia-private");
        self.tanstack_put_back(cwd, &key, older).await;
    }

    /// Checks the pull request's branch out in the folder itself
    /// (`checkoutChangeRequest`). Its head is published as `refs/pull/<n>/head`;
    /// a private one has no such ref and is read from the companion.
    pub(super) async fn tanstack_check_out(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<(), ForgeFailure> {
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| not_checked_out(reference, &error);
        let failed = |detail: &str| refused(CHECKOUT, Some(reference), detail);
        let Named { pull, repository } =
            self.tanstack_named(cwd, repo, reference, CHECKOUT).await?;
        let found = record(&pull, &repository).ok_or_else(|| failed(NOT_CHECKED_OUT))?;
        let number = found.number;
        let remote = self
            .tanstack_remote(cwd, repo, &repository, reference)
            .await?;
        let held = self.git.list_local_branch_names(folder).await;
        let held = held.map_err(failed_git)?;
        let private = format!("{repository}.private");
        let companion = found.head_repository.as_deref();
        let companion = companion.filter(|head| head.eq_ignore_ascii_case(&private));
        let cross = found.is_cross_repository == Some(true);
        // Its private repository may have no remote where the branch goes to,
        // so the branch is noted as soon as it has the commits.
        let noted = found.head_repository.as_deref();
        let noted = noted.map(str::to_ascii_lowercase);
        let noted = noted.filter(|head| head.ends_with(".private"));
        // With the branch, the `pushRemote` to put back if the checkout fails.
        let (branch, pushed) = if !cross || companion.is_some() {
            let branch = found.head_ref.clone();
            if !plain(&branch) {
                return Err(failed(NOT_CHECKED_OUT));
            }
            let from = match companion {
                Some(_) => {
                    let owner = repository.split('/').next().unwrap_or("private");
                    let url = tanstack_repository::clone_url(&private);
                    self.git
                        .ensure_remote(folder, owner, &url, &remote::normalize_url)
                        .await
                        .map_err(failed_git)?
                }
                None => remote,
            };
            let here = held.contains(&branch);
            let push_key = format!("branch.{branch}.pushRemote");
            let older_push = match companion {
                Some(_) => {
                    let older = self.tanstack_setting(cwd, &push_key).await;
                    Some(older.map_err(failed_git)?)
                }
                None => None,
            };
            // The note first: stopped anywhere after it, no branch has the
            // private commits without it.
            let older = match &noted {
                Some(noted) => {
                    let key = format!("branch.{branch}.talia-private");
                    let older = self.tanstack_setting(cwd, &key).await;
                    let older = older.map_err(failed_git)?;
                    let written = self.git.write_private_note(folder, &branch, noted);
                    written.await.map_err(failed_git)?;
                    Some(older)
                }
                None => None,
            };
            // Whatever push defaults say, this branch is not for the public
            // remote.
            let push_away = async || match companion {
                Some(_) => {
                    let args = ["config", &push_key, &from];
                    self.checkout_git(cwd, GIT, &args).await.map(drop)
                }
                None => Ok(()),
            };
            let came = async {
                self.git
                    .fetch_tracking_branch(folder, &from, &branch)
                    .await?;
                push_away().await?;
                // Only made, never moved: one that somebody else made in the
                // meantime is theirs. From the ref, which its log then names:
                // by that too the guard knows it. One step, so a failure has
                // made nothing.
                if !here {
                    let tracking = format!("refs/remotes/{from}/{branch}");
                    let args = ["branch", "--no-track", "--", &branch, &tracking];
                    self.checkout_git(cwd, GIT, &args).await?;
                }
                talia_git::Result::Ok(())
            };
            if let Err(error) = came.await {
                if let Some(older) = older {
                    let older = older.as_deref();
                    self.tanstack_unnote(cwd, &branch, here, older).await;
                }
                if let Some(older) = &older_push {
                    let older = older.as_deref();
                    self.tanstack_put_back(cwd, &push_key, older).await;
                }
                return Err(failed_git(error));
            }
            let followed = async {
                // Again: a call beside this one that failed may have taken
                // them.
                if let Some(noted) = &noted {
                    self.git.write_private_note(folder, &branch, noted).await?;
                }
                push_away().await?;
                self.git
                    .set_branch_upstream(folder, &branch, &from, &branch)
                    .await
            };
            // A branch made here has the private commits, so its `pushRemote`
            // stays.
            let pushed = older_push
                .filter(|_| here)
                .map(|older| (push_key.clone(), older));
            if let Err(error) = followed.await {
                if let Some((key, older)) = &pushed {
                    self.tanstack_put_back(cwd, key, older.as_deref()).await;
                }
                return Err(failed_git(error));
            }
            (branch, pushed)
        } else {
            // A fork's head, or one synced from GitHub, is only reachable
            // through its pull ref.
            let branch = format!("pr-{number}");
            let tracking = format!("refs/remotes/{remote}/pull/{number}");
            let refspec = format!("+refs/pull/{number}/head:{tracking}");
            self.checkout_git(cwd, GIT, &["fetch", "--no-tags", "--", &remote, &refspec])
                .await
                .map_err(failed_git)?;
            // Which pull request `pr-<n>` was made for is recorded, and only
            // that branch is moved, and only while it holds nothing of its own.
            let key = format!("branch.{branch}.t3TanstackSourcePull");
            let owner = format!("{repository}#{number}");
            if held.contains(&branch) {
                let recorded = self
                    .checkout_git(cwd, GIT, &["config", "--get", &key])
                    .await;
                let recorded = recorded.ok();
                if recorded.as_deref().map(talia_prims::js::trim) != Some(owner.as_str()) {
                    return Err(failed(&format!(
                        "Local branch {branch} was not made for pull request #{number}. Rename \
                         it, or check out with force to replace it."
                    )));
                }
                let local = format!("refs/heads/{branch}");
                let behind = ["merge-base", "--is-ancestor", &local, &tracking];
                if self.checkout_git(cwd, GIT, &behind).await.is_err() {
                    return Err(failed(&format!(
                        "Local branch {branch} has commits pull request #{number} does not. \
                         Rename it, or check out with force to replace it."
                    )));
                }
                if let Some(noted) = &noted {
                    let written = self.git.write_private_note(folder, &branch, noted);
                    written.await.map_err(failed_git)?;
                }
                let moved = ["checkout", "--no-track", "-B", &branch, &tracking, "--"];
                self.checkout_git(cwd, GIT, &moved)
                    .await
                    .map_err(failed_git)?;
            } else {
                // The note first, as above.
                let older = match &noted {
                    Some(noted) => {
                        let key = format!("branch.{branch}.talia-private");
                        let older = self.tanstack_setting(cwd, &key).await;
                        let older = older.map_err(failed_git)?;
                        let written = self.git.write_private_note(folder, &branch, noted);
                        written.await.map_err(failed_git)?;
                        Some(older)
                    }
                    None => None,
                };
                if let Err(error) = self.git.create_branch(folder, &branch, &tracking).await {
                    if let Some(older) = older {
                        let older = older.as_deref();
                        self.tanstack_unnote(cwd, &branch, false, older).await;
                    }
                    return Err(failed_git(error));
                }
                // Again, as above.
                if let Some(noted) = &noted {
                    let written = self.git.write_private_note(folder, &branch, noted);
                    written.await.map_err(failed_git)?;
                }
            }
            self.checkout_git(cwd, GIT, &["config", &key, &owner])
                .await
                .map_err(failed_git)?;
            (branch, None)
        };
        let (Ok(folder_name), Ok(ref_name)) = (NonBlankString::new(cwd), GitRefName::new(&*branch))
        else {
            return Err(failed(NOT_CHECKED_OUT));
        };
        let switched = self
            .git
            .switch_ref(&VcsSwitchRefInput {
                cwd: folder_name,
                ref_name,
            })
            .await;
        if let Err(error) = switched {
            if let Some((key, older)) = &pushed {
                self.tanstack_put_back(cwd, key, older.as_deref()).await;
            }
            return Err(failed_git(error));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn a_branch_name_of_a_host_is_no_option_or_refspec() {
        for name in ["main", "feature/4", "a.b_c-d"] {
            assert!(plain(name), "{name}");
        }
        for name in [
            "", "-x", "+a", "a:b", "a b", "a..b", "a*", "a^", "a~1", "a@{1}", "/a", "a/",
        ] {
            assert!(!plain(name), "{name}");
        }
    }
}
