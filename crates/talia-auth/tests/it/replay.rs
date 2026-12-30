//! Sends the requests of `tests/upstream/expected/` and compares every answer,
//! every event of the access stream and the rows at the end with upstream's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{HeaderValue, Request};
use rusqlite::types::{Value as Sql, ValueRef};
use serde_json::{Map, Value, json};
use talia_app::{RpcRequest, RpcSink, SinkClosed};
use talia_auth::{ConnectDevice, Connection};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::support::{START, Server};

const KEPT_HEADERS: [&str; 5] = [
    "content-type",
    "set-cookie",
    "cache-control",
    "pragma",
    "www-authenticate",
];
const TABLES: [(&str, &str); 3] = [
    ("auth_sessions", "session_id"),
    ("auth_pairing_links", "id"),
    ("auth_connect_devices", "proof_key_thumbprint"),
];

pub struct Chan(pub UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Chan {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

/// The names in `names`, each with the other server's in its place.
fn renamed(text: &str, from: &str, to: &str) -> String {
    text.replace(from, to)
}

fn strings(step: &Value, key: &str) -> Vec<String> {
    let list = step[key].as_array().unwrap();
    list.iter()
        .map(|text| text.as_str().unwrap().to_owned())
        .collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn request(step: &Value, theirs: &str, ours: &str) -> Request<Body> {
    let request = &step["request"];
    let mut built = Request::builder()
        .method(request["method"].as_str().unwrap())
        .uri(renamed(request["path"].as_str().unwrap(), theirs, ours));
    for (name, value) in request["headers"].as_object().unwrap() {
        let value = renamed(value.as_str().unwrap(), theirs, ours);
        built = built.header(name, HeaderValue::from_bytes(value.as_bytes()).unwrap());
    }
    let body = request["body"].as_str().unwrap_or_default().to_owned();
    built.body(Body::from(body)).unwrap()
}

fn without_trace_id(body: &str) -> String {
    let mark = "\"traceId\":\"";
    let Some(at) = body.find(mark) else {
        return body.to_owned();
    };
    let start = at + mark.len();
    let end = start + body[start..].find('"').unwrap();
    assert_eq!(end - start, 32, "{body}");
    format!("{}<trace>{}", &body[..start], &body[end..])
}

async fn rows(server: &Server) -> Value {
    let read = server.store.read(|conn| -> Result<_, talia_store::Error> {
        let mut tables = Map::new();
        for (table, key) in TABLES {
            let mut query = conn.prepare(&format!("SELECT * FROM {table} ORDER BY {key}"))?;
            let names: Vec<String> = query.column_names().map(str::to_owned).collect();
            let rows = query.query_map([], |row| {
                let mut object = Map::new();
                for (index, name) in names.iter().enumerate() {
                    let value = match row.get_ref(index)? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(number) => number.into(),
                        ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
                        other => unreachable!("{other:?}"),
                    };
                    object.insert(name.clone(), value);
                }
                Ok(Value::Object(object))
            })?;
            let rows = rows.collect::<Result<Vec<_>, _>>()?;
            tables.insert(table.to_owned(), rows.into());
        }
        Ok(Value::Object(tables))
    });
    read.await.unwrap()
}

/// Puts the rows upstream had at this point in the place of ours.
async fn copy_rows(server: &Server, rows: &Value) {
    let rows = rows.clone();
    let write = server
        .store
        .write(move |tx| -> Result<_, talia_store::Error> {
            for (table, _) in TABLES {
                tx.execute(&format!("DELETE FROM {table}"), [])?;
                for row in rows[table].as_array().unwrap() {
                    let row = row.as_object().unwrap();
                    let names: Vec<&str> = row.keys().map(String::as_str).collect();
                    let marks = vec!["?"; names.len()].join(",");
                    let values = row.values().map(|value| match value {
                        Value::Null => Sql::Null,
                        Value::String(text) => Sql::Text(text.clone()),
                        other => Sql::Integer(other.as_i64().unwrap()),
                    });
                    tx.execute(
                        &format!("INSERT INTO {table} ({}) VALUES ({marks})", names.join(",")),
                        rusqlite::params_from_iter(values),
                    )?;
                }
            }
            Ok(())
        });
    write.await.unwrap();
}

pub async fn next_events(events: &mut UnboundedReceiver<Value>, count: usize) -> Vec<Value> {
    let mut got = Vec::new();
    while got.len() < count {
        // Only a failing test waits this long.
        match tokio::time::timeout(Duration::from_secs(10), events.recv()).await {
            Ok(Some(event)) => got.push(event),
            _ => break,
        }
    }
    got
}

async fn replay(name: &str) {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/upstream/expected")
        .join(format!("{name}.json"));
    let case: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let mut server = Server::start(case["host"].as_str()).await;
    let theirs = case["cookieName"].as_str().unwrap();
    // The name holds a hash of the state directory on a loopback server.
    let ask = Request::get("/api/auth/session").body(Body::empty());
    let about: Value = serde_json::from_str(&server.send(ask.unwrap()).await.body).unwrap();
    let ours = about["auth"]["sessionCookieName"].as_str().unwrap();
    if case["host"].is_null() {
        assert_eq!(ours.len(), theirs.len());
        assert!(ours.starts_with("t3_session_3773_"));
    } else {
        assert_eq!(ours, theirs);
    }

    let mut now = START;
    let mut open: Vec<(String, Connection)> = Vec::new();
    let mut watchers: Vec<UnboundedReceiver<Value>> = Vec::new();
    let mut problems = Vec::new();
    for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let kind = step["kind"].as_str().unwrap();
        let at = format!("{name} step {index} ({kind}, {})", step["note"]);
        if step.get("at").is_some() {
            assert_eq!(step["at"], now, "{at}");
            *server.script.uuids.lock().unwrap() = strings(step, "uuids").into();
            let bytes = strings(step, "bytes");
            *server.script.codes.lock().unwrap() = bytes.iter().map(|hex| unhex(hex)).collect();
        }
        match kind {
            "advance" => {
                let ms = step["ms"].as_u64().unwrap();
                now += i64::try_from(ms).unwrap();
                server.clock.advance(Duration::from_millis(ms)).await;
            }
            "startup" => {
                let origin = step["origin"].as_str().unwrap();
                let url = server.pairing.pairing_url(origin).await.unwrap();
                assert_eq!(url, step["url"], "{at}");
            }
            "http" => {
                let answer = server.send(request(step, theirs, ours)).await;
                let mut headers = BTreeMap::new();
                for name in KEPT_HEADERS {
                    let values: Vec<String> = answer
                        .headers
                        .get_all(name)
                        .iter()
                        .map(|value| renamed(value.to_str().unwrap(), ours, theirs))
                        .collect();
                    match values.as_slice() {
                        [] => {}
                        [one] if name != "set-cookie" => {
                            headers.insert(name, json!(one));
                        }
                        all => {
                            headers.insert(name, json!(all));
                        }
                    }
                }
                let body = renamed(&without_trace_id(&answer.body), ours, theirs);
                let got = json!({ "status": answer.status, "headers": headers, "body": body });
                if got != step["response"] {
                    problems.push(format!(
                        "{at}\n   asked {}\nupstream {}\n   talia {got}",
                        step["request"], step["response"]
                    ));
                }
            }
            "connect-code" => {
                let device = ConnectDevice {
                    key: step["key"].as_str().unwrap(),
                    label: "T3 Connect",
                    ask: step["ask"].as_bool().unwrap(),
                    link: "a link",
                };
                let made = server.connect.connect_code(device).await.unwrap();
                assert_eq!(made.credential, step["credential"], "{at}");
                assert_eq!(json!(made.expires_at), step["expiresAt"], "{at}");
            }
            "rows" => copy_rows(&server, &step["rows"]).await,
            "restart" => server = server.restart().await,
            "connected" => {
                let id = step["sessionId"].as_str().unwrap();
                let connection = server.sessions.connected(&Server::session(id)).await;
                server.settled().await;
                open.push((id.to_owned(), connection));
            }
            "disconnected" => {
                let id = step["sessionId"].as_str().unwrap();
                let one = open.iter().position(|(open, _)| open == id).unwrap();
                drop(open.remove(one));
            }
            "subscribe" => {
                let (sender, receiver) = unbounded_channel();
                let mut request = RpcRequest::local("subscribeAuthAccess", json!({}));
                request.session = Arc::new(Server::session(step["sessionId"].as_str().unwrap()));
                let rpc = server.app.rpc.clone();
                tokio::spawn(async move { rpc.stream(request, &mut Chan(sender)).await });
                watchers.push(receiver);
            }
            // Compared below.
            "events" => {}
            other => unreachable!("{other}"),
        }
        server.settled().await;
        if let Some(expected) = step.get("events") {
            let expected = expected.as_array().unwrap();
            let watcher = usize::try_from(step["watcher"].as_u64().unwrap()).unwrap();
            let events = &mut watchers[watcher];
            let mut got = next_events(events, expected.len()).await;
            while let Ok(more) = events.try_recv() {
                got.push(more);
            }
            // As text, because the order of the keys counts too.
            let (got, expected) = (json!(got).to_string(), json!(expected).to_string());
            if got != expected {
                problems.push(format!("{at}\nupstream {expected}\n   talia {got}"));
            }
        }
        if step.get("at").is_some() {
            let left = server.script.uuids.lock().unwrap().len();
            assert_eq!(left, 0, "{at}: upstream made more ids");
        }
    }
    let (got, expected) = (rows(&server).await, &case["rows"]);
    for (table, key) in TABLES {
        let (got, expected) = (&got[table], &expected[table]);
        if got != expected {
            problems.push(format!(
                "{name} {table} by {key}\nupstream {expected}\n   talia {got}"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));
}

macro_rules! cases {
    ($($test:ident: $file:literal,)*) => {
        $(#[tokio::test]
        async fn $test() {
            replay($file).await;
        })*

        #[test]
        fn every_recording_is_replayed() {
            let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/upstream/expected");
            let mut recorded: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .filter(|file| !["scopes.json", "functions.json"].contains(&file.as_str()))
                .collect();
            recorded.sort();
            assert_eq!(recorded, [$(concat!($file, ".json")),*]);
        }
    };
}

cases! {
    access_stream: "access-stream",
    bearer_tokens: "bearer-tokens",
    browser_session_replaced: "browser-session-replaced",
    client_metadata: "client-metadata",
    connect_devices: "connect-devices",
    dpop_bound_codes: "dpop-bound-codes",
    dpop_exchange: "dpop-exchange",
    dpop_renewal: "dpop-renewal",
    dpop_requests: "dpop-requests",
    dpop_restart: "dpop-restart",
    dpop_tickets: "dpop-tickets",
    malformed_requests: "malformed-requests",
    mcp_clients: "mcp-clients",
    missing_scope: "missing-scope",
    origins: "origins",
    pairing_codes: "pairing-codes",
    pairing_token_requests: "pairing-token-requests",
    refused_credentials: "refused-credentials",
    remote_reachable: "remote-reachable",
    revoke_clients: "revoke-clients",
    rows_of_upstream: "rows-of-upstream",
    startup_address: "startup-address",
    tickets_of_ended_sessions: "tickets-of-ended-sessions",
    tickets: "tickets",
    web_app_remote: "web-app-remote",
    web_app: "web-app",
}
