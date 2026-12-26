//! When the account service is asked for the webhooks that it kept, against
//! what upstream does (`tests/upstream/expected/wake.json`).

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use talia_tunnel::{Program, State};

use crate::apps::{runs, server};
use crate::linking::text;
use crate::service::{Got, Linked, a_moment};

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

/// A linked machine whose webhooks are held, with no tunnel yet, and the service
/// answers with `answer`.
async fn away(answer: &Value) -> Linked {
    let server = server().await;
    server.app_links().await;
    server.clock.advance(Duration::from_secs(4)).await;
    server.tunnel_is(State::NoConnection).await;
    a_moment().await;
    holds(&server, &true.into());
    server.service.always([("wake", answer.clone())]);
    assert_eq!(wakes(&server), []);
    server
}

async fn becomes(server: &Linked, state: State, program: (u32, u32)) {
    let (pid, connections) = program;
    let program = runs(connections).map(|program| Program { pid, ..program });
    *server.program.lock().unwrap() = program;
    server.tunnel_is(state).await;
    a_moment().await;
}

/// How many questions come in the next `seconds`.
async fn asked_in(server: &Linked, seconds: u64) -> usize {
    let mut asked = 0;
    for _ in 0..seconds {
        server.clock.advance(Duration::from_secs(1)).await;
        a_moment().await;
        asked += wakes(server).len();
    }
    asked
}

/// `cloudflared` can answer with 404 by itself then, and the service would take
/// that for a delivery.
#[tokio::test]
async fn it_is_asked_only_while_the_tunnel_leads_here() {
    let mut server = away(&json!({ "status": 500, "body": {} })).await;
    becomes(&server, State::Unrouted, (42, 1)).await;
    assert_eq!(asked_in(&server, 10).await, 0);
    for lost in [State::Unrouted, State::NoConnection] {
        becomes(&server, State::Connected, (42, 1)).await;
        assert_eq!(asked_in(&server, 3).await, 1);
        // Before the second try.
        becomes(&server, lost.clone(), (42, 1)).await;
        assert_eq!(asked_in(&server, 15).await, 0, "{lost:?}");
    }
    becomes(&server, State::Connected, (42, 1)).await;
    assert_eq!(asked_in(&server, 3 + 2).await, 2);
    becomes(&server, State::Unrouted, (42, 1)).await;
    assert_eq!(asked_in(&server, 3).await, 0);
    let had = json!({ "body": { "pending": true } });
    server.service.always([("wake", had)]);
    becomes(&server, State::Connected, (42, 1)).await;
    // Back before the third try: that one is made, and does not take the place of
    // the new question.
    assert_eq!(asked_in(&server, 3).await, 2);
    assert_eq!(asked_in(&server, 15).await, 0);
    server.stop().await;
}

#[tokio::test]
async fn a_link_that_the_account_took_back_is_not_used_for_another_try() {
    let mut server = away(&json!({ "status": 500, "body": {} })).await;
    becomes(&server, State::Connected, (42, 1)).await;
    assert_eq!(asked_in(&server, 3).await, 1);
    // Between two looks of the keeper, which knows better and would write it down
    // again; the second try is a second away.
    assert_eq!(asked_in(&server, 1).await, 0);
    let mut link = server.files.link().unwrap().unwrap();
    link.revoked = true;
    server.files.set_link(&link).unwrap();
    assert_eq!(asked_in(&server, 15).await, 0);
    server.stop().await;
}

#[tokio::test]
async fn another_process_or_connection_asks_and_a_lost_one_does_not() {
    let mut server = away(&json!({ "body": { "pending": false } })).await;
    let steps = [((42, 4), 1), ((43, 4), 1), ((43, 3), 0), ((43, 4), 1)];
    for (program, asked) in steps {
        becomes(&server, State::Connected, program).await;
        assert_eq!(asked_in(&server, 4).await, asked, "{program:?}");
    }
    server.stop().await;
}
