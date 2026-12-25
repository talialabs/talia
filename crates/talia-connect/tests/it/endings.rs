//! What goes wrong while a link is made, held or ended: files that cannot be
//! written or read, somebody who changes their mind, a wrong clock.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use talia_tunnel::State;

use crate::linking::{answers_of, given, like, linked, paths, play, recorded, refused, text};
use crate::service::{LOOK, Linked, a_moment, soon};

const MINUTE: Duration = Duration::from_secs(60);
const LINKS: &str = "link: a challenge that is not a note";

/// Time in steps in which the server can also do something.
async fn passes(server: &Linked, long: Duration) {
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
    mode(&secrets, 0o700);
    passes(&server, LOOK).await;
    assert!(server.files.link().unwrap().unwrap().revoked);
    assert_eq!(server.loan(), None);
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn a_machine_that_is_let_go_while_it_is_linked_is_taken_out_again() {
    let recorded = recorded();
    let mut server = like(&recorded).await;
    server.has_ids();
    let mut answers = answers_of(&recorded, LINKS);
    answers[1]["held"] = true.into();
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
    assert_eq!(server.files.link().unwrap().map(|link| link.host), None);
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

#[tokio::test]
async fn a_wrong_clock_does_not_close_the_way_in() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    server.has_ids();
    server.tunnel_is(State::Connected).await;
    let mut gone = refused(401, "RelayAuthInvalidError", &json!({ "reason": "x" }));
    gone["headers"] = json!({ "date": "Fri, 02 Jan 2026 02:04:05 GMT" });
    server.service.answers([gone]);
    passes(&server, MINUTE).await;
    assert_eq!(paths(&server.service.hears(1).await), ["recovery"]);
    let told = server.says("retrying").await;
    assert!(text(&told["why"]).contains("clock is 6"), "{told}");
    assert!(server.loan().is_some());
    assert!(!server.files.link().unwrap().unwrap().revoked);

    let ready = json!({ "body": { "status": "ready" } });
    server.service.answers([ready]);
    passes(&server, 2 * LOOK).await;
    server.service.hears(1).await;
    server.clock.advance(LOOK).await;
    server.says("open").await;
    server.stop().await;
}

#[tokio::test]
async fn another_account_ends_the_link_with_the_one_before() {
    let recorded = recorded();
    let mut server = linked(&recorded).await;
    let first = server.loan();
    // The same one: it leads here until there is another link.
    server.connect_as("again", Some("user_recorded"));
    server.clock.advance(LOOK).await;
    server.service.hears(1).await;
    let told = server.says("retrying").await;
    let open = "Until there is another link, https://prod-0123456789.connect.example leads here.";
    assert!(text(&told["why"]).contains(open), "{told}");
    assert_eq!(server.loan(), first);

    let full = json!({ "maxTunnels": 3 });
    let full = refused(403, "RelayEnvironmentLinkLimitExceededError", &full);
    server.service.answers([full]);
    server.connect_as("another", Some("user_another"));
    server.clock.advance(LOOK).await;
    server.service.hears(1).await;
    let told = server.says("failed").await;
    assert!(!text(&told["why"]).contains("Until"), "{told}");
    assert_eq!(server.loan(), None);
    assert!(server.files.link().unwrap().is_none());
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
