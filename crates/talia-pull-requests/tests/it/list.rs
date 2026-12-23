//! The list against what upstream asked GitHub and answered (`record.sh list`).

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use futures_util::stream::{self, BoxStream, StreamExt};
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::Cause;
use talia_prims::SystemClock;
use talia_pull_requests::Listing;
use talia_shell::{ProjectChange, ProjectShells};

use crate::branch::git_driver;
use crate::fake::{Answer, Fake};

pub struct Projects(pub Vec<OrchestrationProjectShell>);

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        Ok(self.0.clone())
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        stream::empty().boxed()
    }
}

pub fn project(id: &str, repository: &str) -> anyhow::Result<OrchestrationProjectShell> {
    let (owner, name) = repository.split_once('/').unwrap();
    Ok(serde_json::from_value(json!({
        "id": id,
        "title": id,
        "workspaceRoot": format!("/work/{id}"),
        "repositoryIdentity": {
            "canonicalKey": format!("github.com/{}", repository.to_lowercase()),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": format!("https://github.com/{repository}.git"),
            },
            "provider": "github",
            "owner": owner,
            "name": name,
            "displayName": repository,
        },
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    }))?)
}

#[tokio::test]
async fn pull_requests_are_listed_as_upstream_does() -> anyhow::Result<()> {
    against_recording(
        include_str!("../upstream/expected/list.json"),
        vec![project("app", "Acme/App")?, project("tools", "acme/tools")?],
        |listing, input| Box::pin(async move { listing.list(&input).await }),
        |answer| {
            for at in ["/ok/entries", "/error/listResult/entries"] {
                let entries = answer.pointer_mut(at).and_then(Value::as_array_mut);
                for entry in entries.into_iter().flatten() {
                    entry["observedAt"] = json!(0);
                }
            }
        },
    )
    .await
}

/// Asks `listing` what each recorded case asked upstream, with GitHub answering
/// as recorded, and compares.
pub async fn against_recording(
    recorded: &str,
    projects: Vec<OrchestrationProjectShell>,
    ask: impl Fn(Arc<Listing>, Value) -> BoxFuture<'static, Result<Value, Value>>,
    timeless: impl Fn(&mut Value),
) -> anyhow::Result<()> {
    let recorded: Vec<Value> = serde_json::from_str(recorded)?;
    let projects = Arc::new(Projects(projects));
    let mut failed = Vec::new();
    for case in recorded {
        let name = case["name"].as_str().unwrap().to_owned();
        let fake = Fake::start().await?;
        let exchanges = case["exchanges"].as_array().unwrap().clone();
        // The same request asked again is answered as upstream's was then.
        let answered = Mutex::new(vec![false; exchanges.len()]);
        fake.server.handle(move |seen| {
            let asked = |exchange: &Value| {
                let request = &exchange["request"];
                request["path"] == seen.path.as_str()
                    && request["body"] == seen.body
                    // A path read both as JSON and as a diff says which.
                    && request["accept"]
                        .as_str()
                        .is_none_or(|accept| seen.header("accept") == Some(accept))
            };
            let mut answered = answered.lock().unwrap_or_else(PoisonError::into_inner);
            let next = exchanges
                .iter()
                .zip(answered.iter())
                .position(|(exchange, done)| !done && asked(exchange));
            let found = match next {
                Some(at) => {
                    answered[at] = true;
                    exchanges.get(at)
                }
                None => exchanges.iter().rev().find(|exchange| asked(exchange)),
            };
            Some(match found {
                Some(exchange) => Answer {
                    status: exchange["reply"]["status"].as_u64().unwrap_or(200) as u16,
                    headers: exchange["reply"]["headers"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter_map(|(name, value)| {
                            Some((name.clone(), value.as_str()?.to_owned()))
                        })
                        .collect(),
                    body: match &exchange["reply"]["body"] {
                        // A patch is sent as it is.
                        Value::String(text) => text.clone(),
                        body => body.to_string(),
                    },
                },
                None => Answer {
                    status: 418,
                    headers: Vec::new(),
                    body: json!({ "message": "not recorded" }).to_string(),
                },
            })
        });
        let shells: Arc<dyn ProjectShells> = projects.clone();
        let listing = Arc::new(Listing::new(
            fake.github(),
            git_driver(fake.dir.path()),
            Want::ready(shells),
            Arc::new(SystemClock::default()),
        ));
        let mut input = case["input"].clone();
        // An action's record names the method beside its input.
        if let Some(method) = case.get("method") {
            input["method"] = method.clone();
        }
        let mut answer = match ask(listing, input).await {
            Ok(found) => json!({ "ok": found }),
            Err(error) => json!({ "error": error }),
        };
        timeless(&mut answer);
        let mut differences = Vec::new();
        differ("", &answer, &case["answer"], &mut differences);
        // An action that answers nothing is only right if it sent what upstream sent.
        let seen = fake.server.seen();
        let exchanges = case["exchanges"].as_array().unwrap();
        for exchange in exchanges {
            let request = &exchange["request"];
            if !writes(&request["body"], request["method"].as_str()) {
                continue;
            }
            let same = |path: &Value, body: &Value| {
                *path == request["path"] && *body == request["body"]
            };
            let upstream = exchanges
                .iter()
                .filter(|other| same(&other["request"]["path"], &other["request"]["body"]))
                .count();
            let ours = seen
                .iter()
                .filter(|sent| same(&json!(sent.path), &sent.body))
                .count();
            if upstream != ours {
                differences.push(format!("sent {ours} times, not {upstream}: {request}"));
            }
        }
        // Nothing is written that upstream did not.
        for sent in &seen {
            if writes(&sent.body, Some(&sent.method))
                && !exchanges.iter().any(|exchange| {
                    exchange["request"]["path"] == sent.path.as_str()
                        && exchange["request"]["body"] == sent.body
                })
            {
                differences.push(format!("not upstream's: {} {}", sent.path, sent.body));
            }
        }
        if !differences.is_empty() {
            let asked: Vec<String> = fake
                .server
                .take_seen()
                .iter()
                .map(|seen| format!("{} {}", seen.path, seen.body["variables"]))
                .collect();
            failed.push(format!("{name}: {differences:#?}\nasked: {asked:#?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
    Ok(())
}

/// Whether a request changes anything.
fn writes(body: &Value, method: Option<&str>) -> bool {
    match body["query"].as_str() {
        Some(query) => query.starts_with("mutation"),
        None => method != Some("GET"),
    }
}

/// Where two answers differ, ours first.
fn differ(at: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                let none = Value::String("(absent)".to_owned());
                let (a, b) = (a.get(key).unwrap_or(&none), b.get(key).unwrap_or(&none));
                differ(&format!("{at}/{key}"), a, b, found);
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                differ(&format!("{at}/{index}"), a, b, found);
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            let short = |v: &Value| format!("{}#{}", v["repository"], v["number"]);
            let (a, b): (Vec<_>, Vec<_>) =
                (a.iter().map(short).collect(), b.iter().map(short).collect());
            found.push(format!("{at}: {a:?} != {b:?}"));
        }
        _ if ours != theirs => found.push(format!("{at}: {ours} != {theirs}")),
        _ => {}
    }
}
