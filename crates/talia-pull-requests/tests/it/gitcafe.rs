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
    replies: Mutex<HashMap<String, Value>>,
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
            replies: Mutex::new(replies),
            asked: Mutex::default(),
            token: true,
        })
    }

    /// Makes the host answer `GET /api{path}` with `status` and what `change`
    /// makes of the body it had.
    fn answers(&self, path: &str, status: u16, change: impl Fn(Value) -> Value) {
        let key = line("GET", &format!("https://git.cafe/api{path}"), None);
        let mut replies = self.replies.lock().unwrap();
        let reply = replies.get_mut(&key).unwrap();
        let body = serde_json::from_str(reply["body"].as_str().unwrap()).unwrap();
        reply["status"] = json!(status);
        reply["body"] = json!(change(body).to_string());
    }

    /// Whether anything was sent that is not a read.
    fn wrote(&self) -> bool {
        self.take().iter().any(|one| one.method != "GET")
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
        let reply = self.replies.lock().unwrap().get(&key).cloned();
        let reply = reply.ok_or(Unreachable)?;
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
    listing_of(fake, stand, "web")
}

/// The listing of one project, a checkout of `acme/{name}`.
fn listing_of(fake: &Fake, stand: &Arc<Stand>, name: &str) -> anyhow::Result<Arc<Listing>> {
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": "/work/app",
        "repositoryIdentity": {
            "canonicalKey": format!("git.cafe/acme/{name}"),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": format!("https://git.cafe/acme/{name}.git"),
            },
            "provider": "gitcafe",
            "owner": "acme",
            "name": name,
            "displayName": format!("acme/{name}"),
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

/// A pull request of a repository that no project has is read and answered
/// through another checkout on the host, as upstream's `requireProject` does.
#[tokio::test]
async fn a_pull_request_of_another_gitcafe_repository_is_read() -> anyhow::Result<()> {
    let text = include_str!("../upstream/expected/gitcafe_elsewhere.json");
    let cases: Vec<Value> = serde_json::from_str(text)?;
    for case in &cases {
        let fake = Fake::start().await?;
        let stand = Stand::new(std::slice::from_ref(case));
        let listing = listing_of(&fake, &stand, "site")?;
        let method = case["method"].as_str().unwrap();
        if method == "summary" {
            assert!(listing.linked_summary(&case["input"]).await.is_some());
            continue;
        }
        // `check` makes the call: a write must not be made twice.
        assert!(case["answer"]["error"].is_null(), "{}", case["name"]);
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

/// The pages' recorded host, to be changed by a test.
async fn host() -> anyhow::Result<(Fake, Arc<Stand>, Arc<Listing>)> {
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    let stand = Stand::new(recorded["pages"].as_array().unwrap());
    let listing = listing(&fake, &stand)?;
    Ok((fake, stand, listing))
}

fn four(more: Value) -> Value {
    let mut input = json!({
        "provider": "gitcafe", "host": "git.cafe", "projectId": "app",
        "repository": "acme/web", "number": 4,
    });
    for (name, value) in more.as_object().into_iter().flatten() {
        input[name] = value.clone();
    }
    input
}

#[tokio::test]
async fn to_review_without_a_reader_is_not_every_open_pull_request() -> anyhow::Result<()> {
    let (_fake, stand, listing) = host().await?;
    let open = call(&listing, "list", &json!({ "state": "open" })).await;
    assert_ne!(open["ok"]["entries"], json!([]));

    stand.answers("/auth/principal", 500, |body| body);
    let input = json!({ "state": "open", "involvement": "reviewing" });
    let said = call(&listing, "list", &input).await;

    let entries = said["ok"]["entries"].as_array();
    assert!(entries.is_none_or(Vec::is_empty), "{said}");
    Ok(())
}

#[tokio::test]
async fn nothing_is_written_to_gitcafe_for_one_who_may_not() -> anyhow::Result<()> {
    let (_fake, stand, listing) = host().await?;
    stand.answers("/repos/acme/web/pulls/4", 200, |mut pull| {
        pull["capabilities"] = json!({ "comment": false });
        pull
    });
    let cases = [
        (
            "comment",
            json!({ "body": "No." }),
            "to comment on a change request.",
        ),
        (
            "replyToThread",
            json!({ "threadId": "c2", "body": "No." }),
            "to reply to a review conversation.",
        ),
        (
            "setThreadResolution",
            json!({ "threadId": "c2", "resolved": true }),
            "to resolve a review conversation.",
        ),
    ];
    for (method, more, refusal) in cases {
        let said = call(&listing, method, &four(more)).await;
        let detail = said["error"]["detail"].as_str().unwrap_or_default();
        assert!(detail.ends_with(refusal), "{method}: {said}");
        assert!(!stand.wrote(), "{method}");
    }
    Ok(())
}

#[tokio::test]
async fn a_renumbered_pull_request_of_gitcafe_takes_its_new_number() -> anyhow::Result<()> {
    let (_fake, stand, listing) = host().await?;
    stand.answers("/repos/acme/web/pulls/4", 200, |mut pull| {
        pull["number"] = json!(99);
        pull
    });
    for method in ["detail", "summary"] {
        let said = call(&listing, method, &four(json!({}))).await;
        assert_eq!(said["ok"]["number"], 99, "{method}: {said}");
        let url = said["ok"]["url"].as_str().unwrap_or_default();
        assert!(url.ends_with("/99"), "{method}: {url}");
    }
    Ok(())
}

#[tokio::test]
async fn an_answer_of_gitcafe_that_is_no_object_is_unreadable() -> anyhow::Result<()> {
    let (_fake, stand, listing) = host().await?;
    stand.answers("/repos/acme/web/pulls/4/stack", 200, |_| json!([]));
    stand.answers("/repos/acme/web/pulls/4/comments?limit=100", 200, |_| {
        json!("x")
    });
    for method in ["stack", "activity"] {
        let said = call(&listing, method, &four(json!({}))).await;
        let detail = said["error"]["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("unreadable"), "{method}: {said}");
    }
    Ok(())
}

#[tokio::test]
async fn only_the_root_of_a_thread_is_resolved_on_gitcafe() -> anyhow::Result<()> {
    let (_fake, stand, listing) = host().await?;
    let input = four(json!({ "threadId": "c3", "resolved": true }));

    let said = call(&listing, "setThreadResolution", &input).await;

    let detail = &said["error"]["detail"];
    assert_eq!(*detail, "GitCafe did not return the thread root.", "{said}");
    assert!(!stand.wrote());
    Ok(())
}
