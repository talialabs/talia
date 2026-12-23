//! The writes of the pages on a Bitbucket pull request: the checks of
//! `PullRequestService`, then the requests of `BitbucketPullRequestApi`.
//!
//! Every change is one request that is not sent again, whatever answers it. A
//! review is several, in upstream's order, the verdict last: the first that
//! fails ends it, so that a review sent in part never leaves an approval.

use serde_json::{Value, json};

use crate::act::{Refused, access_refusal, is_head_sha, moved};
use crate::bitbucket::{Bitbucket, BitbucketError};
use crate::bitbucket_page::{literal, read_pull, repository_path, trimmed, unavailable};
use crate::github::Method;
use crate::list::{Listing, Repository};
use crate::remote::encode_component;

/// What Bitbucket can be told to do with a pull request. No endpoint reopens a
/// declined one or changes whether it is a draft.
pub(crate) const ACTIONS: [&str; 2] = ["merge", "close"];
const METHODS: [&str; 3] = ["merge", "squash", "rebase"];
const VERDICTS: [&str; 3] = ["comment", "approve", "request-changes"];

/// What the pages offer for a Bitbucket pull request.
pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": METHODS,
        "search": true,
        "reactions": false,
        "mentions": false,
        "referenceSigils": [],
        "review": {
            "inlineComment": false,
            "reply": false,
            "resolve": false,
            "verdicts": VERDICTS,
        },
        "reviewers": {
            "request": false,
            "listCandidates": false,
            "searchCandidates": false,
        },
        "edit": { "changeRequest": false, "comment": false },
    })
}

/// What the viewer may do (`bitbucketViewerPermissions`). Bitbucket lets the
/// author of a pull request decline it with no more than read access, and its
/// permission answer does not say who the author is.
pub(crate) fn viewer_permissions(writes: bool) -> Value {
    let actions = ACTIONS
        .iter()
        .filter(|action| **action != "merge" || writes);
    json!({
        "actions": actions.collect::<Vec<_>>(),
        "comment": true,
        "resolve": true,
        "verdicts": VERDICTS,
        "requestReviewers": true,
    })
}

/// Whether the token may write to the repository. Bitbucket answers some of
/// these with 403, 404 or 410 whatever the token may do; a write is then left
/// for Bitbucket to refuse (`getRepositoryPermission`).
pub(crate) async fn can_write(api: &Bitbucket, repository: &str) -> Result<bool, BitbucketError> {
    const OPERATION: &str = "getRepositoryPermission";
    repository_path(repository)?;
    let mut segments = repository.split('/').map(talia_prims::js::trim);
    let workspace = segments.next().unwrap_or_default();
    let slug = segments.next().unwrap_or_default();
    let named = literal(&format!("{workspace}/{slug}"));
    let path = format!(
        "/user/workspaces/{}/permissions/repositories?q={}",
        encode_component(workspace),
        encode_component(&format!("repository.full_name=\"{named}\""))
    );
    let found = match api.json(&path, OPERATION).await {
        Ok(found) => found,
        Err(BitbucketError::Refused { status: 403, .. } | BitbucketError::Status(404 | 410)) => {
            return Ok(true);
        }
        Err(error) => return Err(error),
    };
    let readable = found.is_object() && (found["values"].is_array() || found["values"].is_null());
    if !readable {
        return Err(BitbucketError::Unreadable(OPERATION));
    }
    let permission = trimmed(&found["values"][0]["permission"]).map(str::to_lowercase);
    Ok(permission.is_none_or(|permission| permission == "admin" || permission == "write"))
}

fn merge_strategy(method: Option<&str>) -> &'static str {
    match method {
        Some("squash") => "squash",
        Some("rebase") => "rebase_fast_forward",
        _ => "merge_commit",
    }
}

fn comment_of(body: &str) -> Value {
    json!({ "content": { "raw": body } })
}

/// The pull request a write is for.
struct Written<'a> {
    api: &'a Bitbucket,
    repository: &'a Repository,
    number: u64,
    operation: &'a str,
    /// The API's path of the pull request.
    path: String,
}

impl Written<'_> {
    fn refuse<T>(&self, detail: impl Into<String>) -> Result<T, Refused> {
        Err(Refused::say(self.operation, detail))
    }

    fn failed(&self, error: BitbucketError) -> Refused {
        Refused(unavailable(&error, self.operation))
    }

    /// Whether the viewer writes to the repository, asked before each write:
    /// access can change while a page is open.
    async fn writes(&self) -> Result<bool, Refused> {
        let writes = can_write(self.api, &self.repository.name).await;
        writes.map_err(|error| self.failed(error))
    }

    /// Refuses when the head is no longer the one the person read
    /// (`pinnedHead`). Bitbucket takes no commit with a write.
    async fn pinned(&self, input: &Value) -> Result<(), Refused> {
        let Some(expected) = input["expectedHeadSha"].as_str() else {
            return Ok(());
        };
        let pull = read_pull(self.api, &self.repository.name, self.number).await;
        let head = pull.map_err(|error| self.failed(error))?.head_sha;
        match head.as_deref() {
            Some(head) if is_head_sha(head, expected) => Ok(()),
            head => self.refuse(moved(head, expected)),
        }
    }

    /// One change of the pull request, at `below` it.
    async fn send(&self, method: Method, below: &str, body: Option<Value>) -> Result<(), Refused> {
        let path = format!("{}{below}", self.path);
        let sent = self.api.send(method, &path, body.as_ref()).await;
        sent.map(drop).map_err(|error| self.failed(error))
    }

    async fn post(&self, below: &str, body: Option<Value>) -> Result<(), Refused> {
        self.send(Method::POST, below, body).await
    }

    async fn run(&self, input: &Value) -> Result<(), Refused> {
        let action = input["action"].as_str().unwrap_or_default();
        if action == "delete-branch" {
            return self.refuse("This host cannot delete a change request's source branch.");
        }
        if !input["stackNumber"].is_null() {
            return self
                .refuse("This stack action is not supported or has no expected head revision.");
        }
        if !ACTIONS.contains(&action) {
            return self.refuse(format!("This host cannot {action} a change request."));
        }
        let method = input["mergeMethod"].as_str();
        if let Some(method) = method.filter(|method| !METHODS.contains(method)) {
            return self.refuse(format!(
                "This host cannot merge with the {method} strategy."
            ));
        }
        if let Some(method) = input["updateMethod"].as_str() {
            return self.refuse(format!("This host cannot update a branch by {method}."));
        }
        if !self.writes().await? && action == "merge" {
            return self.refuse(access_refusal(action));
        }
        self.pinned(input).await?;
        if action == "merge" {
            // A merge that runs long is answered with a task to ask about;
            // the pages read the pull request again.
            let strategy = json!({ "merge_strategy": merge_strategy(method) });
            return self.post("/merge", Some(strategy)).await;
        }
        self.post("/decline", None).await
    }

    async fn comment(&self, input: &Value) -> Result<(), Refused> {
        self.writes().await?;
        let body = input["body"].as_str().unwrap_or_default();
        self.post("/comments", Some(comment_of(body))).await
    }

    async fn review(&self, input: &Value) -> Result<(), Refused> {
        let verdict = input["verdict"].as_str().unwrap_or_default();
        let body = input["body"].as_str().unwrap_or_default();
        let comments = input["comments"].as_array().map_or(&[][..], Vec::as_slice);
        let said = !talia_prims::js::trim(body).is_empty();
        if !VERDICTS.contains(&verdict) {
            return self.refuse(format!("This host cannot {verdict} a change request."));
        }
        if !comments.is_empty() {
            return self.refuse("This host cannot comment on a line of a change request.");
        }
        if verdict != "approve" && !said {
            return self.refuse("A review needs a summary or at least one comment.");
        }
        self.writes().await?;
        self.pinned(input).await?;
        if said {
            self.post("/comments", Some(comment_of(body))).await?;
        }
        match verdict {
            "approve" => self.post("/approve", None).await,
            "request-changes" => self.post("/request-changes", None).await,
            _ => Ok(()),
        }
    }
}

impl Listing {
    /// A write of upstream's `pullRequests.*` on a Bitbucket pull request.
    pub(crate) async fn bitbucket_act(
        &self,
        method: &str,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let path = repository_path(&repository.name);
        let path = path.map_err(|error| unavailable(&error, method))?;
        let written = Written {
            api,
            repository,
            number,
            operation: method,
            path: format!("{path}/pullrequests/{number}"),
        };
        let done = match method {
            "runAction" => written.run(input).await,
            "comment" => written.comment(input).await,
            "submitReview" => written.review(input).await,
            "update" => written.refuse("This host cannot rewrite a change request."),
            "updateComment" => written.refuse("This host cannot rewrite a comment."),
            "replyToThread" => written.refuse("This host cannot reply to a review conversation."),
            "setThreadResolution" => {
                written.refuse("This host cannot resolve a review conversation.")
            }
            "requestReviewers" => written.refuse("This host cannot ask somebody for a review."),
            "setReaction" => written.refuse("This host has no reactions."),
            "setLabels" => {
                written.refuse("This host cannot change the labels on a change request.")
            }
            _ => written.refuse("This action is not supported."),
        };
        done.map_err(|refused| refused.0)
    }
}
