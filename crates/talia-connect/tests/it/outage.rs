//! What this machine says of an account service that does not answer it, to `talia-auth`, which
//! lets devices in by that.

use std::time::Duration;

use serde_json::{Value, json};
use talia_app::{EnvironmentCapabilities, Registry};
use talia_auth::ConnectOutage;
use talia_connect::command::Command;
use talia_connect::{ConnectFeature, Link};
use talia_prims::{DateTimeUtc, SystemRandom};
use talia_store::Store;

use crate::apps::{HOST, MINUTE, server as machine};
use crate::commands::Person;
use crate::endings::passes;
use crate::linking::{self, refused};
use crate::looks::{WELL, a_server, run, started};
use crate::questions::{link, recorded, sent, server as asked};
use crate::service::{Linked, soon};
use crate::support::{START, Script};

/// How long an answer counts.
const FRESH: Duration = Duration::from_secs(5);

fn outage(script: &Script) -> &dyn ConnectOutage {
    let outage = script.outage.get().unwrap().get();
    &**outage.expect("it is provided")
}

fn linked_by(server: &Linked) -> Option<Option<String>> {
    server.script.linked_by.lock().unwrap().last().cloned()
}

#[tokio::test]
async fn only_silence_and_a_broken_service_count_as_out() {
    let mut server = machine().await;
    let script = server.script.clone();
    let outage = outage(&script);
    assert_eq!(outage.link().await, None);
    assert!(!outage.is_out().await, "there is nothing to be out");
    assert_eq!(server.service.count(), 0);

    server.app_links().await;
    assert!(outage.link().await.is_some());
    for (answer, is_out) in [
        (json!({ "body": { "ok": true } }), false),
        // As a sign-in of a network says it, and one that sends there.
        (json!({ "body": "Welcome to our hotel" }), false),
        (
            json!({ "status": 302, "headers": { "location": "/health" } }),
            false,
        ),
        (json!({ "status": 401 }), false),
        (json!({ "status": 404 }), false),
        (json!({ "status": 429 }), false),
        (json!({ "status": 500 }), true),
        (json!({ "status": 503 }), true),
        (json!({ "status": 522 }), true),
    ] {
        server.clock.advance(FRESH).await;
        server.service.answers([answer.clone()]);
        assert_eq!(outage.is_out().await, is_out, "{answer}");
        let got = server.service.got();
        let asked: Vec<_> = got.iter().map(|got| (&*got.method, &*got.path)).collect();
        assert_eq!(asked, [("GET", "/health")], "{answer}");
        assert_eq!(got[0].authorization, None, "it is told of nobody");
    }

    // Many who ask at once are one question, and so is whoever asks soon after. The next is another.
    server.clock.advance(FRESH).await;
    server
        .service
        .answers([json!({ "status": 503, "held": true }), json!({})]);
    let (one, two, ()) = tokio::join!(outage.is_out(), outage.is_out(), async {
        assert_eq!(server.service.hears(1).await.len(), 1);
        server.service.let_go();
    });
    assert!(one && two);
    for _ in 0..20 {
        assert!(outage.is_out().await);
    }
    server.clock.advance(FRESH - Duration::from_millis(1)).await;
    assert!(outage.is_out().await);
    assert_eq!(server.service.count(), 0, "nobody asked a second time");
    server.clock.advance(Duration::from_millis(1)).await;
    assert!(!outage.is_out().await);
    assert!(!outage.is_out().await, "the other answer holds as long");
    assert_eq!(server.service.got().len(), 1);
    // The clock of the machine was set: nobody knows how old that answer is.
    let now = DateTimeUtc::now(&server.clock).millis();
    server.clock.set_millis(now - 1).await;
    server.service.answers([json!({ "status": 503 })]);
    assert!(outage.is_out().await);
    assert_eq!(server.service.got().len(), 1);

    // Nobody listens there.
    let link = server.files.link().unwrap().unwrap();
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let away = Link {
        service: address,
        ..link
    };
    server.files.set_link(&away).unwrap();
    assert!(outage.is_out().await);
    server.stop().await;
}

/// A full line makes an answer late, and whoever has a session here can fill it.
#[tokio::test]
async fn silence_counts_only_after_a_second_question() {
    // How long the service is asked a second time after the first, and how long both are waited for.
    const FIRST: Duration = Duration::from_secs(4);
    const SECOND: Duration = Duration::from_secs(6);
    let mut server = machine().await;
    server.app_links().await;
    let script = server.script.clone();
    let outage = outage(&script);
    let late = |status: u16| json!({ "status": status, "held": true });
    let soon = |status: u16| json!({ "status": status });
    // Both are late, and the first of them comes after all.
    server.service.answers([late(200), late(200)]);
    let waiting = async {
        server.service.hears(1).await;
        server.clock.advance(FIRST).await;
        server.service.hears(1).await;
        server
            .clock
            .advance(SECOND - Duration::from_millis(1))
            .await;
        server.service.let_go();
    };
    let (is_out, ()) = tokio::join!(outage.is_out(), waiting);
    assert!(!is_out, "the first was answered");
    server.clock.advance(FRESH).await;

    for (answers, is_out, what) in [
        ([late(200), soon(200)], false, "late once, and then there"),
        ([late(200), soon(401)], false, "a no is an answer"),
        ([late(200), soon(503)], true, "late once, and then broken"),
    ] {
        server.service.answers(answers);
        let waiting = async {
            server.service.hears(1).await;
            server.clock.advance(FIRST).await;
            assert_eq!(server.service.hears(1).await[0].path, "/health", "{what}");
        };
        let (found, ()) = tokio::join!(outage.is_out(), waiting);
        assert_eq!(found, is_out, "{what}");
        server.clock.advance(FRESH).await;
    }

    // Neither comes. Whoever asks meanwhile waits for the same.
    server.service.answers([late(200), late(200)]);
    let waiting = async {
        server.service.hears(1).await;
        server.clock.advance(FIRST).await;
        server.service.hears(1).await;
        server.clock.advance(SECOND).await;
    };
    let (one, two, ()) = tokio::join!(outage.is_out(), outage.is_out(), waiting);
    assert!(one && two, "late twice");
    assert_eq!(server.service.count(), 0, "there is no third question");
    server.stop().await;
}

/// The name that a code is made for is the one that is compared later, and tells of every no.
#[tokio::test]
async fn a_link_has_one_name_until_it_ends() {
    let recorded = recorded();
    let server = asked(&recorded).await;
    let outage = outage(&server.script);
    let made = link(&recorded);
    server.files.set_link(&made).unwrap();
    assert_eq!(outage.link().await, None, "nobody wants it any more");
    let folder = server.secrets().join("../connect");
    std::fs::create_dir_all(&folder).unwrap();
    let wish = json!({ "since": "then" }).to_string();
    std::fs::write(folder.join("wanted.json"), wish).unwrap();

    let name = outage.link().await.expect("a link");
    let steps = recorded["steps"].as_array().unwrap();
    let step = steps.iter().find(|step| step["note"] == "mint: good");
    let ahead = step.unwrap()["at"].as_i64().unwrap() - START;
    let ahead = Duration::from_millis(ahead.try_into().unwrap());
    server.clock.advance(ahead).await;
    sent(&server, &recorded, "mint: good").await;
    assert_eq!(
        *server.script.asked_by.lock().unwrap(),
        std::slice::from_ref(&name)
    );

    // Another tunnel is the same link.
    for (other, is_same) in [
        (
            Link {
                host: None,
                ..made.clone()
            },
            true,
        ),
        (
            Link {
                user: "user_2".to_owned(),
                ..made.clone()
            },
            false,
        ),
        (
            Link {
                wish: "later".to_owned(),
                ..made.clone()
            },
            false,
        ),
        (
            Link {
                service: "https://b.example".to_owned(),
                ..made.clone()
            },
            false,
        ),
    ] {
        server.files.set_link(&other).unwrap();
        assert_eq!(outage.link().await == Some(name.clone()), is_same);
    }
    let revoked = Link {
        revoked: true,
        ..made
    };
    server.files.set_link(&revoked).unwrap();
    assert_eq!(outage.link().await, None);
}

#[tokio::test]
async fn every_change_of_the_link_is_told_at_once() {
    let recorded = linking::recorded();
    let mut server = linking::linked(&recorded).await;
    let name = outage(&server.script).link().await;
    assert!(name.is_some());
    soon("the link is told", || {
        linked_by(&server) == Some(name.clone())
    })
    .await;
    let all = server.script.linked_by.lock().unwrap().clone();
    assert_eq!(all[0], None, "what was left of before the start ends");

    // The service says that this machine is not in the account.
    server.has_ids();
    let gone = refused(401, "RelayAuthInvalidError", &json!({ "reason": "x" }));
    server.service.answers([gone]);
    passes(&server, MINUTE).await;
    soon("the no is told", || linked_by(&server) == Some(None)).await;
    assert_eq!(outage(&server.script).link().await, None);
    server.stop().await;
}

#[test]
fn an_app_is_told_that_this_server_can_do_it() {
    let mut app = Registry::new();
    app.add(&ConnectFeature::new(std::sync::Arc::new(SystemRandom)));
    let announced = &app.slot::<EnvironmentCapabilities>().0;
    for name in ["connectOutageRenewal", "connectOutageTunnel"] {
        assert_eq!(announced.get(name), Some(&true.into()), "{name}");
    }
}

/// A session that goes on without the service, as `talia-auth` writes it down.
async fn goes_on(store: &Store, minutes: i64) {
    let time = |millis: i64| DateTimeUtc::from_millis(millis).unwrap().format_iso();
    let (issued, expires) = (time(START), time(START + minutes * 60_000));
    let ends_at = START + minutes * 60_000;
    let done = store.write(move |tx| -> Result<(), talia_store::Error> {
        tx.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS talia_connect_yes (id TEXT NOT NULL PRIMARY KEY, \
             link TEXT NOT NULL, said_at INTEGER NOT NULL, ends_at INTEGER); \
             CREATE TABLE IF NOT EXISTS talia_connect_clock (one INTEGER NOT NULL PRIMARY KEY \
             CHECK (one = 1), seen INTEGER NOT NULL, ahead INTEGER NOT NULL); \
             INSERT INTO auth_sessions (session_id, subject, scopes, method, client_label, \
             client_device_type, issued_at, expires_at) VALUES ('one', 'cloud-connect', '[]', \
             'dpop-access-token', 'A laptop', 'desktop', '{issued}', '{expires}'); \
             INSERT INTO talia_connect_yes VALUES ('one', 'a link', {START}, {ends_at});"
        ))?;
        Ok(())
    });
    done.await.unwrap();
}

#[tokio::test]
async fn the_status_says_who_is_let_in_without_the_service_and_until_when() {
    let mut server = a_server(WELL).await;
    let link = json!({
        "service": server.service.address, "issuer": server.service.address, "user": "user_1",
        "credential": "the-credential", "serviceKey": "a key", "host": HOST,
        "tunnel": { "id": "tunnel-1", "port": 3773, "since": "then" }, "wish": "before",
        "revoked": false,
    });
    server.write("secrets/connect-link.bin", &link);
    let listens = started(&mut server).await;
    let status = async |json| {
        let said = run(&server, Person::default(), Command::Status { json }).await;
        said.unwrap()
    };
    let none: Value = serde_json::from_str(&status(true).await).unwrap();
    assert_eq!(none["letInWithoutConnect"], json!([]));
    assert!(!status(false).await.contains("lets them in by itself"));

    goes_on(&listens.store, 60 * 12).await;
    let until = DateTimeUtc::from_millis(START + 24 * 3_600_000).unwrap();
    let some: Value = serde_json::from_str(&status(true).await).unwrap();
    let expected = json!([{ "device": "A laptop", "until": until.format_iso() }]);
    assert_eq!(some["letInWithoutConnect"], expected);
    let words = status(false).await;
    let line = format!("A laptop, until {until} at the latest");
    assert!(words.contains(&line), "{words}");
    server.stop().await;
}
