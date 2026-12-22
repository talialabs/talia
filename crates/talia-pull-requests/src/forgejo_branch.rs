//! A checkout's pull requests on Forgejo and Gitea, for the git menu and for
//! opening one as a thread (`ForgejoSourceControlProvider`).

use serde_json::{Value, json};
use talia_kernel::CloneUrls;
use talia_prims::DateTimeUtc;

use crate::forgejo::{
    Account, ForgejoCli, ForgejoError, Reach, Target, encoded, ssh_host, web_address,
};
use crate::github::{HeadPullRequest, State};
use crate::remote;

/// Forgejo's default page limit.
const PAGE: usize = 50;
/// Pages walked for a branch: an older Forgejo ignores `head` and lists all.
const PAGES: usize = 10;
/// Forgejo cuts a title there.
const TITLE_BYTES: usize = 255;

fn failed(detail: impl Into<String>) -> ForgejoError {
    ForgejoError::Failed(detail.into())
}

fn text(value: &Value) -> Option<&str> {
    let value = talia_prims::js::trim(value.as_str()?);
    (!value.is_empty()).then_some(value)
}

fn is_wip(title: &str) -> bool {
    let start = talia_prims::js::trim(title).to_ascii_lowercase();
    start.starts_with("wip:") || start.starts_with("[wip]")
}

/// What is left of a checkout.
#[derive(Debug)]
pub(crate) enum CheckedOut {
    /// `gt` did it.
    Done,
    /// `fj` cannot check out a repository that is not a remote of the folder:
    /// git fetches the pull request's head from `url` into `branch`.
    Fetch {
        url: String,
        head: String,
        branch: String,
    },
}

/// A pull request to open.
pub(crate) struct NewPull<'a> {
    /// `branch`, or `owner:branch` of a fork.
    pub head: &'a str,
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

/// `toForgejoChangeRequest`.
fn pull_request(raw: &Value) -> Option<HeadPullRequest> {
    let head = &raw["head"];
    let named = head["ref"].as_str()?;
    // A deleted branch keeps its name only in `label`.
    let head_ref = match text(&head["label"]) {
        Some(label)
            if named.starts_with("refs/pull/") && !head["repo"].is_null() && raw["flow"] != 1 =>
        {
            label
        }
        _ => named,
    };
    let full = text(&head["repo"]["full_name"]);
    let base = text(&raw["base"]["repo"]["full_name"]);
    let cross = base.is_some_and(|base| full.is_none_or(|full| !full.eq_ignore_ascii_case(base)));
    let title = raw["title"].as_str()?;
    Some(HeadPullRequest {
        number: raw["number"].as_i64()?,
        title: title.to_owned(),
        url: raw["html_url"].as_str()?.to_owned(),
        base_ref: raw["base"]["ref"].as_str()?.to_owned(),
        head_ref: head_ref.to_owned(),
        head_sha: text(&head["sha"]).map(str::to_owned),
        state: if raw["merged"] == true {
            State::Merged
        } else if raw["state"] == "closed" {
            State::Closed
        } else {
            State::Open
        },
        is_draft: raw["draft"].as_bool().unwrap_or_else(|| is_wip(title)),
        updated_at: raw["updated_at"]
            .as_str()
            .and_then(DateTimeUtc::parse)
            .map(DateTimeUtc::millis),
        closed_at: raw["closed_at"].as_str().map(str::to_owned),
        merged_at: raw["merged_at"].as_str().map(str::to_owned),
        is_cross_repository: Some(cross),
        head_repository: full.map(str::to_owned),
        head_owner: text(&head["repo"]["owner"]["login"]).map(str::to_owned),
    })
}

/// `owner:branch` in its parts; a branch alone names no owner.
fn split(selector: &str) -> (Option<&str>, &str) {
    match selector.split_once(':') {
        Some((owner, branch)) if !owner.is_empty() && !branch.is_empty() => (Some(owner), branch),
        _ => (None, selector),
    }
}

/// The number a reference names, alone or in a pull request's address.
fn number_of(reference: &str) -> Option<u64> {
    let reference = talia_prims::js::trim(reference);
    let named = match reference.rsplit_once("/pulls/") {
        Some((_, rest)) => rest,
        None => reference.strip_prefix('#').unwrap_or(reference),
    };
    let end = named.find(['/', '?', '#']).unwrap_or(named.len());
    named[..end].parse().ok().filter(|number| *number > 0)
}

impl ForgejoCli {
    /// The repository a remote's address names, as `gt` reaches it.
    pub(crate) async fn target_at(
        &self,
        cwd: &str,
        remote_url: &str,
    ) -> Result<Target, ForgejoError> {
        let normalized = remote::normalize_url(remote_url);
        let (host, name) = normalized.split_once('/').ok_or(ForgejoError::NoLogin)?;
        // The port and whether it is plain HTTP are only in an HTTP address.
        match web_address(remote_url) {
            Some((authority, plain)) => {
                let reach = Reach::Web { plain };
                self.target_over(cwd, &authority, name, reach).await
            }
            None => {
                let reach = match ssh_host(remote_url) {
                    Some(_) => Reach::Ssh,
                    None => Reach::Web { plain: false },
                };
                self.target_over(cwd, host, name, reach).await
            }
        }
    }

    async fn value(&self, cwd: &str, target: &Target, path: &str) -> Result<Value, ForgejoError> {
        self.api(cwd, target, "GET", path, None).await?.json()
    }

    /// The pull requests whose head is `selector`, newest first.
    pub(crate) async fn pull_requests(
        &self,
        cwd: &str,
        remote_url: &str,
        selector: &str,
        open_only: bool,
        limit: usize,
    ) -> Result<Vec<HeadPullRequest>, ForgejoError> {
        let target = self.target_at(cwd, remote_url).await?;
        let (owner, branch) = split(selector);
        let state = if open_only { "open" } else { "all" };
        let mut found = Vec::new();
        for page in 1..=PAGES {
            let path = format!(
                "{}/pulls?state={state}&head={}&sort=recentupdate&limit={PAGE}&page={page}",
                target.repository,
                encoded(branch)
            );
            let listed = self.value(cwd, &target, &path).await?;
            let listed = match listed {
                Value::Array(listed) => listed,
                Value::Null => Vec::new(),
                _ => return Err(failed("Forgejo returned an invalid response.")),
            };
            if listed.is_empty() {
                break;
            }
            let matching = listed.iter().filter_map(pull_request).filter(|pr| {
                pr.head_ref == branch
                    && owner.is_none_or(|owner| {
                        let head = pr.head_owner.as_deref();
                        head.is_some_and(|head| head.eq_ignore_ascii_case(owner))
                    })
            });
            found.extend(matching);
            if found.len() >= limit {
                break;
            }
        }
        found.truncate(limit);
        Ok(found)
    }

    /// The pull request a number or its address names, in the checkout's own
    /// repository.
    pub(crate) async fn pull_request_named(
        &self,
        cwd: &str,
        remote_url: &str,
        reference: &str,
    ) -> Result<HeadPullRequest, ForgejoError> {
        let target = self.target_at(cwd, remote_url).await?;
        let number = number_of(reference)
            .ok_or_else(|| failed("Specify a pull request number or Forgejo pull request URL."))?;
        let path = format!("{}/pulls/{number}", target.repository);
        let raw = self.value(cwd, &target, &path).await?;
        let found =
            pull_request(&raw).ok_or_else(|| failed("Forgejo returned an invalid response."))?;
        // The number of another repository's address would name another change.
        let url = remote::normalize_url(found.url.rsplit_once("/pulls/").map_or("", |u| u.0));
        match reference.rsplit_once("/pulls/") {
            Some((repository, _)) if remote::normalize_url(repository) != url => Err(failed(
                "That address names another repository than this checkout's.",
            )),
            _ => Ok(found),
        }
    }

    pub(crate) async fn default_branch(
        &self,
        cwd: &str,
        remote_url: &str,
    ) -> Result<Option<String>, ForgejoError> {
        let target = self.target_at(cwd, remote_url).await?;
        let repository = self.value(cwd, &target, &target.repository).await?;
        Ok(text(&repository["default_branch"]).map(str::to_owned))
    }

    /// Where the repository `name` on the checkout's server is cloned from.
    pub(crate) async fn clone_urls(
        &self,
        cwd: &str,
        host: &str,
        name: &str,
    ) -> Result<CloneUrls, ForgejoError> {
        let target = self.target(cwd, host, name).await?;
        let repository = self.value(cwd, &target, &target.repository).await?;
        match (text(&repository["clone_url"]), text(&repository["ssh_url"])) {
            (Some(https), Some(ssh)) => Ok(CloneUrls {
                https: https.to_owned(),
                ssh: ssh.to_owned(),
            }),
            _ => Err(failed("Forgejo returned an invalid response.")),
        }
    }

    /// `createChangeRequest`. A draft is one by its title.
    pub(crate) async fn create(
        &self,
        cwd: &str,
        remote_url: &str,
        new: NewPull<'_>,
    ) -> Result<(), ForgejoError> {
        let NewPull {
            head,
            base,
            title,
            body,
            draft,
        } = new;
        let target = self.target_at(cwd, remote_url).await?;
        let title = match draft && !is_wip(title) {
            true => format!("WIP: {}", title.trim_start()),
            false => title.to_owned(),
        };
        if draft && title.len() > TITLE_BYTES {
            return Err(failed(format!(
                "The draft title would exceed Forgejo's {TITLE_BYTES}-byte title limit and be \
                 truncated. Shorten the pull request title first."
            )));
        }
        let path = format!("{}/pulls", target.repository);
        let body = json!({ "base": base, "head": head, "title": title, "body": body });
        self.api(cwd, &target, "POST", &path, Some(&body)).await?;
        Ok(())
    }

    /// `gt pr checkout` with the account the reads go to; with `fj`'s, what
    /// git is to fetch.
    pub(crate) async fn check_out(
        &self,
        cwd: &str,
        remote_url: &str,
        reference: &str,
    ) -> Result<CheckedOut, ForgejoError> {
        let target = self.target_at(cwd, remote_url).await?;
        let number = self
            .pull_request_named(cwd, remote_url, reference)
            .await?
            .number;
        let Account::Gt { user } = &target.account else {
            let repository = self.value(cwd, &target, &target.repository).await?;
            // As the checkout's remote is reached.
            let secure = web_address(remote_url).is_some();
            let key = if secure { "clone_url" } else { "ssh_url" };
            let url = text(&repository[key])
                .filter(|url| !url.starts_with('-'))
                .ok_or_else(|| failed("Forgejo returned an invalid response."))?;
            return Ok(CheckedOut::Fetch {
                url: url.to_owned(),
                head: format!("refs/pull/{number}/head"),
                branch: format!("pulls/{number}"),
            });
        };
        let number = number.to_string();
        let repository: Vec<&str> = target.repository.splitn(2, '/').collect();
        let repository = repository.last().copied().unwrap_or_default();
        let mut args = vec!["pr", "checkout", &number, "--host", &target.base_url];
        if !user.is_empty() {
            args.extend(["--user", user]);
        }
        args.extend(["--repo", repository]);
        let ran = self.run("gt", cwd, &args, None).await?;
        match ran.status {
            Some(0) => Ok(CheckedOut::Done),
            _ => Err(failed("Forgejo CLI command failed.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_is_a_number_or_an_address() {
        for (reference, number) in [
            ("12", Some(12)),
            ("#12", Some(12)),
            ("https://forgejo.example.test/a/b/pulls/12", Some(12)),
            (
                "https://forgejo.example.test/a/b/pulls/12/files?x=1",
                Some(12),
            ),
            ("https://forgejo.example.test/a/b/issues/12", None),
            ("feature", None),
            ("0", None),
        ] {
            assert_eq!(number_of(reference), number, "{reference}");
        }
    }
}
