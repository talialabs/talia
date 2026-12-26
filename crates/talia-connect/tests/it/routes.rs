//! Sends what an app sends to switch the link on and off, and compares every
//! answer, and what the account service hears, with upstream's
//! (`tests/upstream/expected/routes.json`).

use std::path::Path;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_connect::Endpoint;
use talia_tunnel::{Program, State};

use crate::linking::{given, opened, text};
use crate::service::{Got, Linked};
use crate::support::{Answer, SCOPES, Server};

const KEPT_HEADERS: [&str; 3] = ["content-type", "cache-control", "pragma"];
const UNNAMED: &str = "config: an id that is null";

fn recorded() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/routes.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn request(recorded: &Value, body: String) -> Request<Body> {
    let mut request = Request::builder()
        .method(text(&recorded["method"]))
        .uri(text(&recorded["path"]));
    for (name, value) in recorded["headers"].as_object().unwrap() {
        request = request.header(name, text(value));
    }
    if let Some(scopes) = recorded["scopes"].as_array() {
        let scopes: Vec<&str> = scopes.iter().map(text).collect();
        request = request.header(SCOPES, scopes.join(","));
    }
    request.body(Body::from(body)).unwrap()
}

/// `text` with "…" for the value of `name`.
fn without(name: &str, text: &str) -> String {
    let start = format!("\"{name}\":\"");
    let Some((before, after)) = text.split_once(&start) else {
        return text.to_owned();
    };
    let (_, after) = after.split_once('"').unwrap();
    format!("{before}{start}…\"{after}")
}

/// Head and claims of a note, whose id is any.
fn said(note: &str) -> [String; 2] {
    let [head, claims] = opened(note);
    [head, without("jti", &claims)]
}

fn compare(answer: &Answer, expected: &Value, address: &str, there: &str, note: &str) {
    assert_eq!(answer.status, expected["status"], "{note}: {answer:?}");
    if answer.status == 401 {
        // It is talia-auth's own answer.
        return;
    }
    for name in KEPT_HEADERS {
        let ours = answer.headers.get(name).map(|it| it.to_str().unwrap());
        assert_eq!(ours, expected["headers"][name].as_str(), "{note}: {name}");
    }
    let theirs = text(&expected["body"]).replace(there, address);
    if note.starts_with("proof: ") && answer.status == 200 {
        let note_of = |body: &str| said(&serde_json::from_str::<String>(body).unwrap());
        let [head, claims] = note_of(&answer.body);
        let [their_head, their_claims] = note_of(&theirs);
        assert_eq!(head, their_head, "{note}");
        assert_eq!(claims, their_claims.replace(there, address), "{note}");
    } else if theirs.contains("T3 Connect relay returned") {
        // Who made the service is another matter here.
        let tag = |body: &str| serde_json::from_str::<Value>(body).unwrap()["_tag"].clone();
        assert_eq!(tag(&answer.body), tag(&theirs), "{note}");
        assert!(answer.body.contains("Talia Connect"), "{}", answer.body);
    } else {
        assert_eq!(without("traceId", &answer.body), theirs, "{note}");
    }
}

fn heard(got: &[Got], sent: &[Value], address: &str, there: &str, note: &str) {
    assert_eq!(got.len(), sent.len(), "{note}: {got:?}");
    for (got, sent) in got.iter().zip(sent) {
        assert_eq!(got.method, text(&sent["method"]), "{note}");
        assert_eq!(got.path, text(&sent["path"]), "{note}");
        assert_eq!(got.authorization.as_deref(), sent["authorization"].as_str());
        assert_eq!(got.content_type.as_deref(), sent["contentType"].as_str());
        let (mut ours, mut theirs) = (got.body.clone(), sent["body"].clone());
        let proofs = [&mut ours, &mut theirs].map(|body| {
            let proof = body.as_object_mut().unwrap().remove("proof")?;
            Some(said(text(&proof)).map(|part| part.replace(there, address)))
        });
        assert_eq!(proofs[0], proofs[1], "{note}");
        assert_eq!(ours, theirs, "{note}");
    }
}

fn program(pid: u32, connections: u32) -> Program {
    Program {
        pid,
        connections,
        connected: connections > 0,
        protocol: (connections > 0).then_some("quic"),
    }
}

#[tokio::test]
async fn an_app_gets_upstreams_answers() {
    let recorded = recorded();
    let (id, there) = (text(&recorded["environmentId"]), text(&recorded["service"]));
    let descriptor = &recorded["descriptor"];
    let pid = u32::try_from(recorded["pid"].as_u64().unwrap()).unwrap();
    let mut server = Linked::new(id, &[3; 32], descriptor.clone()).await;
    let runs = |server: &Linked, runs| *server.program.lock().unwrap() = Some(runs);
    runs(&server, program(pid, 0));
    server.start().await;
    // This one is as it is at home: no service is on this machine.
    let strict = Server::start(id, &[3; 32], descriptor.clone()).await;
    let address = server.service.address.clone();

    for step in recorded["steps"].as_array().unwrap() {
        let note = text(&step["note"]);
        server.has_ids();
        match step["act"].as_str() {
            Some("tunnel") if step["connector"].is_null() => {
                runs(&server, program(pid, 0));
                continue;
            }
            Some("tunnel") => {
                // Another process: what was found of the one before is not told.
                let connections = step["connector"]["readyConnections"].as_u64().unwrap();
                runs(&server, program(pid + 1, connections.try_into().unwrap()));
                server.tunnel_is(State::Connected).await;
                let open = Endpoint::Status {
                    status: 200,
                    cloudflare: None,
                };
                *server.script.endpoint.lock().unwrap() = open;
                let looks = Request::post("/api/connect/reachability");
                let looks = looks.header(SCOPES, "relay:read").body(Body::empty());
                let found = server.send(looks.unwrap()).await;
                let found: Value = serde_json::from_str(&found.body).unwrap();
                assert_eq!(found, step["latest"]);
                continue;
            }
            Some(_) => {
                server.stop().await;
                let mut link = server.files.link().unwrap().unwrap();
                link.revoked = true;
                server.files.set_link(&link).unwrap();
                server.start().await;
                continue;
            }
            None => {}
        }
        let body = step["request"]["body"].as_str().unwrap_or_default();
        if step["strict"] == true {
            let answer = strict.send(request(&step["request"], body.to_owned()));
            compare(&answer.await, &step["answer"], there, there, note);
            continue;
        }
        let mut answers = step["service"].as_array().unwrap().clone();
        let (mut sent, mut expected) = (
            step["sent"].as_array().unwrap().clone(),
            step["answer"].clone(),
        );
        if note == UNNAMED {
            // Here the service is asked for the tunnel, and says its name.
            let steps = recorded["steps"].as_array().unwrap();
            let named = |step: &&Value| step["note"] == "config: an issuer that is null";
            let named = steps.iter().find(named).unwrap();
            answers = named["service"].as_array().unwrap().clone();
            sent = named["sent"].as_array().unwrap().clone();
            expected = named["answer"].clone();
            let body = text(&expected["body"]).replace(",\"tunnelName\":\"recorded\"", "");
            expected["body"] = json!(body);
        }
        let is_register = |sent: &Value| text(&sent["path"]).ends_with("/tunnel/recovery");
        let asks_for_it = sent.iter().any(is_register);
        if asks_for_it {
            answers.insert(0, given("tunnel-1"));
        } else if sent.is_empty() {
            answers.clear();
        }
        server.service.got();
        server.service.answers(answers);
        let body = body.replace(there, &address);
        let answer = server.send(request(&step["request"], body)).await;
        compare(&answer, &expected, &address, there, note);
        let mut got = server.service.got();
        if asks_for_it {
            let first = got.remove(0);
            assert!(first.path.ends_with("/tunnel"), "{note}: {first:?}");
        }
        // One that the service has given up is repaired by itself.
        if !note.ends_with("wants another tunnel") {
            heard(&got, &sent, &address, there, note);
        }
    }
    server.stop().await;
}
