//! What upstream's `acp-mcp-bridge` and `acp-mcp-call` send and write
//! (`tests/fixtures/bridge.json`, `tests/oracle/regenerate.sh`), against a
//! local endpoint.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse as _, Response};
use serde_json::Value;
use talia_acp_bridge::{call, relay};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::watch;

const FIXTURE: &str = include_str!("../fixtures/bridge.json");
/// Where the recorded run had its endpoint.
const RECORDED: &str = "http://127.0.0.1:1/mcp";
const SENT: [&str; 8] = [
    "accept",
    "authorization",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "mcp-method",
    "mcp-name",
    "t3-tool-exposure",
];

#[derive(Debug, PartialEq, Eq)]
struct Asked {
    method: String,
    headers: BTreeMap<String, String>,
    body: String,
    aborted: bool,
}

fn recorded(requests: &Value) -> Vec<Asked> {
    let requests = requests.as_array().into_iter().flatten();
    requests
        .map(|request| Asked {
            method: text(&request["method"]),
            headers: request["headers"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| (name.clone(), text(value)))
                .collect(),
            body: text(&request["body"]),
            aborted: request["aborted"] == true,
        })
        .collect()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

#[derive(Clone)]
struct Endpoint {
    replies: Arc<Value>,
    asked: watch::Sender<Vec<Asked>>,
}

/// Marks a request that was never answered when its connection goes.
struct Hung(watch::Sender<Vec<Asked>>, usize);

impl Drop for Hung {
    fn drop(&mut self) {
        self.0.send_modify(|asked| asked[self.1].aborted = true);
    }
}

async fn answer(
    State(endpoint): State<Endpoint>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = String::from_utf8_lossy(&body).into_owned();
    let message = talia_json::parse(&body).unwrap_or_default();
    let sent = SENT.iter().filter_map(|name| {
        let value = headers.get(*name)?.to_str().ok()?;
        Some(((*name).to_owned(), value.to_owned()))
    });
    let mut at = 0;
    endpoint.asked.send_modify(|asked| {
        at = asked.len();
        asked.push(Asked {
            method: method.to_string(),
            headers: sent.collect(),
            body: body.clone(),
            aborted: false,
        });
    });
    let key = match method {
        Method::DELETE => "DELETE",
        _ => message["method"].as_str().unwrap_or("response"),
    };
    let reply = &endpoint.replies[key];
    if reply.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    if reply["hang"] == true {
        let _hung = Hung(endpoint.asked.clone(), at);
        std::future::pending::<()>().await;
    }
    let status = reply["status"].as_u64().map_or(200, |status| status as u16);
    let status = StatusCode::from_u16(status).unwrap();
    let id = talia_json::stringify(message.get("id").unwrap_or(&Value::Null));
    let body = text(&reply["body"]).replace("$ID", &id);
    let body = match status {
        StatusCode::ACCEPTED | StatusCode::NO_CONTENT => String::new(),
        _ => body,
    };
    let mut response = (status, body).into_response();
    let out = response.headers_mut();
    out.remove("content-type");
    for (name, value) in reply["headers"].as_object().into_iter().flatten() {
        let name: HeaderName = name.parse().unwrap();
        out.insert(name, HeaderValue::from_str(&text(value)).unwrap());
    }
    if let Some(kind) = reply["type"].as_str() {
        out.insert("content-type", HeaderValue::from_str(kind).unwrap());
    }
    response
}

/// An endpoint that answers as `replies` say, and what it was asked.
async fn serve(replies: &Value) -> (String, watch::Receiver<Vec<Asked>>) {
    let (asked, seen) = watch::channel(Vec::new());
    let endpoint = Endpoint {
        replies: Arc::new(replies.clone()),
        asked,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let router = Router::new().fallback(answer).with_state(endpoint);
    tokio::spawn(async move { axum::serve(listener, router).await });
    (url, seen)
}

/// Fails a test that would otherwise wait for ever.
async fn soon<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), what)
        .await
        .expect("nothing came")
}

async fn bridged(case: &Value) {
    let name = text(&case["name"]);
    let (url, mut asked) = serve(&case["replies"]).await;
    let exposure = case["exposure"].as_str();
    let options = relay::Options::new(&url, "Bearer bridge-test", exposure).unwrap();
    let (mut agent_in, input) = tokio::io::duplex(1 << 16);
    let (output, agent_out) = tokio::io::duplex(1 << 16);
    let running = tokio::spawn(relay::run(options, BufReader::new(input), output));
    let mut lines = BufReader::new(agent_out).lines();

    let mut expected = Vec::new();
    let mut said = Vec::new();
    let mut written = Vec::new();
    for step in list(&case["steps"]) {
        let line = format!("{}\n", text(&step["send"]));
        agent_in.write_all(line.as_bytes()).await.unwrap();
        expected.extend(recorded(&step["requests"]));
        let count = expected.len();
        let waited = soon(asked.wait_for(|asked| asked.len() >= count)).await;
        drop(waited.unwrap());
        for line in list(&step["output"]) {
            said.push(text(line).trim_end_matches('\n').to_owned());
            written.push(soon(lines.next_line()).await.unwrap().unwrap());
        }
    }
    drop(agent_in);
    soon(running).await.unwrap();
    while let Some(line) = soon(lines.next_line()).await.unwrap() {
        written.push(line);
    }
    assert_eq!(written, said, "{name}: written");
    let aborted = expected.iter().filter(|asked| asked.aborted).count();
    let waited =
        soon(asked.wait_for(|asked| asked.iter().filter(|asked| asked.aborted).count() >= aborted))
            .await;
    assert_eq!(&*waited.unwrap(), &expected, "{name}: asked");
}

#[tokio::test]
async fn the_bridge_relays_as_upstream_does() {
    let fixture: Value = talia_agent_names::recorded(FIXTURE).unwrap();
    let cases = list(&fixture["bridges"]);
    assert_eq!(cases.len(), 6);
    for case in cases {
        bridged(case).await;
    }
}

#[tokio::test]
async fn one_call_goes_as_upstream_does() {
    let fixture: Value = talia_agent_names::recorded(FIXTURE).unwrap();
    let cases = list(&fixture["calls"]);
    assert_eq!(cases.len(), 15);
    for case in cases {
        let name = text(&case["name"]);
        let (url, asked) = serve(&case["replies"]).await;
        let env = |key: &str| {
            let value = case["env"][key].as_str()?;
            Some(value.replace(RECORDED, &url))
        };
        let stdin: String = list(&case["stdin"]).iter().map(text).collect();
        let args = list(&case["args"]).iter().map(text).collect();
        let outcome = soon(call::run(
            env(talia_acp_bridge::ENDPOINT),
            env(talia_acp_bridge::AUTHORIZATION),
            args,
            stdin.as_bytes(),
        ))
        .await;
        let expected = call::Outcome {
            stdout: text(&case["stdout"]),
            stderr: text(&case["stderr"]),
            code: case["exit"].as_u64().unwrap() as u8,
        };
        assert_eq!(outcome, expected, "{name}");
        assert_eq!(&*asked.borrow(), &recorded(&case["requests"]), "{name}");
    }
}

#[test]
fn only_an_http_endpoint_is_reached() {
    for endpoint in ["", "https://127.0.0.1/mcp", "/mcp", "file:///mcp"] {
        assert!(
            relay::Options::new(endpoint, "Bearer x", None).is_err(),
            "{endpoint}"
        );
    }
    assert!(relay::Options::new("http://127.0.0.1:1/mcp", "Bearer\nx", None).is_err());
}

/// An open stream must not keep the process, and with it the bearer, once
/// nobody reads what it writes.
#[tokio::test]
async fn a_bridge_nobody_hears_ends_although_a_stream_is_open() {
    let pong = r#"{"jsonrpc":"2.0","id":$ID,"result":{}}"#;
    let replies = serde_json::json!({
        "subscriptions/listen": {"hang": true},
        "ping": {"type": "application/json", "body": pong},
    });
    let (url, mut asked) = serve(&replies).await;
    let options = relay::Options::new(&url, "Bearer bridge-test", None).unwrap();
    let (mut agent_in, input) = tokio::io::duplex(1 << 16);
    let (output, agent_out) = tokio::io::duplex(1 << 16);
    let running = tokio::spawn(relay::run(options, BufReader::new(input), output));
    let listen = br#"{"jsonrpc":"2.0","id":1,"method":"subscriptions/listen"}"#;
    agent_in.write_all(listen).await.unwrap();
    agent_in.write_all(b"\n").await.unwrap();
    drop(
        soon(asked.wait_for(|asked| asked.len() == 1))
            .await
            .unwrap(),
    );
    drop(agent_out);
    let ping = br#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
    agent_in.write_all(ping).await.unwrap();
    agent_in.write_all(b"\n").await.unwrap();
    // The input stays open: the broken output alone ends it.
    soon(running).await.unwrap();
    drop(
        soon(asked.wait_for(|asked| asked[0].aborted))
            .await
            .unwrap(),
    );
}
