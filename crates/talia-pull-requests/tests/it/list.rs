//! The list against what upstream asked GitHub and answered (`record.sh list`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use futures_util::stream::{self, BoxStream, StreamExt};
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::Cause;
use talia_prims::SystemClock;
use talia_pull_requests::{Listing, Summaries};
use talia_shell::{ProjectChange, ProjectShells};

use crate::branch::{git, git_driver};
use crate::fake::{Answer, Chosen, Fake, NOW};
use crate::summary::Folders;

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

/// A list read begun before a merge and answered after it says the older of the
/// two things, and its time has to say so too.
#[tokio::test]
async fn a_list_answered_after_a_merge_is_older_than_what_was_read_since() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/list.json"))?;
    let summaries: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/summary.json"))?;
    let merged = summaries
        .iter()
        .find(|case| case["name"] == "merged-by-a-bot");
    let merged = merged.unwrap()["answer"].clone();
    let exchanges = recorded[0]["exchanges"].as_array().unwrap().clone();

    let fake = Fake::start().await?;
    fake.server.handle(move |seen| {
        let listed = exchanges.iter().find(|exchange| {
            exchange["request"]["path"] == seen.path.as_str()
                && exchange["request"]["body"] == seen.body
        });
        let body = listed.map_or(&merged, |exchange| &exchange["reply"]["body"]);
        Some(Answer::ok(body))
    });
    // GitHub has the list's search and takes its time over the answer.
    let mut search = fake.server.hold(|seen| {
        let query = seen.body["query"].as_str();
        query.is_some_and(|query| query.starts_with("query PullRequestSearch"))
    });
    let projects = vec![project("app", "Acme/App")?, project("tools", "acme/tools")?];
    let listing = Arc::new(Listing::new(
        fake.github(),
        git_driver(fake.dir.path()),
        Want::ready(Arc::new(Projects(projects)) as Arc<dyn ProjectShells>),
        Arc::new(fake.clock.clone()),
    ));
    let input = recorded[0]["input"].clone();
    let list = tokio::spawn(async move { listing.list(&input).await });
    (&mut search.arrived).await?;

    // The merge, and the read of the request after it.
    fake.clock.advance(Duration::from_secs(1)).await;
    let folder = tempfile::tempdir()?;
    git(folder.path(), &["init", "-q"]);
    let origin = "https://github.com/Example/Repo.git";
    git(folder.path(), &["remote", "add", "origin", origin]);
    let read = Summaries::new(
        git_driver(folder.path()),
        fake.github(),
        Want::ready(Arc::new(Folders(folder.path().display().to_string()))),
        Arc::new(fake.clock.clone()),
    );
    let reference = serde_json::from_value(
        json!({ "projectId": "project:one", "repository": "example/repo", "number": 7 }),
    )?;
    let after = read.summary(&reference, false).await;
    let after = after.map_err(|failure| anyhow::anyhow!(failure.wire()))?;
    fake.clock.advance(Duration::from_secs(1)).await;
    search.release();

    let listed = list.await?.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(after["state"], "merged");
    assert_eq!(after["observedAt"], NOW + 1_000);
    for entry in listed["entries"].as_array().unwrap() {
        assert_eq!(entry["observedAt"], NOW);
    }
    assert!(!listed["entries"].as_array().unwrap().is_empty());
    Ok(())
}

/// Asks `listing` what each recorded case asked upstream, with GitHub answering
/// as recorded, and compares. Settings choose a login for the repositories, and
/// every request is made as that login.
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
        let chosen = Chosen::default();
        chosen.choose(json!({
            "acme/app": "worker", "acme/tool": "worker", "acme/tools": "worker", "acme/lib": "worker",
        }));
        // A question about an account may name a repository without a choice.
        let of = case["input"]["repository"].as_str().map(str::to_lowercase);
        let ruled = of.is_some_and(|of| of.starts_with("acme/"));
        let other = case["input"].get("host").is_some() && !ruled;
        let listing = Arc::new(Listing::new(
            fake.github_as(&chosen)?,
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
        // Upstream was asked without a choice of login, so its errors name the
        // other account.
        let named = answer.to_string();
        let named = named.replace("gh account worker", "gh account octo");
        let answer: Value = serde_json::from_str(&named)?;
        let mut differences = Vec::new();
        differ("", &answer, &case["answer"], &mut differences);
        for sent in fake.server.seen() {
            // Upstream leaves the artifacts out of `withRepositoryAccount`.
            let unchosen = sent.path.contains("/artifacts?") || other;
            let login = if unchosen { "octo" } else { "worker" };
            if sent.login() != login {
                let asked = sent.operation();
                differences.push(format!("asked as {}, not {login}: {asked}", sent.login()));
            }
        }
        // An action that answers nothing is only right if it sent what upstream sent.
        let seen = fake.server.seen();
        let exchanges = case["exchanges"].as_array().unwrap();
        for exchange in exchanges {
            let request = &exchange["request"];
            if !writes(&request["body"], request["method"].as_str()) {
                continue;
            }
            let same =
                |path: &Value, body: &Value| *path == request["path"] && *body == request["body"];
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
pub fn differ(at: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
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
