//! What the pages offer for a pull request on Cursor Origin, and the writes of
//! them: the checks of `PullRequestService`, then the requests of
//! `OriginPullRequestProvider`. Every change is one request that is not sent
//! again; one that got no clear answer says so.

use serde_json::{Value, json};

use crate::act::Refused;
use crate::github::Method;
use crate::list::{Listing, Repository};
use crate::origin::{OriginError, repository_path, segment, unavailable};
use crate::origin_page::OriginPages;

/// What can be done with a pull request so far.
pub(crate) const ACTIONS: [&str; 0] = [];
const VERDICTS: [&str; 0] = [];

/// What the pages offer for an Origin pull request.
pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": [],
        "search": false,
        "reactions": false,
        "review": {
            "inlineComment": false,
            "reply": true,
            "resolve": true,
            "verdicts": VERDICTS,
        },
        "reviewers": { "request": false, "listCandidates": false },
        "edit": { "changeRequest": false, "comment": false },
    })
}

/// Origin says nothing about what the reader may do, so what it has is offered
/// and it explains a refusal itself.
pub(crate) fn viewer_permissions() -> Value {
    json!({
        "actions": ACTIONS,
        "comment": true,
        "resolve": true,
        "verdicts": VERDICTS,
        "requestReviewers": false,
    })
}

/// One change: how it is sent, where to and what.
type Change = (Method, String, Value);

fn change(
    method: &str,
    repository: &Repository,
    input: &Value,
) -> Result<Option<Change>, OriginError> {
    let number = input["number"].as_u64().unwrap_or_default();
    let pull = OriginPages::pull_path(&repository.name, number)?;
    let thread = input["threadId"].as_str().unwrap_or_default();
    Ok(match method {
        "comment" => Some((
            Method::POST,
            format!("{pull}/comments"),
            json!({ "body": input["body"] }),
        )),
        "replyToThread" => Some((
            Method::POST,
            format!("{pull}/comments"),
            json!({ "body": input["body"], "threadId": thread }),
        )),
        "setThreadResolution" => {
            let path = repository_path(&repository.name)?;
            Some((
                Method::PATCH,
                format!("{path}/pulls/threads/{}", segment(thread)?),
                json!({ "resolved": input["resolved"] }),
            ))
        }
        _ => None,
    })
}

/// Why `method`, which is none of the changes, is not done.
fn refusal(method: &str, input: &Value) -> String {
    match method {
        "runAction" => {
            let action = input["action"].as_str().unwrap_or_default();
            if action == "delete-branch" {
                return "This host cannot delete a change request's source branch.".to_owned();
            }
            return format!("This host cannot {action} a change request.");
        }
        "submitReview" => {
            let verdict = match input["verdict"].as_str().unwrap_or_default() {
                "comment" => "review",
                "request-changes" => "request changes on",
                verdict => verdict,
            };
            return format!("This host cannot {verdict} a change request.");
        }
        "update" => "This host cannot rewrite a change request.",
        "updateComment" => "This host cannot rewrite a comment.",
        "requestReviewers" => "This host cannot ask somebody for a review.",
        "reviewerCandidates" => "This host cannot say who may review a change request.",
        "setReaction" => "This host has no reactions.",
        "setLabels" | "labelCandidates" => {
            "This host cannot change the labels on a change request."
        }
        "threadComments" => "This host does not page review thread comments.",
        "artifacts" => "This host does not support pull request artifacts.",
        "checkLogs" => "This host cannot read check logs.",
        "rerunChecks" => "This host cannot re-run checks.",
        "diffFileContents" => "This host cannot expand unchanged pull request lines.",
        "filesViewed" | "setFilesViewed" => {
            "This host does not track which files a reader has seen."
        }
        _ => "This action is not supported.",
    }
    .to_owned()
}

impl Listing {
    /// Refuses `method`, which upstream has not for Origin, for a pull request
    /// there.
    pub(crate) async fn origin_lacks(&self, method: &str, input: &Value) -> Result<(), Value> {
        match self.on_origin(input).await {
            Some(_) => Err(Refused::say(method, refusal(method, input)).0),
            None => Ok(()),
        }
    }

    /// A write of upstream's `pullRequests.*` on an Origin pull request.
    pub(crate) async fn origin_act(
        &self,
        pages: &OriginPages,
        method: &str,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let failed = |error: OriginError| unavailable(&error, method);
        let Some((verb, path, body)) = change(method, repository, input).map_err(failed)? else {
            return Err(Refused::say(method, refusal(method, input)).0);
        };
        let sent = pages.origin.write(&repository.root, verb, &path, &body);
        pages.origin.guarded(true, sent).await.map_err(failed)
    }
}
