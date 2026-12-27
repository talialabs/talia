//! The same requests to upstream's endpoint and to this one.
//! `tests/upstream/record.sh` recorded upstream's answers.

use std::collections::HashMap;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_kernel::McpLease;

use crate::support::{Answer, World, fixture, told};

const SESSION: &str = "<mcp-session-id>";

/// Sends recorded requests and keeps track of the MCP session they name.
struct Replay {
    world: World,
    tokens: HashMap<String, String>,
    _leases: Vec<McpLease>,
    session: Option<String>,
}

impl Replay {
    async fn new() -> Self {
        let world = World::new();
        let (mut tokens, mut leases) = (HashMap::new(), Vec::new());
        for name in [
            "thread-claude",
            "thread-claude-browser-device",
            "thread-codex",
            "thread-claude-subagent",
        ] {
            let (session, lease) = world.sign_in(name).await;
            let recorded = format!("Bearer token{}", name.replace('-', ""));
            tokens.insert(recorded, session.authorization.reveal().to_owned());
            leases.push(lease);
        }
        Self {
            world,
            tokens,
            _leases: leases,
            session: None,
        }
    }

    async fn initialize(&mut self, authorization: &str) {
        let body = json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "talia", "version": "1" },
            },
        });
        let request = Request::post("/mcp")
            .header("authorization", authorization)
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = self.world.send(request).await;
        self.note_session(&answer);
        assert!(self.session.is_some());
    }

    fn note_session(&mut self, answer: &Answer) {
        if let Some(session) = answer.headers.get("mcp-session-id") {
            self.session = Some(session.to_str().unwrap().to_owned());
        }
    }

    async fn send(&mut self, recorded: &Value) -> Answer {
        let headers = recorded["headers"].as_object().unwrap();
        let authorization = headers.get("authorization").and_then(Value::as_str);
        let authorization =
            authorization.map(|it| self.tokens.get(it).cloned().unwrap_or(it.into()));
        if headers.get("mcp-session-id") == Some(&json!(SESSION)) && self.session.is_none() {
            self.initialize(authorization.as_deref().unwrap()).await;
        }
        let mut request = Request::builder()
            .method(recorded["method"].as_str().unwrap())
            .uri(recorded["path"].as_str().unwrap())
            .header("host", "127.0.0.1:<port>");
        for (name, value) in headers {
            let value = match (name.as_str(), value.as_str().unwrap()) {
                ("authorization", _) => authorization.clone().unwrap(),
                (_, SESSION) => self.session.clone().unwrap(),
                (_, value) => value.to_owned(),
            };
            request = request.header(name, value);
        }
        let body = match &recorded["body"] {
            Value::Null => Body::empty(),
            body => {
                let content_type = recorded["contentType"].as_str();
                request =
                    request.header("content-type", content_type.unwrap_or("application/json"));
                match body {
                    Value::String(text) => Body::from(text.clone()),
                    body => Body::from(talia_json::stringify(body)),
                }
            }
        };
        let answer = self.world.send(request.body(body).unwrap()).await;
        self.note_session(&answer);
        answer
    }
}

/// The recordings hold only the names of listed tools; what is listed is
/// compared in `listings.rs`.
fn cut(mut message: Value) -> Value {
    if let Some(tools) = message.pointer_mut("/result/tools") {
        for tool in tools.as_array_mut().unwrap() {
            if tool["name"].is_string() {
                *tool = tool["name"].clone();
            }
        }
    }
    message
}

fn headers(answer: &Answer) -> Value {
    let mut headers: Vec<(String, Value)> = (answer.headers.iter())
        // Not recorded.
        .filter(|(name, _)| *name != "content-length")
        .map(|(name, value)| match name.as_str() {
            "mcp-session-id" => (name.to_string(), json!(SESSION)),
            name => (name.to_owned(), json!(value.to_str().unwrap())),
        })
        .collect();
    headers.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Object(headers.into_iter().collect())
}

fn sorted(headers: &Value) -> Value {
    let headers = headers.as_object().unwrap();
    let mut headers: Vec<_> = headers.clone().into_iter().collect();
    headers.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Object(headers.into_iter().collect())
}

/// The messages of an event stream; an open one is read up to `count`.
async fn events(answer: Answer, count: Option<usize>) -> Vec<Value> {
    let text = match count {
        None => answer.text().await,
        Some(count) => {
            let mut text = String::new();
            let mut stream = answer.body.into_data_stream().take(count);
            while let Some(chunk) = stream.next().await {
                text.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
            }
            text
        }
    };
    let events = text.split_terminator("\n\n");
    let data = events.map(|event| event.strip_prefix("data: ").expect("a data line"));
    data.map(|data| serde_json::from_str(data).unwrap())
        .collect()
}

async fn replay(name: &str) {
    let mut replay = Replay::new().await;
    let recorded = fixture(&format!("wire/{name}.json"));
    for exchange in recorded["exchanges"].as_array().unwrap() {
        let label = exchange["label"].as_str().unwrap();
        let at = format!("{name}: {label}");
        let answer = replay.send(&exchange["request"]).await;
        let caller = exchange["request"]["headers"]["authorization"].as_str();
        // One that is not let in may be an agent whose thread has ended.
        let agent = caller.is_none_or(|it| replay.tokens.contains_key(it));
        let expected = match agent || exchange["response"]["status"] == 401 {
            true => &told(&exchange["response"]),
            false => &exchange["response"],
        };
        assert_eq!(json!(answer.status.as_u16()), expected["status"], "{at}");
        assert_eq!(headers(&answer), sorted(&expected["headers"]), "{at}");
        match expected["bodyKind"].as_str().unwrap() {
            "empty" => assert_eq!(answer.text().await, "", "{at}"),
            "json" => {
                let text = answer.text().await;
                let body: Value = serde_json::from_str(&text).expect(&at);
                // As text, so that the order of the keys counts.
                let expected = talia_json::stringify(&expected["body"]);
                assert_eq!(talia_json::stringify(&cut(body.clone())), expected, "{at}");
                assert_eq!(talia_json::stringify(&body), text, "{at}");
            }
            "sse" => {
                let expected_events = expected["body"].as_array().unwrap();
                let open = expected["open"] == true;
                let events = events(answer, open.then_some(expected_events.len())).await;
                let expected: Vec<Value> =
                    (expected_events.iter().map(|it| it["data"].clone())).collect();
                assert_eq!(
                    talia_json::stringify(&json!(events)),
                    talia_json::stringify(&json!(expected)),
                    "{at}"
                );
            }
            other => panic!("{at}: {other}"),
        }
    }
}

#[tokio::test]
async fn a_session() {
    replay("session-2025-06-18").await;
}

#[tokio::test]
async fn errors_in_a_session() {
    replay("errors-2025-06-18").await;
}

#[tokio::test]
async fn corners_of_a_session() {
    replay("corners-2025-06-18").await;
}

#[tokio::test]
async fn who_may_not_call() {
    replay("sign-in").await;
}

#[tokio::test]
async fn stateless_requests() {
    replay("stateless-2026-07-28").await;
}

#[tokio::test]
async fn corners_of_stateless_requests() {
    replay("corners-2026-07-28").await;
}

#[tokio::test]
async fn subscriptions() {
    replay("subscriptions-2026-07-28").await;
}

#[tokio::test]
async fn failures_of_tools() {
    replay("tool-failures").await;
}

#[tokio::test]
async fn an_open_stream_shows_life_and_ends_with_the_server() {
    let mut replay = Replay::new().await;
    let recorded = fixture("wire/subscriptions-2026-07-28.json");
    let answer = replay.send(&recorded["exchanges"][0]["request"]).await;
    let mut stream = answer.body.into_data_stream();
    stream.next().await.unwrap().unwrap();
    let reading = tokio::spawn(async move {
        let chunk = stream.next().await.unwrap().unwrap();
        (chunk, stream)
    });
    while replay.world.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    replay.world.clock.advance(Duration::from_secs(15)).await;
    let (chunk, mut stream) = reading.await.unwrap();
    assert_eq!(chunk, ": keepalive\n\n");
    replay.world.stop().await;
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn tools_loaded_as_they_are_needed() {
    replay("deferred-tools").await;
}
