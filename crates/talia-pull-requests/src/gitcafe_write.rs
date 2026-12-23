//! What is written on a `GitCafe` pull request, and what may be chosen for
//! it (`GitCafePullRequestProvider`). The refusals before a write are those of
//! upstream's `PullRequestService`.

use serde_json::{Value, json};

use crate::act::{Refused, access_refusal, is_head_sha, moved};
use crate::gitcafe::{GitCafe, pull_path, query, repository_path, unreadable};
use crate::gitcafe_json as said;
use crate::gitcafe_page::{stack_read, unavailable};
use crate::hosted::ApiError;
use crate::list::{Listing, Repository};
use crate::origin::UNCLEAR;

/// The actions on a pull request this server does.
pub(crate) const ACTIONS: [&str; 6] = [
    "ready",
    "draft",
    "close",
    "reopen",
    "merge",
    "update-branch",
];
const MERGE_METHODS: [&str; 3] = ["merge", "squash", "rebase"];
/// The only update of a branch: a stack's restack moves every layer above.
const UPDATE_METHODS: [&str; 1] = ["rebase"];
const VERDICTS: [&str; 3] = ["approve", "request-changes", "comment"];

const REVIEWER_SCOPES: &str = "This GitCafe token cannot request reviewers. It needs the \
                               pr:review:read and pr:reviewers:write scopes.";
const STACK_MOVED: &str = "The stack changed since it was read. Refresh it and try again.";
const FAILED_STACK_STATES: [&str; 4] =
    ["failed", "stopped", "cancelled", "reconciliation_required"];

pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": MERGE_METHODS,
        "updateMethods": UPDATE_METHODS,
        "search": true,
        "stacks": true,
        "stackActions": true,
        "reactions": true,
        "mentions": true,
        "referenceSigils": [],
        "labels": true,
        "review": { "inlineComment": false, "reply": true, "resolve": true, "verdicts": VERDICTS },
        "reviewers": { "request": true, "listCandidates": true, "searchCandidates": false },
        "edit": { "changeRequest": true, "comment": true },
    })
}

pub(crate) struct Written<'a> {
    pub(crate) api: &'a GitCafe,
    pub(crate) repository: &'a Repository,
    pub(crate) number: u64,
    pub(crate) operation: &'a str,
    /// The API's path of the pull request.
    pub(crate) path: String,
}

/// Whether `id` is one of the host's opaque slugs, which alone go into a path.
pub(crate) fn slug(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// A thread's id as it goes into a path.
fn thread_of(input: &Value) -> Result<&str, ApiError> {
    let id = input["threadId"].as_str().unwrap_or_default();
    match slug(id) {
        true => Ok(id),
        false => Err(ApiError::failed("GitCafe thread ids are opaque slugs.")),
    }
}

/// A write that may have been made says so.
fn told(mut error: ApiError) -> ApiError {
    if error.unclear {
        error.detail = format!("{} {UNCLEAR}", error.detail);
    }
    error
}

/// Whether the layers a stack's action moves are at the heads the person saw
/// (`stackHeadsCurrent`): those up to `number` for a merge, else all.
fn heads_current(stack: &Value, number: u64, merge: bool, expected: &[Value]) -> bool {
    let mut members: Vec<&Value> = list(&stack["members"]).iter().collect();
    members.sort_by_key(|member| member["position"].as_u64());
    let at = members
        .iter()
        .position(|member| member["pullRequestNumber"].as_u64() == Some(number));
    let Some(at) = at else {
        return false;
    };
    if merge {
        members.truncate(at + 1);
    }
    members.retain(|member| member["state"] != "merged");
    members.len() == expected.len()
        && members.iter().all(|member| {
            member["headOid"].is_string()
                && expected.iter().any(|head| {
                    head["number"].as_u64() == member["pullRequestNumber"].as_u64()
                        && head["headSha"] == member["headOid"]
                })
        })
}

pub(crate) fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

impl Written<'_> {
    pub(crate) fn failed(&self, error: &ApiError) -> Refused {
        let mut said = unavailable(error, self.operation);
        // A refusal for want of the token's scopes says which.
        let reviewers = matches!(self.operation, "requestReviewers" | "reviewerCandidates");
        if reviewers && error.status == Some(403) {
            said["detail"] = json!(REVIEWER_SCOPES);
        }
        Refused(said)
    }

    pub(crate) fn refuse<T>(&self, detail: impl Into<String>) -> Result<T, Refused> {
        Err(self.failed(&ApiError::failed(detail)))
    }

    pub(crate) async fn pull(&self) -> Result<Value, Refused> {
        let (host, name) = (&self.repository.host, &self.repository.name);
        let pull = self.api.pull(host, name, self.number).await;
        // A refused read keeps the host's words, not the sentence on scopes.
        pull.map_err(|error| Refused(unavailable(&error, self.operation)))
    }

    /// Asked before each write, so that nothing is written about a pull
    /// request that cannot be read.
    /// What it says this person may do is kept to: `may` names what is about
    /// to be done, and `refusal` is upstream's sentence for one who may not.
    pub(crate) async fn read(&self, may: &str, refusal: &str) -> Result<Value, Refused> {
        let pull = self.pull().await?;
        if said::viewer_permissions(&pull)[may] == true {
            return Ok(pull);
        }
        self.refuse(refusal)
    }

    /// One change at `path`, sent once, and the host's object in answer.
    pub(crate) async fn write(
        &self,
        method: &'static str,
        path: &str,
        body: &Value,
    ) -> Result<Value, Refused> {
        let host = &self.repository.host;
        let sent = self.api.send(host, method, path, Some(body)).await;
        sent.map_err(|error| self.failed(&told(error)))
    }

    /// As `write`, for a change whose answer is not read.
    pub(crate) async fn done(
        &self,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(), Refused> {
        let host = &self.repository.host;
        let sent = self.api.done(host, method, path, body).await;
        sent.map_err(|error| self.failed(&told(error)))
    }

    /// One change of the pull request, at `below` it.
    async fn post(&self, below: &str, body: &Value) -> Result<(), Refused> {
        let path = format!("{}{below}", self.path);
        self.write("POST", &path, body).await.map(drop)
    }

    pub(crate) fn base(&self) -> Result<String, Refused> {
        repository_path(&self.repository.name).map_err(|error| self.failed(&error))
    }

    pub(crate) async fn pages(&self, path: &str) -> Result<(Vec<Value>, bool), Refused> {
        let pages = self.api.pages(&self.repository.host, path).await;
        pages.map_err(|error| self.failed(&error))
    }

    async fn run(&self, input: &Value) -> Result<(), Refused> {
        let action = input["action"].as_str().unwrap_or_default();
        let stack = !input["stackNumber"].is_null();
        let update = input["updateMethod"].as_str();
        let stackable = matches!(action, "merge" | "update-branch")
            && input["expectedStackHeads"].is_array()
            && (action != "update-branch" || update == Some("rebase"));
        if stack && !stackable {
            return self
                .refuse("This stack action is not supported or has no expected head revision.");
        }
        if action == "delete-branch" {
            return self.refuse("This host cannot delete a change request's source branch.");
        }
        if !ACTIONS.contains(&action) {
            return self.refuse(format!("This host cannot {action} a change request."));
        }
        let strategy = input["mergeMethod"].as_str();
        if let Some(strategy) = strategy.filter(|strategy| !MERGE_METHODS.contains(strategy)) {
            return self.refuse(format!(
                "This host cannot merge with the {strategy} strategy."
            ));
        }
        if let Some(method) = update.filter(|method| !UPDATE_METHODS.contains(method)) {
            return self.refuse(format!("This host cannot update a branch by {method}."));
        }
        let pull = self.pull().await?;
        let permissions = said::viewer_permissions(&pull);
        let allowed = if stack && action == "update-branch" {
            permissions["stackRebase"] == true
        } else {
            list(&permissions["actions"]).iter().any(|a| a == action)
        };
        // Only a restack takes a way of updating.
        let restack = stack && action == "update-branch";
        if !allowed || (!restack && update.is_some()) {
            return self.refuse(access_refusal(if allowed {
                "update-branch"
            } else {
                action
            }));
        }
        let head = pull["headOid"].as_str();
        let expected = input["expectedHeadSha"].as_str();
        if let Some(expected) = expected
            && !head.is_some_and(|head| is_head_sha(head, expected))
        {
            return self.refuse(moved(head, expected));
        }
        if stack {
            return self.run_stack(input, action == "merge").await;
        }
        match action {
            "merge" => self.merge(&pull, strategy.unwrap_or("merge")).await,
            "update-branch" => self.refuse("GitCafe cannot update-branch from T3 Code."),
            _ => {
                let path = format!("{}/{action}", self.path);
                let body = json!({ "expectedVersion": pull["version"] });
                self.done("POST", &path, Some(&body)).await
            }
        }
    }

    /// The head that was read and compared is the one sent: the host refuses
    /// another, so a commit pushed meanwhile is not merged.
    async fn merge(&self, pull: &Value, strategy: &str) -> Result<(), Refused> {
        let route = pull["mergeRoute"].as_str().unwrap_or_default();
        if route == "unsupported" {
            return self.refuse("This GitCafe pull request has no supported merge route.");
        }
        // Native merges fence on the target's commit now; a routed one supplies it.
        let base = if route == "provider" {
            pull["observedBaseOid"].as_str().map(str::to_owned)
        } else {
            let branch = pull["targetBranch"].as_str().unwrap_or_default();
            let branch = format!("refs/heads/{branch}");
            let path = format!("{}/commit?{}", self.base()?, query(&[("ref", &branch)]));
            let found = self.api.get(&self.repository.host, &path).await;
            let found = found.map_err(|error| self.failed(&error))?;
            found["oid"].as_str().map(str::to_owned)
        };
        let (Some(head), Some(base)) = (pull["headOid"].as_str(), base) else {
            return self.refuse(
                "GitCafe has not reported the pull request's head and base yet. Refresh and try \
                 again.",
            );
        };
        let body = json!({
            "requestId": self.api.request_id(),
            "expectedVersion": pull["version"],
            "headOid": head,
            "baseOid": base,
            "strategy": strategy,
        });
        let path = format!("{}/merge", self.path);
        let outcome = self.write("POST", &path, &body).await?;
        match outcome["state"].as_str() {
            Some("accepted" | "completed") => Ok(()),
            Some("failed") => {
                // The host's words are cut, and its token taken out, as in
                // every other text of it.
                let reason = match outcome["reason"].as_str() {
                    Some(reason) => self.api.quoted(&self.repository.host, reason).await,
                    None => None,
                };
                let without = || "GitCafe could not merge the pull request.".to_owned();
                self.refuse(reason.unwrap_or_else(without))
            }
            _ => Err(self.failed(&told(ApiError {
                unclear: true,
                ..unreadable()
            }))),
        }
    }

    /// Lands the stack through this pull request, or restacks it.
    async fn run_stack(&self, input: &Value, land: bool) -> Result<(), Refused> {
        let (host, name) = (&self.repository.host, &self.repository.name);
        let stack = stack_read(self.api, host, name, self.number).await;
        let stack = stack.map_err(|error| self.failed(&error))?;
        let expected = list(&input["expectedStackHeads"]);
        if stack.is_null()
            || stack["number"].as_u64() != input["stackNumber"].as_u64()
            || !heads_current(&stack, self.number, land, expected)
        {
            return self.refuse(STACK_MOVED);
        }
        let Some(number) = stack["number"].as_u64() else {
            return self.refuse(STACK_MOVED);
        };
        // Without it the host could not tell that the stack moved.
        let Some(revision) = stack["revision"].as_u64() else {
            return Err(self.failed(&unreadable()));
        };
        let mut body = json!({
            "expectedRevision": revision,
            "requestId": self.api.request_id(),
        });
        if land {
            body["throughPullRequestNumber"] = json!(self.number);
            body["strategy"] = json!(input["mergeMethod"].as_str().unwrap_or("merge"));
        }
        let step = if land { "land-through" } else { "restack" };
        let path = format!("{}/pulls/stacks/{number}/{step}", self.base()?);
        let outcome = self.write("POST", &path, &body).await?;
        match outcome["state"].as_str() {
            Some(state) if FAILED_STACK_STATES.contains(&state) => self.refuse(format!(
                "GitCafe's stack operation {state}. Lower layers may have landed or \
                     moved already; look at the stack first."
            )),
            Some(_) => Ok(()),
            None => Err(self.failed(&told(ApiError {
                unclear: true,
                ..unreadable()
            }))),
        }
    }

    async fn review(&self, input: &Value) -> Result<(), Refused> {
        let verdict = input["verdict"].as_str().unwrap_or_default();
        let access = match verdict {
            "approve" => "approve",
            "request-changes" => "request changes on",
            _ => "review",
        };
        if !VERDICTS.contains(&verdict) {
            return self.refuse(format!("This host cannot {access} a change request."));
        }
        if !list(&input["comments"]).is_empty() {
            return self.refuse("This host cannot comment on a line of a change request.");
        }
        let body = input["body"].as_str().unwrap_or_default();
        if verdict != "approve" && talia_prims::js::trim(body).is_empty() {
            return self.refuse("A review needs a summary or at least one comment.");
        }
        let pull = self.pull().await?;
        let permissions = said::viewer_permissions(&pull);
        if !list(&permissions["verdicts"]).iter().any(|v| v == verdict) {
            return self.refuse(format!(
                "You need write access on this repository to {access} a change request."
            ));
        }
        let head = pull["headOid"].as_str();
        if let Some(expected) = input["expectedHeadSha"].as_str()
            && !head.is_some_and(|head| is_head_sha(head, expected))
        {
            return self.refuse(moved(head, expected));
        }
        let Some(head) = head else {
            return self.refuse("GitCafe has not reported the pull request's head.");
        };
        let said = match verdict {
            "request-changes" => "request_changes",
            other => other,
        };
        let mut review = json!({ "verdict": said });
        if !body.is_empty() {
            review["body"] = json!(body);
        }
        review["commitOid"] = json!(head);
        review["expectedVersion"] = pull["version"].clone();
        review["requestId"] = json!(self.api.request_id());
        self.post("/reviews", &review).await
    }

    async fn comment(&self, input: &Value) -> Result<(), Refused> {
        let refusal = "You need write access on this repository to comment on a change request.";
        self.read("comment", refusal).await?;
        self.post("/comments/", &json!({ "body": input["body"] }))
            .await
    }

    async fn reply(&self, input: &Value) -> Result<(), Refused> {
        let thread = thread_of(input).map_err(|error| self.failed(&error))?;
        let refusal = "You need write access on this repository to reply to a review conversation.";
        self.read("comment", refusal).await?;
        let below = format!("/comments/{thread}/replies");
        self.post(&below, &json!({ "body": input["body"] })).await
    }

    async fn resolve(&self, input: &Value) -> Result<(), Refused> {
        let thread = thread_of(input).map_err(|error| self.failed(&error))?;
        let refusal = "You need write access on this repository, or to have opened this change \
                       request, to resolve a review conversation.";
        self.read("resolve", refusal).await?;
        let (comments, _) = self.pages(&format!("{}/comments", self.path)).await?;
        // A reply names its thread's root, so it is not taken for one.
        let root = comments
            .iter()
            .find(|comment| comment["id"] == thread && comment["threadId"] == thread);
        let Some((root, version)) = root.zip(root.and_then(|root| root["version"].as_u64())) else {
            let error = ApiError::failed("GitCafe did not return the thread root.");
            return Err(self.failed(&error));
        };
        let resolved = input["resolved"] == true;
        if !root["resolvedAt"].is_null() == resolved {
            return Ok(());
        }
        let action = if resolved { "resolve" } else { "unresolve" };
        let below = format!("/comments/{thread}/{action}");
        self.post(&below, &json!({ "expectedVersion": version }))
            .await
    }
}

impl<'a> Written<'a> {
    fn new(
        method: &'a str,
        api: &'a GitCafe,
        repository: &'a Repository,
        input: &Value,
    ) -> Result<Self, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let path = pull_path(&repository.name, number);
        let path = path.map_err(|error| unavailable(&error, method))?;
        Ok(Self {
            api,
            repository,
            number,
            operation: method,
            path,
        })
    }
}

impl Listing {
    /// A write of upstream's `pullRequests.*` on a `GitCafe` pull request.
    pub(crate) async fn gitcafe_act(
        &self,
        method: &str,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let written = Written::new(method, api, repository, input)?;
        let done = match method {
            "comment" => written.comment(input).await,
            "replyToThread" => written.reply(input).await,
            "setThreadResolution" => written.resolve(input).await,
            "runAction" => written.run(input).await,
            "submitReview" => written.review(input).await,
            "update" => written.update(input).await,
            "updateComment" => written.edit_comment(input).await,
            "setReaction" => written.react(input).await,
            "setLabels" => written.label(input).await,
            "requestReviewers" => written.ask_review(input).await,
            _ => Err(Refused::say(method, "This action is not supported.")),
        };
        done.map_err(|refused| refused.0)
    }

    /// `labelCandidates` or `reviewerCandidates` of a `GitCafe` pull request.
    pub(crate) async fn gitcafe_choices(
        &self,
        method: &str,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let written = Written::new(method, api, repository, input)?;
        let listed = if method == "labelCandidates" {
            written.label_candidates().await
        } else {
            written.reviewer_candidates().await
        };
        listed.map_err(|refused| refused.0)
    }
}
