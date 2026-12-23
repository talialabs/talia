//! A checkout's pull requests on Forgejo and Gitea, for the git menu and for
//! opening one as a thread (`ForgejoSourceControlProvider`).

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_kernel::CloneUrls;
use talia_prims::DateTimeUtc;

use crate::forgejo::{
    Account, ForgejoCli, ForgejoError, Reach, Target, encoded, ssh_host, web_address,
};
use crate::github::{HeadPullRequest, State};
use crate::list::lock;
use crate::remote;

/// Forgejo's default page limit.
const PAGE: usize = 50;
/// No repository has this many pages: a server that answers more repeats itself.
const MOST_PAGES: usize = 2_000;
/// A renamed fork or a deleted pull request moves nothing in the list, so it is
/// read in full again.
const UNFILTERED_AGE_MS: i64 = 60 * 60_000;
#[derive(Default)]
pub(crate) struct Unfiltered(tokio::sync::Mutex<Held>);

/// Every pull request of one repository.
#[derive(Default)]
struct Held {
    /// Only what is matched: a repository can hold thousands, and the server's
    /// whole answer for each is many times this.
    pulls: HashMap<i64, HeadPullRequest>,
    /// The newest `updated_at` on the first page when it was last read.
    newest: Option<i64>,
    read_at: i64,
}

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

    async fn listed(
        &self,
        cwd: &str,
        target: &Target,
        query: &str,
        page: usize,
    ) -> Result<Vec<Value>, ForgejoError> {
        if page > MOST_PAGES {
            return Err(failed("Forgejo's list of pull requests does not end."));
        }
        let path = format!(
            "{}/pulls?{query}&sort=recentupdate&limit={PAGE}&page={page}",
            target.repository
        );
        match self.value(cwd, target, &path).await? {
            Value::Array(listed) => Ok(listed),
            Value::Null => Ok(Vec::new()),
            _ => Err(failed("Forgejo returned an invalid response.")),
        }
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
        let matches = |pr: &HeadPullRequest| {
            pr.head_ref == branch
                && owner.is_none_or(|owner| {
                    let head = pr.head_owner.as_deref();
                    head.is_some_and(|head| head.eq_ignore_ascii_case(owner))
                })
                && (!open_only || pr.state == State::Open)
        };
        let matching = |raw: &Value| pull_request(raw).filter(&matches);
        let key = format!("{}\n{}", target.base_url, target.repository);
        let mut known = lock(&self.unfiltered).get(&key).cloned();
        let mut first = None;
        if known.is_none() {
            let query = format!("state={state}&head={}", encoded(branch));
            let mut found = Vec::new();
            for page in 1.. {
                let listed = self.listed(cwd, &target, &query, page).await?;
                // A deleted branch keeps its name only in `label`.
                let ignored = listed
                    .iter()
                    .any(|raw| raw["head"]["ref"] != branch && raw["head"]["label"] != branch);
                if ignored {
                    known = Some(Arc::clone(lock(&self.unfiltered).entry(key).or_default()));
                    if page == 1 && !open_only {
                        first = Some(listed);
                    }
                    break;
                }
                found.extend(listed.iter().filter_map(&matching));
                if listed.is_empty() || found.len() >= limit {
                    break;
                }
            }
            if known.is_none() {
                found.truncate(limit);
                return Ok(found);
            }
        }
        // Gitea, and Forgejo before 16, list everything whatever `head` says.
        let known = known.unwrap_or_default();
        let mut held = known.0.lock().await;
        self.read_all(cwd, &target, &mut held, first).await?;
        let mut candidates: Vec<HeadPullRequest> = held
            .pulls
            .values()
            .filter(|pr| matches(pr))
            .cloned()
            .collect();
        candidates.sort_by_key(|pr| Reverse((pr.updated_at.unwrap_or(0), pr.number)));
        let mut found = Vec::new();
        for candidate in candidates {
            if found.len() >= limit {
                break;
            }
            // A deleted pull request moves nothing in the list, so a remembered
            // one is read again.
            let path = format!("{}/pulls/{}", target.repository, candidate.number);
            let current = match self.value(cwd, &target, &path).await {
                Ok(current) => current,
                Err(ForgejoError::NotFound) => Value::Null,
                Err(error) => return Err(error),
            };
            if current["number"].as_i64() != Some(candidate.number) {
                held.pulls.remove(&candidate.number);
                continue;
            }
            found.extend(matching(&current));
        }
        Ok(found)
    }

    /// Reads the whole list once, and after that only what is newer than what
    /// was read, for an hour.
    async fn read_all(
        &self,
        cwd: &str,
        target: &Target,
        held: &mut Held,
        first: Option<Vec<Value>>,
    ) -> Result<(), ForgejoError> {
        let now = self.clock.now_millis();
        let since = held
            .newest
            .filter(|_| now - held.read_at < UNFILTERED_AGE_MS);
        let mut all = HashMap::new();
        let mut newest = since;
        let mut first = first.filter(|_| held.pulls.is_empty());
        for page in 1.. {
            let listed = match first.take() {
                Some(listed) => listed,
                None => self.listed(cwd, target, "state=all", page).await?,
            };
            let updated: Vec<i64> = listed
                .iter()
                .filter_map(|raw| DateTimeUtc::parse(raw["updated_at"].as_str()?))
                .map(DateTimeUtc::millis)
                .collect();
            let done = listed.is_empty()
                || since.is_some_and(|since| updated.iter().any(|at| *at < since));
            all.extend(
                listed
                    .iter()
                    .filter_map(pull_request)
                    .map(|pr| (pr.number, pr)),
            );
            // Only the first page's: a later one can hold updates newer than
            // it, which pushed down what is not read yet.
            if page == 1 {
                newest = updated.into_iter().max().or(newest);
            }
            if done {
                break;
            }
        }
        if since.is_none() {
            held.read_at = now;
            held.pulls = all;
        } else {
            held.pulls.extend(all);
        }
        held.newest = newest;
        Ok(())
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
