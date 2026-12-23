//! Pull requests on `GitCafe`: the pages and the answers to a thread, against
//! what upstream asked and answered for the same scripted replies
//! (`upstream/gitcafe.mjs`). A stand-in takes the place of the network and of
//! `cafe`; the token is an invented `CAFE_TOKEN`.

use std::collections::{HashMap, HashSet};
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

use crate::bitbucket::comparable;
use crate::fake::Fake;
use crate::list::Projects;

const TOKEN: &str = "test-token";

/// The hosts, the CLI and Settings: every request is answered with what
/// upstream was answered for it.
struct Stand {
    replies: HashMap<String, Value>,
    asked: Mutex<Vec<Asked>>,
    token: bool,
}

struct Asked {
    method: String,
    url: String,
    authorization: String,
    body: Option<Value>,
}

/// A request as one line. The order of the fields of a body does not matter.
fn line(method: &str, url: &str, body: Option<&Value>) -> String {
    format!("{method} {url} {}", body.unwrap_or(&Value::Null))
}

fn sent(asked: &Value) -> Option<Value> {
    let text = asked["sent"].as_str()?;
    Some(serde_json::from_str(text).unwrap())
}

impl Stand {
    fn new(cases: &[Value]) -> Arc<Self> {
        let mut replies = HashMap::new();
        for asked in cases.iter().flat_map(|case| case["asked"].as_array()) {
            for one in asked {
                let method = one["method"].as_str().unwrap();
                let url = one["url"].as_str().unwrap();
                let key = line(method, url, sent(one).as_ref());
                replies.insert(key, one["reply"].clone());
            }
        }
        Arc::new(Self {
            replies,
            asked: Mutex::default(),
            token: true,
        })
    }

    fn take(&self) -> Vec<Asked> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

#[async_trait]
impl Http for Stand {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        assert!(!request.follow, "redirects are chosen here");
        let key = line(request.method, &request.url, request.body.as_ref());
        self.asked.lock().unwrap().push(Asked {
            method: request.method.to_owned(),
            url: request.url.clone(),
            authorization: request.authorization.expose().to_owned(),
            body: request.body,
        });
        tokio::task::yield_now().await;
        let reply = self.replies.get(&key).ok_or(Unreachable)?;
        let headers = reply["headers"].as_object().into_iter().flatten();
        Ok(HttpResponse {
            status: u16::try_from(reply["status"].as_u64().unwrap()).unwrap(),
            headers: headers
                .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
                .collect(),
            body: reply["body"].as_str().unwrap().as_bytes().to_vec(),
        })
    }
}

#[async_trait]
impl Tools for Stand {
    async fn run(&self, _call: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, name: &str) -> Option<String> {
        (self.token && name == "CAFE_TOKEN").then(|| TOKEN.to_owned())
    }
}

impl LoginSettings for Stand {
    fn host(&self, _kind: &str) -> (Value, Value) {
        (Value::Null, Value::Null)
    }
}

fn recorded() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/gitcafe.json");
    Ok(serde_json::from_str(text)?)
}

fn api(stand: &Arc<Stand>) -> Arc<Api> {
    let clock = Arc::new(ManualClock::at(0));
    Arc::new(Api {
        http: Arc::clone(stand) as Arc<dyn Http>,
        logins: Logins::new(
            Arc::clone(stand) as Arc<dyn Tools>,
            Arc::clone(stand) as Arc<dyn LoginSettings>,
            clock,
            "/server".to_owned(),
        ),
    })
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
    let listing = Listing::new(
        fake.github(),
        driver,
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    )
    .with_gitcafe(api(stand));
    Ok(Arc::new(listing))
}

async fn call(listing: &Arc<Listing>, method: &str, input: &Value) -> Value {
    let said = match method {
        "list" => listing.list(input).await,
        "detail" => listing.detail(input).await,
        "activity" => listing.activity(input).await,
        "checks" => listing.checks(input).await,
        "preview" => listing.preview(input).await,
        "stack" => listing.stack(input).await,
        "diff" => listing.diff(input).await,
        "diffFileContents" => listing.diff_file_contents(input).await,
        "summary" => {
            let read = listing.linked_summary(input).await.unwrap();
            read.map_err(|error| error.wire())
        }
        _ => listing.act(method, input).await.map(|_| Value::Null),
    };
    match said {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    }
}

/// Upstream says what it can do in slice two as well; those parts are ours.
fn ours_of_capabilities(said: &Value, theirs: &mut Value) {
    let listed = theirs["error"]["listResult"].is_object();
    let (said, theirs) = match listed {
        true => (
            &said["error"]["listResult"],
            theirs.pointer_mut("/error/listResult"),
        ),
        false => (&said["ok"], theirs.get_mut("ok")),
    };
    let Some(theirs) = theirs.and_then(Value::as_object_mut) else {
        return;
    };
    for name in ["capabilities", "viewerPermissions"] {
        if theirs.contains_key(name) {
            theirs.insert(name.to_owned(), said[name].clone());
        }
    }
    for provider in theirs
        .get_mut("providers")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if provider.get("actions").is_some() {
            let ours = said["providers"][0]["actions"].clone();
            provider["actions"] = ours;
        }
    }
}

/// Each case asks only what upstream asked, with the same token and the same
/// writes, and answers what it answered.
async fn check(listing: &Arc<Listing>, stand: &Stand, case: &Value) {
    let name = case["name"].as_str().unwrap();
    let method = case["method"].as_str().unwrap();
    let said = call(listing, method, &case["input"]).await;
    assert!(!said.to_string().contains(TOKEN), "{name}");

    let seen = stand.take();
    let theirs = case["asked"].as_array().unwrap();
    for one in &seen {
        assert!(one.url.starts_with("https://git.cafe/api/"), "{name}");
        assert_eq!(one.authorization, format!("Bearer {TOKEN}"), "{name}");
    }
    let known: HashSet<String> = theirs
        .iter()
        .map(|one| {
            let method = one["method"].as_str().unwrap();
            line(method, one["url"].as_str().unwrap(), sent(one).as_ref())
        })
        .collect();
    let ours: Vec<String> = seen
        .iter()
        .map(|one| line(&one.method, &one.url, one.body.as_ref()))
        .collect();
    let unknown: Vec<_> = ours.iter().filter(|one| !known.contains(*one)).collect();
    // A failed read ends upstream's others before they are sent.
    let failed = case["answer"]["error"].is_object();
    let unknown: Vec<_> = unknown
        .into_iter()
        .filter(|one| !(failed && one.contains("/diff-files ")))
        .collect();
    assert!(unknown.is_empty(), "{name}: {unknown:#?}");
    // The writes are upstream's, each once.
    let written = |lines: Vec<String>| {
        let mut kept: Vec<String> = lines
            .into_iter()
            // Asking which hunks some files have is a read too.
            .filter(|line| !line.starts_with("GET ") && !line.contains("/diff-files "))
            .collect();
        kept.sort();
        kept
    };
    let their_lines = theirs
        .iter()
        .map(|one| {
            let method = one["method"].as_str().unwrap();
            line(method, one["url"].as_str().unwrap(), sent(one).as_ref())
        })
        .collect();
    assert_eq!(written(ours), written(their_lines), "{name}");

    let mut theirs = case["answer"].clone();
    if method == "checks" && !theirs["ok"].is_object() {
        return;
    }
    if method == "summary" {
        crate::sync::same_summary(&said, &theirs);
        return;
    }
    ours_of_capabilities(&said, &mut theirs);
    assert_eq!(
        comparable(method, said),
        comparable(method, theirs),
        "{name}"
    );
}

#[tokio::test]
async fn the_pages_of_a_gitcafe_project_answer_as_upstream_does() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = recorded["pages"].as_array().unwrap();
    let fake = Fake::start().await?;
    let stand = Stand::new(cases);
    let listing = listing(&fake, &stand)?;
    for case in cases {
        check(&listing, &stand, case).await;
    }
    Ok(())
}

#[tokio::test]
async fn each_failure_on_gitcafe_answers_as_upstream_does() -> anyhow::Result<()> {
    let recorded = recorded()?;
    for case in recorded["failing"].as_array().unwrap() {
        let fake = Fake::start().await?;
        let stand = Stand::new(std::slice::from_ref(case));
        let listing = listing(&fake, &stand)?;
        check(&listing, &stand, case).await;
    }
    Ok(())
}
