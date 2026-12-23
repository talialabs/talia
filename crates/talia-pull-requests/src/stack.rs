//! A native stack as a whole: putting a pull request into one
//! (`githubStackLink.ts`) and merging it with all that is below it
//! (`githubStackActions.ts`). Rebasing a stack is not built.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};

use crate::act::{Refused, Target, is_head_sha, moved, refused};
use crate::around::{failure, stack_of};
use crate::github::{Context, GitHubError, GraphQlRequest, Method, RestRequest};
use crate::list::{Listing, Repository};
use crate::remote::encode_component;

/// Well past any stack a person reviews; it only stops a base-branch cycle.
const MAX_LAYERS: usize = 30;
const MERGE_WAIT_MS: i64 = 5 * 60_000;
const UNREADABLE: &str = "GitHub returned an unreadable stack operation response.";
const CHANGED: &str = "The stack changed. Refresh it before trying again.";
const UNSUPPORTED: &str = "This operation is not supported for this stack.";
const RUNNING: &str = "The merge is still running on GitHub. Check its status there before submitting another request.";
/// For a merge that was sent and whose end talia cannot tell: asked again, it
/// would go by the heads of then.
const MAY_RUN: &str = "The merge may still be running on GitHub. Check its status there before submitting another request.";

/// Whether GitHub certainly did not do a write that failed like this.
fn not_taken(error: &GitHubError) -> bool {
    match error {
        GitHubError::Request { .. } => false,
        GitHubError::Response { status, .. } => *status < 500 && *status != 408,
        GitHubError::Credential(_)
        | GitHubError::Authentication { .. }
        | GitHubError::RateLimit { .. }
        | GitHubError::NotFound { .. }
        | GitHubError::Paused { .. } => true,
    }
}

/// Why a pull request was not put into a stack.
enum Unlinked {
    Host(GitHubError),
    Said(String),
    /// The head is not the one the caller named: the refusal the action would
    /// give.
    Moved(String),
}

impl From<GitHubError> for Unlinked {
    fn from(error: GitHubError) -> Self {
        Self::Host(error)
    }
}

fn unreadable_link() -> Unlinked {
    Unlinked::Said(UNREADABLE.to_owned())
}

/// What a stack is merged with, once its heads are those the caller named.
struct Pinned<'a> {
    method: &'static str,
    head: &'a str,
}

/// One pull request as linking reads it.
struct Below {
    number: u64,
    base: String,
    default_branch: String,
}

fn below_of(raw: &Value) -> Option<Below> {
    raw["head"]["ref"].as_str()?;
    Some(Below {
        number: raw["number"].as_u64()?,
        base: raw["base"]["ref"].as_str()?.to_owned(),
        default_branch: raw["base"]["repo"]["default_branch"].as_str()?.to_owned(),
    })
}

/// Whether the project of `input` is on a host that has no stacks here.
fn no_stacks(error: &Value) -> bool {
    error["reason"] == "provider-unsupported"
}

impl Listing {
    /// `pullRequests.stack` with `bypassCache`: what is about to be merged is
    /// not decided on an answer held from before.
    pub async fn fresh_stack(&self, input: &Value) -> Result<Value, Value> {
        match self.addressed(input).await {
            Ok(repository) => self.read_stack(&repository, &input["number"]).await,
            Err(error) if no_stacks(&error) => Ok(Value::Null),
            Err(error) => Err(error),
        }
    }

    /// Joins the pull request to a native stack with the open ones below it,
    /// which its base branch chain names, or reads the one it is in. Null when
    /// nothing is below it, or the host has no stacks. With `expectedHeadSha`,
    /// a pull request whose head is another is not stacked.
    pub async fn link_stack(&self, input: &Value) -> Result<Value, Value> {
        let repository = match self.addressed(input).await {
            Ok(repository) => repository,
            Err(error) if no_stacks(&error) => return Ok(Value::Null),
            Err(error) => return Err(error),
        };
        let number = input["number"].as_u64().unwrap_or_default();
        let expected = input["expectedHeadSha"].as_str();
        match self.linked(&repository, number, expected).await {
            Ok(Some(mut stack)) => {
                // Host replies carry only the API url; this is the page.
                stack["url"] = json!(format!(
                    "https://{}/{}/stack/{}",
                    repository.host, repository.name, stack["number"]
                ));
                Ok(stack)
            }
            // 404 means this host has no stacks.
            Ok(None) | Err(Unlinked::Host(GitHubError::NotFound { .. })) => Ok(Value::Null),
            Err(Unlinked::Host(error)) => Err(failure("linkStack", error)),
            Err(Unlinked::Moved(detail)) => Err(Refused::say("runAction", detail).0),
            Err(Unlinked::Said(detail)) => Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "linkStack",
                "detail": detail,
            })),
        }
    }

    async fn linked(
        &self,
        repository: &Repository,
        number: u64,
        expected: Option<&str>,
    ) -> Result<Option<Value>, Unlinked> {
        if let Some(own) = self.stack_holding(repository, number).await? {
            return Ok(Some(own));
        }
        let endpoint = format!("repos/{}", repository.name);
        let owner = repository.name.split('/').next().unwrap_or_default();
        let own = self.link_read(repository, format!("{endpoint}/pulls/{number}"));
        let own = own.await?;
        let mut current = below_of(&own).ok_or_else(unreadable_link)?;
        // Before anything is written: a merge of the stack refused for a head
        // that moved must not leave a new stack behind.
        if let (Some(expected), Some(head)) = (expected, own["head"]["sha"].as_str())
            && !is_head_sha(head, expected)
        {
            return Err(Unlinked::Moved(moved(Some(head), expected)));
        }
        // Top first; reversed into the host's bottom-to-top order when sent.
        let mut above = vec![number];
        let bottom_first = |above: &[u64]| {
            let numbers: Vec<u64> = above.iter().rev().copied().collect();
            json!({ "pull_requests": numbers })
        };
        while current.base != current.default_branch {
            let head = encode_component(&format!("{owner}:{}", current.base));
            // Two are asked for: with one of them taken on GitHub's order, a
            // merge of the stack could land a pull request nobody meant.
            let path = format!("{endpoint}/pulls?state=open&head={head}&per_page=2");
            let found = self.link_read(repository, path).await?;
            let found = found.as_array().ok_or_else(unreadable_link)?;
            let below = match found.as_slice() {
                [] => break,
                [only] => below_of(only).ok_or_else(unreadable_link)?,
                [one, other, ..] => {
                    return Err(Unlinked::Said(format!(
                        "PR #{} and PR #{} are both open from {}, so it is not clear which one PR #{number} sits on, and it was not stacked.",
                        one["number"], other["number"], current.base,
                    )));
                }
            };
            if let Some(stack) = self.stack_holding(repository, below.number).await? {
                let layers = stack["layers"].as_array();
                let top = layers.and_then(|layers| layers.last()?["number"].as_u64());
                if top != Some(below.number) {
                    return Err(Unlinked::Said(format!(
                        "PR #{} already has PR #{} above it in stack #{}, so PR #{number} cannot join that stack.",
                        below.number,
                        top.unwrap_or(number),
                        stack["number"],
                    )));
                }
                let path = format!("{endpoint}/stacks/{}/add", stack["number"]);
                let added = self.link_write(repository, path, bottom_first(&above));
                return stack_of(&added.await?)
                    .map(Some)
                    .ok_or_else(unreadable_link);
            }
            // Stacking only the top of a longer chain would leave its bottom out
            // of every merge.
            if above.len() == MAX_LAYERS {
                return Err(Unlinked::Said(format!(
                    "PR #{number} sits on more than {MAX_LAYERS} open PRs, so it was not stacked."
                )));
            }
            above.push(below.number);
            current = below;
        }
        if above.len() < 2 {
            return Ok(None);
        }
        let path = format!("{endpoint}/stacks");
        let created = self.link_write(repository, path, bottom_first(&above));
        stack_of(&created.await?)
            .map(Some)
            .ok_or_else(unreadable_link)
    }

    /// The stack that holds `number`, as the list of them has it.
    async fn stack_holding(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Option<Value>, Unlinked> {
        let path = format!("repos/{}/stacks?pull_request={number}", repository.name);
        let found = self.link_read(repository, path).await?;
        match found.as_array().ok_or_else(unreadable_link)?.first() {
            Some(first) => stack_of(first).map(Some).ok_or_else(unreadable_link),
            None => Ok(None),
        }
    }

    async fn link_read(&self, repository: &Repository, path: String) -> Result<Value, Unlinked> {
        self.link_request(repository, RestRequest::get(path)).await
    }

    async fn link_write(
        &self,
        repository: &Repository,
        path: String,
        body: Value,
    ) -> Result<Value, Unlinked> {
        let mut request = RestRequest::new(Method::POST, path);
        request.body = Some(body);
        self.link_request(repository, request).await
    }

    async fn link_request(
        &self,
        repository: &Repository,
        request: RestRequest,
    ) -> Result<Value, Unlinked> {
        let context = Context::new(&repository.host, "linkPullRequestStack").interactive(true);
        let response = self.github.rest(&context, request).await?;
        response.json().ok_or_else(unreadable_link)
    }

    /// `runAction` on a whole stack: `merge`, `enable-auto-merge` or
    /// `disable-auto-merge`.
    pub(crate) async fn run_stack(
        &self,
        target: &Target<'_>,
        input: &Value,
        action: &str,
    ) -> Result<(), Refused> {
        match action {
            // The request sits on the layer it was armed on and covers those
            // below.
            "disable-auto-merge" => {
                let id = self.node_id(target).await?;
                let variables = json!({ "pullRequestId": id });
                self.send(target, "DisableStackAutoMerge", variables)
                    .await
                    .map(drop)
            }
            "enable-auto-merge" => self.arm_stack(target, input).await,
            _ => self.merge_stack(target, input).await,
        }
    }

    /// Checks the stack is as the caller named it, to the head of every layer
    /// that would land. What a caller saw is the caller's: the agents' tool
    /// names its own read of the lower layers (`stack_scope`).
    async fn pin_stack<'a>(
        &self,
        target: &Target<'_>,
        input: &'a Value,
    ) -> Result<Pinned<'a>, Refused> {
        let refuse = |detail: &str| Refused::say("runAction", detail);
        let number = target.number;
        let path = format!(
            "repos/{}/stacks?pull_request={number}",
            target.repository.name
        );
        let read = self.stack_rest(target, RestRequest::get(path)).await?;
        let stack = match read.as_array().ok_or_else(|| refuse(UNREADABLE))?.first() {
            Some(first) => Some(stack_of(first).ok_or_else(|| refuse(UNREADABLE))?),
            None => None,
        };
        let stack = stack.filter(|stack| stack["number"] == input["stackNumber"]);
        let stack = stack.ok_or_else(|| refuse(CHANGED))?;
        let layers = stack["layers"].as_array().map_or(&[][..], Vec::as_slice);
        let at = layers.iter().position(|layer| layer["number"] == number);
        let at = at.ok_or_else(|| refuse(CHANGED))?;
        let open: Vec<&Value> = layers[..=at]
            .iter()
            .filter(|layer| layer["state"] != "merged")
            .collect();
        if layers[at]["state"] != "open" {
            return Err(refuse(UNSUPPORTED));
        }
        let expected = input["expectedStackHeads"].as_array();
        let expected = expected.ok_or_else(|| refuse(CHANGED))?;
        let numbers: HashSet<Option<u64>> = expected
            .iter()
            .map(|layer| layer["number"].as_u64())
            .collect();
        let held = |layer: &Value| {
            layer["headSha"].as_str().is_some_and(|sha| !sha.is_empty())
                && expected.iter().any(|wanted| {
                    wanted["number"] == layer["number"] && wanted["headSha"] == layer["headSha"]
                })
        };
        if expected.len() != open.len()
            || numbers.len() != open.len()
            || !open.iter().all(|layer| held(layer))
        {
            return Err(refuse(CHANGED));
        }
        if open.is_empty()
            || open
                .iter()
                .any(|layer| layer["state"] != "open" || layer["isDraft"] == true)
        {
            return Err(refuse(UNSUPPORTED));
        }
        let head = expected
            .iter()
            .find(|layer| layer["number"] == number)
            .and_then(|layer| layer["headSha"].as_str())
            .ok_or_else(|| refuse(CHANGED))?;
        let base = stack["base"].as_str().unwrap_or_default();
        let method = self.stack_method(target, base, input).await?;
        Ok(Pinned { method, head })
    }

    /// The method the branch under the whole stack is merged with.
    async fn stack_method(
        &self,
        target: &Target<'_>,
        base: &str,
        input: &Value,
    ) -> Result<&'static str, Refused> {
        let found = json!({ "pullRequest": { "stack": { "baseRefName": base } } });
        let rules = self.merge_rules(&target.repository, &found, true).await;
        let rules = rules.map_err(|failure| {
            let mut wire = failure.wire();
            if wire["_tag"] == "PullRequestOperationError" {
                wire["operation"] = json!("runAction");
            }
            Refused(wire)
        })?;
        let applied = rules["rules"].as_array().map_or(&[][..], Vec::as_slice);
        let linear = rules["requiresLinearHistory"] == true;
        let allowed = crate::act::allowed_methods(&rules, linear, applied);
        crate::act::chosen_method(&allowed, input["mergeMethod"].as_str(), base)
    }

    async fn stack_rest(
        &self,
        target: &Target<'_>,
        request: RestRequest,
    ) -> Result<Value, Refused> {
        let sent = self.github.rest(&stack_context(target), request).await;
        let response = sent.map_err(refused("runAction"))?;
        response
            .json()
            .ok_or_else(|| Refused::say("runAction", UNREADABLE))
    }

    /// Once the request may have reached GitHub, only its own refusal is told
    /// as one: every other failure says that the merge may be running.
    async fn merge_stack(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let pinned = self.pin_stack(target, input).await?;
        let path = format!(
            "repos/{}/pulls/{}/merge-async",
            target.repository.name, target.number
        );
        let mut request = RestRequest::new(Method::PUT, path.clone());
        request.body = Some(json!({
            "merge_method": pinned.method,
            "merge_action": "default",
            "sha": pinned.head,
        }));
        let unsure = || Refused::say("runAction", MAY_RUN);
        let sent = self.github.rest(&stack_context(target), request).await;
        let response = sent.map_err(|error| match not_taken(&error) {
            true => refused("runAction")(error),
            false => unsure(),
        })?;
        let answer = response.json().and_then(|body| merge_answer(&body).ok());
        let mut answer = answer.ok_or_else(unsure)?;
        let deadline = self.clock.now_millis() + MERGE_WAIT_MS;
        let mut wait = 1_000;
        while answer.0 == "pending" && self.clock.now_millis() < deadline {
            let uuid = answer
                .1
                .filter(|uuid| !uuid.is_empty())
                .ok_or_else(unsure)?;
            self.clock.sleep(Duration::from_millis(wait)).await;
            wait = (wait * 2).min(10_000);
            let poll = format!("{path}/{}", encode_component(&uuid));
            let read = self.stack_rest(target, RestRequest::get(poll)).await;
            let read = read.and_then(|body| merge_answer(&body));
            answer = read.map_err(|_| unsure())?;
        }
        match answer.0.as_str() {
            "pending" => Err(Refused::say("runAction", RUNNING)),
            "failed" => Err(Refused::say(
                "runAction",
                "GitHub refused the stack merge. Check the stack's branch rules and merge requirements.",
            )),
            _ => Ok(()),
        }
    }

    async fn arm_stack(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let pinned = self.pin_stack(target, input).await?;
        let id = self.node_id(target).await?;
        let variables = json!({ "input": {
            "pullRequestId": id,
            "mergeMethod": pinned.method.to_uppercase(),
            "expectedHeadOid": pinned.head,
            "includeStack": true,
        }});
        let request = GraphQlRequest {
            query: crate::act::document("EnablePullRequestAutoMerge").to_owned(),
            operation_name: "EnablePullRequestAutoMerge".to_owned(),
            variables,
            max_bytes: None,
            timeout: None,
        };
        let context = Context::new(&target.repository.host, target.operation).interactive(true);
        let answer = self.github.graphql(&context, request).await;
        match answer.and_then(|answer| answer.strict()) {
            Ok(_) => Ok(()),
            // Like `gh pr merge --auto`: a stack that can merge now merges,
            // pinned anew.
            Err(GitHubError::Response { errors, .. })
                if errors.iter().any(|said| said.contains("already mergeable")) =>
            {
                self.merge_stack(target, input).await
            }
            Err(error) => Err(refused(target.operation)(error)),
        }
    }
}

fn stack_context<'a>(target: &'a Target<'_>) -> Context<'a> {
    Context::new(&target.repository.host, "runGitHubStackAction").interactive(true)
}

/// `{status, details: {uuid?, message?}}` of a merge that was asked for.
fn merge_answer(body: &Value) -> Result<(String, Option<String>), Refused> {
    let unreadable = || Refused::say("runAction", UNREADABLE);
    let status = body["status"]
        .as_str()
        .filter(|status| matches!(*status, "pending" | "merged" | "enqueued" | "failed"))
        .ok_or_else(unreadable)?;
    let details = body["details"].as_object().ok_or_else(unreadable)?;
    let text = |key: &str| match details.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(unreadable()),
    };
    text("message")?;
    Ok((status.to_owned(), text("uuid")?))
}
