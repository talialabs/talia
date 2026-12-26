//! When the account service is asked for the webhooks that it kept, against
//! what upstream does (`tests/upstream/expected/wake.json`).

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use talia_tunnel::State;

use crate::apps::{runs, server};
use crate::linking::text;
use crate::service::{Got, Linked, a_moment, soon};

fn recorded() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/wake.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn holds(server: &Linked, hold: &Value) {
    server.write(
        "connect/preferences.json",
        &json!({ "holdWebhooksWhileOffline": hold }),
    );
}

/// The questions about webhooks among what the service got.
fn wakes(server: &Linked) -> Vec<Got> {
    let mut got = server.service.got();
    got.retain(|got| got.path.ends_with("/hooks/wake"));
    got
}

async fn moves_to(server: &Linked, now: &mut u64, at: u64) {
    server.clock.advance(Duration::from_millis(at - *now)).await;
    *now = at;
}

#[tokio::test]
async fn held_webhooks_are_asked_for_when_upstream_does() {
    for scenario in recorded()["scenarios"].as_array().unwrap() {
        let name = text(&scenario["name"]);
        let mut server = server().await;
        server.app_links().await;
        // The connections so far are not what this is about: nothing is held.
        server.clock.advance(Duration::from_secs(4)).await;
        *server.program.lock().unwrap() = runs(0);
        server.tunnel_is(State::NoConnection).await;
        a_moment().await;
        assert_eq!(wakes(&server), [], "{name}");
        holds(&server, &scenario["hold"]);

        let asked = scenario["asked"].as_array().unwrap();
        let mut answers = scenario["answers"].as_array().unwrap().iter();
        let mut answer = answers.next().unwrap();
        server.service.always([("wake", answer.clone())]);
        let time = |it: &Value| it["at"].as_u64().unwrap();
        let events = scenario["events"].as_array().unwrap();
        let mut times: Vec<u64> = events.iter().chain(asked).map(time).collect();
        times.sort_unstable();
        times.dedup();
        let (mut now, mut connections) = (0, 0);
        for at in times {
            // Not before its time.
            if at > now {
                moves_to(&server, &mut now, at - 1).await;
                a_moment().await;
                assert_eq!(wakes(&server), [], "{name}, before {at}");
                moves_to(&server, &mut now, at).await;
            }
            // Two can come at once.
            let mut got = Vec::new();
            for wanted in asked.iter().filter(|asked| time(asked) == at) {
                let waiting = async {
                    while got.is_empty() {
                        tokio::time::sleep(Duration::from_millis(2)).await;
                        got.extend(wakes(&server));
                    }
                };
                let waited = tokio::time::timeout(Duration::from_secs(20), waiting).await;
                assert!(waited.is_ok(), "{name}: nothing at {at}");
                let got = got.remove(0);
                assert_eq!(got.method, text(&wanted["method"]), "{name}");
                assert_eq!(got.path, text(&wanted["path"]), "{name}");
                let bearer = "Bearer the-credential-of-user_1";
                assert_eq!(got.authorization.as_deref(), Some(bearer), "{name}");
                assert_eq!(got.body, Value::Null, "{name}");
                answer = answers.next().unwrap_or(answer);
                server.service.always([("wake", answer.clone())]);
            }
            assert_eq!(got, [], "{name}, at {at}");
            for event in events.iter().filter(|event| time(event) == at) {
                if event["connects"] == true {
                    connections += 1;
                    *server.program.lock().unwrap() = runs(connections);
                    server.tunnel_is(State::Connected).await;
                }
                if event.get("hold").is_some() {
                    holds(&server, &event["hold"]);
                }
            }
            a_moment().await;
        }
        moves_to(&server, &mut now, 40_000).await;
        a_moment().await;
        assert_eq!(wakes(&server), [], "{name}, at the end");
        server.stop().await;
    }
}

/// `cloudflared` answers by itself then, and the service would take that for a
/// delivery.
#[tokio::test]
async fn nothing_is_asked_for_before_the_tunnel_leads_here() {
    let mut server = server().await;
    server.app_links().await;
    server.clock.advance(Duration::from_secs(4)).await;
    *server.program.lock().unwrap() = runs(1);
    server.tunnel_is(State::Unrouted).await;
    a_moment().await;
    holds(&server, &true.into());
    server
        .service
        .always([("wake", json!({ "body": { "pending": true } }))]);
    server.clock.advance(Duration::from_secs(10)).await;
    a_moment().await;
    assert_eq!(wakes(&server), []);
    server.tunnel_is(State::Connected).await;
    a_moment().await;
    server.clock.advance(Duration::from_secs(3)).await;
    soon("the question", || server.service.count() > 0).await;
    assert_eq!(wakes(&server).len(), 1);
    server.stop().await;
}
