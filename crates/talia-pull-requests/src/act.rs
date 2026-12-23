//! Acting on a pull request: `pullRequests.runAction`, `comment`,
//! `submitReview`, `update` and the writes of `talk` on GitHub.

use serde_json::{Map, Value, json};

use crate::bitbucket::waited_for;
use crate::detail::{Pull, Run, allowed_actions, can_write, missing_pull_ref};
use crate::github::{Context, GitHubError, GraphQlRequest, Method, RestRequest};
use crate::list::{Listing, Repository};
use crate::merge_message::without_agent_credits;
use crate::summary::ReadFailure;

/// Every other document an action sends, one a line.
const DOCUMENTS: &str = include_str!("github/queries/actions.graphql");

pub(crate) fn document(name: &str) -> &'static str {
    let found = DOCUMENTS.lines().find(|line| {
        let after = line.split_once(' ').map_or("", |(_, rest)| rest);
        after
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('('))
    });
    found.unwrap_or_default()
}

/// Whether `expected` names `head`: the full SHA, or a hex prefix of at least
/// 7 characters.
pub(crate) fn is_head_sha(head: &str, expected: &str) -> bool {
    let wanted = expected.to_ascii_lowercase();
    if wanted.len() >= 7 && wanted.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        head.to_ascii_lowercase().starts_with(&wanted)
    } else {
        head == expected
    }
}

/// The refusal when the head is not the one the caller named.
pub(crate) fn moved(head: Option<&str>, expected: &str) -> String {
    format!(
        "The head is now {}, not {expected}. Review the new commits first.",
        head.unwrap_or("unknown")
    )
}

/// The methods the repository (`found`) and the branch's rules both allow.
pub(crate) fn allowed_methods(found: &Value, linear: bool, applied: &[Value]) -> Vec<&'static str> {
    let linear = linear
        || applied
            .iter()
            .any(|rule| rule["type"] == "REQUIRED_LINEAR_HISTORY");
    let allows = |method: &str, repository: &str| {
        let wanted = method.to_uppercase();
        found[repository] == true
            && !(method == "merge" && linear)
            && applied.iter().all(|rule| {
                let allowed = rule["parameters"]["allowedMergeMethods"].as_array();
                allowed.is_none_or(|allowed| allowed.iter().any(|m| *m == wanted))
            })
    };
    [
        ("merge", "mergeCommitAllowed"),
        ("squash", "squashMergeAllowed"),
        ("rebase", "rebaseMergeAllowed"),
    ]
    .into_iter()
    .filter(|(method, repository)| allows(method, repository))
    .map(|(method, _)| method)
    .collect()
}

/// The one asked for, or the first of `allowed`.
pub(crate) fn chosen_method(
    allowed: &[&'static str],
    wanted: Option<&str>,
    branch: &str,
) -> Result<&'static str, Refused> {
    let method = match wanted {
        None => allowed.first().copied(),
        Some(wanted) => allowed.iter().find(|method| **method == wanted).copied(),
    };
    method.ok_or_else(|| {
        let detail = match wanted {
            Some(wanted) if !allowed.is_empty() => format!(
                "The {wanted} merge method is unavailable for {branch}. Allowed methods: {}.",
                allowed.join(", ")
            ),
            _ => format!("No merge method is allowed for {branch}."),
        };
        Refused::say("runAction", detail)
    })
}

/// Why an action did not happen.
pub(crate) struct Refused(pub(crate) Value);

impl Refused {
    pub(crate) fn say(operation: &str, detail: impl Into<String>) -> Self {
        Self(json!({
            "_tag": "PullRequestOperationError",
            "operation": operation,
            "detail": detail.into(),
        }))
    }
}

/// The failure of a request to GitHub as the action's error.
pub(crate) fn refused(operation: &str) -> impl Fn(GitHubError) -> Refused {
    move |error| {
        let mut wire = ReadFailure::from(error).wire();
        if wire["_tag"] == "PullRequestOperationError" {
            wire["operation"] = json!(operation);
        }
        Refused(wire)
    }
}

/// What the viewer may do here.
pub(crate) struct Viewer {
    actions: Vec<&'static str>,
    pub(crate) authored: bool,
    pub(crate) writes: bool,
    /// May change labels.
    pub(crate) triages: bool,
}

/// What upstream refuses before it looks for the project.
fn blank(method: &str, input: &Value) -> Result<(), Refused> {
    let detail = match method {
        "comment" | "updateComment" => "A comment cannot be empty.",
        "replyToThread" => "A reply cannot be empty.",
        _ => return Ok(()),
    };
    let body = input["body"].as_str().unwrap_or_default();
    if talia_prims::js::trim(body).is_empty() {
        return Err(Refused::say(method, detail));
    }
    Ok(())
}

pub(crate) fn access_refusal(action: &str) -> &'static str {
    match action {
        "merge" => "You need write access on this repository to merge.",
        "ready" => {
            "You need write access on this repository, or to have opened this change request, to mark it ready for review."
        }
        "draft" => {
            "You need write access on this repository, or to have opened this change request, to return it to a draft."
        }
        "close" => {
            "You need write access on this repository, or to have opened this change request, to close it."
        }
        "reopen" => {
            "You need write access on this repository, or to have opened this change request, to reopen it."
        }
        "update-branch" => {
            "You need write access on this repository, or to have opened this change request, to update its branch."
        }
        "enable-auto-merge" => {
            "Auto-merge needs write access on this repository, and the repository has to allow it."
        }
        "disable-auto-merge" => {
            "You need write access on this repository to stop it being merged for you once it is ready."
        }
        "revert" => "You need write access on this repository to open a revert pull request.",
        "delete-branch" => "You need write access on the source repository to delete its branch.",
        _ => {
            "You need write access on this repository to approve workflows from a fork pull request."
        }
    }
}

pub(crate) struct Target<'a> {
    pub(crate) repository: Repository,
    pub(crate) owner: String,
    pub(crate) name: String,
    pub(crate) number: u64,
    pub(crate) operation: &'a str,
}

impl<'a> Target<'a> {
    pub(crate) fn new(
        method: &'a str,
        repository: Repository,
        input: &Value,
    ) -> Result<Self, Refused> {
        let (owner, name) = repository
            .name
            .split_once('/')
            .map(|(owner, name)| (owner.to_owned(), name.to_owned()))
            .ok_or_else(|| Refused::say(method, "The repository name is not valid."))?;
        Ok(Self {
            owner,
            name,
            number: input["number"].as_u64().unwrap_or_default(),
            operation: method,
            repository,
        })
    }

    /// How GitHub is asked: under the login that Settings choose for the
    /// repository, reads and writes alike (`withRepositoryAccount`).
    pub(crate) fn context<'c>(&'c self, operation: &'c str) -> Context<'c> {
        Context::new(&self.repository.host, operation)
            .repository(&self.repository.name)
            .interactive(true)
    }
}

impl Listing {
    /// A write of upstream's `pullRequests.*`, by the method's last word.
    /// Answers the project's folder.
    pub async fn act(&self, method: &str, input: &Value) -> Result<String, Value> {
        blank(method, input).map_err(|refused| refused.0)?;
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            self.gitcafe_act(method, api, &repository, input).await?;
            return Ok(repository.root);
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let root = repository.root.clone();
            self.tanstack_act(method, api, &repository, input).await?;
            return Ok(root);
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            let root = repository.root.clone();
            waited_for(self.bitbucket_act(method, api, &repository, input)).await?;
            return Ok(root);
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            let root = repository.root.clone();
            if method == "setLabels" {
                self.forgejo_set_labels(gt, &repository, input).await?;
            } else {
                self.forgejo_act(gt, &repository, method, input).await?;
            }
            return Ok(root);
        }
        if let Some((pages, repository)) = self.on_azure(input).await {
            self.azure_act(pages, method, &repository, input).await?;
            return Ok(repository.root);
        }
        if let Some((pages, repository)) = self.on_origin(input).await {
            waited_for(self.origin_act(pages, method, &repository, input)).await?;
            return Ok(repository.root);
        }
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            let root = repository.root.clone();
            self.gitlab_act(glab, &repository, method, input).await?;
            return Ok(root);
        }
        let repository = self.addressed(input).await?;
        let root = repository.root.clone();
        let done = self.acted(method, repository, input).await;
        done.map(|()| root).map_err(|refused| refused.0)
    }

    async fn acted(
        &self,
        method: &str,
        repository: Repository,
        input: &Value,
    ) -> Result<(), Refused> {
        let target = Target::new(method, repository, input)?;
        match method {
            "comment" => self.post_comment(&target, input).await,
            "submitReview" => self.review(&target, input).await,
            "update" => self.rewrite(&target, input).await,
            "runAction" => self.run(&target, input).await,
            "replyToThread" => self.reply(&target, input).await,
            "setThreadResolution" => self.resolve(&target, input).await,
            "setReaction" => self.react(&target, input).await,
            "updateComment" => self.edit_comment(&target, input).await,
            "setLabels" => self.label(&target, input).await,
            "requestReviewers" => self.ask_review(&target, input).await,
            _ => Err(Refused::say(method, "This action is not supported.")),
        }
    }

    /// `labelCandidates` or `reviewerCandidates`, which only read.
    pub async fn choices(&self, method: &str, input: &Value) -> Result<Value, Value> {
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            // Nothing is chosen here yet: both are refused.
            let refused = self.gitcafe_act(method, api, &repository, input).await;
            return refused.map(|()| Value::Null);
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            return if method == "labelCandidates" {
                self.forgejo_label_choices(gt, &repository, input).await
            } else {
                self.forgejo_reviewer_choices(gt, &repository, input).await
            };
        }
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            return self.gitlab_choices(glab, &repository, method, input).await;
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            if method == "labelCandidates" {
                let detail = "This host cannot change the labels on a change request.";
                return Err(Refused::say(method, detail).0);
            }
            return waited_for(self.bitbucket_candidates(api, &repository, input)).await;
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            if method != "labelCandidates" {
                let detail = "This host cannot say who may review a change request.";
                return Err(Refused::say(method, detail).0);
            }
            return self.tanstack_label_choices(api, &repository, input).await;
        }
        if let Some((pages, repository)) = self.on_azure(input).await {
            // Azure DevOps names nobody and no label to choose from: both are
            // refused.
            let refused = self.azure_act(pages, method, &repository, input).await;
            return refused.map(|()| Value::Null);
        }
        self.origin_lacks(method, input).await?;
        let repository = self.addressed(input).await?;
        let listed = match Target::new(method, repository, input) {
            Ok(target) if method == "labelCandidates" => self.label_choices(&target).await,
            Ok(target) => self.reviewer_choices(&target, input).await,
            Err(refused) => Err(refused),
        };
        listed.map_err(|refused| refused.0)
    }

    pub(crate) async fn send(
        &self,
        target: &Target<'_>,
        name: &str,
        variables: Value,
    ) -> Result<Value, Refused> {
        self.send_document(target, name, document(name).to_owned(), variables)
            .await
    }

    /// As `send`, for a document written for the request.
    pub(crate) async fn send_document(
        &self,
        target: &Target<'_>,
        name: &str,
        query: String,
        variables: Value,
    ) -> Result<Value, Refused> {
        let request = GraphQlRequest {
            query,
            operation_name: name.to_owned(),
            variables,
            max_bytes: None,
            timeout: None,
        };
        let context = target.context(target.operation);
        let answer = self.github.graphql(&context, request).await;
        // Without the pull request's ref only the comparison against it fails:
        // the rest of the state stands, and how far behind it is stays unknown.
        answer
            .and_then(|answer| {
                if name == "PullRequestActionState" && answer.problems.iter().all(missing_pull_ref)
                {
                    Ok(answer.data)
                } else {
                    answer.strict()
                }
            })
            .map_err(refused(target.operation))
    }

    /// A query about the pull request itself, which has to be there.
    pub(crate) async fn about(
        &self,
        target: &Target<'_>,
        name: &str,
        extra: Value,
    ) -> Result<Value, Refused> {
        let mut variables = Map::new();
        variables.insert("owner".to_owned(), json!(target.owner));
        variables.insert("name".to_owned(), json!(target.name));
        variables.insert("number".to_owned(), json!(target.number));
        if let Value::Object(extra) = extra {
            variables.extend(extra);
        }
        let data = self.send(target, name, Value::Object(variables)).await?;
        let repository = data["repository"].clone();
        if repository["pullRequest"].is_null() {
            return Err(refused(target.operation)(GitHubError::NotFound {
                host: target.repository.host.clone(),
                operation: target.operation.to_owned(),
                errors: Vec::new(),
                credential: None,
                account: None,
                repository_visible: false,
            }));
        }
        Ok(repository)
    }

    pub(crate) async fn node_id(&self, target: &Target<'_>) -> Result<Value, Refused> {
        let found = self.about(target, "PullRequestNodeId", Value::Null).await?;
        Ok(found["pullRequest"]["id"].clone())
    }

    pub(crate) async fn access(&self, target: &Target<'_>) -> Result<Viewer, Refused> {
        let found = self.about(target, "ViewerPermissions", Value::Null).await?;
        let pr = &found["pullRequest"];
        let writes = can_write(&found["viewerPermission"], &[]);
        let head = pr["headRepository"].get("viewerPermission");
        Ok(Viewer {
            actions: allowed_actions(
                writes,
                head.is_some_and(|permission| can_write(permission, &[])),
                found["autoMergeAllowed"] == true,
                pr["viewerCanUpdate"] != false,
                false,
            ),
            authored: pr["viewerDidAuthor"] == true,
            writes,
            triages: can_write(&found["viewerPermission"], &["TRIAGE"]),
        })
    }

    pub(crate) async fn rest_write(
        &self,
        target: &Target<'_>,
        method: Method,
        path: String,
        body: Option<Value>,
    ) -> Result<(), Refused> {
        let mut request = RestRequest::new(method, path);
        request.body = body;
        let context = target.context(target.operation);
        let sent = self.github.rest(&context, request).await;
        sent.map(drop).map_err(refused(target.operation))
    }

    /// Refuses when the head is no longer the one the person read
    /// (`pinnedHead`).
    pub(crate) async fn pinned(
        &self,
        target: &Target<'_>,
        input: &Value,
    ) -> Result<Option<String>, Refused> {
        let Some(expected) = input["expectedHeadSha"].as_str() else {
            return Ok(None);
        };
        let found = self.current(target).await?;
        let head = found["pullRequest"]["headRefOid"].as_str();
        match head {
            Some(head) if is_head_sha(head, expected) => Ok(Some(head.to_owned())),
            _ => Err(Refused::say(target.operation, moved(head, expected))),
        }
    }

    async fn current(&self, target: &Target<'_>) -> Result<Value, Refused> {
        let found = self.core(&target.repository, target.number, true).await;
        found.map_err(|failure| {
            let mut wire = failure.wire();
            if wire["_tag"] == "PullRequestOperationError" {
                wire["operation"] = json!(target.operation);
            }
            Refused(wire)
        })
    }

    async fn post_comment(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let body = input["body"].as_str().unwrap_or_default();
        self.access(target).await?;
        let id = self.node_id(target).await?;
        let variables = json!({ "subjectId": id, "body": body });
        self.send(target, "AddComment", variables).await.map(drop)
    }

    async fn rewrite(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let mut variables = Map::new();
        for key in ["title", "body"] {
            if let Some(value) = input.get(key).filter(|value| value.is_string()) {
                variables.insert(key.to_owned(), value.clone());
            }
        }
        if variables.is_empty() {
            return Err(Refused::say("update", "Nothing was changed."));
        }
        let id = self.node_id(target).await?;
        variables.insert("pullRequestId".to_owned(), id);
        let variables = Value::Object(variables);
        self.send(target, "UpdatePullRequest", variables)
            .await
            .map(drop)
    }

    async fn review(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let verdict = input["verdict"].as_str().unwrap_or_default();
        let body = input["body"].as_str().unwrap_or_default();
        let comments = input["comments"].as_array().map_or(&[][..], Vec::as_slice);
        let refuse = |detail: String| Err(Refused::say("submitReview", detail));
        if verdict != "approve" && talia_prims::js::trim(body).is_empty() && comments.is_empty() {
            return refuse("A review needs a summary or at least one comment.".to_owned());
        }
        let viewer = self.access(target).await?;
        // GitHub refuses an author's approval of their own change.
        if viewer.authored && verdict != "comment" {
            let what = if verdict == "approve" {
                "approve"
            } else {
                "request changes on"
            };
            return refuse(format!(
                "You need write access on this repository to {what} a change request."
            ));
        }
        let commit = self.pinned(target, input).await?;
        let mut submission = Map::new();
        if let Some(commit) = commit {
            submission.insert("commit_id".to_owned(), json!(commit));
        }
        let event = match verdict {
            "approve" => "APPROVE",
            "request-changes" => "REQUEST_CHANGES",
            _ => "COMMENT",
        };
        submission.insert("event".to_owned(), json!(event));
        submission.insert("body".to_owned(), json!(body));
        submission.insert("comments".to_owned(), json!(review_comments(comments)));
        let path = format!(
            "repos/{}/pulls/{}/reviews",
            target.repository.name, target.number
        );
        self.rest_write(target, Method::POST, path, Some(Value::Object(submission)))
            .await
    }

    async fn run(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let target = &Target {
            repository: target.repository.clone(),
            owner: target.owner.clone(),
            name: target.name.clone(),
            number: target.number,
            operation: "runAction",
        };
        let action = input["action"].as_str().unwrap_or_default();
        let stack = !input["stackNumber"].is_null();
        if stack {
            let pins = input["expectedStackHeads"].is_array();
            let detail = match action {
                "merge" | "enable-auto-merge" if pins => None,
                "disable-auto-merge" => None,
                "update-branch" if pins && input["updateMethod"] == "rebase" => None,
                _ => Some("This stack action is not supported or has no expected head revision."),
            };
            if let Some(detail) = detail {
                return Err(Refused::say("runAction", detail));
            }
        }
        if stack && action == "update-branch" {
            return self.rebase_stack(target, input).await;
        }
        let update = input["updateMethod"].as_str();
        let may = if action == "update-branch" {
            let found = self.current(target).await?;
            let pr = &found["pullRequest"];
            pr["state"] == "OPEN"
                && pr["baseRef"]["compare"].is_object()
                && pr["viewerCanUpdateBranch"] == true
        } else {
            if action == "delete-branch" {
                // The deletion is one account's from here to the end.
                let seen = self.viewer(&target.repository.host).await;
                seen.map_err(|failure| Refused(failure.wire()))?;
            }
            self.access(target).await?.actions.contains(&action)
        };
        if !may {
            return Err(Refused::say("runAction", access_refusal(action)));
        }
        let expected = self.pinned(target, input).await?;
        if stack {
            return self.run_stack(target, input, action).await;
        }
        match action {
            "ready" | "draft" | "close" | "reopen" | "revert" => {
                let id = self.node_id(target).await?;
                let name = match action {
                    "ready" => "MarkPullRequestReadyForReview",
                    "draft" => "ConvertPullRequestToDraft",
                    "close" => "ClosePullRequest",
                    "reopen" => "ReopenPullRequest",
                    _ => "RevertPullRequest",
                };
                let variables = json!({ "pullRequestId": id });
                self.send(target, name, variables).await.map(drop)
            }
            "delete-branch" => self.delete_branch(target).await,
            "approve-workflows" => self.approve_workflows(target).await,
            _ => {
                // Set by the server from its settings (`Shared::act`).
                let drop_credits = input["removeAgentCreditsOnMerge"] == true;
                self.merge(
                    target,
                    action,
                    input["mergeMethod"].as_str(),
                    update,
                    expected,
                    drop_credits,
                )
                .await
            }
        }
    }

    async fn merge(
        &self,
        target: &Target<'_>,
        action: &str,
        wanted: Option<&str>,
        update: Option<&str>,
        expected: Option<String>,
        drop_credits: bool,
    ) -> Result<(), Refused> {
        let rules = matches!(action, "merge" | "enable-auto-merge");
        let extra = json!({
            "headRef": format!("refs/pull/{}/head", target.number),
            "branchRules": rules,
        });
        let found = self.about(target, "PullRequestActionState", extra).await?;
        let state = &found["pullRequest"];
        let id = state["id"].clone();
        let of_id = json!({ "pullRequestId": id });
        if action == "disable-auto-merge" {
            let name = if state["isInMergeQueue"] == true {
                "DequeuePullRequest"
            } else {
                "DisablePullRequestAutoMerge"
            };
            return self.send(target, name, of_id).await.map(drop);
        }
        if action == "update-branch" {
            if state["baseRef"]["compare"]["behindBy"] == 0 {
                return Ok(());
            }
            let method = if update == Some("rebase") {
                "REBASE"
            } else {
                "MERGE"
            };
            let variables = json!({
                "pullRequestId": id,
                "expectedHeadOid": state["headRefOid"],
                "updateMethod": method,
            });
            return self
                .send(target, "UpdatePullRequestBranch", variables)
                .await
                .map(drop);
        }
        let ready = matches!(
            state["mergeStateStatus"].as_str(),
            Some("CLEAN" | "HAS_HOOKS" | "UNSTABLE")
        );
        let queued = state["isMergeQueueEnabled"] == true;
        if queued && (ready || found["autoMergeAllowed"] != true) {
            let head = expected.map_or_else(|| state["headRefOid"].clone(), Value::from);
            let input = json!({ "input": { "pullRequestId": id, "expectedHeadOid": head } });
            return self
                .send(target, "EnqueuePullRequest", input)
                .await
                .map(drop);
        }

        // A queue merges its own way.
        let wanted = wanted.filter(|_| !queued);
        let method = self.landing_method(target, &found, wanted).await?;
        // The message without agents' credits, and the head it was written of.
        let mut body = None;
        let mut written_of = None;
        if !queued && drop_credits && method != "rebase" {
            let extra = json!({ "method": method.to_uppercase() });
            let found = self.about(target, "PullRequestMergeMessage", extra).await?;
            let message = &found["pullRequest"];
            // A merge queue chooses its own message and ignores this one.
            if message["isMergeQueueEnabled"] != true {
                let text = message["viewerMergeBodyText"].as_str().unwrap_or_default();
                let cleaned = without_agent_credits(text);
                if cleaned != text {
                    body = Some(cleaned);
                    written_of = message["headRefOid"].as_str().map(str::to_owned);
                }
            }
        }
        let mut merge = Map::new();
        merge.insert("pullRequestId".to_owned(), id);
        merge.insert("mergeMethod".to_owned(), json!(method.to_uppercase()));
        if let Some(head) = expected.or(written_of) {
            merge.insert("expectedHeadOid".to_owned(), json!(head));
        }
        if let Some(body) = body {
            merge.insert("commitBody".to_owned(), json!(body));
        }
        let auto = queued || (action == "enable-auto-merge" && !ready);
        let name = if auto {
            "EnablePullRequestAutoMerge"
        } else {
            "MergePullRequest"
        };
        self.send(target, name, json!({ "input": merge }))
            .await
            .map(drop)
    }

    /// The method `found`'s merge is made with, by every rule of the branch it
    /// lands on: for a layer of a stack the one under the whole stack.
    pub(crate) async fn landing_method(
        &self,
        target: &Target<'_>,
        found: &Value,
        wanted: Option<&str>,
    ) -> Result<&'static str, Refused> {
        let rules = self.merge_rules(&target.repository, found, true).await;
        let rules = rules.map_err(|failure| {
            let mut wire = failure.wire();
            if wire["_tag"] == "PullRequestOperationError" {
                wire["operation"] = json!(target.operation);
            }
            Refused(wire)
        })?;
        let applied = rules["rules"].as_array().map_or(&[][..], Vec::as_slice);
        let linear = rules["requiresLinearHistory"] == true;
        let allowed = allowed_methods(&rules, linear, applied);
        let pr = &found["pullRequest"];
        let base = pr["baseRefName"].as_str().unwrap_or_default();
        let branch = pr["stack"]["baseRefName"].as_str().unwrap_or(base);
        chosen_method(&allowed, wanted, branch)
    }

    async fn delete_branch(&self, target: &Target<'_>) -> Result<(), Refused> {
        let refuse = |detail: String| Err(Refused::say("runAction", detail));
        let number = target.number;
        let found = self
            .about(target, "PullRequestBranchToDelete", Value::Null)
            .await?;
        let branch = &found["pullRequest"];
        if branch["state"] == "OPEN" {
            return refuse(format!(
                "Close or merge pull request #{number} before deleting its source branch."
            ));
        }
        let unavailable =
            format!("GitHub did not report a complete source branch for pull request #{number}.");
        let (Some(repository), Some(head), Some(sha)) = (
            branch["headRepository"]["id"].as_str(),
            branch["headRefName"].as_str(),
            branch["headRefOid"].as_str(),
        ) else {
            return refuse(unavailable);
        };
        let unsafe_branch =
            "The source branch is a default or base branch and cannot be deleted here.".to_owned();
        if branch["headRefName"] == branch["baseRefName"] {
            return refuse(unsafe_branch);
        }
        let name = format!("refs/heads/{head}");
        let variables = json!({ "repositoryId": repository, "ref": name });
        let source = self
            .send(target, "PullRequestSourceBranch", variables)
            .await?;
        let node = &source["node"];
        if node["__typename"] != "Repository" {
            return refuse(unavailable);
        }
        // Already gone.
        if node["ref"].is_null() {
            return Ok(());
        }
        if node["defaultBranchRef"].is_null() || node["defaultBranchRef"]["name"] == head {
            return refuse(unsafe_branch);
        }
        if node["ref"]["target"]["oid"] != sha {
            return refuse("The source branch has new commits and was not deleted.".to_owned());
        }
        let update = json!({ "input": {
            "repositoryId": repository,
            "refUpdates": [{
                "name": name,
                "beforeOid": sha,
                "afterOid": "0000000000000000000000000000000000000000",
            }],
        }});
        self.send(target, "DeletePullRequestBranch", update)
            .await
            .map(drop)
    }

    /// Approves the runs waiting on the head as it is now. Before each
    /// approval the head and the waiting runs are read again: it stops once
    /// the head has changed, and leaves a run that no longer waits.
    async fn approve_workflows(&self, target: &Target<'_>) -> Result<(), Refused> {
        let first = self.head_to_approve(target).await?;
        for run in self.waiting_on(target, &first, &first).await? {
            let current = self.head_to_approve(target).await?;
            if current.cross_repository != first.cross_repository
                || current.sha != first.sha
                || current.branch != first.branch
                || current.owner.to_lowercase() != first.owner.to_lowercase()
            {
                let detail = format!(
                    "The head revision of #{} changed before its workflows could be approved.",
                    target.number
                );
                return Err(Refused::say("runAction", detail));
            }
            let still = self.waiting_on(target, &current, &first).await?;
            if !still.iter().any(|other| other.id == run.id) {
                continue;
            }
            let path = format!(
                "repos/{}/actions/runs/{}/approve",
                target.repository.name, run.id
            );
            self.rest_write(target, Method::POST, path, None).await?;
        }
        Ok(())
    }

    async fn head_to_approve(&self, target: &Target<'_>) -> Result<Head, Refused> {
        let found = self.current(target).await?;
        let pr = &found["pullRequest"];
        let (Some(sha), Some(owner)) = (
            pr["headRefOid"].as_str(),
            pr["headRepositoryOwner"]["login"].as_str(),
        ) else {
            let detail = format!(
                "GitHub did not report a complete head revision for #{}.",
                target.number
            );
            return Err(Refused::say("runAction", detail));
        };
        Ok(Head {
            sha: sha.to_owned(),
            owner: owner.to_owned(),
            branch: pr["headRefName"].as_str().unwrap_or_default().to_owned(),
            cross_repository: pr["isCrossRepository"] == true,
        })
    }

    /// The runs waiting on `head`, of the kind of repository `first` had.
    async fn waiting_on(
        &self,
        target: &Target<'_>,
        head: &Head,
        first: &Head,
    ) -> Result<Vec<Run>, Refused> {
        let pull = Pull {
            repository: &target.repository,
            number: target.number,
            head_sha: &head.sha,
            head_branch: &head.branch,
            head_owner: Some(&head.owner),
            cross_repository: first.cross_repository,
            interactive: true,
        };
        let waiting = self.waiting(&pull).await.map_err(refused("runAction"))?;
        waiting.ok_or_else(|| {
            Refused::say(
                "runAction",
                "GitHub could not determine which workflows are awaiting approval.",
            )
        })
    }
}

/// The head an approval was asked for.
struct Head {
    sha: String,
    owner: String,
    branch: String,
    cross_repository: bool,
}

/// `buildReviewSubmission`: comments at one position are sent as one, which
/// GitHub otherwise answers with a server error.
fn review_comments(drafts: &[Value]) -> Vec<Value> {
    let position = |at: &Value| match at["kind"].as_str() {
        Some("added") => (at["newLine"].clone(), "RIGHT"),
        Some("deleted") => (at["oldLine"].clone(), "LEFT"),
        _ if at["side"] == "left" => (at["oldLine"].clone(), "LEFT"),
        _ => (at["newLine"].clone(), "RIGHT"),
    };
    let mut sent: Vec<(Value, String)> = Vec::new();
    for draft in drafts {
        let (line, side) = position(&draft["position"]);
        let mut anchor = json!({ "path": draft["path"], "line": line, "side": side });
        if let Some(start) = draft.get("startPosition").filter(|at| at.is_object()) {
            let (start_line, start_side) = position(start);
            if start_line != anchor["line"] || start_side != side {
                anchor["start_line"] = start_line;
                anchor["start_side"] = json!(start_side);
            }
        }
        let body = draft["body"].as_str().unwrap_or_default();
        match sent.iter_mut().find(|(at, _)| *at == anchor) {
            Some((_, held)) => {
                held.push_str("\n\n");
                held.push_str(body);
            }
            None => sent.push((anchor, body.to_owned())),
        }
    }
    sent.into_iter()
        .map(|(mut anchor, body)| {
            anchor["body"] = json!(body);
            anchor
        })
        .collect()
}
