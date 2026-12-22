//! A GitHub of our own, and the `gh` that signs in to it: the Rust side of
//! `upstream/github.mjs`, which says what the state and the log are.

use std::collections::BTreeMap;
use std::fs::Permissions;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::{Map, Value, json};
use talia_pull_requests::github::{Endpoints, EndpointsFor};
use tokio::task::JoinHandle;

const UPDATED: &str = "2026-01-01T00:00:00Z";

/// Serves until it is dropped.
pub struct GitHub {
    served: JoinHandle<()>,
    base: String,
}

impl Drop for GitHub {
    fn drop(&mut self) {
        self.served.abort();
    }
}

impl GitHub {
    pub async fn serve(root: PathBuf) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let router = Router::new().fallback(answer).with_state(Arc::new(root));
        let served = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self { served, base })
    }

    pub fn endpoints(&self) -> EndpointsFor {
        let base = self.base.clone();
        Arc::new(move |_| Endpoints {
            rest: base.clone(),
            graphql: format!("{base}/graphql"),
        })
    }
}

/// An `ssh` that goes nowhere: see `writeNoSsh` in `upstream/github.mjs`.
pub fn write_no_ssh(bin: &Path) -> Result<()> {
    let ssh = bin.join("ssh");
    std::fs::write(
        &ssh,
        "#!/bin/sh\necho 'no ssh in this sandbox' >&2\nexit 255\n",
    )?;
    std::fs::set_permissions(&ssh, Permissions::from_mode(0o755))?;
    Ok(())
}

/// `gh` in `bin`, signed in unless `$ROOT/signed-out` exists.
pub fn write_gh(bin: &Path, root: &Path) -> Result<()> {
    let root = root.display();
    let script = format!(
        r#"#!/bin/sh
case "$1 $2" in
  "auth token")
    [ -f '{root}/signed-out' ] && {{ echo "no oauth token found for github.com" >&2; exit 1; }}
    echo test-token ;;
  "config get")
    case "$3" in
      user) echo octo ;;
      *) exit 1 ;;
    esac ;;
  *) exit 1 ;;
esac
"#
    );
    let gh = bin.join("gh");
    std::fs::write(&gh, script)?;
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields: BTreeMap<_, _> = fields.iter().collect();
            let fields = fields.into_iter();
            Value::Object(fields.map(|(k, v)| (k.clone(), sorted(v))).collect())
        }
        Value::Array(values) => values.iter().map(sorted).collect(),
        other => other.clone(),
    }
}

/// The repository a pull request's head is in: the fork it came from, if any.
/// `None` for a fork that was deleted.
fn head_repository(pull: &Value) -> Option<&str> {
    pull.get("fork").unwrap_or(&pull["repo"]).as_str()
}

fn sha(pull: &Value) -> Value {
    match pull["sha"].as_str() {
        Some(sha) => sha.into(),
        None => "0".repeat(40).into(),
    }
}

fn when(happened: bool) -> Value {
    happened.then_some(UPDATED).into()
}

fn url(pull: &Value) -> String {
    let repo = pull["repo"].as_str().unwrap_or_default();
    format!("https://github.com/{repo}/pull/{}", pull["number"])
}

fn state_of(pull: &Value) -> &str {
    pull["state"].as_str().unwrap_or("OPEN")
}

fn node(pull: &Value) -> Value {
    let head = head_repository(pull);
    let state = state_of(pull);
    let (owner, name) = head
        .and_then(|head| head.split_once('/'))
        .unwrap_or_default();
    json!({
        "number": pull["number"],
        "title": pull["title"],
        "url": url(pull),
        "baseRefName": pull["base"],
        "headRefName": pull["head"],
        "headRefOid": sha(pull),
        "state": state,
        "isDraft": false,
        "mergedAt": when(state == "MERGED"),
        "closedAt": when(state != "OPEN"),
        "updatedAt": UPDATED,
        "isCrossRepository": pull.get("fork").is_some(),
        "headRepository": head.map(|head| json!({ "name": name, "nameWithOwner": head })),
        "headRepositoryOwner":
            head.map(|_| json!({ "__typename": "Organization", "login": owner })),
    })
}

fn repository(repo: &str) -> Value {
    let (owner, name) = repo.split_once('/').unwrap_or_default();
    json!({
        "full_name": repo,
        "owner": { "login": owner, "type": "Organization" },
        "name": name,
    })
}

fn rest(pull: &Value) -> Value {
    let repo = pull["repo"].as_str().unwrap_or_default();
    let state = state_of(pull);
    json!({
        "number": pull["number"],
        "title": pull["title"],
        "html_url": url(pull),
        "state": if state == "OPEN" { "open" } else { "closed" },
        "draft": false,
        "merged_at": when(state == "MERGED"),
        "closed_at": when(state != "OPEN"),
        "updated_at": UPDATED,
        "base": { "ref": pull["base"], "repo": repository(repo) },
        "head": {
            "ref": pull["head"],
            "sha": sha(pull),
            "repo": head_repository(pull).map(repository),
        },
    })
}

type Reply = (u16, Value, Map<String, Value>);

fn found(status: u16, body: Value) -> Reply {
    (status, body, Map::new())
}

fn reply(root: &Path, method: &str, path: &str, body: Option<Value>) -> Result<Reply> {
    let file = root.join("github.json");
    let state: Value = match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str(&text)?,
        Err(_) => json!({}),
    };
    let pulls = state["pulls"].as_array().cloned().unwrap_or_default();
    let graphql = path == "/graphql";
    let body = body.unwrap_or_default();
    let route = path.split('?').next().unwrap_or_default();
    let asked = match graphql {
        true => format!(
            "graphql {}",
            body["operationName"].as_str().unwrap_or_default()
        ),
        false => format!("{method} {route}"),
    };
    let noted = match graphql {
        true => sorted(&body["variables"]),
        false => sorted(&body),
    };
    let mut line = match graphql {
        true => asked.clone(),
        false => format!("{method} {path}"),
    };
    if !noted.is_null() {
        line = format!("{line} {noted}");
    }
    // A lookup of merged ones too, or of a linked pull request, is the
    // server's own, made when it pleases.
    let states = body["variables"]["_0_states"].as_array();
    let own = states.is_some_and(|s| s.iter().any(|s| s == "MERGED"))
        || asked.starts_with("graphql PullRequestSummary");
    let status = (graphql && own) || path.contains("state=all");
    if !status {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("github-log"));
        writeln!(log?, "{line}")?;
    }
    let refused = &state["refuse"][&asked];
    if !refused.is_null() {
        let status = refused["status"].as_u64().unwrap_or(500);
        let headers = refused["headers"].as_object().cloned().unwrap_or_default();
        return Ok((u16::try_from(status)?, refused["body"].clone(), headers));
    }
    if asked == "graphql PullRequestsByHead" {
        let variables = body["variables"].as_object().cloned().unwrap_or_default();
        let mut data = Map::from_iter([("rateLimit".to_owned(), json!({ "cost": 1 }))]);
        for key in variables.keys() {
            let Some(alias) = key.strip_suffix("_head") else {
                continue;
            };
            let value = |name: &str| variables[&format!("{alias}_{name}")].clone();
            let text = |name: &str| value(name).as_str().unwrap_or_default().to_owned();
            let repo = format!("{}/{}", text("owner"), text("name"));
            let states = value("states");
            let nodes: Vec<Value> = pulls
                .iter()
                .filter(|pull| {
                    pull["repo"] == repo.as_str()
                        && pull["head"] == value("head")
                        && states
                            .as_array()
                            .is_some_and(|s| s.iter().any(|s| s == state_of(pull)))
                })
                .map(node)
                .collect();
            data.insert(
                format!("{alias}_repository"),
                json!({ "pullRequests": { "nodes": nodes } }),
            );
        }
        return Ok(found(200, json!({ "data": data })));
    }
    if asked == "graphql PullRequestByNumber" {
        let wanted = &body["variables"];
        let text = |name: &str| wanted[name].as_str().unwrap_or_default();
        let repo = format!("{}/{}", text("owner"), text("name"));
        let of_number =
            |pull: &&Value| pull["repo"] == repo.as_str() && pull["number"] == wanted["number"];
        if let Some(pull) = pulls.iter().find(of_number) {
            let data = json!({ "repository": { "pullRequest": node(pull) } });
            return Ok(found(200, json!({ "data": data })));
        }
        let error = json!({
            "type": "NOT_FOUND",
            "path": ["repository", "pullRequest"],
            "message": format!(
                "Could not resolve to a PullRequest with the number of {}.",
                wanted["number"]
            ),
        });
        let data = json!({ "repository": { "pullRequest": null } });
        return Ok(found(200, json!({ "data": data, "errors": [error] })));
    }
    let parts: Vec<&str> = route.split('/').collect();
    let (repo, listing) = match parts.as_slice() {
        ["", "repos", owner, name] => (format!("{owner}/{name}"), false),
        ["", "repos", owner, name, "pulls"] => (format!("{owner}/{name}"), true),
        _ => return Ok(found(404, json!({ "message": "Not Found" }))),
    };
    if !listing {
        let mut answer = repository(&repo);
        answer["id"] = 1.into();
        answer["html_url"] = format!("https://github.com/{repo}").into();
        answer["ssh_url"] = format!("git@github.com:{repo}.git").into();
        answer["default_branch"] = state["default"].as_str().unwrap_or("main").into();
        return Ok(found(200, answer));
    }
    if method == "GET" {
        let query = path.split_once('?').map_or("", |(_, query)| query);
        let head = url::form_urlencoded::parse(query.as_bytes())
            .find(|(name, _)| name == "head")
            .and_then(|(_, head)| head.split(':').nth(1).map(str::to_owned));
        let listed: Vec<Value> = pulls
            .iter()
            .filter(|pull| {
                pull["repo"] == repo.as_str() && pull["head"].as_str() == head.as_deref()
            })
            .map(rest)
            .collect();
        return Ok(found(200, listed.into()));
    }
    let head = body["head"].as_str().unwrap_or_default();
    let (of, branch) = match head.split_once(':') {
        Some((of, branch)) => (Some(of), branch),
        None => (None, head),
    };
    let mut made = json!({
        "number": 10 + pulls.len(),
        "repo": repo,
        "title": body["title"],
        "head": branch,
        "base": body["base"],
    });
    if let Some(of) = of {
        let name = repo.split('/').nth(1).unwrap_or_default();
        made["fork"] = format!("{of}/{name}").into();
    }
    let mut state = state.clone();
    let mut pulls = pulls.clone();
    pulls.push(made.clone());
    state["pulls"] = pulls.into();
    std::fs::write(&file, state.to_string())?;
    Ok(found(201, rest(&made)))
}

async fn answer(State(root): State<Arc<PathBuf>>, request: Request) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path_and_query().map(ToString::to_string);
    let body = to_bytes(request.into_body(), usize::MAX).await;
    let body = body
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let (status, body, headers) = reply(&root, &method, path.as_deref().unwrap_or("/"), body)
        .unwrap_or_else(|error| (500, json!({ "message": error.to_string() }), Map::new()));
    let mut response = Response::builder()
        .status(status)
        .header("content-type", "application/json");
    for (name, value) in &headers {
        response = response.header(name, value.as_str().unwrap_or_default());
    }
    let text = body
        .as_str()
        .map_or_else(|| body.to_string(), str::to_owned);
    response.body(Body::from(text)).unwrap_or_default()
}
