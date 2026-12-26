//! Titles and short texts with OpenCode 2, against what upstream asked of the
//! same scripted server and made of its answers
//! (`tests/oracle/texts2.mjs`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_kernel::{TextGenerator as _, TextQuestion};
use talia_opencode::{Host, OpenCodeFactory};
use talia_prims::ManualClock;
use tokio::sync::mpsc;

const SESSION: &str = "ses_text";
const PASSWORD: &str = "parity-password";
/// The `Authorization` of `opencode:parity-password`.
const BASIC: &str = "Basic b3BlbmNvZGU6cGFyaXR5LXBhc3N3b3Jk";

#[derive(Default)]
struct Seen {
    requests: Vec<Value>,
    /// The open event stream. Dropped: the stream ends.
    events: Option<mpsc::UnboundedSender<Value>>,
    /// Where the running script hears of answered permission requests.
    replies: Option<mpsc::UnboundedSender<String>>,
}

#[derive(Clone)]
struct Fake {
    case: Arc<Value>,
    seen: Arc<Mutex<Seen>>,
    /// Each request's `METHOD path`, as it arrives.
    arrived: mpsc::UnboundedSender<String>,
}

impl Fake {
    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, event: Value) {
        if let Some(events) = &self.seen().events {
            let _ = events.send(event);
        }
    }

    /// What the server does once it has the prompt.
    async fn run(self, mut replied: mpsc::UnboundedReceiver<String>) {
        for step in self.case["script"].as_array().unwrap() {
            match step.as_str() {
                Some("replied") => while replied.recv().await.is_some_and(|it| it != "per_1") {},
                Some(_) => self.seen().events = None,
                None => self.send(step.clone()),
            }
        }
    }
}

fn json_answer(status: StatusCode, value: &Value) -> Response {
    let headers = [(header::CONTENT_TYPE, "application/json")];
    (status, headers, value.to_string()).into_response()
}

async fn serve(
    State(fake): State<Fake>,
    method: Method,
    uri: Uri,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    let password = headers.get(header::AUTHORIZATION);
    if password.is_none_or(|it| it != BASIC) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let path = uri.path().to_owned();
    if path == "/api/info" {
        return json_answer(StatusCode::OK, &json!({"version": "2.3.4", "pid": 1}));
    }
    let mut request = json!({"method": method.as_str(), "path": path});
    if !body.is_empty() {
        request["body"] = serde_json::from_slice(&body).unwrap();
    }
    // A heartbeat of the test's own is not something upstream was asked.
    if !path.contains("/permission/beat") {
        fake.seen().requests.push(request);
    }
    let arrived = format!("{method} {path}");
    let answer = respond(&fake, &method, &path);
    let _ = fake.arrived.send(arrived);
    answer
}

fn respond(fake: &Fake, method: &Method, path: &str) -> Response {
    let none = || StatusCode::NO_CONTENT.into_response();
    let refused = |status: &Value| {
        let status = StatusCode::from_u16(u16::try_from(status.as_u64().unwrap()).unwrap());
        json_answer(status.unwrap(), &json!({"_tag": "InvalidRequestError"}))
    };
    let session = format!("/api/session/{SESSION}");
    if path == "/api/event" {
        let (send, receive) = mpsc::unbounded_channel::<Value>();
        fake.seen().events = Some(send);
        let stream = futures_util::stream::unfold(receive, |mut receive| async {
            let event = receive.recv().await?;
            Some((format!("data: {event}\n\n"), receive))
        });
        let stream = stream.map(Ok::<_, std::convert::Infallible>);
        let headers = [(header::CONTENT_TYPE, "text/event-stream")];
        (headers, Body::from_stream(stream)).into_response()
    } else if path == "/api/session" {
        match &fake.case["create"] {
            Value::Null => json_answer(StatusCode::OK, &json!({"data": {"id": SESSION}})),
            status => refused(status),
        }
    } else if path == format!("{session}/prompt") {
        if !fake.case["prompt"].is_null() {
            return refused(&fake.case["prompt"]);
        }
        let (send, receive) = mpsc::unbounded_channel();
        fake.seen().replies = Some(send);
        tokio::spawn(fake.clone().run(receive));
        json_answer(StatusCode::OK, &json!({"data": {"id": "msg_inbox"}}))
    } else if let Some(rest) = path.strip_prefix(&format!("{session}/permission/")) {
        let id = rest.trim_end_matches("/reply").to_owned();
        if let Some(replies) = &fake.seen().replies {
            let _ = replies.send(id);
        }
        none()
    } else if path == format!("{session}/interrupt") {
        json_answer(StatusCode::OK, &json!({"interrupted": true}))
    } else if *method == Method::DELETE && path == session {
        none()
    } else {
        json_answer(StatusCode::NOT_FOUND, &json!({"_tag": "NotFoundError"}))
    }
}

struct Asked {
    outcome: Option<Result<Value, String>>,
    requests: Vec<Value>,
}

/// The schema talia asks with, as far as the driver reads it.
fn schema(operation: &str) -> &'static str {
    match operation {
        "generateThreadTitle" => r#"{"title":{},"needsRefinement":{}}"#,
        "generateBranchName" => r#"{"branch":{}}"#,
        "generateCommitMessage" => r#"{"subject":{},"body":{}}"#,
        _ => r#"{"title":{},"body":{}}"#,
    }
}

async fn arrival(arrived: &mut mpsc::UnboundedReceiver<String>, suffix: &str) {
    loop {
        let request = arrived.recv().await.expect("the server is up");
        if request.ends_with(suffix) {
            return;
        }
    }
}

async fn ask(case: &Value) -> Asked {
    ask_with(case, true).await
}

async fn ask_with(case: &Value, as_usual: bool) -> Asked {
    let (arrived, mut arrivals) = mpsc::unbounded_channel();
    let fake = Fake {
        case: Arc::new(case.clone()),
        seen: Arc::default(),
        arrived,
    };
    let routes = Router::new().fallback(serve).with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });

    let home = tempfile::tempdir().unwrap();
    let clock = ManualClock::at(0);
    let mut env = talia_kernel::testing::env();
    env.clock = Arc::new(clock.clone());
    let factory = Arc::new(OpenCodeFactory::new(Host {
        env,
        process_env: Default::default(),
        home: home.path().to_owned(),
        cwd: home.path().to_owned(),
        state_dir: home.path().to_owned(),
        attachments_dir: home.path().to_owned(),
        mcp: Default::default(),
        continuations: Default::default(),
        background_compaction: Arc::new(|| false),
        scopes: Default::default(),
        snapshots: talia_app::Want::absent(),
    }));
    let question = TextQuestion {
        instance: json!({"driver": "opencode", "config": {"serverUrl": url, "serverPassword": PASSWORD}}),
        selection: talia_contracts::stored::as_written(|| {
            serde_json::from_value(case["selection"].clone())
        })
        .unwrap(),
        project: None,
        cwd: case["cwd"].as_str().unwrap().to_owned(),
        prompt: "Write it.".to_owned(),
        attachments: case["attachments"].as_array().unwrap().clone(),
        schema: schema(case["operation"].as_str().unwrap()),
        for_title: false,
    };
    let asking = tokio::spawn(async move {
        match as_usual {
            true => factory.ask(&question).await,
            false => factory.ask_without_tools(&question).await,
        }
    });

    let outcome = match case["control"].as_str() {
        None => Some(asking.await.unwrap()),
        Some(control) => {
            arrival(&mut arrivals, "/prompt").await;
            if control == "giveUp" {
                asking.abort();
                arrival(&mut arrivals, &format!("DELETE /api/session/{SESSION}")).await;
                None
            } else {
                let steps: &[u64] = if control == "timeout" {
                    &[30, 30, 30, 30, 30, 29, 2]
                } else {
                    &[44, 2]
                };
                for (beat, step) in steps.iter().enumerate() {
                    // Once the beat is answered, the stream was heard just now.
                    if control == "timeout" {
                        fake.send(json!({"type": "permission.asked", "data": {
                            "sessionID": SESSION, "id": format!("beat_{beat}"),
                        }}));
                        arrival(&mut arrivals, &format!("beat_{beat}/reply")).await;
                    }
                    clock.advance(Duration::from_secs(*step)).await;
                }
                Some(asking.await.unwrap())
            }
        }
    };
    server.abort();
    let requests = std::mem::take(&mut fake.seen().requests);
    Asked { outcome, requests }
}

/// Without the members upstream's client writes as `null`.
fn set(mut request: Value) -> Value {
    if let Some(body) = request.get_mut("body").and_then(Value::as_object_mut) {
        body.retain(|_, value| !value.is_null());
        // The prompt is the test's own.
        body.remove("text");
    }
    request
}

#[tokio::test]
async fn asks_and_answers_as_upstream() {
    let text = include_str!("../fixtures/texts2.json");
    let fixture: Value = serde_json::from_str(text).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let asked = ask(case).await;
        let expected = case["requests"].as_array().unwrap();
        let expected: Vec<Value> = expected.iter().cloned().map(set).collect();
        let found: Vec<Value> = asked.requests.into_iter().map(set).collect();
        assert_eq!(found, expected, "{name}");
        let outcome = &case["outcome"];
        match asked.outcome {
            None => assert_eq!(outcome["givenUp"], true, "{name}"),
            Some(Err(error)) => {
                assert_eq!(Some(error.as_str()), outcome["error"].as_str(), "{name}")
            }
            // Upstream's answer has been through the reading of its texts,
            // which drops what is empty.
            Some(Ok(value)) => {
                let upstream = outcome["ok"].as_object();
                let upstream = upstream.unwrap_or_else(|| panic!("{name}: {outcome}"));
                for (key, expected) in upstream {
                    assert_eq!(&value[key], expected, "{name}: {key}");
                }
            }
        }
    }
}

/// Without tools nothing may even be asked for: a tool that is denied for
/// everything is not offered.
#[tokio::test]
async fn a_question_without_tools_denies_them_all() {
    let text = include_str!("../fixtures/texts2.json");
    let fixture: Value = serde_json::from_str(text).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    let case = cases.iter().find(|case| case["outcome"]["ok"].is_object());
    let asked = ask_with(case.unwrap(), false).await;
    assert!(asked.outcome.unwrap().is_ok());
    let created = asked
        .requests
        .iter()
        .find(|it| !it["body"]["permissions"].is_null());
    assert_eq!(
        created.unwrap()["body"]["permissions"],
        json!([{ "action": "*", "resource": "*", "effect": "deny" }])
    );
}
