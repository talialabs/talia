//! The webhook of a task whose machine is linked with an account, with the real
//! binary: its address at the account service, and what that passes on over the
//! tunnel. The service is the stand-in of `connect_request.rs`.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::Ed25519KeyPair;
use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use crate::client::Client;
use crate::connect_request::Service;
use crate::server::{PATIENCE, Server};
use crate::tunnel::{Answer, Bench, Tunnel};

pub const PERSON: &str = "theo@example.com";
const HOUR: i64 = 3_600_000;
const SAID: &str = "what the sender said";

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis().try_into().unwrap()
}

/// What the service sends with a request that it passes on.
struct Passed {
    note: String,
    id: String,
    received_at: String,
}

impl Passed {
    fn on(service: &Service, environment_id: &str, hook_id: &str, id: &str, ago: i64) -> Self {
        let received_at = DateTimeUtc::from_millis(now() - ago).unwrap().format_iso();
        let seconds = now() / 1000;
        let claims = json!({
            "iss": service.address,
            "aud": format!("t3-env:{environment_id}"),
            "sub": environment_id,
            "jti": format!("jti-{id}-{seconds}"),
            "iat": seconds,
            "exp": seconds + 25 * 3600,
            "environmentId": environment_id,
            "deliveryId": id,
            "receivedAt": received_at,
            "hookId": hook_id,
        });
        let head = json!({ "alg": "EdDSA", "typ": "t3-relay-hook-delivery+jwt" });
        let [head, claims] = [head, claims].map(|part| URL_SAFE_NO_PAD.encode(part.to_string()));
        let signed = format!("{head}.{claims}");
        // The key of the stand-in.
        let key = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
        let signature = URL_SAFE_NO_PAD.encode(key.sign(signed.as_bytes()));
        Self {
            note: format!("{signed}.{signature}"),
            id: id.to_owned(),
            received_at,
        }
    }

    async fn send(&self, tunnel: &Tunnel, path: &str) -> (u16, Value, String) {
        let headers = [
            ("Content-Type", "text/plain"),
            ("X-T3-Relay-Delivery", self.note.as_str()),
            ("X-T3-Relay-Delivery-Id", &self.id),
            ("X-T3-Relay-Received-At", &self.received_at),
        ];
        let answer = tunnel.ask(&format!("POST {path}"), &headers, SAID).await;
        let outcome = outcome(&answer);
        (
            answer.status,
            talia_json::parse(&answer.body).unwrap(),
            outcome,
        )
    }
}

fn outcome(answer: &Answer) -> String {
    let named = |line: &str| Some(line.strip_prefix("x-t3-hook-outcome: ")?.to_owned());
    answer.head.lines().find_map(named).unwrap_or_default()
}

/// Reads on until the list has a webhook whose address is `wanted`.
async fn shows(client: &mut Client, list: &str, wanted: Option<&str>) {
    let reading = async {
        loop {
            let chunk = client.next(list).await;
            let lists = chunk["values"].as_array().unwrap();
            let task = &lists.last().unwrap()["tasks"][0];
            if task["webhook"]["path"].is_string() && task["webhook"]["url"].as_str() == wanted {
                return;
            }
        }
    };
    let shown = tokio::time::timeout(PATIENCE, reading).await;
    assert!(shown.is_ok(), "{wanted:?}");
}

/// Until what comes over the tunnel is taken.
pub async fn opens(bench: &Bench, server: &Server) {
    // An open tunnel is looked at, which takes a while where its name does not exist.
    let end = tokio::time::Instant::now() + PATIENCE * 2;
    loop {
        let status = ["connect", "status", "--json"];
        let (_, status, _) = bench.talia_apart(&status, &[]).await;
        if talia_json::parse(&status).is_ok_and(|status| status["state"] == "open") {
            return;
        }
        let log = || server.log.text();
        assert!(tokio::time::Instant::now() < end, "{status}\n{}", log());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_webhook_has_a_lasting_address_while_the_machine_is_linked() {
    let bench = Bench::new().await;
    let state = bench.home.state_dir();
    let service = Service::open(&state.join("environment-id")).await;
    let variables = service.variables();
    let variables = variables
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    let (well, said) = bench.talia(&["connect", "--for", PERSON], &variables).await;
    assert!(well, "{said}");

    let (server, tunnel) = bench.start().await;
    let issue = ["auth", "session", "issue", "--token-only"];
    let (well, session) = bench.talia(&issue, &[]).await;
    assert!(well, "{session}");
    let session = session.trim();
    let environment_id = std::fs::read_to_string(state.join("environment-id")).unwrap();
    let environment_id = environment_id.trim();
    let mut client = Client::connect_bearer(&server, session).await;
    let project = json!({
        "type": "project.create", "commandId": "create-hooks", "projectId": "project-hooks",
        "title": "Hooks", "workspaceRoot": bench.home.project(),
    });
    let id = client.request("projects.mutate", project).await;
    let exit = client.next(&id).await["exit"].take();
    assert_eq!(exit["_tag"], "Success", "{exit}");
    // Gathered for two minutes, so that nothing runs here.
    let task = json!({
        "id": "scheduled-task:hook", "title": "Hooked", "prompt": "Say what came.",
        "enabled": true, "projectId": "project-hooks",
        "schedule": {
            "type": "webhook", "maxDeliveryAgeMinutes": 60,
            "dedupe": { "coalesceKey": "{{body}}" },
        },
        "workspaceStrategy": { "type": "root" },
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-haiku-4-5" },
        "runtimeMode": "full-access", "interactionMode": "default",
    });
    let id = client.request("scheduledTasks.upsert", task).await;
    let exit = client.next(&id).await["exit"].take();
    let webhook = &exit["value"]["task"]["webhook"];
    assert_eq!(webhook["url"], Value::Null, "{exit}");
    let path = webhook["path"].as_str().unwrap().to_owned();
    let list = client.request("scheduledTasks.subscribe", json!({})).await;
    shows(&mut client, &list, None).await;

    // Somebody says yes, and whoever looks at the list is told.
    *service.status.lock().unwrap() = "approved";
    let hook = path.strip_prefix("/api/hooks/").unwrap();
    let url = format!("{}/v1/hooks/0123456789abcdef/{hook}", service.address);
    shows(&mut client, &list, Some(&url)).await;
    opens(&bench, &server).await;

    let pass = |id, ago| Passed::on(&service, environment_id, "scheduled-task:hook", id, ago);
    let first = pass("one", 0);
    let (status, body, outcome) = first.send(&tunnel, &path).await;
    assert_eq!((status, outcome.as_str()), (202, "accepted"), "{body}");
    assert_eq!(body["deliveryId"], "delivery:relay:one");
    let again = pass("one", 0).send(&tunnel, &path).await;
    assert_eq!((again.0, again.2.as_str()), (202, "duplicate"));
    let old = pass("two", 2 * HOUR).send(&tunnel, &path).await;
    assert_eq!((old.0, old.2.as_str()), (410, "expired"));
    assert_eq!(old.1["error"], "delivery_too_old");
    // The note of another one, and none that is good: a request like any other.
    for note in [first.note.as_str(), "one.two.three"] {
        let forged = Passed {
            note: note.to_owned(),
            ..pass("three", 2 * HOUR)
        };
        let (status, body, outcome) = forged.send(&tunnel, &path).await;
        assert_eq!((status, outcome.as_str()), (202, "coalesced"), "{body}");
        let id = body["deliveryId"].as_str().unwrap();
        assert!(!id.starts_with("delivery:relay:"), "{id}");
    }

    // The service did not hear the answer, and talia was killed since.
    let logs = [server.log.clone()];
    drop(client);
    server.kill().await;
    let (server, tunnel) = bench.start().await;
    opens(&bench, &server).await;
    let again = pass("one", 0).send(&tunnel, &path).await;
    assert_eq!((again.0, again.2.as_str()), (202, "duplicate"));

    let mut client = Client::connect_bearer(&server, session).await;
    let list = client.request("scheduledTasks.subscribe", json!({})).await;
    shows(&mut client, &list, Some(&url)).await;
    let (well, said) = bench.talia(&["connect", "unlink"], &variables).await;
    assert!(well, "{said}");
    shows(&mut client, &list, None).await;

    let token = path.rsplit('/').next().unwrap();
    for log in logs.iter().chain([&server.log]) {
        let log = log.text();
        for secret in [token, first.note.as_str(), SAID] {
            assert!(!log.contains(secret), "{secret}: {log}");
        }
    }
    server.stop().await;
}
