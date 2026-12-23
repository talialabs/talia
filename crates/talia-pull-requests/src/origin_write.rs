//! What the pages offer for a pull request on Cursor Origin, and the writes of
//! them: the checks of `PullRequestService`, then the requests of
//! `OriginPullRequestProvider`. Every change is one request that is not sent
//! again; one that got no clear answer says so.

use serde_json::{Value, json};

use crate::act::{Refused, is_head_sha, moved};
use crate::github::Method;
use crate::list::{Listing, Repository, lock};
use crate::origin::{OriginError, repository_path, segment, unavailable};
use crate::origin_json::Pull;
use crate::origin_page::{BASE_TIP, OriginPages};

pub(crate) const ACTIONS: [&str; 5] = ["merge", "ready", "draft", "close", "reopen"];
/// Origin has no rebase merge.
const MERGE_METHODS: [&str; 2] = ["merge", "squash"];
const VERDICTS: [&str; 3] = ["comment", "approve", "request-changes"];

/// What the pages offer for an Origin pull request.
pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": MERGE_METHODS,
        "search": false,
        "reactions": false,
        "review": {
            "inlineComment": true,
            "reply": true,
            "resolve": true,
            "verdicts": VERDICTS,
        },
        "reviewers": { "request": false, "listCandidates": false },
        "edit": { "changeRequest": true, "comment": true },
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

/// The change of the pull request itself that `runAction` asks for.
fn action(pull: String, input: &Value) -> Option<Change> {
    let changed = match input["action"].as_str()? {
        "merge" => {
            // Without one Origin takes a method that the repository allows.
            let mut body = json!({});
            if input["mergeMethod"].is_string() {
                body["mergeMethod"] = input["mergeMethod"].clone();
            }
            return Some((Method::POST, format!("{pull}/merge"), body));
        }
        "close" => json!({ "state": "closed" }),
        "reopen" => json!({ "state": "open" }),
        "ready" => json!({ "draft": false }),
        "draft" => json!({ "draft": true }),
        _ => return None,
    };
    Some((Method::PATCH, pull, changed))
}

/// The side and the line of a review's position, of the old file or the new.
fn line_of(position: &Value) -> (&'static str, &Value) {
    let old = match position["kind"].as_str() {
        Some("deleted") => true,
        Some("added") => false,
        _ => position["side"] == "left",
    };
    match old {
        true => ("left", &position["oldLine"]),
        false => ("right", &position["newLine"]),
    }
}

/// Where a review's comment is: its side, its first line and its last. `None`
/// when these are not on one side, or not in this order.
fn lines_of(draft: &Value) -> Option<(&'static str, &Value, &Value)> {
    let (side, end) = line_of(&draft["position"]);
    let first = &draft["startPosition"];
    if first.is_null() {
        return Some((side, end, end));
    }
    let (other, start) = line_of(first);
    (other == side && start.as_u64()? <= end.as_u64()?).then_some((side, start, end))
}

fn line_comment(draft: &Value) -> Option<Value> {
    let (side, start, end) = lines_of(draft)?;
    Some(json!({
        "body": draft["body"],
        "inline": { "path": draft["path"], "side": side, "startLine": start, "endLine": end },
    }))
}

fn change(
    method: &str,
    repository: &Repository,
    input: &Value,
) -> Result<Option<Change>, OriginError> {
    let number = input["number"].as_u64().unwrap_or_default();
    let pull = OriginPages::pull_path(&repository.name, number)?;
    let thread = input["threadId"].as_str().unwrap_or_default();
    Ok(match method {
        "runAction" => action(pull, input),
        "submitReview" => {
            let verdict = match input["verdict"].as_str() {
                Some("request-changes") => "request_changes",
                verdict => verdict.unwrap_or_default(),
            };
            let drafts = input["comments"].as_array().into_iter().flatten();
            let comments: Vec<Value> = drafts.filter_map(line_comment).collect();
            let body = json!({ "verdict": verdict, "body": input["body"], "comments": comments });
            Some((Method::POST, format!("{pull}/reviews"), body))
        }
        "update" => {
            // Only what is named is sent: the rest may have changed meanwhile.
            let mut changed = json!({});
            for field in ["title", "body"] {
                if input[field].is_string() {
                    changed[field] = input[field].clone();
                }
            }
            Some((Method::PATCH, pull, changed))
        }
        "updateComment" => {
            let path = repository_path(&repository.name)?;
            let comment = segment(input["commentId"].as_str().unwrap_or_default())?;
            Some((
                Method::PATCH,
                format!("{path}/pulls/comments/{comment}"),
                json!({ "body": input["body"] }),
            ))
        }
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

/// Why the action is not asked of Origin at all.
fn refused_action(input: &Value) -> Option<String> {
    let action = input["action"].as_str().unwrap_or_default();
    if action == "delete-branch" {
        return Some("This host cannot delete a change request's source branch.".to_owned());
    }
    if !input["stackNumber"].is_null() {
        return Some(
            "This stack action is not supported or has no expected head revision.".to_owned(),
        );
    }
    if !ACTIONS.contains(&action) {
        return Some(format!("This host cannot {action} a change request."));
    }
    if let Some(method) = input["mergeMethod"].as_str()
        && !MERGE_METHODS.contains(&method)
    {
        return Some(format!(
            "This host cannot merge with the {method} strategy."
        ));
    }
    let update = input["updateMethod"].as_str()?;
    Some(format!("This host cannot update a branch by {update}."))
}

/// Why `method` is not asked of Origin with this `input`.
fn refusal(method: &str, input: &Value) -> Option<String> {
    let said = match method {
        "runAction" => return refused_action(input),
        "comment" | "replyToThread" | "setThreadResolution" | "updateComment" => return None,
        "submitReview" => {
            let verdict = input["verdict"].as_str().unwrap_or_default();
            if !VERDICTS.contains(&verdict) {
                return Some(format!("This host cannot {verdict} a change request."));
            }
            let body = input["body"].as_str().unwrap_or_default();
            let drafts = input["comments"].as_array().map_or(&[][..], Vec::as_slice);
            if drafts.iter().any(|draft| lines_of(draft).is_none()) {
                "A comment on several lines has to begin and end on the same side of the change."
            } else if verdict == "approve"
                || !drafts.is_empty()
                || !talia_prims::js::trim(body).is_empty()
            {
                return None;
            } else {
                "A review needs a summary or at least one comment."
            }
        }
        "update" if !input["maintainerCanModify"].is_null() => {
            "This host does not support maintainer edits."
        }
        "update" if input["title"].is_string() || input["body"].is_string() => return None,
        "update" => "Nothing was changed.",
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
    };
    Some(said.to_owned())
}

/// Why the pull request in this state is not opened again or made ready:
/// Origin does both with either request, so that one that is closed would be
/// opened and a draft published unasked.
fn misplaced(action: &str, state: &str) -> Option<&'static str> {
    match (action, state) {
        ("reopen" | "ready", "merged") => Some("This pull request is merged already."),
        ("reopen", "open") => Some("This pull request is open already."),
        ("ready", "closed") => Some("This pull request is closed. Reopen it first."),
        _ => None,
    }
}

/// Reads the pull request where the change depends on how it is now, and puts
/// into `body` what holds Origin to it. Or says why it is not to be changed:
/// its head is not the one the person read, or it would be merged with an open
/// one below it, which the pages do not show.
async fn prepare(
    pages: &OriginPages,
    method: &str,
    repository: &Repository,
    input: &Value,
    body: &mut Value,
) -> Result<Option<String>, OriginError> {
    let action = match method {
        "runAction" => input["action"].as_str().unwrap_or_default(),
        _ => "",
    };
    let merges = action == "merge";
    let expected = input["expectedHeadSha"].as_str();
    if expected.is_none() && !matches!(action, "merge" | "reopen" | "ready") {
        return Ok(None);
    }
    // Read afresh, not what a page was given a moment ago.
    let read = async |number| -> Result<Pull, OriginError> {
        let path = OriginPages::pull_path(&repository.name, number)?;
        let pull: Pull = pages.origin.get(&repository.root, &path).await?;
        Ok(pull)
    };
    let pull = read(input["number"].as_u64().unwrap_or_default()).await?;
    let head = pull.head_sha();
    if let Some(expected) = expected
        && !head.is_some_and(|head| is_head_sha(head, expected))
    {
        return Ok(Some(moved(head, expected)));
    }
    if let Some(misplaced) = misplaced(action, pull.state()) {
        return Ok(Some(misplaced.to_owned()));
    }
    if action == "reopen" && pull.is_draft() {
        // Otherwise it is published too.
        body["draft"] = json!(true);
    }
    if method == "submitReview"
        && let Some(version) = pull.version_number()
    {
        // The verdict and the lines are of the head that was read.
        if pull.version_head() != head {
            let detail = "Cursor Origin is still taking in a push. Read the changes again and \
                          send the review then.";
            return Ok(Some(detail.to_owned()));
        }
        body["versionNumber"] = json!(version);
    }
    if !merges {
        return Ok(None);
    }
    let Some(head) = head else {
        let detail = "Cursor Origin does not say which commit it would merge.";
        return Ok(Some(detail.to_owned()));
    };
    // Origin merges nothing if there was a push since.
    body["expectedHeadSha"] = json!(head);
    let Some(parent) = pull.stacked_on() else {
        return Ok(None);
    };
    if read(parent).await?.state() != "open" {
        return Ok(None);
    }
    Ok(Some(format!(
        "This pull request is stacked on #{parent}. Merge #{parent} first, or merge the stack on \
         Cursor Origin."
    )))
}

impl Listing {
    /// Refuses `method`, which upstream has not for Origin, for a pull request
    /// there.
    pub(crate) async fn origin_lacks(&self, method: &str, input: &Value) -> Result<(), Value> {
        match self.on_origin(input).await {
            Some(_) => {
                let refused = refusal(method, input).unwrap_or_default();
                Err(Refused::say(method, refused).0)
            }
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
        let say = |detail: String| Refused::say(method, detail).0;
        let failed = |error: OriginError| unavailable(&error, method);
        if let Some(refused) = refusal(method, input) {
            return Err(say(refused));
        }
        let Some((verb, path, mut body)) = change(method, repository, input).map_err(failed)?
        else {
            return Err(say("This action is not supported.".to_owned()));
        };
        let merges = method == "runAction" && input["action"] == "merge";
        let work = async {
            let against = prepare(pages, method, repository, input, &mut body).await?;
            if against.is_some() {
                return Ok(against);
            }
            let sent = pages.origin.write(&repository.root, verb, &path, &body);
            match sent.await {
                Err(error) if merges && error.status == Some(409) => Ok(Some(format!(
                    "The head has moved, so nothing was merged. Review the new commits first. \
                     Cursor Origin says: {}",
                    error.detail
                ))),
                sent => sent.map(|()| None),
            }
        };
        let done = pages.origin.guarded(true, work).await;
        if merges {
            // Every other pull request into its base is compared with that.
            lock(&self.cache).retain(|key, _| !key.starts_with(BASE_TIP));
        }
        match done.map_err(failed)? {
            Some(against) => Err(say(against)),
            None => Ok(()),
        }
    }
}
