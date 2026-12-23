//! The writes of the pages on a Bitbucket pull request, and who can be asked
//! for a review: the checks of `PullRequestService`, then the requests of
//! `BitbucketPullRequestApi`.
//!
//! Every change is one request that is not sent again, whatever answers it. A
//! review is several, in upstream's order, the verdict last: the first that
//! fails ends it, so that a review sent in part never leaves an approval.

use futures_util::future::join;
use serde_json::{Value, json};

use crate::act::{Refused, access_refusal, is_head_sha, moved};
use crate::bitbucket::{Bitbucket, BitbucketError};
use crate::bitbucket_page::{
    MAX_PAGES, PAGE, actor, literal, pages, pull, read_pull, repository_path, trimmed, unavailable,
};
use crate::github::Method;
use crate::list::{Listing, Repository};
use crate::remote::encode_component;

/// What Bitbucket can be told to do with a pull request. No endpoint reopens a
/// declined one or changes whether it is a draft.
pub(crate) const ACTIONS: [&str; 2] = ["merge", "close"];
const METHODS: [&str; 3] = ["merge", "squash", "rebase"];
const VERDICTS: [&str; 3] = ["comment", "approve", "request-changes"];
const CANDIDATES: &str = "listReviewerCandidates";
const MEMBERS_TTL_MS: i64 = 60_000;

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
            "inlineComment": true,
            "reply": true,
            "resolve": true,
            "verdicts": VERDICTS,
        },
        "reviewers": {
            "request": true,
            "listCandidates": true,
            "searchCandidates": true,
        },
        "edit": { "changeRequest": true, "comment": true },
        // Bitbucket keeps none, so this server does.
        "viewedFiles": "environment",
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

/// A review's comment on a line: `to` names a line of the new file, `from` one
/// of the old (`bitbucketReviewPosition`).
fn line_comment(draft: &Value) -> Value {
    let position = &draft["position"];
    let old = match position["kind"].as_str() {
        Some("deleted") => true,
        Some("context") => position["side"] == "left",
        _ => false,
    };
    let (end, line) = match old {
        true => ("from", &position["oldLine"]),
        false => ("to", &position["newLine"]),
    };
    let mut comment = comment_of(draft["body"].as_str().unwrap_or_default());
    comment["inline"] = json!({ "path": draft["path"] });
    comment["inline"][end] = line.clone();
    comment
}

/// JavaScript's `Number(id)` of a comment's id, as the body of a reply has it.
fn numbered(id: &str) -> Value {
    let id = talia_prims::js::trim(id);
    match id.is_empty() {
        true => json!(0),
        false => id.parse::<u64>().map_or(Value::Null, Value::from),
    }
}

/// The reviewers of a pull request by id, which a write replaces as a whole,
/// and its author.
async fn reviewers_of(
    api: &Bitbucket,
    path: &str,
) -> Result<(Vec<String>, Option<String>), BitbucketError> {
    const OPERATION: &str = "getPullRequest";
    let raw = api.json(path, OPERATION).await?;
    let read = pull(&raw).ok_or(BitbucketError::Unreadable(OPERATION))?;
    let listed = raw["reviewers"].as_array().into_iter().flatten();
    let mut ids: Vec<String> = Vec::new();
    for id in listed.filter_map(|reviewer| trimmed(&reviewer["uuid"])) {
        if !ids.iter().any(|held| held == id) {
            ids.push(id.to_owned());
        }
    }
    let author = read
        .author
        .as_ref()
        .and_then(|author| author["login"].as_str());
    Ok((ids, author.map(str::to_owned)))
}

/// A workspace's member as somebody to ask, with Atlassian's account id, which
/// is matched and never sent: a write names the UUID.
fn member(raw: &Value) -> Option<(Value, Option<String>)> {
    let user = &raw["user"];
    let id = trimmed(&user["uuid"])?;
    let mut candidate = actor(user)?;
    candidate["id"] = json!(id);
    candidate["kind"] = json!("user");
    candidate["isRequested"] = json!(false);
    Some((candidate, trimmed(&user["account_id"]).map(str::to_owned)))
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
        if verdict != "approve" && !said && comments.is_empty() {
            return self.refuse("A review needs a summary or at least one comment.");
        }
        self.writes().await?;
        self.pinned(input).await?;
        for draft in comments {
            self.post("/comments", Some(line_comment(draft))).await?;
        }
        if said {
            self.post("/comments", Some(comment_of(body))).await?;
        }
        match verdict {
            "approve" => self.post("/approve", None).await,
            "request-changes" => self.post("/request-changes", None).await,
            _ => Ok(()),
        }
    }

    async fn reply(&self, input: &Value) -> Result<(), Refused> {
        self.writes().await?;
        let mut reply = comment_of(input["body"].as_str().unwrap_or_default());
        let thread = input["threadId"].as_str().unwrap_or_default();
        reply["parent"] = json!({ "id": numbered(thread) });
        self.post("/comments", Some(reply)).await
    }

    async fn resolve(&self, input: &Value) -> Result<(), Refused> {
        self.writes().await?;
        let thread = input["threadId"].as_str().unwrap_or_default();
        let below = format!("/comments/{}/resolve", encode_component(thread));
        let method = match input["resolved"] == true {
            true => Method::POST,
            false => Method::DELETE,
        };
        self.send(method, &below, None).await
    }

    async fn rewrite(&self, input: &Value) -> Result<(), Refused> {
        if !input["maintainerCanModify"].is_null() {
            return self.refuse("This host does not support maintainer edits.");
        }
        // Only what is named is sent: the rest may have changed meanwhile.
        let mut changed = json!({});
        for (ours, theirs) in [("title", "title"), ("body", "description")] {
            if let Some(value) = input.get(ours).filter(|value| value.is_string()) {
                changed[theirs] = value.clone();
            }
        }
        if changed.as_object().is_none_or(serde_json::Map::is_empty) {
            return self.refuse("Nothing was changed.");
        }
        self.send(Method::PUT, "", Some(changed)).await
    }

    async fn edit_comment(&self, input: &Value) -> Result<(), Refused> {
        let id = input["commentId"].as_str().unwrap_or_default();
        let below = format!("/comments/{}", encode_component(id));
        let body = input["body"].as_str().unwrap_or_default();
        self.send(Method::PUT, &below, Some(comment_of(body))).await
    }

    /// Asks `reviewers` for a review, or no longer. Bitbucket takes the whole
    /// list, so it is read just before.
    async fn ask_review(&self, input: &Value) -> Result<(), Refused> {
        self.writes().await?;
        let read = reviewers_of(self.api, &self.path).await;
        let (mut ids, _) = read.map_err(|error| self.failed(error))?;
        let named = input["reviewers"].as_array().into_iter().flatten();
        for id in named.filter_map(|reviewer| reviewer["id"].as_str()) {
            match input["requested"] == true {
                true if !ids.iter().any(|held| held == id) => ids.push(id.to_owned()),
                true => {}
                false => ids.retain(|held| held != id),
            }
        }
        let listed: Vec<Value> = ids.iter().map(|id| json!({ "uuid": id })).collect();
        let body = json!({ "reviewers": listed });
        self.send(Method::PUT, "", Some(body)).await
    }
}

impl Listing {
    /// Everybody of the workspace, held a minute for one account: a search
    /// asks with each letter typed. Without an account to hold them by, they
    /// are read every time.
    async fn bitbucket_members(
        &self,
        api: &Bitbucket,
        first: &str,
    ) -> Result<Vec<Value>, BitbucketError> {
        let user = api.json("/user", "getViewer").await.ok();
        let account = user
            .as_ref()
            .and_then(|user| trimmed(&user["account_id"]).or_else(|| trimmed(&user["uuid"])));
        let key = account.map(|account| format!("bitbucket members {account} {first}"));
        if let Some(key) = &key
            && let Some(Value::Array(held)) = self.held(key, MEMBERS_TTL_MS, MEMBERS_TTL_MS)
        {
            return Ok(held);
        }
        let (found, _) = pages(api, first.to_owned(), CANDIDATES, MAX_PAGES).await?;
        let members: Vec<Value> = found.into_iter().flatten().collect();
        if let Some(key) = key {
            self.hold(key, Value::Array(members.clone()));
        }
        Ok(members)
    }

    /// `pullRequests.reviewerCandidates`: the workspace's members but for the
    /// author. Bitbucket asks only people, and lists a repository's own to
    /// admins alone.
    pub(crate) async fn bitbucket_candidates(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let failed = |error: BitbucketError| unavailable(&error, "reviewerCandidates");
        let writes = can_write(api, &repository.name).await;
        writes.map_err(failed)?;
        let path = repository_path(&repository.name).map_err(failed)?;
        let path = format!("{path}/pullrequests/{number}");
        let workspace = repository.name.split('/').next().unwrap_or_default();
        let workspace = encode_component(talia_prims::js::trim(workspace));
        let first = format!("/workspaces/{workspace}/members?pagelen={PAGE}");
        let query = input["query"].as_str().unwrap_or_default();
        let query = talia_prims::js::trim(query).to_lowercase();
        let members = async {
            if !query.is_empty() {
                let members = self.bitbucket_members(api, &first).await?;
                return Ok((members, false));
            }
            let (members, next) = api.page(&first, CANDIDATES).await?;
            Ok((members, next.is_some()))
        };
        let (pull, members) = join(reviewers_of(api, &path), members).await;
        let (requested, author) = pull.map_err(failed)?;
        let (members, truncated) = members.map_err(failed)?;
        let matches = |value: &Value| {
            let value = value.as_str().map(str::to_lowercase);
            value.is_some_and(|value| value.contains(&query))
        };
        let candidates: Vec<Value> = members
            .iter()
            .filter_map(member)
            .filter_map(|(mut candidate, account)| {
                if author.is_some() && candidate["login"].as_str() == author.as_deref() {
                    return None;
                }
                let id = candidate["id"].as_str().unwrap_or_default();
                let asked = requested.iter().any(|held| held == id);
                candidate["isRequested"] = json!(asked);
                // Shown as the login, so that what matches logins takes it.
                if let Some(account) = account
                    && account.to_lowercase() == query
                {
                    candidate["login"] = json!(account);
                    return Some(candidate);
                }
                let id = candidate["id"].as_str().map(str::to_lowercase);
                let found = query.is_empty()
                    || matches(&candidate["login"])
                    || matches(&candidate["name"])
                    || id.as_deref() == Some(query.as_str());
                found.then_some(candidate)
            })
            .collect();
        Ok(json!({ "candidates": candidates, "truncated": truncated }))
    }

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
            "update" => written.rewrite(input).await,
            "updateComment" => written.edit_comment(input).await,
            "replyToThread" => written.reply(input).await,
            "setThreadResolution" => written.resolve(input).await,
            "requestReviewers" => written.ask_review(input).await,
            "setReaction" => written.refuse("This host has no reactions."),
            "setLabels" => {
                written.refuse("This host cannot change the labels on a change request.")
            }
            _ => written.refuse("This action is not supported."),
        };
        done.map_err(|refused| refused.0)
    }
}
