//! Sends the requests of `tests/upstream/expected/questions.json` and compares
//! every answer with upstream's, byte for byte.

use std::path::Path;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_connect::{Link, Tunnel};
use talia_prims::DateTimeUtc;

use crate::support::{PORT, START, Server, settings};

const KEPT_HEADERS: [&str; 3] = ["content-type", "cache-control", "pragma"];

pub fn recorded() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/questions.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn unhex(text: &str) -> Vec<u8> {
    let pairs = text.as_bytes().chunks(2);
    pairs
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

pub fn link(recorded: &Value) -> Link {
    Link {
        service: text(&recorded["link"]["issuer"]).to_owned(),
        issuer: text(&recorded["link"]["issuer"]).to_owned(),
        user: text(&recorded["link"]["user"]).to_owned(),
        credential: "unused".to_owned(),
        service_key: text(&recorded["link"]["serviceKey"]).to_owned(),
        host: Some("prod-0123456789.connect.example".to_owned()),
        tunnel: Some(Tunnel {
            id: "tunnel-1".to_owned(),
            port: PORT,
            since: "then".to_owned(),
        }),
        wish: "then".to_owned(),
        revoked: false,
    }
}

pub async fn server(recorded: &Value) -> Server {
    Server::start(
        text(&recorded["environmentId"]),
        &unhex(text(&recorded["serverSeed"])),
        recorded["descriptor"].clone(),
    )
    .await
}

fn request(recorded: &Value) -> Request<Body> {
    let mut request = Request::post(text(&recorded["path"]));
    for (name, value) in recorded["headers"].as_object().unwrap() {
        request = request.header(name, text(value));
    }
    let body = text(&recorded["body"]).to_owned();
    request.body(Body::from(body)).unwrap()
}

#[tokio::test]
async fn the_account_service_gets_upstreams_answers() {
    let recorded = recorded();
    let server = server(&recorded).await;
    let mut now = START;
    for step in recorded["steps"].as_array().unwrap() {
        let note = text(&step["note"]);
        if step.get("link").is_some() {
            server.files.set_link(&link(&recorded)).unwrap();
            continue;
        }
        if let Some(approval) = step.get("approval") {
            *server.script.settings.lock().unwrap() = settings(approval == true);
            continue;
        }
        let at = step["at"].as_i64().unwrap();
        let ahead = Duration::from_millis((at - now).try_into().unwrap());
        server.clock.advance(ahead).await;
        now = at;

        let codes = step["codes"].as_array().unwrap();
        let script = &server.script;
        *script.codes.lock().unwrap() = codes
            .iter()
            .map(|code| {
                let expires_at = DateTimeUtc::parse(text(&code["expiresAt"])).unwrap();
                (text(&code["credential"]).to_owned(), expires_at)
            })
            .collect();
        script.devices.lock().unwrap().clear();
        // Upstream also makes ids for the names of partial files.
        let answered = step["answer"]["status"] == 200;
        let ids = step["uuids"].as_array().unwrap();
        *script.uuids.lock().unwrap() = ids
            .last()
            .filter(|_| answered)
            .map(|id| text(id).to_owned())
            .into_iter()
            .collect();

        let answer = server.send(request(&step["request"])).await;
        let expected = &step["answer"];
        assert_eq!(answer.status, expected["status"], "{note}: {}", answer.body);
        assert_eq!(answer.body, text(&expected["body"]), "{note}");
        let headers: serde_json::Map<String, Value> = KEPT_HEADERS
            .iter()
            .filter_map(|name| {
                let value = answer.headers.get(*name)?.to_str().unwrap();
                Some(((*name).to_owned(), value.into()))
            })
            .collect();
        assert_eq!(Value::Object(headers), expected["headers"], "{note}");
        let devices: Vec<(String, bool)> = codes
            .iter()
            .map(|code| {
                let ask = code["ask"].as_bool().unwrap();
                (text(&code["key"]).to_owned(), ask)
            })
            .collect();
        assert_eq!(*script.devices.lock().unwrap(), devices, "{note}");
        assert!(script.uuids.lock().unwrap().is_empty(), "{note}");
    }
}

/// The answer to the step with this note, on a server of its own.
pub async fn sent(server: &Server, recorded: &Value, note: &str) -> u16 {
    let steps = recorded["steps"].as_array().unwrap();
    let step = steps.iter().find(|step| step["note"] == note).unwrap();
    server.script.uuids.lock().unwrap().push_back("id".into());
    server.send(request(&step["request"])).await.status
}

#[tokio::test]
async fn a_note_stays_used_when_the_server_starts_again() {
    let recorded = recorded();
    let server = server(&recorded).await;
    server.files.set_link(&link(&recorded)).unwrap();
    // It was made at a later time of the recording.
    let steps = recorded["steps"].as_array().unwrap();
    let step = steps.iter().find(|step| step["note"] == "health: good");
    let ahead = step.unwrap()["at"].as_i64().unwrap() - START;
    let ahead = Duration::from_millis(ahead.try_into().unwrap());
    server.clock.advance(ahead).await;
    assert_eq!(sent(&server, &recorded, "health: good").await, 200);
    let server = server.restart().await;
    assert_eq!(sent(&server, &recorded, "health: good").await, 409);
}

#[tokio::test]
async fn a_link_that_cannot_be_read_lets_nobody_in() {
    let recorded = recorded();
    let server = server(&recorded).await;
    std::fs::write(server.secrets().join("connect-link.bin"), "{\"user\"").unwrap();
    assert_eq!(sent(&server, &recorded, "mint: good").await, 500);
    assert!(server.script.devices.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_long_question_is_not_read() {
    let recorded = recorded();
    let server = server(&recorded).await;
    let long = json!({ "proof": "a".repeat(70_000) }).to_string();
    let request = Request::post("/api/t3-connect/health").body(Body::from(long));
    assert_eq!(server.send(request.unwrap()).await.status, 413);
}
