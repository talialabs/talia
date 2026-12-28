//! What the server does about the link by itself: first against upstream's own
//! requests (`tests/upstream/expected/link.json`), then in the cases where
//! talia goes its own way.

use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use talia_connect::{Link, Tunnel};
use talia_tunnel::{Failure, State};

use crate::service::{Got, LOOK, Linked, a_moment, descriptor, soon};
use crate::support::PORT;

const ID: &str = "7a11a000-0000-4000-8000-000000000001";
const HOST: &str = "prod-0123456789.connect.example";
/// The longest wait before a server that starts asks about its link.
const SPREAD: Duration = Duration::from_secs(30);
const MINUTE: Duration = Duration::from_secs(60);

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

pub fn recorded() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/link.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn step<'a>(recorded: &'a Value, note: &str) -> &'a Value {
    let steps = recorded["steps"].as_array().unwrap();
    steps.iter().find(|step| step["note"] == note).unwrap()
}

/// The server upstream was, with a service that answers as it did in `step`.
pub async fn like(recorded: &Value) -> Linked {
    let id = text(&recorded["environmentId"]);
    let server = Linked::new(id, &[3; 32], recorded["descriptor"].clone()).await;
    server.connect("then");
    server
}

pub fn play(server: &Linked, recorded: &Value, note: &str) {
    server.script.uuids.lock().unwrap().clear();
    then(server, recorded, note);
}

pub fn answers_of(recorded: &Value, note: &str) -> Vec<Value> {
    step(recorded, note)["answers"].as_array().unwrap().clone()
}

/// And after what is played already, `note`.
fn then(server: &Linked, recorded: &Value, note: &str) {
    let step = step(recorded, note);
    let ids = step["uuids"].as_array().unwrap();
    let ids = ids.iter().map(|id| text(id).to_owned());
    server.script.uuids.lock().unwrap().extend(ids);
    server.service.answers(answers_of(recorded, note));
}

/// Head and claims of a note.
pub fn opened(note: &str) -> [String; 2] {
    let mut parts = note.split('.');
    [(); 2].map(|()| {
        let part = URL_SAFE_NO_PAD.decode(parts.next().unwrap()).unwrap();
        String::from_utf8(part).unwrap()
    })
}

/// That `got` is what upstream sent, whose service was at another address.
fn compare(server: &Linked, recorded: &Value, got: &[Got], note: &str) {
    let sent = step(recorded, note)["sent"].as_array().unwrap();
    compare_sent(server, recorded, got, sent, note);
}

pub fn compare_sent(server: &Linked, recorded: &Value, got: &[Got], sent: &[Value], note: &str) {
    assert_eq!(got.len(), sent.len(), "{note}");
    for (got, sent) in got.iter().zip(sent) {
        assert_eq!(got.method, text(&sent["method"]), "{note}");
        assert_eq!(got.path, text(&sent["path"]), "{note}");
        assert_eq!(got.authorization.as_deref(), sent["authorization"].as_str());
        assert_eq!(got.content_type.as_deref(), sent["contentType"].as_str());
        let (mut body, mut expected) = (got.body.clone(), sent["body"].clone());
        let ours = body.as_object_mut().unwrap().remove("proof");
        let theirs = expected.as_object_mut().unwrap().remove("proof");
        assert_eq!(body, expected, "{note}");
        let (Some(ours), Some(theirs)) = (ours, theirs) else {
            continue;
        };
        let [head, claims] = opened(text(&ours));
        let [expected_head, mut expected_claims] = opened(text(&theirs));
        assert_eq!(head, expected_head, "{note}");
        // Upstream registered at once. Here the test's time goes on until then.
        let time = |claims: &str, name: &str| {
            let claims: Value = serde_json::from_str(claims).unwrap();
            claims[name].as_i64().unwrap()
        };
        let passed = time(&claims, "iat") - time(&expected_claims, "iat");
        let passes = !note.starts_with("link");
        assert!(passed == 0 || passes && passed > 0, "{note}: {passed}");
        for name in ["iat", "exp"] {
            let then = time(&expected_claims, name);
            let now = then + passed;
            expected_claims = expected_claims
                .replace(&format!("\"{name}\":{then}"), &format!("\"{name}\":{now}"));
        }
        // A link answers with the name of the service it is with; before that
        // the address is taken.
        let address = format!("\"aud\":\"{}\"", server.service.address);
        let there = format!("\"aud\":\"{}\"", text(&recorded["service"]));
        assert_eq!(claims.replace(&address, &there), expected_claims, "{note}");
    }
}

#[tokio::test]
async fn a_server_is_linked_as_upstream_links_it() {
    let recorded = recorded();
    for note in [
        "link: a challenge that is not a note",
        "link: a challenge of half a second",
        "link: a challenge from before all time",
        "link: a challenge without a time",
        "link: a challenge of another clock",
    ] {
        let mut server = like(&recorded).await;
        play(&server, &recorded, note);
        server.start().await;
        compare(&server, &recorded, &server.service.hears(2).await, note);

        let told = server.says("opening").await;
        assert_eq!(
            (&told["host"], &told["wish"]),
            (&json!(HOST), &json!("then"))
        );
        let answer = &step(&recorded, note)["answers"][1]["body"];
        let link = server.files.link().unwrap().unwrap();
        assert_eq!(link.service, server.service.address);
        assert_eq!(link.issuer, text(&answer["relayIssuer"]));
        assert_eq!(link.user, text(&answer["cloudUserId"]));
        assert_eq!(link.credential, text(&answer["environmentCredential"]));
        assert_eq!(link.service_key, text(&answer["cloudMintPublicKey"]));
        let tunnel = link.tunnel.unwrap();
        assert_eq!((link.host.as_deref(), tunnel.port), (Some(HOST), PORT));
        assert_eq!(tunnel.id, "tunnel-1");
        let loan = server.loan().unwrap();
        assert_eq!(loan.setting.host.as_str(), HOST);
        // `cloudflared` would not get it from a file others can read.
        let token = talia_tunnel::read_token(&loan.setting.token_file).unwrap();
        assert_eq!(token, text(&answer["endpointRuntime"]["connectorToken"]));
        server.tunnel_is(State::Connected).await;
        server.clock.advance(LOOK).await;
        server.says("open").await;
        server.stop().await;
        assert_eq!(server.status(), Value::Null);
    }
}

/// A server that starts with a link which the service gives it now.
pub async fn linked(recorded: &Value) -> Linked {
    let mut server = like(recorded).await;
    play(&server, recorded, "link: a challenge that is not a note");
    server.start().await;
    server.service.hears(2).await;
    server.says("opening").await;
    server
}

#[tokio::test]
async fn it_registers_and_recovers_as_upstream_does() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    let first = server.loan().unwrap();
    server.stop().await;

    // The tunnel is there at once; the service is asked a little later.
    play(&server, &recorded, "register: ready");
    server.start().await;
    assert_eq!(server.loan().as_ref(), Some(&first));
    server.clock.advance(SPREAD).await;
    let got = server.service.hears(1).await;
    compare(&server, &recorded, &got, "register: ready");
    // And again after an hour, or a little more.
    play(&server, &recorded, "register: ready");
    server.clock.advance(59 * MINUTE).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    server.clock.advance(17 * MINUTE).await;
    let got = server.service.hears(1).await;
    compare(&server, &recorded, &got, "register: ready");
    server.stop().await;

    // The service says that the tunnel is no longer good.
    play(&server, &recorded, "register: recovery");
    then(&server, &recorded, "recover");
    server.start().await;
    server.clock.advance(SPREAD).await;
    soon("an answer", || server.service.count() > 0).await;
    a_moment().await;
    server.clock.advance(LOOK).await;
    let got = server.service.hears(2).await;
    compare(&server, &recorded, &got[..1], "register: recovery");
    compare(&server, &recorded, &got[1..], "recover");
    soon("the new tunnel", || server.loan().as_ref() != Some(&first)).await;
    let second = server.loan().unwrap();
    let token = talia_tunnel::read_token(&second.setting.token_file).unwrap();
    assert_eq!(
        talia_tunnel::check_token(&token).as_deref(),
        Some("tunnel-2")
    );
    server.stop().await;

    play(&server, &recorded, "register: the new tunnel");
    server.start().await;
    server.clock.advance(SPREAD).await;
    let got = server.service.hears(1).await;
    compare(&server, &recorded, &got, "register: the new tunnel");
    server.stop().await;

    // Somebody took the machine out of the account.
    let note = "register: no longer known";
    play(&server, &recorded, note);
    server.start().await;
    server.clock.advance(SPREAD).await;
    compare(&server, &recorded, &server.service.hears(1).await, note);
    let told = server.says("failed").await;
    assert!(text(&told["why"]).contains("taken out of the account"));
    assert_eq!(server.loan(), None);
    assert!(server.files.link().unwrap().unwrap().revoked);

    // A wrong clock looks the same, so it is asked again, but seldom.
    let note = "register: known again";
    play(&server, &recorded, note);
    server.clock.advance(29 * MINUTE).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    server.clock.advance(MINUTE + LOOK).await;
    compare(&server, &recorded, &server.service.hears(1).await, note);
    soon("the tunnel is back", || {
        !server.files.link().unwrap().unwrap().revoked
    })
    .await;
    let lent = || server.loan().as_ref() == Some(&second);
    server.moves_until(LOOK, "it is lent", lent).await;

    let note = "recover: no longer known";
    play(&server, &recorded, note);
    let refused = Failure::Token("the token is refused".to_owned());
    server.tunnel_is(State::Failed(refused)).await;
    compare(&server, &recorded, &server.service.hears(1).await, note);
    server.says("failed").await;
    assert_eq!(server.loan(), None);
}

pub fn given(tunnel: &str) -> Value {
    let recorded = recorded();
    let mut answer = step(&recorded, "recover")["answers"][0].clone();
    answer["body"]["endpointRuntime"]["tunnelId"] = tunnel.into();
    answer
}

fn tunnel_of(server: &Linked) -> Tunnel {
    let link = server.files.link().unwrap().unwrap();
    link.tunnel.unwrap()
}

pub fn paths(got: &[Got]) -> Vec<&str> {
    got.iter()
        .map(|got| got.path.rsplit('/').next().unwrap())
        .collect()
}

fn elsewhere() -> State {
    State::Failed(Failure::Elsewhere("to ssh://127.0.0.1:22".to_owned()))
}

/// Cloudflare's settings were changed. The service gives out the tunnel of its
/// records without a look at them, so asking for one would change nothing.
#[tokio::test]
async fn a_tunnel_that_leads_elsewhere_is_put_right_by_the_service() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let before = tunnel_of(&server);
    let token = || std::fs::read(server.files.tunnel_token()).unwrap();
    let its_token = token();
    server.clock.advance(LOOK).await;

    server
        .service
        .answers([json!({ "body": { "status": "ready" } })]);
    server.tunnel_is(elsewhere()).await;
    let got = server.service.hears(1).await;
    assert_eq!(paths(&got), ["recovery"]);
    assert_eq!(got[0].body["tunnelId"], before.id);
    assert_eq!(got[0].body["origin"]["localHttpPort"], PORT);
    let tunnel = || tunnel_of(&server);
    soon("it is held anew", || tunnel().since != before.since).await;
    assert_eq!(tunnel().id, before.id);
    assert_eq!(token(), its_token);
    server.tunnel_is(State::Connected).await;
    server.clock.advance(LOOK).await;
    server.says("open").await;
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn a_tunnel_that_cannot_be_put_right_is_replaced_with_growing_pauses() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let status = |status: &str| json!({ "body": { "status": status } });
    let gone = || status("recovery_required");

    server.service.answers([gone(), given("tunnel-2")]);
    server.tunnel_is(elsewhere()).await;
    assert_eq!(
        paths(&server.service.hears(2).await),
        ["recovery", "tunnel"]
    );
    let tunnel = |server: &Linked| tunnel_of(server).id;
    soon("the second", || tunnel(&server) == "tunnel-2").await;

    // It is not better: the next one comes after two minutes, not at once.
    server.service.answers([gone(), given("tunnel-3")]);
    server.clock.advance(LOOK).await;
    server.tunnel_is(elsewhere()).await;
    let told = server.says("retrying").await;
    assert!(
        text(&told["why"]).contains("lead its tunnel elsewhere"),
        "{told}"
    );
    server.clock.advance(MINUTE).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    server.clock.advance(MINUTE).await;
    server.service.hears(2).await;
    soon("the third", || tunnel(&server) == "tunnel-3").await;

    // The one after that takes four, unless a tunnel was good for a while.
    server
        .service
        .answers([status("ready"), gone(), given("tunnel-4")]);
    server.clock.advance(LOOK).await;
    server.tunnel_is(State::Connected).await;
    server.says("open").await;
    // The service hears of a new tunnel that it is in use.
    server.clock.advance(MINUTE).await;
    assert_eq!(paths(&server.service.hears(1).await), ["recovery"]);
    server.clock.advance(10 * MINUTE).await;
    server.tunnel_is(elsewhere()).await;
    assert_eq!(
        paths(&server.service.hears(2).await),
        ["recovery", "tunnel"]
    );
    server.stop().await;
}

#[tokio::test]
async fn a_tunnel_to_another_port_is_not_opened() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.stop().await;
    server.lent.end();
    let mut other = server.files.link().unwrap().unwrap();
    other.tunnel.as_mut().unwrap().port = PORT + 1;
    server.files.set_link(&other).unwrap();

    // The service does not answer yet: nothing may be open meanwhile.
    server.has_ids();
    server.start().await;
    assert_eq!(paths(&server.service.hears(1).await), ["tunnel"]);
    server.says("retrying").await;
    assert_eq!(server.loan(), None);
    server.service.answers([given("tunnel-2")]);
    // It may have been at it with Cloudflare, so it is not asked at once.
    server.clock.advance(MINUTE).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    server.clock.advance(MINUTE + LOOK).await;
    let got = server.service.hears(1).await;
    assert_eq!(got[0].body["origin"]["localHttpPort"], PORT);
    soon("it is lent", || server.loan().is_some()).await;
    assert_eq!(tunnel_of(&server).port, PORT);
    server.stop().await;
}

#[tokio::test]
async fn without_the_wish_the_link_goes_after_the_tunnel() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
    server.clock.advance(LOOK).await;
    soon("the link is gone", || {
        server.files.link().unwrap().is_none()
    })
    .await;
    assert_eq!(server.loan(), None);
    soon("nothing is told", || server.status() == Value::Null).await;
    assert!(!server.path("secrets/connect-tunnel-token.bin").exists());
    // The sign-in is the command's to end.
    assert!(server.path("secrets/connect-sign-in.bin").exists());
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

pub fn refused(status: u16, tag: &str, more: &Value) -> Value {
    let mut body = json!({ "_tag": tag, "code": "x", "traceId": "trace-1" });
    let more = more.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(more);
    json!({ "status": status, "body": body, "headers": { "retry-after": "40" } })
}

#[tokio::test]
async fn a_service_that_is_down_is_asked_again_and_one_that_says_no_is_not() {
    let recorded = recorded();
    let mut server = like(&recorded).await;
    server.has_ids();
    let down = refused(
        503,
        "RelayInternalError",
        &json!({ "reason": "internal_error" }),
    );
    server.service.answers([down]);
    server.start().await;
    server.service.hears(1).await;
    let told = server.says("retrying").await;
    assert!(text(&told["why"]).contains("Trace ID: trace-1"), "{told}");
    server.clock.advance(Duration::from_secs(38)).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0, "it asked for forty seconds");

    let full = refused(
        403,
        "RelayEnvironmentLinkLimitExceededError",
        &json!({ "maxTunnels": 3 }),
    );
    let challenge = json!({ "body": { "challenge": "challenge", "expiresAt": "then" } });
    server.service.answers([challenge, full]);
    server.clock.advance(2 * LOOK).await;
    server.service.hears(2).await;
    let told = server.says("failed").await;
    assert!(
        text(&told["why"]).contains("has its 3 machines already"),
        "{told}"
    );
    server.clock.advance(60 * MINUTE).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);

    // Until a person says it again.
    play(&server, &recorded, "link: a challenge that is not a note");
    server.connect("now");
    server.clock.advance(LOOK).await;
    server.service.hears(2).await;
    let told = server.says("opening").await;
    assert_eq!(told["wish"], "now");
    server.stop().await;
}

#[tokio::test]
async fn saying_it_again_makes_another_link_and_keeps_the_tunnel_until_then() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    let first = server.loan();
    server.connect("again");
    server.clock.advance(LOOK).await;
    server.service.hears(1).await;
    server.says("retrying").await;
    assert_eq!(server.loan(), first);
    play(&server, &recorded, "link: a challenge that is not a note");
    server.clock.advance(LOOK).await;
    server.service.hears(2).await;
    server.says("opening").await;
    let link: Link = server.files.link().unwrap().unwrap();
    assert_eq!(link.wish, "again");
    assert_ne!(server.loan(), first);
    server.stop().await;
}

#[tokio::test]
async fn what_the_service_gives_has_to_be_a_tunnel_of_this_machine() {
    let recorded = recorded();
    let good = step(&recorded, "link: a challenge that is not a note")["answers"].clone();
    let odd: [(&str, Value, &str); 7] = [
        ("/environmentId", json!("another"), "another machine"),
        ("/cloudMintPublicKey", json!("a key"), "a key that is none"),
        (
            "/endpoint/httpBaseUrl",
            json!("http://a.example.org"),
            "an address",
        ),
        (
            "/endpoint/httpBaseUrl",
            json!("https://127.0.0.1"),
            "an address",
        ),
        ("/endpoint/providerKind", json!("manual"), "no tunnel"),
        ("/endpointRuntime/connectorToken", json!("x"), "run token"),
        ("/endpointRuntime/tunnelId", Value::Null, "without an id"),
    ];
    for (name, value, why) in odd {
        let mut server = like(&recorded).await;
        server
            .script
            .uuids
            .lock()
            .unwrap()
            .push_back("id".to_owned());
        let mut answers = good.as_array().unwrap().clone();
        *answers[1]["body"].pointer_mut(name).unwrap() = value;
        server.service.answers(answers);
        server.start().await;
        let told = server.says("failed").await;
        assert!(text(&told["why"]).contains(why), "{name}: {told}");
        assert!(server.files.link().unwrap().is_none());
        assert_eq!(server.loan(), None);
        server.stop().await;
    }
}

#[tokio::test]
async fn a_server_that_is_not_signed_in_says_so() {
    let mut server = Linked::new(ID, &[3; 32], descriptor(ID)).await;
    server.connect("then");
    std::fs::remove_file(server.path("secrets/connect-sign-in.bin")).unwrap();
    server.start().await;
    let told = server.says("failed").await;
    assert!(text(&told["why"]).contains("not signed in"), "{told}");
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}
