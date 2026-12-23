//! The logs of a `GitCafe` pull request's checks and running them again,
//! against what upstream asked and answered for the same scripted replies
//! (`upstream/gitcafe_logs.mjs`). A stand-in takes the place of the network
//! and of `cafe`; the token is an invented `CAFE_TOKEN`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{ManualClock, SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{
    Api, Call, Failure, Http, HttpRequest, HttpResponse, Listing, LoginSettings, Logins, Output,
    Tools, Unreachable,
};
use talia_shell::ProjectShells;

use crate::fake::Fake;
use crate::list::Projects;

const TOKEN: &str = "test-token";

/// The host, the CLI and Settings: a request is answered with what upstream was
/// answered for it, and one with no answer gets none.
#[derive(Default)]
struct Stand {
    replies: Mutex<HashMap<String, (u64, String)>>,
    asked: Mutex<Vec<String>>,
}

impl Stand {
    fn of(case: &Value) -> Arc<Self> {
        let stand = Self::default();
        for one in case["asked"].as_array().into_iter().flatten() {
            let key = key(one["method"].as_str(), one["url"].as_str());
            let reply = &one["reply"];
            stand.set(
                &key,
                reply["status"].as_u64().unwrap(),
                reply["body"].as_str().unwrap(),
            );
        }
        Arc::new(stand)
    }

    fn set(&self, key: &str, status: u64, body: &str) {
        let mut replies = self.replies.lock().unwrap();
        replies.insert(key.to_owned(), (status, body.to_owned()));
    }

    /// Answers the rerun of `run` with `status`.
    fn rerun(&self, run: &str, status: u64, body: &str) {
        let url = format!("https://git.cafe/api/repos/acme/web/actions/runs/{run}/rerun");
        self.set(&key(Some("POST"), Some(&url)), status, body);
    }

    /// The requests about logs and runs, in an order of their own: several are
    /// sent at once.
    fn about_runs(asked: &[String]) -> Vec<String> {
        let mut kept: Vec<String> = asked
            .iter()
            .filter(|line| line.contains("/ci/") || line.contains("/actions/"))
            .cloned()
            .collect();
        kept.sort();
        kept
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn key(method: Option<&str>, url: Option<&str>) -> String {
    format!("{} {}", method.unwrap(), url.unwrap())
}

#[async_trait]
impl Http for Stand {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        assert!(!request.follow, "redirects are chosen here");
        assert!(request.url.starts_with("https://git.cafe/api/"));
        assert_eq!(request.authorization.expose(), format!("Bearer {TOKEN}"));
        assert!(request.body.is_none(), "nothing here sends a body");
        let key = key(Some(request.method), Some(&request.url));
        self.asked.lock().unwrap().push(key.clone());
        tokio::task::yield_now().await;
        let reply = self.replies.lock().unwrap().get(&key).cloned();
        let (status, body) = reply.ok_or(Unreachable)?;
        Ok(HttpResponse {
            status: u16::try_from(status).unwrap(),
            headers: Vec::new(),
            body: body.into_bytes(),
        })
    }
}

#[async_trait]
impl Tools for Stand {
    async fn run(&self, _call: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, name: &str) -> Option<String> {
        (name == "CAFE_TOKEN").then(|| TOKEN.to_owned())
    }
}

impl LoginSettings for Stand {
    fn host(&self, _kind: &str) -> (Value, Value) {
        (Value::Null, Value::Null)
    }
}

fn recorded() -> anyhow::Result<Vec<Value>> {
    let text = include_str!("../upstream/expected/gitcafe_logs.json");
    let recorded: Value = serde_json::from_str(text)?;
    Ok(recorded["cases"].as_array().cloned().unwrap_or_default())
}

fn case(name: &str) -> anyhow::Result<Value> {
    let found = recorded()?.into_iter().find(|case| case["name"] == name);
    found.ok_or_else(|| anyhow::anyhow!("no case {name}"))
}

fn listing(fake: &Fake, stand: &Arc<Stand>) -> anyhow::Result<Arc<Listing>> {
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": "/work/app",
        "repositoryIdentity": {
            "canonicalKey": "git.cafe/acme/web",
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": "https://git.cafe/acme/web.git",
            },
            "provider": "gitcafe",
            "owner": "acme",
            "name": "web",
            "displayName": "acme/web",
        },
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    }))?;
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
    let settings = GitSettings::new(Default::default());
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let driver = GitDriver::new(settings, Arc::new(uuids));
    let logins = Logins::new(
        Arc::clone(stand) as Arc<dyn Tools>,
        Arc::clone(stand) as Arc<dyn LoginSettings>,
        Arc::new(ManualClock::at(0)),
        "/server".to_owned(),
    );
    let api = Arc::new(Api {
        http: Arc::clone(stand) as Arc<dyn Http>,
        logins,
    });
    let listing = Listing::new(
        fake.github(),
        driver,
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    )
    .with_gitcafe(
        api,
        Arc::new(Uuids::new(
            Arc::new(SystemRandom),
            Arc::new(SystemClock::new()),
        )),
    );
    Ok(Arc::new(listing))
}

async fn ask(listing: &Listing, method: &str, input: &Value) -> Value {
    let said = match method {
        "checkLogs" => listing.gitcafe_check_logs(input).await,
        _ => listing.gitcafe_rerun_checks(input).await,
    };
    match said {
        Some(Ok(found)) => json!({ "ok": found }),
        Some(Err(error)) => json!({ "error": error }),
        None => Value::Null,
    }
}

/// Each case answers what upstream answered, and asks what upstream asked
/// about logs and runs.
#[tokio::test]
async fn logs_and_reruns_are_upstreams() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    for case in recorded()? {
        let name = case["name"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        let stand = Stand::of(&case);
        let listing = listing(&fake, &stand)?;
        let said = ask(&listing, method, &case["input"]).await;
        assert_eq!(said, case["answer"], "{name}");
        let theirs: Vec<String> = case["asked"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| key(one["method"].as_str(), one["url"].as_str()))
            .collect();
        assert_eq!(
            Stand::about_runs(&stand.asked()),
            Stand::about_runs(&theirs),
            "{name}"
        );
    }
    Ok(())
}

fn of<'a>(answer: &'a Value, name: &str) -> &'a Value {
    let mut checks = answer["ok"].as_array().into_iter().flatten();
    checks
        .find(|check| check["name"] == name)
        .unwrap_or(&Value::Null)
}

/// Unlike upstream, a failure after a run started does not fail the call: the
/// answer says which run did.
#[tokio::test]
async fn a_rerun_that_fails_after_another_started_says_which_did() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let case = case("what failed runs again")?;
    for status in [401, 429] {
        let stand = Stand::of(&case);
        stand.rerun("actwfrun_def", status, r#"{"title":"No"}"#);
        let listing = listing(&fake, &stand)?;
        let said = ask(&listing, "rerunChecks", &case["input"]).await;
        assert_eq!(of(&said, "Build")["rerun"], true, "{said}");
        assert_eq!(of(&said, "Build arm")["rerun"], true, "{said}");
        assert_eq!(of(&said, "Release")["rerun"], false, "{said}");
        assert_eq!(of(&said, "Release")["detail"], "No", "{said}");
    }
    Ok(())
}

/// A rerun that got a 5xx or no answer may have been made.
#[tokio::test]
async fn an_unclear_rerun_says_that_it_may_have_been_done() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let case = case("one run again")?;
    let failing = Stand::of(&case);
    failing.rerun("actwfrun_def", 502, "{}");
    let silent = Stand::of(&case);
    let url = "https://git.cafe/api/repos/acme/web/actions/runs/actwfrun_def/rerun";
    silent
        .replies
        .lock()
        .unwrap()
        .remove(&key(Some("POST"), Some(url)));
    for stand in [failing, silent] {
        let listing = listing(&fake, &stand)?;
        let said = ask(&listing, "rerunChecks", &case["input"]).await;
        let release = of(&said, "Release");
        assert_eq!(release["rerun"], false, "{said}");
        let detail = release["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("may have been done"), "{said}");
        // Sent once.
        let posts = stand.asked();
        let posts = posts.iter().filter(|line| line.starts_with("POST "));
        assert_eq!(posts.count(), 1);
    }
    Ok(())
}

/// An empty answer to a rerun is a yes, as upstream reads none of it.
#[tokio::test]
async fn a_rerun_is_done_whatever_its_answer_says() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let case = case("one run again")?;
    let stand = Stand::of(&case);
    stand.rerun("actwfrun_def", 204, "");
    let listing = listing(&fake, &stand)?;
    let said = ask(&listing, "rerunChecks", &case["input"]).await;
    assert_eq!(of(&said, "Release")["rerun"], true, "{said}");
    Ok(())
}

/// Neither is asked of another forge.
#[tokio::test]
async fn another_forge_is_left_to_its_own() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let stand = Arc::new(Stand::default());
    let listing = listing(&fake, &stand)?;
    let input = json!({ "host": "github.com", "repository": "acme/web", "number": 4 });
    assert_eq!(ask(&listing, "checkLogs", &input).await, Value::Null);
    assert_eq!(ask(&listing, "rerunChecks", &input).await, Value::Null);
    assert!(stand.asked().is_empty());
    Ok(())
}
