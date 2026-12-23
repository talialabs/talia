//! What the thread header shows of one pull request (`getPullRequestSummary`,
//! `GitHubPullRequestApi.ts`; `toPullRequestSummary`,
//! `gitHubPullRequestJson.ts`).

use serde_json::{Map, Value, json};

use super::{Context, GitHub, GitHubError, GraphQlRequest};
use crate::repository::Locator;

pub(super) const OPERATION: &str = "getPullRequestSummary";

/// The question, and its name: github.com also has stacks.
pub(super) fn asked(host: &str) -> (&'static str, &'static str) {
    if host.eq_ignore_ascii_case("github.com") {
        let query = include_str!("queries/summary_with_stacks.graphql");
        ("PullRequestSummaryWithStacks", query.trim_end())
    } else {
        let query = include_str!("queries/summary.graphql");
        ("PullRequestSummary", query.trim_end())
    }
}

/// A number GraphQL can take.
pub(super) fn number_of(number: u64) -> Option<i32> {
    i32::try_from(number).ok().filter(|number| *number > 0)
}

pub(super) fn missing(host: &str, repository_visible: bool) -> GitHubError {
    GitHubError::NotFound {
        host: host.to_owned(),
        operation: OPERATION.to_owned(),
        errors: Vec::new(),
        credential: None,
        account: None,
        repository_visible,
    }
}

/// The summary in what was answered for one repository.
pub(super) fn found(repository: Option<&Value>, host: &str) -> Result<Value, GitHubError> {
    let Some(repository) = repository.filter(|found| !found.is_null()) else {
        return Err(missing(host, false));
    };
    let node = repository.get("pullRequest");
    let Some(node) = node.filter(|node| !node.is_null()) else {
        return Err(missing(host, true));
    };
    summary(node, host).ok_or_else(|| GitHubError::Response {
        host: host.to_owned(),
        operation: OPERATION.to_owned(),
        status: 200,
        errors: vec!["GitHub returned an invalid pull request.".to_owned()],
        types: Vec::new(),
    })
}

impl GitHub {
    /// The fields of `ProviderChangeRequestSummary` for one pull request.
    /// github.com also says where it stands in a stack.
    pub async fn pull_request_summary(
        &self,
        repository: &Locator,
        number: u64,
        interactive: bool,
    ) -> Result<Value, GitHubError> {
        let name = repository.name_with_owner();
        let host = repository.host.as_str();
        let Some(number) = number_of(number) else {
            return Err(missing(host, false));
        };
        let (operation_name, query) = asked(host);
        let request = GraphQlRequest {
            query: query.to_owned(),
            operation_name: operation_name.to_owned(),
            variables: json!({
                "_0_owner": repository.owner,
                "_0_name": repository.name,
                "_0_number": number,
            }),
            max_bytes: None,
            timeout: None,
        };
        let context = Context::new(host, OPERATION)
            .repository(&name)
            .interactive(interactive);
        let data = self.graphql(&context, request).await?.strict()?;
        found(data.get("_0_repository"), host)
    }
}

pub(super) fn trimmed(value: Option<&Value>) -> Option<&str> {
    let text = talia_prims::js::trim(value?.as_str()?);
    (!text.is_empty()).then_some(text)
}

pub(super) fn upper(value: Option<&Value>) -> String {
    trimmed(value).unwrap_or_default().to_uppercase()
}

/// `toPullRequestSummary`. `None` for a node that lacks what every one has.
fn summary(node: &Value, host: &str) -> Option<Value> {
    let state = upper(node.get("state"));
    let state = if trimmed(node.get("mergedAt")).is_some() || state == "MERGED" {
        "merged"
    } else if state == "CLOSED" {
        "closed"
    } else {
        "open"
    };
    let mergeability = match upper(node.get("mergeable")).as_str() {
        "MERGEABLE" => "mergeable",
        "CONFLICTING" => "conflicting",
        _ => "unknown",
    };
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| fields.insert(key.to_owned(), value);
    put("number", node.get("number")?.clone());
    put("title", node.get("title")?.clone());
    put("url", node.get("url")?.clone());
    put("headBranch", node.get("headRefName")?.clone());
    put("baseBranch", node.get("baseRefName")?.clone());
    put("state", json!(state));
    put("isDraft", node.get("isDraft")?.clone());
    put("closedAt", json!(trimmed(node.get("closedAt"))));
    put("mergedAt", json!(trimmed(node.get("mergedAt"))));
    put("updatedAt", node.get("updatedAt")?.clone());
    put("author", actor(node.get("author"), host));
    put("additions", node.get("additions")?.clone());
    put("deletions", node.get("deletions")?.clone());
    put("changedFiles", node.get("changedFiles")?.clone());
    put("reviewDecision", json!(review_decision(node)));
    put("checksState", json!(checks_state(node)));
    put("mergeability", json!(mergeability));
    // Null says there is no stack; absent, that none was asked about.
    if let Some(stack) = node.get("stack") {
        let entry = node.get("stackEntry").filter(|entry| !entry.is_null());
        let membership = match (stack.is_null(), entry) {
            (false, Some(entry)) => json!({
                "number": stack.get("number")?,
                "size": stack.get("size")?,
                "base": stack.get("baseRefName")?,
                "position": entry.get("position")?,
            }),
            _ => Value::Null,
        };
        put("stack", membership);
    }
    Some(Value::Object(fields))
}

/// The author, with the avatar of the login where GitHub named none.
pub(crate) fn actor(raw: Option<&Value>, host: &str) -> Value {
    let Some(login) = raw.and_then(|raw| trimmed(raw.get("login"))) else {
        return Value::Null;
    };
    let field = |key: &str| raw.and_then(|raw| trimmed(raw.get(key)));
    let mut actor = json!({
        "login": login,
        "name": field("name"),
        "avatarUrl": field("avatarUrl"),
    });
    if field("__typename") == Some("Bot") {
        actor["isBot"] = json!(true);
    }
    if actor["avatarUrl"].is_null() && is_login(login) {
        actor["avatarUrl"] = json!(format!("https://{host}/{login}.png?size=80"));
    }
    actor
}

fn is_login(login: &str) -> bool {
    let mut chars = login.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && login.len() <= 39
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// GitHub's summary of the reviews, or what the latest ones add up to.
pub(crate) fn review_decision(node: &Value) -> Option<&'static str> {
    let summarized = match upper(node.get("reviewDecision")).as_str() {
        "APPROVED" => Some("approved"),
        "CHANGES_REQUESTED" => Some("changes-requested"),
        "REVIEW_REQUIRED" => Some("review-required"),
        _ => None,
    };
    if matches!(summarized, Some("approved" | "changes-requested")) {
        return summarized;
    }
    let reviews = node
        .pointer("/latestReviews/nodes")
        .and_then(Value::as_array);
    let states: Vec<String> = reviews
        .into_iter()
        .flatten()
        .filter(|review| !review.is_null() && review.get("isMinimized") != Some(&json!(true)))
        .map(|review| upper(review.get("state")))
        .collect();
    if states.iter().any(|state| state == "CHANGES_REQUESTED") {
        return Some("changes-requested");
    }
    if summarized.is_none() && states.iter().any(|state| state == "APPROVED") {
        return Some("approved");
    }
    summarized
}

/// What the rollup of the head's checks comes to.
pub(super) fn checks_state(node: &Value) -> Option<&'static str> {
    let commits = node.pointer("/commits/nodes").and_then(Value::as_array);
    let states: Vec<String> = commits
        .into_iter()
        .flatten()
        .filter_map(|commit| trimmed(commit.pointer("/commit/statusCheckRollup/state")))
        .map(str::to_uppercase)
        .collect();
    let any = |names: &[&str]| states.iter().any(|state| names.contains(&state.as_str()));
    if any(&[
        "FAILURE",
        "ERROR",
        "TIMED_OUT",
        "STARTUP_FAILURE",
        "CANCELLED",
    ]) {
        Some("failing")
    } else if any(&["PENDING", "EXPECTED", "ACTION_REQUIRED"]) {
        Some("pending")
    } else {
        any(&["SUCCESS"]).then_some("passing")
    }
}
