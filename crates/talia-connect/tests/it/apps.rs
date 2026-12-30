//! A machine that an app links, where talia goes its own way: more than one
//! that wants something at a time, `talia connect` beside it, and what the
//! server does later.

use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_connect::{Endpoint, NoPlace, Place};
use talia_prims::Clock as _;
use talia_tunnel::{Failure, Program, State};

use crate::linking::{given, opened, paths, refused, text};
use crate::service::{Got, LOOK, Linked, a_moment, descriptor, soon};
use crate::support::{Answer, SCOPES};

pub const ID: &str = "7a11a000-0000-4000-8000-000000000001";
pub const HOST: &str = "prod-0123456789.connect.example";
pub const SECOND: Duration = Duration::from_secs(1);
pub const MINUTE: Duration = Duration::from_secs(60);
const KEY: &str = "-----BEGIN PUBLIC KEY-----\n\
    MCowBQYDK2VwAyEAiojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w=\n-----END PUBLIC KEY-----\n";

pub fn ready() -> Value {
    json!({ "body": { "status": "ready" } })
}

pub fn held(mut answer: Value) -> Value {
    answer["held"] = true.into();
    answer
}

pub fn runs(connections: u32) -> Option<Program> {
    Some(Program {
        pid: 42,
        connections,
        connected: connections > 0,
        protocol: None,
    })
}

pub async fn server() -> Linked {
    let mut server = Linked::new(ID, &[3; 32], descriptor(ID)).await;
    server.has_ids();
    *server.program.lock().unwrap() = runs(0);
    server.start().await;
    server
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

impl Linked {
    pub fn asks(&self, name: &str, body: &Value) -> impl Future<Output = Answer> + use<> {
        let method = if name == "link-state" { "GET" } else { "POST" };
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/connect/{name}"))
            .header(SCOPES, "relay:read,relay:write,relay:configure");
        self.send(request.body(Body::from(body.to_string())).unwrap())
    }

    pub fn brings(&self, user: &str) -> impl Future<Output = Answer> + use<> {
        self.asks("relay-config", &self.config(user))
    }

    pub fn config(&self, user: &str) -> Value {
        json!({
            "relayUrl": self.service.address,
            "cloudUserId": user,
            "environmentCredential": format!("the-credential-of-{user}"),
            "cloudMintPublicKey": KEY,
            "endpointRuntime": {
                "providerKind": "cloudflare_tunnel", "connectorToken": "the-run-token",
            },
        })
    }

    pub async fn state(&self) -> Value {
        self.asks("link-state", &Value::Null).await.json()
    }

    /// Linked by an app, and open.
    pub async fn app_links(&self) {
        self.service.answers([given("tunnel-1"), ready()]);
        let answer = self.brings("user_1").await;
        // With what was asked: a request that failed and was made again takes the next answer.
        assert_eq!(answer.status, 200, "{answer:?} {:?}", self.service.got());
        *self.program.lock().unwrap() = runs(4);
        self.tunnel_is(State::Connected).await;
        self.says("open").await;
        self.service.got();
    }

    pub fn user(&self) -> Option<String> {
        self.files.link().unwrap().map(|link| link.user)
    }
}

#[tokio::test]
async fn an_unlink_wins_over_a_link_that_is_being_made() {
    let mut server = server().await;
    server.service.answers([held(given("tunnel-1"))]);
    let link = tokio::spawn(server.brings("user_1"));
    server.service.hears(1).await;
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    let answer = link.await.unwrap();
    assert_eq!(answer.status, 409, "{answer:?}");
    assert_eq!(answer.json()["_tag"], "EnvironmentHttpConflictError");
    server.service.let_go();
    server.clock.advance(LOOK).await;
    a_moment().await;
    assert_eq!((server.user(), server.loan()), (None, None));
    assert!(!server.path("secrets/connect-tunnel-token.bin").exists());
    assert!(!server.path("connect/wanted.json").exists());
    assert_eq!(server.state().await["linked"], false);
    // Nor does the program of a tunnel stand in its way.
    *server.program.lock().unwrap() = None;
    server.service.answers([given("tunnel-1"), ready()]);
    let link = tokio::spawn(server.brings("user_1"));
    soon("it is lent", || server.loan().is_some()).await;
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    assert_eq!(link.await.unwrap().status, 409);
    assert_eq!((server.user(), server.loan()), (None, None));
    server.stop().await;
}

#[tokio::test]
async fn a_client_that_hangs_up_changes_nothing() {
    let mut server = server().await;
    server.service.answers([held(given("tunnel-1")), ready()]);
    let link = tokio::spawn(server.brings("user_1"));
    server.service.hears(1).await;
    link.abort();
    assert!(link.await.unwrap_err().is_cancelled());
    server.service.let_go();
    soon("it is lent", || server.loan().is_some()).await;
    assert_eq!(server.loan().unwrap().setting.host.as_str(), HOST);
    assert_eq!(server.user().as_deref(), Some("user_1"));
    server.stop().await;
}

#[tokio::test]
async fn two_clients_at_once_take_turns() {
    let mut server = server().await;
    let (first, second) = (held(given("tunnel-1")), given("tunnel-2"));
    server.service.answers([first, ready(), second, ready()]);
    let one = tokio::spawn(server.brings("user_1"));
    server.service.hears(1).await;
    let other = tokio::spawn(server.brings("user_1"));
    a_moment().await;
    let anothers = tokio::spawn(server.brings("user_2"));
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    server.service.let_go();
    let tunnel = |answer: Answer| answer.json()["endpointRuntimeStatus"]["tunnelId"].clone();
    assert_eq!(tunnel(one.await.unwrap()), "tunnel-1");
    assert_eq!(tunnel(other.await.unwrap()), "tunnel-2");
    assert_eq!(anothers.await.unwrap().status, 409);
    let link = server.files.link().unwrap().unwrap();
    assert_eq!(link.tunnel.unwrap().id, "tunnel-2");
    assert_eq!(link.credential, "the-credential-of-user_1");
    server.stop().await;
}

#[tokio::test]
async fn the_app_and_the_command_take_each_others_place() {
    let mut server = server().await;
    server.app_links().await;
    assert_eq!(server.user().as_deref(), Some("user_1"));

    // `talia connect` makes a link of its own.
    let linked = crate::linking::answers_of(
        &crate::linking::recorded(),
        "link: a challenge that is not a note",
    );
    let commands = text(&linked[1]["body"]["cloudUserId"]).to_owned();
    server.service.answers(linked);
    server.connect("later");
    server.clock.advance(LOOK).await;
    let got = server.service.hears(2).await;
    assert_eq!(
        got[0].authorization.as_deref(),
        Some("Bearer the-access-token")
    );
    soon("the command's link", || {
        server.user() == Some(commands.clone())
    })
    .await;
    server.says("opening").await;

    // And an app one of its own again, if it is of the same account.
    assert_eq!(server.brings("user_9").await.status, 409);
    server.service.got();
    server.service.answers([given("tunnel-3"), ready()]);
    assert_eq!(server.brings(&commands).await.status, 200);
    assert_eq!(paths(&server.service.got()), ["tunnel", "recovery"]);
    // Which the wish of the command does not undo.
    server.clock.advance(LOOK).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    let link = server.files.link().unwrap().unwrap();
    assert_eq!(link.tunnel.unwrap().id, "tunnel-3");
    server.stop().await;
}

/// With the same account the app's link holds until there is another; with
/// another account it ends at once, however long the new one takes.
#[tokio::test]
async fn what_the_app_linked_stays_open_for_its_own_account_only() {
    let recorded = crate::linking::recorded();
    let made = "link: a challenge that is not a note";
    for (user, stays) in [("user_1", true), ("user_2", false)] {
        let mut server = server().await;
        server.app_links().await;
        let first = server.loan();
        let mut answers = crate::linking::answers_of(&recorded, made);
        answers[1]["held"] = true.into();
        answers[1]["body"]["cloudUserId"] = user.into();
        server.service.answers(answers);
        server.connect_as("later", Some(user));
        server.clock.advance(LOOK).await;
        // The service is at it, and has not answered.
        server.service.hears(2).await;
        if stays {
            assert_eq!(server.loan(), first);
            assert_eq!(server.user().as_deref(), Some("user_1"));
        } else {
            assert_eq!((server.loan(), server.user()), (None, None));
            assert!(!server.path("secrets/connect-tunnel-token.bin").exists());
        }
        server.service.let_go();
        soon("the new link", || {
            let link = server.files.link().unwrap();
            link.is_some_and(|link| link.wish == "later")
        })
        .await;
        soon("it is lent", || server.loan().is_some()).await;
        assert_eq!(server.user().as_deref(), Some(user));
        server.stop().await;
    }
}

/// What an app asks for first, for a link with this account service.
fn proof(service: &str) -> Value {
    json!({
        "challenge": "challenge", "relayIssuer": service,
        "endpoint": {
            "httpBaseUrl": "http://127.0.0.1:9", "wsBaseUrl": "ws://127.0.0.1:9",
            "providerKind": "manual",
        },
        "origin": { "localHttpHost": "elsewhere.example", "localHttpPort": 9 },
    })
}

const OWN: &str = "https://relay.talialabs.dev";
const ANOTHERS: &str = "https://relay.example.org";

#[tokio::test]
async fn an_app_links_with_talias_own_service_and_no_other() {
    let mut server = server().await;
    let takes = async |server: &Linked, service: &str| {
        let answer = server.asks("link-proof", &proof(service)).await;
        if answer.status != 200 {
            assert_eq!(answer.status, 400, "{answer:?}");
            assert!(answer.body.contains("only with the account service"));
        }
        answer.status == 200
    };
    assert!(takes(&server, OWN).await);
    assert!(takes(&server, " https://relay.talialabs.dev/ ").await);
    for other in [
        ANOTHERS,
        "https://relay.talialabs.dev.example.org",
        "https://relay.talialabs.dev:444",
    ] {
        assert!(!takes(&server, other).await, "{other}");
    }

    // Nor does the last step alone make a link, or end the one there is.
    let mut config = server.config("user_1");
    config["relayUrl"] = ANOTHERS.into();
    let refused = server.asks("relay-config", &config).await;
    assert_eq!(refused.status, 400);
    assert!(refused.body.contains(OWN), "{refused:?}");
    assert_eq!(server.state().await["linked"], false);
    server.app_links().await;
    assert_eq!(server.asks("relay-config", &config).await.status, 400);
    // The issuer says who may come in over the link: it is not another one's at our address.
    for (service, issuer) in [(OWN, ANOTHERS), (&*server.service.address, OWN)] {
        config["relayUrl"] = service.into();
        config["relayIssuer"] = issuer.into();
        let refused = server.asks("relay-config", &config).await;
        assert_eq!(refused.status, 400, "{service}: {refused:?}");
        assert!(refused.body.contains(OWN), "{refused:?}");
    }
    let mut link = server.files.link().unwrap().unwrap();
    assert_eq!(link.service, server.service.address);
    assert_eq!(server.service.count(), 0);

    // A machine that is linked with another one since before may renew that link.
    link.service = ANOTHERS.to_owned();
    link.issuer = ANOTHERS.to_owned();
    server.files.set_link(&link).unwrap();
    assert!(takes(&server, ANOTHERS).await);
    assert!(!takes(&server, "https://third.example.org").await);
    config["relayUrl"] = ANOTHERS.into();
    config["relayIssuer"] = OWN.into();
    assert_eq!(server.asks("relay-config", &config).await.status, 400);
    assert_eq!(server.files.link().unwrap().unwrap().issuer, ANOTHERS);
    server.stop().await;
}

#[tokio::test]
async fn the_environment_of_the_server_names_another_service() {
    let own = Place {
        service: ANOTHERS.to_owned(),
        ..Place::read(|_| None).unwrap()
    };
    let half = NoPlace::Missing("TALIA_CONNECT_PAGE_URL");
    for (place, another, talias) in [(Ok(own), 200, 400), (Err(half), 400, 400)] {
        let mut server = Linked::new(ID, &[3; 32], descriptor(ID)).await;
        server.has_ids();
        server.place = Some(place);
        server.start().await;
        for (service, expected) in [(ANOTHERS, another), (OWN, talias)] {
            let answer = server.asks("link-proof", &proof(service)).await;
            assert_eq!(answer.status, expected, "{service}: {answer:?}");
        }
        server.stop().await;
    }
}

#[tokio::test]
async fn a_link_of_an_app_needs_no_sign_in_and_outlives_the_server() {
    let mut server = server().await;
    server.app_links().await;
    let loan = server.loan();
    server.stop().await;
    server.start().await;
    soon("it is lent", || server.loan() == loan).await;
    assert!(!server.path("secrets/connect-sign-in.bin").exists());
    // Its tunnel is looked after as any other.
    let broken = json!({ "body": { "status": "recovery_required" } });
    server.service.answers([broken, given("tunnel-2")]);
    server.clock.advance(MINUTE).await;
    server.service.hears(1).await;
    let id = || server.files.link().unwrap().unwrap().tunnel.unwrap().id;
    let another = || id() == "tunnel-2";
    server.moves_until(LOOK, "another tunnel", another).await;
    server.stop().await;

    // Without the link nobody here can make another, but an app can.
    std::fs::write(server.path("secrets/connect-link.bin"), "{").unwrap();
    server.start().await;
    let told = server.says("failed").await;
    assert!(text(&told["why"]).contains("Switch Talia Connect on again"));
    assert_eq!(server.loan(), None);
    assert_eq!(server.state().await["linked"], false);
    server.app_links().await;
    server.stop().await;
}

#[tokio::test]
async fn a_tunnel_that_does_not_open_is_said_and_tried_again() {
    let mut server = server().await;
    *server.program.lock().unwrap() = None;
    server.service.answers([given("tunnel-1"), ready()]);
    let link = tokio::spawn(server.brings("user_1"));
    soon("it is lent", || server.loan().is_some()).await;
    // For the program to open the tunnel.
    soon("its start is waited for", || server.waited(40 * SECOND) > 0).await;
    server.clock.advance(39 * SECOND).await;
    a_moment().await;
    assert!(!link.is_finished());
    server.clock.advance(SECOND).await;
    let answer = link.await.unwrap();
    assert_eq!(answer.status, 503);
    let status = &answer.json()["endpointRuntimeStatus"];
    assert_eq!(
        (&status["status"], &status["failure"], &status["tunnelId"]),
        (
            &json!("failed"),
            &json!("not-installed"),
            &json!("tunnel-1")
        )
    );
    // The link holds, and the tunnel can still come.
    assert!(server.loan().is_some());
    assert_eq!(server.state().await["linked"], true);

    server.service.answers([given("tunnel-1"), ready()]);
    server.service.got();
    let link = tokio::spawn(server.brings("user_1"));
    server.service.hears(2).await;
    soon("it is lent", || server.loan().is_some()).await;
    let broken = Failure::Program("it does not run here".to_owned());
    server.tunnel_is(State::Failed(broken)).await;
    let status = link.await.unwrap().json()["endpointRuntimeStatus"].clone();
    assert_eq!(status["failure"], "spawn-failed");
    assert!(text(&status["reason"]).contains("it does not run here"));
    server.stop().await;
}

#[tokio::test]
async fn the_users_own_tunnel_stays_as_it_is() {
    let mut server = server().await;
    let own = json!({ "host": "talia.example", "setUpAt": "then" });
    std::fs::create_dir(server.path("tunnel")).unwrap();
    server.write("tunnel/setting.json", &own);
    let answer = server.brings("user_1").await;
    assert_eq!(answer.status, 503, "{answer:?}");
    let why = &answer.json()["endpointRuntimeStatus"]["reason"];
    assert!(text(why).contains("talia tunnel remove"), "{why}");
    assert_eq!((server.user(), server.service.count()), (None, 0));
    // A link without a tunnel is not in its way.
    let mut config = server.config("user_1");
    config["endpointRuntime"] = Value::Null;
    let answer = server.asks("relay-config", &config).await;
    assert_eq!(answer.status, 200);
    server.says("linked").await;
    server.stop().await;
}

/// The service heard of it, and then it cannot be kept.
#[tokio::test]
async fn preferences_change_whole_or_not_at_all() {
    let mut server = server().await;
    server.app_links().await;
    let answer = json!({ "body": { "holdWebhooksWhileOffline": true } });
    let wanted = json!({ "publishAgentActivity": true, "holdWebhooksWhileOffline": true });
    server
        .service
        .answers([held(answer.clone()), answer.clone()]);
    let change = tokio::spawn(server.asks("preferences", &wanted));
    server.service.hears(1).await;
    let file = server.path("connect/preferences.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    server.service.let_go();
    assert_eq!(change.await.unwrap().status, 500);
    let got = server.service.got();
    assert_eq!(paths(&got), ["link-preferences"]);
    assert_eq!(got[0].body, json!({ "holdWebhooksWhileOffline": false }));
    std::fs::remove_dir(&file).unwrap();

    // The end of the link is the end of what was wanted of it.
    server.service.answers([held(answer)]);
    let change = tokio::spawn(server.asks("preferences", &wanted));
    server.service.hears(1).await;
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    server.service.let_go();
    assert_eq!(change.await.unwrap().status, 400);
    let state = server.state().await;
    assert_eq!(state["publishAgentActivity"], false);
    assert_eq!(state["holdWebhooksWhileOffline"], false);
    server.stop().await;
}

/// What a look that the clock has started found. It reads the link on a thread of its own, so it
/// can take longer than any fixed wait on a busy machine.
async fn found(server: &Linked, status: &str) -> Value {
    let looked = async {
        loop {
            let found = server.state().await["reachability"].clone();
            if found["status"] == status {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(20), looked).await;
    waited.unwrap_or_else(|_| panic!("never {status}"))
}

/// Moves the time on until the service is asked for the tunnel.
async fn until_asked(server: &Linked) -> Got {
    let got = std::cell::RefCell::new(Vec::new());
    let asks = || {
        got.borrow_mut().extend(server.service.got());
        paths(&got.borrow()).contains(&"tunnel")
    };
    server.moves_until(MINUTE, "it is asked for", asks).await;
    let mut got = got.into_inner().into_iter();
    got.find(|got| got.path.ends_with("/tunnel")).unwrap()
}

/// Public DNS loses the name of a tunnel that is all right: after five minutes
/// the service is told, and the tunnel stays as it is.
#[tokio::test]
async fn a_name_that_public_dns_lost_is_asked_for_again() {
    let mut server = server().await;
    server.app_links().await;
    let answers = [("tunnel", given("tunnel-1")), ("recovery", ready())];
    server.service.always(answers);
    let loan = server.loan();
    *server.script.endpoint.lock().unwrap() = Endpoint::NoName(Some(false));
    let lost = server.clock.monotonic();
    let asked = until_asked(&server).await;
    assert!(server.clock.monotonic() - lost >= 5 * MINUTE);
    let [_, claims] = opened(text(&asked.body["proof"]));
    assert!(claims.contains(r#""dnsMissing":true"#), "{claims}");
    // The same tunnel with the same token is not started again.
    a_moment().await;
    assert_eq!(server.loan(), loan);
    server.stop().await;
}

/// A tunnel that does not get through though the edge answers is said to be
/// stuck, and the service is asked for it.
#[tokio::test]
async fn a_tunnel_that_is_stuck_is_named_and_asked_for_again() {
    let mut server = server().await;
    server.app_links().await;
    let answers = [("tunnel", given("tunnel-1")), ("recovery", ready())];
    server.service.always(answers);
    let loan = server.loan();
    *server.program.lock().unwrap() = runs(0);
    server.tunnel_is(State::NoConnection).await;
    for _ in 0..2 {
        server.clock.advance(MINUTE).await;
        a_moment().await;
    }
    // A connection that comes and goes between two checks starts the time anew.
    *server.program.lock().unwrap() = runs(4);
    server.tunnel_is(State::Connected).await;
    a_moment().await;
    *server.program.lock().unwrap() = runs(0);
    let stuck = server.clock.monotonic();
    server.tunnel_is(State::NoConnection).await;
    let asked = until_asked(&server).await;
    assert!(server.clock.monotonic() - stuck >= 3 * MINUTE);
    let [_, claims] = opened(text(&asked.body["proof"]));
    assert!(!claims.contains("dnsMissing"), "{claims}");
    let state = server.state().await;
    let reason = text(&state["reachability"]["reason"]);
    assert!(reason.ends_with("for over 3 minutes."), "{reason}");
    a_moment().await;
    assert_eq!(server.loan(), loan);
    server.stop().await;
}

/// A service that answers a stuck tunnel with another one has it lent, and one
/// that says no changes nothing and is not asked again at once.
#[tokio::test]
async fn what_the_service_answers_to_a_stuck_tunnel_is_taken() {
    let no = refused(403, "RelayEnvironmentLinkProofInvalidError", &json!({}));
    for (answer, another) in [(given("tunnel-2"), true), (no, false)] {
        let mut server = server().await;
        server.app_links().await;
        let answers = [("tunnel", answer), ("recovery", ready())];
        server.service.always(answers);
        let loan = server.loan();
        *server.program.lock().unwrap() = runs(0);
        server.tunnel_is(State::NoConnection).await;
        until_asked(&server).await;
        let tunnel = || server.files.link().unwrap().unwrap().tunnel.unwrap().id;
        if another {
            soon("the other one is lent", || {
                server.loan().is_some() && server.loan() != loan
            })
            .await;
            assert_eq!(tunnel(), "tunnel-2");
        } else {
            for _ in 0..20 {
                server.clock.advance(MINUTE).await;
                a_moment().await;
            }
            assert!(!paths(&server.service.got()).contains(&"tunnel"));
            assert_eq!((server.loan(), tunnel()), (loan, "tunnel-1".to_owned()));
            assert!(!server.files.link().unwrap().unwrap().revoked);
        }
        server.stop().await;
    }
}

#[tokio::test]
async fn the_tunnel_is_checked_by_itself() {
    let mut server = server().await;
    server.app_links().await;
    let state = server.state().await;
    assert_eq!(state["tunnelHostname"], HOST);
    assert_eq!(state.get("reachability"), None);

    // A new name is waited for before it is used.
    let names = [false, false, true];
    server.script.names.lock().unwrap().extend(names);
    let unknown = || server.script.names.lock().unwrap().len();
    // Once the tunnel has settled.
    let looked = || unknown() == 2;
    server.moves_until(SECOND, "a look", looked).await;
    a_moment().await;
    server.clock.advance(SECOND).await;
    soon("another", || unknown() == 1).await;
    a_moment().await;
    server.clock.advance(SECOND).await;
    soon("it is known", || unknown() == 0).await;
    let first = found(&server, "unreachable").await;
    assert_eq!(first["cause"], "timeout");

    *server.script.endpoint.lock().unwrap() = Endpoint::Status {
        status: 200,
        cloudflare: None,
    };
    server.clock.advance(5 * MINUTE).await;
    let second = found(&server, "reachable").await;
    assert_eq!(second["readyConnections"], 4);

    // Nothing is told of a tunnel that is not there any more.
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    assert_eq!(server.state().await.get("reachability"), None);
    let found = server.asks("reachability", &Value::Null).await.json();
    assert_eq!(found["cause"], "not_linked");
    server.stop().await;
}

#[tokio::test]
async fn what_is_secret_stays_in_its_file() {
    use std::os::unix::fs::PermissionsExt as _;

    let mut server = server().await;
    let no = json!({ "status": 403, "body": "the-credential-of-user_1 and the-run-token" });
    server.service.answers([given("tunnel-1"), no]);
    let answer = server.brings("user_1").await;
    assert_eq!(answer.status, 403);
    let state = server.state().await.to_string();
    let told = server.status().to_string();
    for text in [&answer.body, &state, &told] {
        for secret in ["the-credential", "the-run-token", "BEGIN PUBLIC KEY"] {
            assert!(!text.contains(secret), "{text}");
        }
    }
    let file = server.path("secrets/connect-link.bin");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // What the app said the token is, is not kept: the service's own is.
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("the-run-token")
    );
    let token = std::fs::read_to_string(server.files.tunnel_token()).unwrap();
    assert!(!token.contains("the-run-token"));
    server.stop().await;
}
