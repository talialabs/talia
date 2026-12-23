//! What sits around a pull request on its page: the stack it is part of
//! (`pullRequests.stack`) and its artifacts (`pullRequests.artifacts`).

use serde_json::{Map, Value, json};

use crate::answers::About;
use crate::detail::ref_key;
use crate::detail::trimmed;
use crate::github::{Context, GitHub, GitHubError, RestRequest, RestResponse};
use crate::list::{Listing, Repository};
use crate::repository::Locator;
use crate::summary::{ReadFailure, Reason};

const HELD_MS: i64 = 60_000;
const MARKDOWN_CHARS: usize = 65_536;
const HTML_BYTES: usize = 2 * 1024 * 1024;
const PAGE_BYTES: usize = 64 * 1024 * 1024;

pub(crate) fn failure(operation: &str, error: GitHubError) -> Value {
    let mut wire = ReadFailure::from(error).wire();
    if wire["_tag"] == "PullRequestOperationError" {
        wire["operation"] = json!(operation);
    }
    wire
}

/// Why the artifacts were not read. That the host forbids them is not of
/// upstream's wire: the agents' tool passes over that one, and the page is not
/// told ([`Listing::artifacts`]'s two callers).
fn artifacts_failure(error: GitHubError) -> Value {
    let forbidden = error.is_forbidden();
    let mut wire = failure("artifacts", error);
    if forbidden {
        wire["forbidden"] = json!(true);
    }
    wire
}

fn unreadable(operation: &str, read: &str) -> Value {
    json!({
        "_tag": "PullRequestOperationError",
        "operation": operation,
        "detail": format!("GitHub returned an unreadable {read} response."),
    })
}

impl Listing {
    async fn get(
        &self,
        context: Context<'_>,
        path: String,
        max_bytes: Option<usize>,
    ) -> Result<RestResponse, GitHubError> {
        let mut request = RestRequest::get(path);
        if let Some(max_bytes) = max_bytes {
            request.max_bytes = Some(max_bytes);
        }
        self.github.rest(&context, request).await
    }

    /// The pull request's native stack, or nothing: it is in none, or the
    /// repository has no stacks.
    pub async fn stack(&self, input: &Value) -> Result<Value, Value> {
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            let key = ref_key("stack", &repository, number);
            if let Some(held) = self.held(&key, HELD_MS, HELD_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let stack = self.gitcafe_stack(api, &repository, input).await?;
            self.hold_read(key, about, mark, stack.clone());
            return Ok(stack);
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            let key = ref_key("stack", &repository, number);
            if let Some(held) = self.held(&key, HELD_MS, HELD_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let stack = self.tanstack_stack(api, &repository, number).await?;
            self.hold_read(key, about, mark, stack.clone());
            return Ok(stack);
        }
        let repository = self.addressed(input).await?;
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("stack", &repository, number);
        if let Some(held) = self.held(&key, HELD_MS, HELD_MS) {
            return Ok(held);
        }
        // One kept by an earlier run of the server is good for as long as it
        // would have been in that run.
        let stored = format!("{key} {}", repository.root);
        if let Some(kept) = &self.kept
            && let Some((stack, _)) = kept.get(&stored)
        {
            return Ok(stack);
        }
        let about = About::of(&repository, number);
        let started = self.clock.now_millis();
        let marks = (
            self.mark(&about),
            self.kept.as_ref().map(|kept| kept.mark()),
        );
        let stack = self.read_stack(&repository, &input["number"]).await?;
        if self.mark(&about) == marks.0 {
            self.hold_about(key, about.clone(), stack.clone());
        }
        if let (Some(kept), Some(mark)) = (&self.kept, marks.1) {
            kept.put(&stored, about, &stack, started, mark);
        }
        Ok(stack)
    }

    pub(crate) async fn read_stack(
        &self,
        repository: &Repository,
        number: &Value,
    ) -> Result<Value, Value> {
        const READ: &str = "getPullRequestStack";
        let stacks = format!("repos/{}/stacks", repository.name);
        let path = format!("{stacks}?pull_request={number}");
        // The list is polled for a linked pull request, so ask conditionally.
        let context = repository.context(READ).interactive(true);
        let first = match self.github.revalidated(&context, &path).await {
            Ok(body) => body,
            Err(GitHubError::NotFound { .. }) => return Ok(Value::Null),
            Err(error) => return Err(failure("stack", error)),
        };
        let found = first.and_then(|body| body.as_array().map(|list| list.first().cloned()));
        let Some(found) = found.ok_or_else(|| unreadable("stack", READ))? else {
            return Ok(Value::Null);
        };
        let Some(of) = found["number"].as_u64() else {
            return Err(unreadable("stack", READ));
        };
        // The list leaves out titles and drafts.
        let path = format!("{stacks}/{of}");
        let detailed = match self.get(context, path, None).await {
            Ok(response) => response,
            Err(GitHubError::NotFound { .. }) => return Ok(Value::Null),
            Err(error) => return Err(failure("stack", error)),
        };
        detailed
            .json()
            .as_ref()
            .and_then(stack_of)
            .ok_or_else(|| unreadable("stack", READ))
    }

    /// A page of the pull request's artifacts. Their HTML reports stay here
    /// until one is asked for by number.
    pub async fn artifacts(&self, input: &Value) -> Result<Value, Value> {
        self.origin_lacks("artifacts", input).await?;
        let page = input["page"].as_u64().unwrap_or(1);
        let head = input["headSha"].as_str().unwrap_or_default();
        let repository = self.addressed(input).await?;
        let number = input["number"].as_u64().unwrap_or_default();
        let key = format!(
            "{} {page} {head}",
            ref_key("artifacts", &repository, number)
        );
        let held = match self.held(&key, HELD_MS, HELD_MS) {
            Some(held) => held,
            None => {
                let read = self.read_artifacts(input, page, head).await?;
                self.hold_about(key, About::of(&repository, number), read.clone());
                read
            }
        };
        Ok(shown(&held, &input["html"]))
    }

    async fn read_artifacts(&self, input: &Value, page: u64, head: &str) -> Result<Value, Value> {
        const READ: &str = "getPullRequestArtifacts";
        let repository = self.addressed(input).await?;
        let mut path = format!(
            "repos/{}/pulls/{}/artifacts?per_page=5&page={page}",
            repository.name, input["number"]
        );
        if !head.is_empty() {
            path.push_str("&commit_oid=");
            path.push_str(&crate::remote::encode_component(head));
        }
        // The one read of a repository that upstream leaves to the host's own
        // login: `getChangeRequestArtifacts` has no `inRepository`.
        let context = Context::new(&repository.host, READ).interactive(true);
        let response = self
            .get(context, path, Some(PAGE_BYTES))
            .await
            .map_err(artifacts_failure)?;
        let next = response
            .headers
            .get("link")
            .and_then(|link| link.to_str().ok())
            .is_some_and(|link| link.contains("rel=\"next\""));
        let rows = response.json();
        let rows = rows
            .as_ref()
            .and_then(Value::as_array)
            .and_then(|rows| rows.iter().map(artifact).collect::<Option<Vec<_>>>())
            .ok_or_else(|| unreadable("artifacts", READ))?;
        Ok(json!({ "items": rows, "hasNextPage": next }))
    }
}

/// The stack for the sync of linked pull requests, from one conditional
/// request of the background's share: without the titles of its layers.
pub(crate) async fn linked_stack(
    github: &GitHub,
    repository: &Locator,
    number: u64,
) -> Result<Value, ReadFailure> {
    const READ: &str = "getPullRequestStack";
    let name = repository.name_with_owner();
    let path = format!("repos/{name}/stacks?pull_request={number}");
    let context = Context::new(&repository.host, READ).repository(&name);
    let listed = match github.revalidated(&context, &path).await {
        Ok(body) => body,
        Err(GitHubError::NotFound { .. }) => return Ok(Value::Null),
        Err(error) => return Err(error.into()),
    };
    let found = listed
        .as_ref()
        .and_then(Value::as_array)
        .map(|list| list.first());
    let stack = match found {
        Some(None) => Some(Value::Null),
        Some(Some(raw)) => stack_of(raw),
        None => None,
    };
    stack.ok_or_else(|| ReadFailure {
        reason: Reason::Failed,
        detail: "GitHub returned an unreadable getPullRequestStack response.".to_owned(),
        operation: "stack",
    })
}

/// `decodePullRequestStacksJson` of one stack, as `toStack` has it.
pub(crate) fn stack_of(raw: &Value) -> Option<Value> {
    let number = raw["number"].as_u64()?;
    let id = match &raw["id"] {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        _ => trimmed(&raw["node_id"]).map_or_else(|| number.to_string(), str::to_owned),
    };
    let url = trimmed(&raw["html_url"]).or_else(|| raw["url"].as_str())?;
    let base = raw["base"]
        .as_str()
        .or_else(|| raw["base"]["ref"].as_str())?;
    let layers = raw["pull_requests"].as_array()?;
    let layers = layers.iter().map(layer_of).collect::<Option<Vec<_>>>()?;
    Some(json!({ "id": id, "number": number, "url": url, "base": base, "layers": layers }))
}

fn layer_of(raw: &Value) -> Option<Value> {
    let mut layer = Map::new();
    if let Some(title) = raw["title"].as_str() {
        layer.insert("title".to_owned(), json!(title));
    }
    if let Some(draft) = raw["draft"].as_bool() {
        layer.insert("isDraft".to_owned(), json!(draft));
    }
    if let Some(sha) = raw["head"]["sha"].as_str() {
        layer.insert("headSha".to_owned(), json!(sha));
    }
    layer.insert("number".to_owned(), json!(raw["number"].as_u64()?));
    layer.insert("headBranch".to_owned(), json!(raw["head"]["ref"].as_str()?));
    let written = talia_prims::js::trim(raw["state"].as_str().unwrap_or_default());
    let state = if trimmed(&raw["merged_at"]).is_some() || written.eq_ignore_ascii_case("merged") {
        "merged"
    } else if written.eq_ignore_ascii_case("closed") {
        "closed"
    } else {
        "open"
    };
    layer.insert("state".to_owned(), json!(state));
    Some(Value::Object(layer))
}

/// One artifact as it is held, its report with it.
fn artifact(row: &Value) -> Option<Value> {
    let kind = row["type"].as_str()?;
    let body = row["body"].as_str()?;
    let length = body.encode_utf16().count();
    let markdown = (kind == "generic" && length <= MARKDOWN_CHARS).then_some(body);
    let report = kind == "embedded_html" && body.len() <= HTML_BYTES;
    let mut artifact = Map::new();
    artifact.insert("number".to_owned(), json!(row["number"].as_u64()?));
    artifact.insert("name".to_owned(), json!(row["name"].as_str()?));
    let author = row["updated_by_actor"]["login"].as_str();
    artifact.insert("author".to_owned(), json!(author));
    artifact.insert("commitSha".to_owned(), json!(row["commit_oid"].as_str()));
    artifact.insert("markdown".to_owned(), json!(markdown));
    artifact.insert("updatedAt".to_owned(), json!(row["updated_at"].as_str()?));
    if report {
        artifact.insert("html".to_owned(), json!(body));
    }
    Some(Value::Object(artifact))
}

/// What `ws.ts` answers from a page: the list without the reports, or the one
/// report asked for while it has not changed.
fn shown(page: &Value, asked: &Value) -> Value {
    let items = page["items"].as_array().into_iter().flatten();
    let next = &page["hasNextPage"];
    if asked.is_object() {
        let report = items
            .into_iter()
            .find(|item| {
                item["number"] == asked["number"] && item["updatedAt"] == asked["updatedAt"]
            })
            .and_then(|item| item.get("html"));
        let mut answer = json!({ "items": [], "hasNextPage": next });
        if let Some(report) = report {
            answer["html"] = report.clone();
        }
        return answer;
    }
    let items: Vec<Value> = items
        .map(|item| {
            let mut row = json!({
                "number": item["number"],
                "name": item["name"],
                "author": item["author"],
                "commitSha": item["commitSha"],
                "markdown": item["markdown"],
            });
            if item.get("html").is_some() {
                row["htmlUpdatedAt"] = item["updatedAt"].clone();
            }
            row
        })
        .collect();
    json!({ "items": items, "hasNextPage": next })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_that_forbids_the_artifacts_is_said_to() {
        let answered = |status| {
            artifacts_failure(GitHubError::Response {
                host: "github.com".to_owned(),
                operation: "getPullRequestArtifacts".to_owned(),
                status,
                errors: Vec::new(),
                types: Vec::new(),
            })
        };
        assert_eq!(answered(403)["forbidden"], true);
        assert_eq!(answered(500)["forbidden"], Value::Null);
    }
}
