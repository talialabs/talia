//! The pull requests of a branch (`listByHead`,
//! `GitHubSourceControlProvider.ts`; `gitHubPullRequests.ts`).

use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use super::{Context, GitHub, GitHubError, GraphQlRequest, RestRequest};
use crate::remote::encode_component;
use crate::repository::Locator;

/// 50 default-branch lookups can each match 100 pull requests of forks.
const HEAD_LOOKUP_MAX_BYTES: usize = 16_000_000;
const OWNER_HEAD_SCAN_LIMIT: u32 = 100;
const OPERATION: &str = "listPullRequestsByHead";

/// Open, merged or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    Merged,
}

impl State {
    pub fn text(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

/// Which states a listing asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Open,
    All,
}

/// One pull request of a head listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadPullRequest {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub base_ref: String,
    pub head_ref: String,
    pub head_sha: Option<String>,
    pub state: State,
    pub is_draft: bool,
    /// Milliseconds. `None` where a lookup says nothing about it.
    pub updated_at: Option<i64>,
    /// As GitHub writes it, for one that is no longer open.
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
    pub is_cross_repository: Option<bool>,
    pub head_repository: Option<String>,
    pub head_owner: Option<String>,
}

fn trimmed(value: &str) -> Option<&str> {
    let value = talia_prims::js::trim(value);
    (!value.is_empty()).then_some(value)
}

/// A node GitHub sent, or `None` for one that cannot be used
/// (`PullRequestNode`, `toPullRequestRecord`).
fn record(node: &Value) -> Option<HeadPullRequest> {
    let text = |key: &str| node.get(key)?.as_str();
    let flag = |key: &str| node.get(key)?.as_bool();
    let nullable = |key: &str| match node.get(key)? {
        Value::Null => Some(None),
        Value::String(text) => Some(Some(text.as_str())),
        _ => None,
    };
    let number = node.get("number")?.as_i64()?;
    let title = trimmed(text("title")?)?;
    let url = trimmed(text("url")?)?;
    let base = text("baseRefName")?.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let head_ref = trimmed(text("headRefName")?)?;
    let head_sha = trimmed(text("headRefOid")?);
    let state = text("state")?;
    if !["OPEN", "CLOSED", "MERGED"].contains(&state) {
        return None;
    }
    let is_draft = flag("isDraft")?;
    let merged_at = nullable("mergedAt")?;
    let closed_at = nullable("closedAt")?;
    let updated_at = DateTimeUtc::parse(text("updatedAt")?)?;
    let cross = flag("isCrossRepository")?;
    let (repository_name, name_with_owner) = match node.get("headRepository")? {
        Value::Null => (None, None),
        repository => {
            let text = |key: &str| repository.get(key)?.as_str();
            (trimmed(text("name")?), trimmed(text("nameWithOwner")?))
        }
    };
    let login = match node.get("headRepositoryOwner")? {
        Value::Null => None,
        owner => {
            owner.get("__typename")?.as_str()?;
            trimmed(owner.get("login")?.as_str()?)
        }
    };
    if number < 1 || base.is_empty() {
        return None;
    }
    let head_owner = login.map(str::to_owned).or_else(|| {
        let (owner, _) = name_with_owner?.split_once('/')?;
        Some(owner.to_owned())
    });
    let head_repository = name_with_owner.map(str::to_owned).or_else(|| {
        let owner = head_owner.as_deref().filter(|owner| !owner.is_empty())?;
        Some(format!("{owner}/{}", repository_name?))
    });
    Some(HeadPullRequest {
        number,
        title: title.to_owned(),
        url: url.to_owned(),
        base_ref: base.to_owned(),
        head_ref: head_ref.to_owned(),
        head_sha: head_sha.map(str::to_owned),
        state: if merged_at.and_then(trimmed).is_some() || state == "MERGED" {
            State::Merged
        } else if state == "CLOSED" {
            State::Closed
        } else {
            State::Open
        },
        is_draft,
        updated_at: Some(updated_at.millis()),
        closed_at: closed_at.and_then(trimmed).map(str::to_owned),
        merged_at: merged_at.and_then(trimmed).map(str::to_owned),
        is_cross_repository: Some(cross),
        head_repository,
        head_owner: head_owner.filter(|owner| !owner.is_empty()),
    })
}

/// A REST pull request in the shape of the GraphQL node
/// (`restPullRequestNode`), so that both are read the same way.
fn rest_node(entry: &Value) -> Option<Value> {
    let text = |value: &Value, key: &str| -> Option<Value> {
        value.get(key)?.is_string().then(|| value[key].clone())
    };
    let nullable = |key: &str| {
        let value = entry.get(key)?;
        (value.is_null() || value.is_string()).then(|| value.clone())
    };
    let number = entry.get("number")?.is_number().then(|| &entry["number"])?;
    let draft = match entry.get("draft") {
        None => false,
        Some(draft) => draft.as_bool()?,
    };
    let merged_at = nullable("merged_at")?;
    let base = entry.get("base")?;
    let base_repository = base.get("repo")?.get("full_name")?.as_str()?;
    let head = entry.get("head")?;
    let (repository, owner, cross) = match head.get("repo")? {
        Value::Null => (Value::Null, Value::Null, true),
        repository => {
            let name = text(repository, "name")?;
            let full_name = text(repository, "full_name")?;
            let owner = repository.get("owner")?;
            let cross = full_name.as_str() != Some(base_repository);
            (
                json!({ "name": name, "nameWithOwner": full_name }),
                json!({ "__typename": text(owner, "type")?, "login": text(owner, "login")? }),
                cross,
            )
        }
    };
    let state = text(entry, "state")?;
    Some(json!({
        "number": number,
        "title": text(entry, "title")?,
        "url": text(entry, "html_url")?,
        "baseRefName": text(base, "ref")?,
        "headRefName": text(head, "ref")?,
        "headRefOid": text(head, "sha")?,
        "state": match merged_at.is_null() {
            true => state.as_str()?.to_uppercase(),
            false => "MERGED".to_owned(),
        },
        "isDraft": draft,
        "mergedAt": merged_at,
        "closedAt": nullable("closed_at")?,
        "updatedAt": text(entry, "updated_at")?,
        "isCrossRepository": cross,
        "headRepository": repository,
        "headRepositoryOwner": owner,
    }))
}

fn owner_and_head(selector: &str) -> Option<(&str, &str)> {
    let (owner, head) = selector.split_once(':')?;
    let owner_ok = !owner.is_empty() && !owner.contains(|c: char| c == '/' || c.is_whitespace());
    (owner_ok && !head.is_empty()).then_some((owner, head))
}

fn invalid(locator: &Locator) -> GitHubError {
    GitHubError::Response {
        host: locator.host.clone(),
        operation: OPERATION.to_owned(),
        status: 200,
        errors: vec!["GitHub returned an invalid change request list.".to_owned()],
        types: Vec::new(),
    }
}

impl GitHub {
    /// The pull request of that number. `Ok(None)` when GitHub knows the
    /// repository or the pull request as `null`.
    pub async fn pull_request_by_number(
        &self,
        repository: &Locator,
        number: i64,
    ) -> Result<Option<HeadPullRequest>, GitHubError> {
        const OPERATION: &str = "getPullRequest";
        let name = repository.name_with_owner();
        let context = Context::new(&repository.host, OPERATION)
            .repository(&name)
            .interactive(true);
        let request = GraphQlRequest {
            query: include_str!("queries/pull_request_by_number.graphql")
                .trim_end()
                .to_owned(),
            operation_name: "PullRequestByNumber".to_owned(),
            variables: json!({
                "owner": repository.owner,
                "name": repository.name,
                "number": number,
            }),
            max_bytes: None,
            timeout: None,
        };
        let data = self.graphql(&context, request).await?.strict()?;
        let node = match data.pointer("/repository/pullRequest") {
            None | Some(Value::Null) => return Ok(None),
            Some(node) => node,
        };
        record(node).map(Some).ok_or_else(|| GitHubError::Response {
            host: repository.host.clone(),
            operation: OPERATION.to_owned(),
            status: 200,
            errors: vec!["GitHub returned an invalid pull request.".to_owned()],
            types: Vec::new(),
        })
    }

    /// The pull requests of `repository` whose head is `selector`, a branch or
    /// `owner:branch`, newest first. `interactive` may spend the quota reserve.
    pub async fn pull_requests_by_head(
        &self,
        repository: &Locator,
        selector: &str,
        wanted: Wanted,
        limit: u32,
        interactive: bool,
    ) -> Result<Vec<HeadPullRequest>, GitHubError> {
        let limit = limit.clamp(1, 100);
        let name = repository.name_with_owner();
        let context = Context::new(&repository.host, OPERATION)
            .repository(&name)
            .interactive(interactive);
        let selector = talia_prims::js::trim(selector);
        if let Some((owner, head)) = owner_and_head(selector) {
            // GraphQL cannot filter heads by owner, and a fork's `main` matches
            // thousands.
            let state = match wanted {
                Wanted::Open => "open",
                Wanted::All => "all",
            };
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("head", &format!("{owner}:{head}"))
                .append_pair("state", state)
                .append_pair("sort", "created")
                .append_pair("direction", "desc")
                .append_pair("per_page", &OWNER_HEAD_SCAN_LIMIT.to_string())
                .finish();
            let path = format!(
                "repos/{}/{}/pulls?{query}",
                encode_component(&repository.owner),
                encode_component(&repository.name),
            );
            let response = self.rest(&context, RestRequest::get(path)).await?;
            let Some(Value::Array(entries)) = response.json() else {
                return Err(invalid(repository));
            };
            return Ok(entries
                .iter()
                .filter_map(|entry| record(&rest_node(entry)?))
                .filter(|found| wanted == Wanted::All || found.state == State::Open)
                .take(limit as usize)
                .collect());
        }
        let states: &[&str] = match wanted {
            Wanted::Open => &["OPEN"],
            Wanted::All => &["OPEN", "CLOSED", "MERGED"],
        };
        let request = GraphQlRequest {
            query: include_str!("queries/pull_requests_by_head.graphql")
                .trim_end()
                .to_owned(),
            operation_name: "PullRequestsByHead".to_owned(),
            variables: json!({
                "_0_owner": repository.owner,
                "_0_name": repository.name,
                "_0_head": selector,
                "_0_states": states,
                "_0_first": limit,
            }),
            max_bytes: Some(HEAD_LOOKUP_MAX_BYTES),
            timeout: None,
        };
        let data = self.graphql(&context, request).await?.strict()?;
        let found = match data.get("_0_repository") {
            Some(Value::Null) => {
                return Err(GitHubError::NotFound {
                    host: repository.host.clone(),
                    operation: OPERATION.to_owned(),
                    errors: Vec::new(),
                    credential: None,
                    account: None,
                    repository_visible: false,
                });
            }
            Some(found) => found,
            None => return Err(invalid(repository)),
        };
        match found.pointer("/pullRequests/nodes") {
            Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(nodes)) => Ok(nodes.iter().filter_map(record).collect()),
            _ => Err(invalid(repository)),
        }
    }
}
