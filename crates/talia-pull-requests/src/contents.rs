//! `pullRequests.diffFileContents`: both sides of one file of a diff, so the
//! client can show the lines around a change
//! (`getPullRequestDiffFileContents`).

use std::time::Duration;

use futures_util::future::try_join;
use serde_json::{Value, json};

use crate::detail::encoded;
use crate::github::{Context, GitHubError, RestRequest, RestResponse};
use crate::list::{Listing, Repository};
use crate::summary::ReadFailure;

const OPERATION: &str = "getPullRequestDiffFileContents";
const TIMEOUT: Duration = Duration::from_secs(60);
/// The longest file whose lines are sent.
const MAX_BYTES: usize = 1024 * 1024;

enum Failed {
    GitHub(GitHubError),
    Told(String),
}

impl From<GitHubError> for Failed {
    fn from(error: GitHubError) -> Self {
        Self::GitHub(error)
    }
}

fn commit_sha(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// The two commits a file is read at.
struct Revisions {
    old: String,
    head: String,
}

impl Listing {
    /// Upstream's `pullRequests.diffFileContents`, or its error.
    pub async fn diff_file_contents(&self, input: &Value) -> Result<Value, Value> {
        let mut input = input.clone();
        // Azure DevOps lists no commits and reads the whole change.
        if self.on_azure(&input).await.is_some()
            && let Some(input) = input.as_object_mut()
        {
            input.remove("commit");
        }
        if input["commit"].is_string() && self.on_gitcafe(&input).await.is_some() {
            return Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "diffFileContents",
                "detail": "GitCafe commit diff contents are not supported yet.",
            }));
        }
        if input["commit"].is_string() && self.on_tanstack(&input).await.is_some() {
            return Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "diffFileContents",
                "detail": "TanStack Source cannot list one commit's files here yet.",
            }));
        }
        if let Some(wanted) = input["commit"].as_str() {
            let wanted = wanted.to_lowercase();
            let found = self.listed_commit(&input, "diffFileContents", &wanted);
            input["commit"] = json!(found.await?);
        }
        if !self.changes_file(&input).await? {
            return Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "diffFileContents",
                "detail": "This file is not part of the change request.",
                "reason": "not-found",
            }));
        }
        if let Some((pages, repository)) = self.on_azure(&input).await {
            return self.azure_file_contents(pages, &repository, &input).await;
        }
        if let Some((api, repository)) = self.on_gitcafe(&input).await {
            return self.gitcafe_file_contents(api, &repository, &input).await;
        }
        if let Some((api, repository)) = self.on_tanstack(&input).await {
            return self.tanstack_contents(api, &repository, &input).await;
        }
        self.origin_lacks("diffFileContents", &input).await?;
        let repository = self.addressed(&input).await?;
        let read = self.both_sides(&repository, &input).await;
        read.map_err(|failed| match failed {
            Failed::Told(detail) => json!({
                "_tag": "PullRequestOperationError",
                "operation": "diffFileContents",
                "detail": detail,
            }),
            Failed::GitHub(error) => {
                let mut wire = ReadFailure::from(error).wire();
                if wire["_tag"] == "PullRequestOperationError" {
                    wire["operation"] = json!("diffFileContents");
                }
                wire
            }
        })
    }

    async fn both_sides(&self, repository: &Repository, input: &Value) -> Result<Value, Failed> {
        let revisions = self.revisions(repository, input).await?;
        let side = async |absent: &str, revision: &str, path: &str| match input["changeType"] {
            Value::String(ref change) if change == absent => Ok(String::new()),
            _ => {
                let path = input[path].as_str().unwrap_or_default();
                self.file(repository, revision, path).await
            }
        };
        let (old, new) = try_join(
            side("new", &revisions.old, "oldPath"),
            side("deleted", &revisions.head, "newPath"),
        )
        .await?;
        Ok(json!({ "oldContents": old, "newContents": new }))
    }

    async fn revisions(&self, repository: &Repository, input: &Value) -> Result<Revisions, Failed> {
        // A commit here is one the pull request lists, by its whole sha.
        let commit = input["commit"].as_str();
        let name = &repository.name;
        let number = input["number"].as_u64().unwrap_or_default();
        let path = match commit {
            None => format!("repos/{name}/pulls/{number}"),
            Some(sha) => format!("repos/{name}/commits/{sha}"),
        };
        let found = self.read_rest(repository, RestRequest::get(path)).await?;
        let found = found.json().unwrap_or_default();
        let (base, head) = match commit {
            None => (found["base"]["sha"].as_str(), found["head"]["sha"].as_str()),
            // A commit without parents has nothing on its old side.
            Some(_) => (
                Some(found["parents"][0]["sha"].as_str().unwrap_or_default()),
                found["sha"].as_str(),
            ),
        };
        let added = input["changeType"] == "new";
        let first = commit.is_some() && added && base == Some("");
        let usable = |sha: Option<&str>| sha.filter(|sha| commit_sha(sha)).map(str::to_owned);
        let base = if first {
            Some(String::new())
        } else {
            usable(base)
        };
        let (Some(base), Some(head)) = (base, usable(head)) else {
            let detail = match commit {
                None => {
                    format!("Pull request #{number} reported no usable base and head revisions.")
                }
                Some(sha) => format!("Commit {sha} reported no usable revisions for this file."),
            };
            return Err(Failed::Told(detail));
        };
        // A pull request's patch runs from the merge base, and the base branch
        // may have moved on since. Page 2 of a compare leaves out the files.
        let old = if commit.is_none() && !added {
            let path = format!("repos/{name}/compare/{base}...{head}?per_page=1&page=2");
            let compared = self.read_rest(repository, RestRequest::get(path)).await;
            compared
                .ok()
                .and_then(|response| response.json())
                .and_then(|body| usable(body["merge_base_commit"]["sha"].as_str()))
                .unwrap_or(base)
        } else {
            base
        };
        Ok(Revisions { old, head })
    }

    async fn file(
        &self,
        repository: &Repository,
        revision: &str,
        path: &str,
    ) -> Result<String, Failed> {
        let segments: Vec<String> = path.split('/').map(encoded).collect();
        let mut request = RestRequest::get(format!(
            "repos/{}/contents/{}?ref={}",
            repository.name,
            segments.join("/"),
            encoded(revision),
        ));
        request.accept = Some("application/vnd.github.raw+json");
        request.max_bytes = Some(MAX_BYTES);
        let response = self.read_rest(repository, request).await?;
        if response.truncated {
            return Err(Failed::Told(format!(
                "The diff file '{path}' exceeds the 1 MB expansion limit."
            )));
        }
        if response.invalid_utf8 || response.body.contains('\0') {
            return Err(Failed::Told(format!("The diff file '{path}' is binary.")));
        }
        Ok(response.body)
    }

    async fn read_rest(
        &self,
        repository: &Repository,
        mut request: RestRequest,
    ) -> Result<RestResponse, GitHubError> {
        request.timeout = Some(TIMEOUT);
        let context = Context::new(&repository.host, OPERATION);
        self.github.rest(&context, request).await
    }
}
