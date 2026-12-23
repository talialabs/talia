//! The list over projects on several hosts: one that does not answer holds up
//! nobody else's. Upstream reads the repositories side by side
//! (`PullRequestService.list`, `REPOSITORY_CONCURRENCY`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{
    Api, Call, Failure, Http, HttpRequest, HttpResponse, Listing, LoginSettings, Logins, Output,
    Tools, Unreachable,
};
use talia_shell::ProjectShells;

use crate::fake::Fake;
use crate::list::Projects;

/// Both hosts' tokens; no program.
struct Tokens;

#[async_trait]
impl Tools for Tokens {
    async fn run(&self, _: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, name: &str) -> Option<String> {
        matches!(name, "CAFE_TOKEN" | "SRC_TOKEN").then(|| "test-token".to_owned())
    }
}

impl LoginSettings for Tokens {
    fn host(&self, _: &str) -> (Value, Value) {
        (Value::Null, Value::Null)
    }
}

/// git.cafe takes a request and never answers; the other is noted.
#[derive(Default)]
struct Hanging {
    asked: Mutex<Vec<String>>,
    other: tokio::sync::Notify,
}

#[async_trait]
impl Http for Hanging {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        self.asked.lock().unwrap().push(request.url.clone());
        if request.url.starts_with("https://git.cafe/") {
            std::future::pending::<()>().await;
        }
        self.other.notify_one();
        Err(Unreachable)
    }
}

fn project(id: &str, provider: &str, host: &str) -> Value {
    json!({
        "id": id,
        "title": id,
        "workspaceRoot": format!("/work/{id}"),
        "repositoryIdentity": {
            "canonicalKey": format!("{host}/acme/{id}"),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": format!("https://{host}/acme/{id}.git"),
            },
            "provider": provider,
            "owner": "acme",
            "name": id,
            "displayName": format!("acme/{id}"),
        },
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    })
}

#[tokio::test]
async fn a_host_that_hangs_does_not_keep_another_from_being_asked() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let http = Arc::new(Hanging::default());
    let clock = Arc::new(SystemClock::new());
    let logins = Logins::new(
        Arc::new(Tokens),
        Arc::new(Tokens),
        Arc::clone(&clock) as _,
        "/work".to_owned(),
    );
    let api = Arc::new(Api {
        http: Arc::clone(&http) as _,
        logins,
    });
    let projects = vec![
        serde_json::from_value(project("web", "gitcafe", "git.cafe"))?,
        serde_json::from_value(project("app", "tanstack-source", "source.tanstack.com"))?,
    ];
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(projects));
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::clone(&clock) as _);
    let git = GitDriver::new(GitSettings::new(Default::default()), Arc::new(uuids));
    let listing = Listing::new(fake.github(), git, Want::ready(shells), clock)
        .with_gitcafe(Arc::clone(&api), Arc::new(crate::gitcafe::Ids))
        .with_hosted(api);
    let listing = Arc::new(listing);

    let input = json!({ "state": "open" });
    tokio::select! {
        _ = listing.list(&input) => {}
        () = http.other.notified() => {}
        () = tokio::time::sleep(Duration::from_secs(5)) => {}
    }
    let asked = http.asked.lock().unwrap().clone();
    assert!(
        asked.iter().any(|url| url.contains("git.cafe")),
        "{asked:?}"
    );
    assert!(
        asked.iter().any(|url| url.contains("source.tanstack.com")),
        "only the host that hangs was asked: {asked:?}"
    );
    Ok(())
}

/// GitHub was asked after all the others had answered.
#[tokio::test]
async fn nor_does_it_keep_github_from_being_asked() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let http = Arc::new(Hanging::default());
    let clock = Arc::new(SystemClock::new());
    let logins = Logins::new(
        Arc::new(Tokens),
        Arc::new(Tokens),
        Arc::clone(&clock) as _,
        "/work".to_owned(),
    );
    let api = Arc::new(Api {
        http: Arc::clone(&http) as _,
        logins,
    });
    let projects = vec![
        serde_json::from_value(project("web", "gitcafe", "git.cafe"))?,
        serde_json::from_value(project("app", "github", "github.com"))?,
    ];
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(projects));
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::clone(&clock) as _);
    let git = GitDriver::new(GitSettings::new(Default::default()), Arc::new(uuids));
    let listing = Listing::new(fake.github(), git, Want::ready(shells), clock)
        .with_gitcafe(api, Arc::new(crate::gitcafe::Ids));
    let listing = Arc::new(listing);

    let input = json!({ "state": "open" });
    let asked = async {
        while fake.server.seen().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        _ = listing.list(&input) => {}
        () = asked => {}
        () = tokio::time::sleep(Duration::from_secs(5)) => {}
    }
    assert!(!fake.server.seen().is_empty(), "GitHub was not asked");
    Ok(())
}
