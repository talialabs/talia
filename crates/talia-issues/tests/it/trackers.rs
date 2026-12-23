//! One sitting in Settings and on the issues page with Linear and Jira, as
//! `tests/upstream/trackers.mjs` recorded it from upstream: each step must
//! answer the same bytes, having asked the trackers only what upstream asked.
//! Then what upstream's run cannot show: where keys are kept, and that nothing
//! said carries one.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_issues::{
    Connections, Credentials, Http, HttpRequest, HttpResponse, IssueService, Network, Token,
    Unreachable, standalone_trackers,
};
use talia_kernel::testing::CountingUuids;
use talia_prims::{Clock, ManualClock, UuidSource};
use talia_settings::SecretFiles;
use talia_store::{Options, StateDir, Store};
use tokio::sync::Notify;

use crate::projects::Projects;

fn recorded() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/trackers.json")).unwrap()
}

/// Answers each recorded request with its recorded reply.
struct Recorded {
    exchanges: Vec<Value>,
    unknown: Mutex<Vec<Value>>,
}

fn response(reply: &Value) -> HttpResponse {
    let headers = reply["headers"].as_object().into_iter().flatten();
    let body = match &reply["body"] {
        Value::Null => Vec::new(),
        Value::String(text) => text.clone().into_bytes(),
        other => other.to_string().into_bytes(),
    };
    HttpResponse {
        status: u16::try_from(reply["status"].as_u64().unwrap_or(200)).unwrap(),
        headers: headers
            .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
            .collect(),
        body,
    }
}

#[async_trait]
impl Http for Recorded {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        let seen = json!({
            "method": request.method,
            "url": request.url,
            "authorization": request.authorization.expose(),
            "body": request.body,
        });
        let found = self.exchanges.iter().find(|each| each["request"] == seen);
        match found {
            Some(found) => Ok(response(&found["reply"])),
            None => {
                self.unknown.lock().unwrap().push(seen);
                Err(Unreachable)
            }
        }
    }
}

/// The ids upstream drew.
struct Drawn(Vec<String>);

impl UuidSource for Drawn {
    fn v4(&self) -> String {
        self.0[0].clone()
    }
    fn v7(&self) -> String {
        unreachable!()
    }
}

struct World {
    home: tempfile::TempDir,
    service: IssueService,
    connections: Arc<Connections>,
}

impl World {
    async fn new(
        http: Arc<dyn Http>,
        projects: &[&str],
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
    ) -> Result<Self> {
        let home = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
        let state = home.path().to_owned();
        let credentials = Credentials::new(move || SecretFiles::new(&state));
        let trackers = standalone_trackers(&http, &credentials, &clock, None);
        let listed = projects.iter().map(|id| {
            let shell = json!({
                "id": id,
                "title": format!("Project {id}"),
                "workspaceRoot": format!("/work/{id}"),
                "defaultModelSelection": null,
                "scripts": [],
                "createdAt": "2026-01-01T00:00:00.000Z",
                "updatedAt": "2026-01-01T00:00:00.000Z",
            });
            serde_json::from_value(shell).unwrap()
        });
        let shells = Projects {
            listed: listed.collect(),
            looked_up: Vec::new(),
        };
        let service = IssueService::new(Arc::new(shells), Vec::new(), Arc::clone(&clock))
            .with_bindable(trackers.clone(), store.clone());
        let connections = Connections::new(trackers, credentials, store, clock, uuids);
        Ok(Self {
            home,
            service,
            connections,
        })
    }

    fn secrets(&self) -> PathBuf {
        self.home.path().join("secrets")
    }

    /// What a call answers, as the recording writes it.
    async fn answer(&self, method: &str, input: Value) -> Value {
        macro_rules! issues {
            ($name:ident) => {
                self.service
                    .$name(serde_json::from_value(input).unwrap())
                    .await
                    .map_err(|error| error.to_value())
            };
        }
        let answer = match method {
            "trackers.list" => self.connections.list().await.map_err(|e| e.to_value()),
            "trackers.connect" => {
                let input = serde_json::from_value(input).unwrap();
                let made = self.connections.connect(input).await;
                made.map_err(|e| e.to_value())
            }
            "trackers.bindProject" => {
                let input = serde_json::from_value(input).unwrap();
                let bound = self.connections.bind_project(input).await;
                bound.map_err(|e| e.to_value())
            }
            "list" => issues!(list),
            "detail" => issues!(detail),
            "comments" => issues!(comments),
            "summaries" => issues!(summaries),
            "templates" => issues!(templates),
            "candidates" => issues!(candidates),
            "create" => issues!(create),
            "comment" => issues!(comment),
            "update" => issues!(update),
            "setState" => issues!(set_state),
            "react" => issues!(react),
            other => panic!("no such call: {other}"),
        };
        match answer {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error }),
        }
    }
}

fn files(directory: &Path) -> Vec<(String, u32)> {
    let Ok(listing) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut found: Vec<(String, u32)> = listing
        .map(|entry| {
            let entry = entry.unwrap();
            let mode = entry.metadata().unwrap().permissions().mode();
            (entry.file_name().into_string().unwrap(), mode & 0o777)
        })
        .collect();
    found.sort();
    found
}

/// The bytes of an answer. Upstream fills `nextCursors` as the scopes answer,
/// so its order says which tracker was quicker and nothing else.
fn written(mut answer: Value) -> String {
    if let Some(cursors) = answer["ok"]["nextCursors"].as_object_mut() {
        cursors.sort_keys();
    }
    talia_json::stringify(&answer)
}

#[tokio::test]
async fn each_step_answers_as_upstream_and_keys_stay_in_their_files() -> Result<()> {
    let recorded = recorded();
    let steps = recorded["steps"].as_array().unwrap();
    let exchanges = recorded["exchanges"].as_array().unwrap().clone();
    let account = steps
        .iter()
        .find_map(|step| step["answer"]["ok"]["accountId"].as_str())
        .unwrap()
        .to_owned();
    // Upstream recorded on the real clock: Jira's "try again in" is counted
    // from what it was then.
    let wait = exchanges
        .iter()
        .find_map(|each| each["reply"]["headers"]["retry-after"].as_str())
        .unwrap()
        .parse::<i64>()?;
    let retry = steps
        .iter()
        .filter(|step| step["input"]["tracker"] == "jira")
        .find_map(|step| step["answer"]["error"]["retryAt"].as_i64())
        .unwrap();
    let http = Arc::new(Recorded {
        exchanges,
        unknown: Mutex::default(),
    });
    let projects: Vec<&str> = recorded["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();
    let world = World::new(
        http.clone(),
        &projects,
        Arc::new(ManualClock::at(retry - wait * 1_000)),
        Arc::new(Drawn(vec![account.clone()])),
    )
    .await?;
    let keys: Vec<&str> = ["linear", "linear2", "jira"]
        .iter()
        .map(|name| recorded["keys"][name].as_str().unwrap())
        .collect();

    let mut differing = Vec::new();
    let mut said = String::new();
    let mut kept = Vec::new();
    for (number, step) in steps.iter().enumerate() {
        let method = step["method"].as_str().unwrap();
        let found = world.answer(method, step["input"].clone()).await;
        let found = written(found);
        let wanted = written(step["answer"].clone());
        said.push_str(&found);
        if found != wanted {
            differing.push(format!(
                "step {number} {method} {}\n  upstream {wanted}\n  talia    {found}",
                step["input"]
            ));
        }
        let now = files(&world.secrets());
        if now.len() > kept.len() {
            kept = now;
        }
    }
    assert!(differing.is_empty(), "\n{}", differing.join("\n"));
    let unknown = http.unknown.lock().unwrap();
    assert!(
        unknown.is_empty(),
        "asked what upstream did not: {unknown:#?}"
    );

    for key in keys {
        assert!(!said.contains(key), "an answer carried a key");
    }
    let added = format!("issue-tracker-bGluZWFy-account-{account}-token.bin");
    let expected = [
        "issue-tracker-amlyYQ-token.bin",
        added.as_str(),
        "issue-tracker-bGluZWFy-token.bin",
    ];
    let expected: Vec<(String, u32)> = expected.map(|name| (name.to_owned(), 0o600)).to_vec();
    assert_eq!(kept, expected);
    let mode = std::fs::metadata(world.secrets())?.permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    // Every account was disconnected by the end.
    assert_eq!(files(&world.secrets()), Vec::new());
    Ok(())
}

/// What `talia import` leaves: the added account and the bindings, no keys.
#[tokio::test]
async fn an_account_without_its_key_is_signed_in_again_as_itself() -> Result<()> {
    const ID: &str = "5cf7ba02-d425-40cd-b854-5652d441d1f4";
    let recorded = recorded();
    let http = Arc::new(Recorded {
        exchanges: recorded["exchanges"].as_array().unwrap().clone(),
        unknown: Mutex::default(),
    });
    let world = World::new(
        http,
        &["p1", "p3"],
        Arc::new(ManualClock::at(0)),
        Arc::new(Drawn(vec![ID.to_owned()])),
    )
    .await?;
    let first = json!({ "tracker": "linear", "token": recorded["keys"]["linear"] });
    let mut added = json!({ "tracker": "linear", "token": recorded["keys"]["linear2"] });
    added["addAccount"] = json!(true);
    for (method, input) in [
        ("trackers.connect", first.clone()),
        ("trackers.connect", added),
        (
            "trackers.bindProject",
            json!({ "projectId": "p1", "binding": { "tracker": "linear", "scope": "ENG" } }),
        ),
        (
            "trackers.bindProject",
            json!({ "projectId": "p3",
                    "binding": { "tracker": "linear", "accountId": ID, "scope": "ENG" } }),
        ),
    ] {
        let answer = world.answer(method, input).await;
        assert!(answer.get("ok").is_some(), "{method}: {answer}");
    }
    let signed_in = world.answer("trackers.list", json!({})).await;
    for name in files(&world.secrets()) {
        std::fs::remove_file(world.secrets().join(name.0))?;
    }

    let list = world.answer("trackers.list", json!({})).await;
    for account in [&list["ok"]["trackers"][0], &list["ok"]["accounts"][0]] {
        assert_eq!(account["connected"], false);
        assert_eq!(account["detail"], Value::Null);
    }
    assert_eq!(list["ok"]["accounts"][0]["accountId"], ID);
    for bindings in ["bindings", "accountBindings"] {
        assert_eq!(
            list["ok"][bindings], signed_in["ok"][bindings],
            "{bindings}"
        );
    }

    // As the web app signs in: by the account the row shows.
    let again =
        json!({ "tracker": "linear", "accountId": ID, "token": recorded["keys"]["linear2"] });
    for input in [first, again] {
        let answer = world.answer("trackers.connect", input).await;
        assert_eq!(answer["ok"]["connected"], true, "{answer}");
    }
    let list = world.answer("trackers.list", json!({})).await;
    assert_eq!(written(list), written(signed_in));
    Ok(())
}

/// A tracker that repeats what it was sent in its refusals.
struct Echoing {
    /// Waited for before answering, when set.
    held: Option<Arc<Notify>>,
    asked: Arc<Notify>,
}

#[async_trait]
impl Http for Echoing {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        self.asked.notify_one();
        if let Some(held) = &self.held {
            held.notified().await;
        }
        let sent = request.authorization.expose();
        let reply = if request.url.contains("linear") {
            json!({ "body": { "errors": [{ "message": format!("who is {sent}?") }] } })
        } else {
            json!({ "status": 400, "body": { "errorMessages": [format!("bad {sent}")] } })
        };
        Ok(response(&reply))
    }
}

#[tokio::test]
async fn a_tracker_that_repeats_a_key_is_quoted_without_it() -> Result<()> {
    let http = Arc::new(Echoing {
        held: None,
        asked: Arc::default(),
    });
    let world = World::new(
        http,
        &[],
        Arc::new(ManualClock::at(0)),
        Arc::new(CountingUuids::default()),
    )
    .await?;
    let linear = json!({ "tracker": "linear", "token": "lin_api_echoed" });
    let refused = world.answer("trackers.connect", linear).await;
    let error = &refused["error"];
    assert_eq!(error["detail"], "who is [redacted]?");
    assert_eq!(
        error["cause"]["message"],
        "linear failed in viewer: who is [redacted]?"
    );
    let jira = json!({
        "tracker": "jira", "token": "jira-echoed",
        "fields": { "site": "acme", "email": "a@b.example" },
    });
    let refused = world.answer("trackers.connect", jira).await;
    // Jira is sent the key inside a `Basic` header, which is what it repeats.
    assert_eq!(refused["error"]["detail"], "bad Basic [redacted]");
    assert_eq!(files(&world.secrets()), Vec::new());
    Ok(())
}

/// A tracker that accepts any key, once allowed to answer.
struct Slow(Echoing);

#[async_trait]
impl Http for Slow {
    async fn send(&self, _: HttpRequest) -> Result<HttpResponse, Unreachable> {
        self.0.asked.notify_one();
        if let Some(held) = &self.0.held {
            held.notified().await;
        }
        let viewer = json!({
            "viewer": { "id": "u1", "name": "Ada", "displayName": "ada", "email": null, "avatarUrl": null },
            "organization": { "urlKey": "acme" },
            "teams": { "nodes": [] },
        });
        Ok(response(&json!({ "body": { "data": viewer } })))
    }
}

#[tokio::test]
async fn a_disconnect_while_a_key_is_checked_wins() -> Result<()> {
    let (held, asked) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let http = Arc::new(Slow(Echoing {
        held: Some(held.clone()),
        asked: asked.clone(),
    }));
    let world = World::new(
        http,
        &[],
        Arc::new(ManualClock::at(0)),
        Arc::new(CountingUuids::default()),
    )
    .await?;
    let connect = json!({ "tracker": "linear", "token": "lin_api_late" });
    let disconnect = async {
        asked.notified().await;
        let gone = json!({ "tracker": "linear", "token": null });
        let answer = world.answer("trackers.connect", gone).await;
        held.notify_one();
        answer
    };
    let (connected, disconnected) =
        tokio::join!(world.answer("trackers.connect", connect), disconnect);
    assert_eq!(disconnected["ok"]["connected"], false);
    assert_eq!(
        connected["error"]["detail"],
        "This account was disconnected while checking the credential."
    );
    assert_eq!(files(&world.secrets()), Vec::new());
    Ok(())
}

#[tokio::test]
async fn a_key_is_sent_without_the_newline_of_its_file() -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/", listener.local_addr()?);
    let echo = axum::routing::get(|headers: axum::http::HeaderMap| async move {
        let sent = headers.get("authorization");
        sent.and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    });
    let server =
        tokio::spawn(axum::serve(listener, axum::Router::new().route("/", echo)).into_future());
    let request = HttpRequest {
        method: "GET",
        url,
        authorization: Token::new("lin_api_by_hand\r\n"),
        body: None,
        timeout: Duration::from_secs(30),
        agent: None,
        follow: true,
    };
    let answer = Network::shared().send(request).await.unwrap();
    assert_eq!(answer.body, b"lin_api_by_hand");
    server.abort();
    Ok(())
}
