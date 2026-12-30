//! What goes wrong while a link is made, held or ended: files that cannot be
//! written or read, somebody who changes their mind, a wrong clock.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use talia_tunnel::State;

use crate::linking::{
    answers_of, given, like, linked, opened, paths, play, recorded, refused, text,
};
use crate::service::{LOOK, Linked, a_moment, soon};

const MINUTE: Duration = Duration::from_secs(60);
const LINKS: &str = "link: a challenge that is not a note";

/// Time in steps in which the server can also do something.
pub async fn passes(server: &Linked, long: Duration) {
    let mut passed = Duration::ZERO;
    while passed < long {
        server.clock.advance(LOOK).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
        passed += LOOK;
    }
    a_moment().await;
}

fn unwish(server: &Linked) {
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
}

fn hold(mut answer: Value) -> Value {
    answer["held"] = true.into();
    answer
}

#[tokio::test]
async fn a_link_that_cannot_be_kept_is_not_made_again_at_once() {
    let recorded = recorded();
    let mut server = like(&recorded).await;
    // Nothing takes the place of a folder that has something in it.
    let there = server.path("secrets/connect-tunnel-token.bin");
    std::fs::create_dir_all(there.join("in the way")).unwrap();
    play(&server, &recorded, LINKS);
    server.start().await;
    server.service.hears(2).await;
    let told = server.says("failed").await;
    assert!(
        text(&told["why"]).contains("connect-tunnel-token"),
        "{told}"
    );
    passes(&server, 2 * MINUTE - 3 * LOOK).await;
    assert_eq!(server.service.count(), 0);
    play(&server, &recorded, LINKS);
    passes(&server, 3 * LOOK).await;
    assert_eq!(server.service.hears(2).await.len(), 2);
    passes(&server, 4 * MINUTE - 3 * LOOK).await;
    assert_eq!(server.service.count(), 0);

    std::fs::remove_dir_all(there).unwrap();
    play(&server, &recorded, LINKS);
    passes(&server, 3 * LOOK).await;
    server.says("opening").await;
    server.stop().await;
}

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn a_link_that_is_gone_stays_closed_when_that_cannot_be_written() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    let secrets = server.path("secrets");
    mode(&secrets, 0o500);
    if std::fs::write(secrets.join("root can"), "").is_ok() {
        return;
    }
    server.has_ids();
    let gone = refused(401, "RelayAuthInvalidError", &json!({ "reason": "x" }));
    server.service.answers([gone]);
    passes(&server, MINUTE).await;
    assert_eq!(paths(&server.service.hears(1).await), ["recovery"]);
    for _ in 0..3 {
        passes(&server, 2 * LOOK).await;
        assert_eq!(server.loan(), None);
    }
    let told = server.says("failed").await;
    assert!(
        text(&told["why"]).contains("taken out of the account"),
        "{told}"
    );
    assert!(!server.files.link().unwrap().unwrap().revoked);

    // Nor does it open while another one is made.
    server.connect("again");
    passes(&server, 3 * LOOK).await;
    assert_eq!(server.service.hears(1).await[0].method, "POST");
    server.says("retrying").await;
    assert_eq!(server.loan(), None);
    mode(&secrets, 0o700);
    passes(&server, 2 * LOOK).await;
    server.service.got();
    let written = || server.files.link().unwrap().unwrap().revoked;
    server
        .moves_until(LOOK, "that is written down", written)
        .await;
    assert_eq!(server.loan(), None);
    server.stop().await;
}

#[tokio::test]
async fn a_machine_that_is_let_go_while_it_is_linked_is_taken_out_again() {
    let recorded = recorded();
    let mut server = like(&recorded).await;
    server.has_ids();
    let mut answers = answers_of(&recorded, LINKS);
    answers[1]["held"] = true.into();
    // The first time the service is not there.
    answers.push(refused(503, "RelayInternalError", &json!({})));
    answers.push(json!({ "body": { "ok": true } }));
    server.service.answers(answers);
    server.start().await;
    server.service.hears(2).await;
    server.says("linking").await;

    // `talia connect unlink` waits for this, and then asks the account, which
    // does not have the machine yet.
    unwish(&server);
    server.clock.advance(LOOK).await;
    soon("nothing is told", || server.status() == Value::Null).await;
    assert_eq!(server.service.count(), 0);
    server.service.let_go();
    let got = server.service.hears(1).await;
    assert_eq!(got[0].method, "DELETE");
    let id = text(&recorded["environmentId"]);
    assert_eq!(got[0].path, format!("/v1/client/environment-links/{id}"));
    let bearer = Some("Bearer the-access-token");
    assert_eq!(got[0].authorization.as_deref(), bearer);
    passes(&server, 3 * LOOK).await;
    assert_eq!(server.service.hears(1).await[0].method, "DELETE");
    passes(&server, 3 * LOOK).await;
    assert_eq!(server.files.link().unwrap().map(|link| link.user), None);
    assert_eq!(server.loan(), None);
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn the_way_in_does_not_wait_for_a_repair() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let recovery = json!({ "body": { "status": "recovery_required" } });
    server.service.answers([recovery, hold(given("tunnel-2"))]);
    server.tunnel_is(State::Connected).await;
    passes(&server, MINUTE + LOOK).await;
    let got = server.service.hears(2).await;
    assert_eq!(paths(&got), ["recovery", "tunnel"]);
    assert!(server.loan().is_some(), "it is open until there is another");

    unwish(&server);
    server.clock.advance(LOOK).await;
    soon("the tunnel is ended", || server.loan().is_none()).await;
    soon("the link is gone", || {
        server.files.link().unwrap().is_none()
    })
    .await;
    server.service.let_go();
    passes(&server, 3 * LOOK).await;
    assert!(server.files.link().unwrap().is_none());
    assert_eq!(server.loan(), None);
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn a_link_that_nobody_can_read_is_no_link() {
    let recorded = recorded();
    let mut server = like(&recorded).await;
    let link = server.path("secrets/connect-link.bin");
    std::fs::write(&link, "half a li").unwrap();
    play(&server, &recorded, LINKS);
    server.start().await;
    server.service.hears(2).await;
    server.says("opening").await;
    assert_eq!(server.files.link().unwrap().unwrap().wish, "then");

    std::fs::write(&link, "half a li").unwrap();
    unwish(&server);
    server.clock.advance(LOOK).await;
    soon("the link is gone", || !link.exists()).await;
    assert_eq!(server.loan(), None);
    server.stop().await;
}

/// Without the key nothing can be asked of the service, but let go.
#[tokio::test]
async fn a_machine_with_a_damaged_key_can_be_let_go() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.stop().await;
    std::fs::write(server.path("secrets/connect-key.bin"), "short").unwrap();
    server.start().await;
    soon("the tunnel", || server.loan().is_some()).await;
    unwish(&server);
    server.clock.advance(LOOK).await;
    soon("the link is gone", || {
        server.files.link().unwrap().is_none()
    })
    .await;
    assert_eq!(server.loan(), None);
    server.stop().await;
}

/// The service does not believe a note that is too old or too new, and says the
/// same as when the machine is gone.
fn unbelieved(there: &str) -> Value {
    let mut gone = refused(401, "RelayAuthInvalidError", &json!({ "reason": "x" }));
    gone["headers"] = json!({ "date": there });
    gone
}

fn ready() -> Value {
    json!({ "body": { "status": "ready" } })
}

#[tokio::test]
async fn a_wrong_clock_does_not_close_the_way_in() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    server.tunnel_is(State::Connected).await;
    // The test's time is an hour later. With the time from there the note is good.
    let there = "Fri, 02 Jan 2026 02:04:05 GMT";
    server.service.answers([unbelieved(there), ready()]);
    passes(&server, MINUTE).await;
    let got = server.service.hears(2).await;
    assert_eq!(paths(&got), ["recovery", "recovery"]);
    let [_, claims] = opened(text(&got[1].body["proof"]));
    let claims: Value = serde_json::from_str(&claims).unwrap();
    assert_eq!(claims["iat"], 1_767_319_445);
    let told = server.says("retrying").await;
    assert!(text(&told["why"]).contains("clock is 6"), "{told}");
    assert!(server.loan().is_some());
    assert!(!server.files.link().unwrap().unwrap().revoked);

    // It is put right.
    server.service.answers([ready()]);
    passes(&server, 7 * MINUTE).await;
    assert_eq!(server.service.hears(1).await.len(), 1);
    server.says("open").await;
    server.stop().await;
}

#[tokio::test]
async fn a_wrong_clock_does_not_keep_the_way_in_open() {
    let recorded = recorded();
    // An hour, and so little that the note could still have been good.
    for there in [
        "Fri, 02 Jan 2026 02:04:05 GMT",
        "Fri, 02 Jan 2026 03:06:35 GMT",
    ] {
        let mut server = linked(&recorded).await;
        server.has_ids();
        server.tunnel_is(State::Connected).await;
        let gone = || unbelieved(there);
        server.service.answers([gone(), gone()]);
        passes(&server, MINUTE + LOOK).await;
        assert_eq!(server.service.hears(2).await.len(), 2);
        let told = server.says("failed").await;
        assert!(text(&told["why"]).contains("taken out"), "{told}");
        assert_eq!(server.loan(), None);
        assert!(server.files.link().unwrap().unwrap().revoked);
        server.stop().await;
    }
}

fn full() -> Value {
    let full = json!({ "maxTunnels": 5 });
    refused(403, "RelayEnvironmentLinkLimitExceededError", &full)
}

const UNTIL: &str = "Until there is another link, https://prod-0123456789.connect.example leads";

#[tokio::test]
async fn another_account_ends_the_link_with_the_one_before() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    let first = server.loan();
    server.tunnel_is(State::Connected).await;
    // That was one more look, which must not fall together with the next.
    server.says("open").await;
    // The same one: it leads here until there is another link.
    server.connect_as("again", Some("user_recorded"));
    server.clock.advance(LOOK).await;
    server.service.hears(1).await;
    let told = server.says("retrying").await;
    assert!(text(&told["why"]).contains(UNTIL), "{told}");
    assert_eq!(server.loan(), first);

    server.service.answers([full()]);
    server.connect_as("another", Some("user_another"));
    server.clock.advance(LOOK).await;
    server.service.hears(1).await;
    let told = server.says("failed").await;
    assert!(!text(&told["why"]).contains("Until"), "{told}");
    assert_eq!(server.loan(), None);
    assert!(server.files.link().unwrap().is_none());
    server.stop().await;
}

/// The link before stays when there is no new one, but not without a question.
#[tokio::test]
async fn a_link_that_waits_for_another_is_still_asked_about() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let first = server.loan();
    server.tunnel_is(State::Connected).await;
    server.service.always([("recovery", ready())]);
    server.service.answers([full()]);
    server.connect_as("again", Some("user_recorded"));
    server.clock.advance(LOOK).await;
    server.service.hears(1).await;
    let told = server.says("failed").await;
    assert!(text(&told["why"]).contains("5 machines already"), "{told}");
    assert!(text(&told["why"]).contains(UNTIL), "{told}");
    passes(&server, MINUTE).await;
    assert_eq!(paths(&server.service.hears(1).await), ["recovery"]);
    assert_eq!(server.loan(), first);

    // Its tunnel is repaired as any other.
    let broken = json!({ "body": { "status": "recovery_required" } });
    server.service.answers([broken, given("tunnel-2")]);
    server.clock.advance(75 * MINUTE).await;
    let link = || server.files.link().unwrap().unwrap();
    soon("another tunnel", || link().tunnel.unwrap().id == "tunnel-2").await;
    let got = server.service.got();
    assert_eq!(paths(&got)[..2], ["recovery", "tunnel"]);
    assert_eq!(link().wish, "then");
    let says = |what: &str| text(&server.status()["why"]).contains(what);
    server.tunnel_is(State::Connected).await;
    passes(&server, 2 * LOOK).await;
    assert!(says("5 machines already") && says(UNTIL));

    // And then somebody takes the machine out of the account.
    let gone = refused(401, "RelayAuthInvalidError", &json!({ "reason": "x" }));
    server.service.always([("recovery", gone)]);
    server.clock.advance(75 * MINUTE).await;
    soon("the tunnel is ended", || server.loan().is_none()).await;
    soon("that is written down", || link().revoked).await;
    passes(&server, 2 * LOOK).await;
    assert_eq!(server.loan(), None);
    assert!(says("5 machines already") && !says("Until"));
    server.stop().await;
}

/// `talia connect` was refused, and then somebody else only signs in.
#[tokio::test]
async fn signing_in_alone_does_not_end_a_link() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let first = server.loan();
    server.tunnel_is(State::Connected).await;
    server.says("open").await;
    server.service.always([("recovery", ready())]);
    server.service.answers([full(), full()]);
    server.connect_as("again", Some("user_recorded"));
    server.clock.advance(LOOK).await;
    server.says("failed").await;
    server.connect_as("again", Some("user_another"));
    passes(&server, 3 * LOOK).await;
    assert_eq!(server.loan(), first);
    assert!(server.files.link().unwrap().is_some());

    server.connect_as("now", Some("user_another"));
    passes(&server, LOOK).await;
    soon("the tunnel is ended", || server.loan().is_none()).await;
    assert!(server.files.link().unwrap().is_none());
    server.stop().await;
}

/// `unlink` waits until nothing is told any more.
#[tokio::test]
async fn letting_go_does_not_wait_for_the_repair_of_a_former_link() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    server.tunnel_is(State::Connected).await;
    server.says("open").await;
    let broken = json!({ "body": { "status": "recovery_required" } });
    server
        .service
        .always([("recovery", broken), ("tunnel", hold(given("tunnel-2")))]);
    server.service.answers([full()]);
    server.connect_as("again", Some("user_recorded"));
    server.clock.advance(LOOK).await;
    server.says("failed").await;
    passes(&server, MINUTE + LOOK).await;
    assert_eq!(
        paths(&server.service.hears(3).await)[1..],
        ["recovery", "tunnel"]
    );

    unwish(&server);
    server.clock.advance(LOOK).await;
    soon("nothing is told", || server.status() == Value::Null).await;
    assert_eq!(server.loan(), None);
    assert!(server.files.link().unwrap().is_none());
    server.service.let_go();
    passes(&server, 2 * LOOK).await;
    assert_eq!(server.status(), Value::Null);
    assert!(server.files.link().unwrap().is_none());
    server.stop().await;
}

#[tokio::test]
async fn another_account_does_not_wait_for_what_the_one_before_began() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let mut answers = answers_of(&recorded, LINKS);
    answers[1]["held"] = true.into();
    answers.push(json!({ "body": { "ok": true } }));
    answers.push(full());
    server.service.answers(answers);
    server.connect_as("again", Some("user_recorded"));
    server.clock.advance(LOOK).await;
    server.service.hears(2).await;
    assert!(server.loan().is_some());

    server.connect_as("another", Some("user_another"));
    server.clock.advance(LOOK).await;
    soon("the tunnel is ended", || server.loan().is_none()).await;
    soon("the link is gone", || {
        server.files.link().unwrap().is_none()
    })
    .await;
    // What the service made for the first account goes again.
    server.service.let_go();
    assert_eq!(server.service.hears(1).await[0].method, "DELETE");
    passes(&server, 2 * LOOK).await;
    let told = server.says("failed").await;
    assert_eq!(told["wish"], "another");
    assert_eq!(server.loan(), None);
    server.stop().await;
}

/// `unlink` waits for the link to be gone, and says so if it is not.
#[tokio::test]
async fn a_link_that_leads_nowhere_does_not_wait_for_another_one() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let mut link = server.files.link().unwrap().unwrap();
    link.revoked = true;
    server.stop().await;
    server.files.set_link(&link).unwrap();
    server.connect("again");
    server.start().await;
    let mut answers = answers_of(&recorded, LINKS);
    answers[1]["held"] = true.into();
    answers.push(json!({ "body": { "ok": true } }));
    server.service.answers(answers);
    passes(&server, MINUTE / 2).await;
    server.service.hears(2).await;
    assert_eq!(server.loan(), None);

    unwish(&server);
    server.clock.advance(LOOK).await;
    soon("the link is gone", || {
        server.files.link().unwrap().is_none()
    })
    .await;
    soon("nothing is told", || server.status() == Value::Null).await;
    server.service.let_go();
    assert_eq!(server.service.hears(1).await[0].method, "DELETE");
    server.stop().await;
}

/// The service says of each new tunnel that it is no good.
#[tokio::test]
async fn a_tunnel_that_is_never_good_is_repaired_less_and_less_often() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    let broken = json!({ "body": { "status": "recovery_required" } });
    let another = given("tunnel-2");
    server
        .service
        .always([("recovery", broken), ("tunnel", another)]);
    let mut repairs = 0;
    for _ in 0..180 {
        server.tunnel_is(State::Connected).await;
        server.clock.advance(10 * LOOK).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        let got = server.service.got();
        repairs += paths(&got).iter().filter(|path| **path == "tunnel").count();
    }
    // After 1, 2, 4, 8, 16 and 30 minutes.
    assert!((4..=6).contains(&repairs), "{repairs}");
    server.stop().await;
}
