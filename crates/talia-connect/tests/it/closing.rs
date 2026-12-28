//! Who ends a link means it: nothing from before that opens the machine again,
//! and nobody hears that it is closed before it is.

use serde_json::{Value, json};
use talia_connect::Tunnel;
use talia_connect::command::Command;
use talia_store::{OwnerLock, StateDir};
use talia_tunnel::State;

use crate::apps::{MINUTE, SECOND, held, ready, server};
use crate::commands::{Person, nothing_typed, told};
use crate::linking::{answers_of, given, paths, recorded, text};
use crate::service::{LOOK, Linked, a_moment, soon};

const MADE: &str = "link: a challenge that is not a note";

/// As `talia connect unlink` of an older talia does it, which leaves no other
/// trace, while a newer server runs.
fn commands_unlink(server: &Linked) {
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
    let _ = std::fs::remove_file(server.path("connect/preferences.json"));
}

/// Nothing opens it, however long that takes.
async fn stays_closed(server: &Linked) {
    for _ in 0..4 {
        server.clock.advance(LOOK).await;
        a_moment().await;
        assert_eq!((server.user(), server.loan()), (None, None));
    }
    for file in ["connect/wanted.json", "secrets/connect-tunnel-token.bin"] {
        assert!(!server.path(file).exists(), "{file}");
    }
    // What `talia connect unlink` waits for.
    assert_eq!(server.status(), Value::Null);
}

fn has_token(server: &Linked) -> bool {
    server.path("secrets/connect-tunnel-token.bin").exists()
}

fn said(status: &Value) -> &str {
    text(&status["why"])
}

/// The app gave up, and somebody tried again. Then came the command.
#[tokio::test]
async fn a_link_that_waits_does_not_undo_the_commands_unlink() {
    let mut server = server().await;
    server.service.answers([held(given("tunnel-1"))]);
    let first = tokio::spawn(server.brings("user_1"));
    server.service.hears(1).await;
    let second = tokio::spawn(server.brings("user_1"));
    a_moment().await;
    commands_unlink(&server);
    server.clock.advance(LOOK).await;
    assert_eq!(first.await.unwrap().status, 409);
    assert_eq!(second.await.unwrap().status, 409);
    stays_closed(&server).await;
    server.service.let_go();
    server.stop().await;
}

/// Before the server has seen that the command ended the link.
#[tokio::test]
async fn a_link_that_comes_after_the_commands_unlink_is_wanted() {
    let mut server = server().await;
    server.service.answers([held(given("tunnel-1"))]);
    let first = tokio::spawn(server.brings("user_1"));
    server.service.hears(1).await;
    let second = tokio::spawn(server.brings("user_1"));
    a_moment().await;
    commands_unlink(&server);
    server.service.answers([given("tunnel-3"), ready()]);
    let third = tokio::spawn(server.brings("user_1"));
    assert_eq!(first.await.unwrap().status, 409);
    assert_eq!(second.await.unwrap().status, 409);
    let answer = third.await.unwrap();
    assert_eq!(answer.status, 200, "{answer:?}");
    server.service.let_go();
    server.clock.advance(LOOK).await;
    a_moment().await;
    assert!(server.loan().is_some());
    let link = server.files.link().unwrap().unwrap();
    assert_eq!(link.tunnel.unwrap().id, "tunnel-3");
    server.stop().await;
}

/// The end comes at once, and the answer of the service after it.
#[tokio::test]
async fn a_link_that_waits_behind_a_repair_does_not_undo_the_unlink() {
    let mut server = server().await;
    server.app_links().await;
    let broken = json!({ "body": { "status": "recovery_required" } });
    server.service.answers([broken, held(given("tunnel-2"))]);
    server.clock.advance(75 * MINUTE).await;
    soon("the question", || server.service.count() >= 1).await;
    a_moment().await;
    server.clock.advance(LOOK).await;
    let got = server.service.hears(2).await;
    assert_eq!(paths(&got), ["recovery", "tunnel"]);
    let waits = tokio::spawn(server.brings("user_1"));
    a_moment().await;
    commands_unlink(&server);
    server.clock.advance(LOOK).await;
    assert_eq!(waits.await.unwrap().status, 409);
    soon("it is ended", || server.status() == Value::Null).await;
    server.service.let_go();
    a_moment().await;
    stays_closed(&server).await;
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

/// While the tunnel before it is being closed.
#[tokio::test]
async fn an_unlink_that_comes_while_the_old_tunnel_closes_is_heard() {
    for by_command in [true, false] {
        let mut server = server().await;
        server.app_links().await;
        server.lingers.send_replace(true);
        let link = tokio::spawn(server.brings("user_1"));
        soon("the tunnel is to end", || server.loan().is_none()).await;
        let unlink = if by_command {
            commands_unlink(&server);
            None
        } else {
            let unlink = tokio::spawn(server.asks("unlink", &Value::Null));
            // Before the old tunnel ends: else the new link is made first, and asks the service,
            // which has no answer for it.
            let wish = server.path("connect/wanted.json");
            soon("the unlink is heard", || !wish.exists()).await;
            assert!(!unlink.is_finished(), "it is not closed yet");
            Some(unlink)
        };
        server.lingers.send_replace(false);
        assert_eq!(link.await.unwrap().status, 409);
        if let Some(unlink) = unlink {
            assert_eq!(unlink.await.unwrap().status, 200);
        }
        server.clock.advance(LOOK).await;
        soon("it is ended", || server.status() == Value::Null).await;
        stays_closed(&server).await;
        assert_eq!(server.service.count(), 0);
        server.stop().await;
    }
}

/// `talia connect` was at it, an app ended that, and linked the machine itself.
#[tokio::test]
async fn what_an_app_linked_since_is_not_taken_out_of_the_account() {
    for (user, goes) in [("user_1", false), ("user_2", true)] {
        let mut server = server().await;
        let mut answers = answers_of(&recorded(), MADE);
        answers[1]["held"] = true.into();
        answers[1]["body"]["cloudUserId"] = "user_1".into();
        server.service.answers(answers);
        server.connect("then");
        server.clock.advance(LOOK).await;
        server.service.hears(2).await;
        assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
        let link = tokio::spawn(server.brings(user));
        a_moment().await;
        if goes {
            server.service.answers([json!({ "body": { "ok": true } })]);
        }
        server.service.answers([given("tunnel-2"), ready()]);
        server.service.let_go();
        assert_eq!(link.await.unwrap().status, 200);
        let got = server.service.got();
        // The account that has no link here any more is another one.
        let methods: Vec<_> = got.iter().map(|got| got.method.as_str()).collect();
        assert_eq!(methods.contains(&"DELETE"), goes, "{methods:?}");
        assert_eq!(server.user().as_deref(), Some(user));
        server.stop().await;
    }
}

#[tokio::test]
async fn an_unlink_does_not_wait_until_the_account_has_heard_of_the_one_before() {
    let mut server = server().await;
    let mut answers = answers_of(&recorded(), MADE);
    answers[1]["held"] = true.into();
    answers.push(held(json!({ "body": { "ok": true } })));
    server.service.answers(answers);
    server.connect("then");
    server.clock.advance(LOOK).await;
    server.service.hears(2).await;
    for _ in 0..2 {
        // While the service still makes the link, and again.
        assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    }
    server.service.let_go();
    assert_eq!(server.service.hears(1).await[0].method, "DELETE");
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    server.service.let_go();
    stays_closed(&server).await;
    server.stop().await;
}

/// From a link with a tunnel to one that only tells the account what agents do.
#[tokio::test]
async fn an_open_tunnel_is_closed_before_the_link_without_one_is_confirmed() {
    let mut server = server().await;
    server.app_links().await;
    server.lingers.send_replace(true);
    let mut config = server.config("user_1");
    config["endpointRuntime"] = Value::Null;
    let link = tokio::spawn(server.asks("relay-config", &config));
    soon("the tunnel is to end", || server.loan().is_none()).await;
    a_moment().await;
    assert!(!link.is_finished());
    server.lingers.send_replace(false);
    let answer = link.await.unwrap();
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.json()["endpointRuntimeStatus"]["status"], "disabled");
    assert!(!has_token(&server));
    assert!(server.lent.held().borrow().is_none());
    assert_eq!(server.loan(), None);
    let state = server.state().await;
    assert_eq!(
        (&state["linked"], &state["managedTunnelActive"]),
        (&json!(true), &json!(false))
    );
    server.says("linked").await;
    server.stop().await;
}

/// Then nothing takes its place, and nobody is told that it is closed.
#[tokio::test]
async fn a_tunnel_that_does_not_end_is_never_called_closed() {
    let mut server = server().await;
    server.app_links().await;
    server.lingers.send_replace(true);
    let mut config = server.config("user_1");
    config["endpointRuntime"] = Value::Null;
    let before = server.waited(20 * SECOND);
    let link = tokio::spawn(server.asks("relay-config", &config));
    soon("the tunnel is to end", || server.loan().is_none()).await;
    soon("its end is waited for", || {
        server.waited(20 * SECOND) > before
    })
    .await;
    server.clock.advance(20 * SECOND).await;
    let answer = link.await.unwrap();
    assert_eq!(answer.status, 500, "{answer:?}");
    assert!(answer.body.contains("does not close"), "{answer:?}");
    // The link there was is still the one.
    assert_eq!(server.state().await["managedTunnelActive"], true);

    let before = server.waited(20 * SECOND);
    let unlink = tokio::spawn(server.asks("unlink", &Value::Null));
    soon("its end is waited for", || {
        server.waited(20 * SECOND) > before
    })
    .await;
    server.clock.advance(20 * SECOND).await;
    let told = server.says("failed").await;
    assert!(said(&told).contains("may still be open"), "{told}");
    // Nobody gets in with the link itself any more.
    assert_eq!((server.user(), has_token(&server)), (None, false));
    let state = server.state().await;
    assert_eq!(
        (&state["linked"], &state["managedTunnelActive"]),
        (&json!(false), &json!(true))
    );
    server.clock.advance(10 * SECOND).await;
    assert_eq!(unlink.await.unwrap().status, 500);
    assert_ne!(server.status(), Value::Null);

    server.lingers.send_replace(false);
    server.clock.advance(20 * SECOND).await;
    soon("it is ended", || server.status() == Value::Null).await;
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    stays_closed(&server).await;
    server.stop().await;
}

/// The app gives up after a minute.
#[tokio::test]
async fn an_app_has_its_answer_in_time() {
    let mut server = server().await;
    server.service.answers([held(given("tunnel-1"))]);
    let first = tokio::spawn(server.brings("user_1"));
    server.service.hears(1).await;
    let second = tokio::spawn(server.brings("user_1"));
    a_moment().await;
    server.clock.advance(20 * SECOND).await;
    let answer = second.await.unwrap();
    assert_eq!(answer.status, 409);
    assert!(
        answer.body.contains("Link it again in a minute"),
        "{answer:?}"
    );
    assert!(!first.is_finished());
    server.clock.advance(30 * SECOND).await;
    let answer = first.await.unwrap();
    assert_eq!(answer.status, 500);
    assert!(
        answer.body.contains("has not answered in time"),
        "{answer:?}"
    );
    // Which is so: it has the link, and the tunnel comes later.
    let state = server.state().await;
    assert_eq!(
        (&state["linked"], &state["linkRevoked"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(state.get("tunnelHostname"), None);
    assert_eq!(server.loan(), None);
    server.service.let_go();
    // The one that was told that it is not used is not taken up later.
    server.clock.advance(LOOK).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);

    server.service.answers([given("tunnel-2"), ready()]);
    server.clock.advance(2 * MINUTE).await;
    soon("it is lent", || server.loan().is_some()).await;
    assert_eq!(paths(&server.service.hears(1).await), ["tunnel"]);
    server.stop().await;
}

/// What a link that was being written leaves at each step.
#[tokio::test]
async fn half_a_link_is_none() {
    let link = "secrets/connect-link.bin";
    let token = "secrets/connect-tunnel-token.bin";
    for left in [vec![link, token], vec![token], vec![link], vec![]] {
        let mut server = server().await;
        server.app_links().await;
        server.stop().await;
        std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
        for file in [link, token] {
            if !left.contains(&file) {
                std::fs::remove_file(server.path(file)).unwrap();
            }
        }
        server.lent.end();
        server.start().await;
        soon("nothing is left", || {
            [link, token].iter().all(|file| !server.path(file).exists())
        })
        .await;
        stays_closed(&server).await;
        server.stop().await;
    }
}

/// Of the four steps each can fail.
#[tokio::test]
async fn a_link_that_cannot_be_written_opens_nothing() {
    use std::os::unix::fs::PermissionsExt as _;

    let mode = |server: &Linked, folder: &str, mode: u32| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(server.path(folder), mode).unwrap();
    };
    // Neither the link before it nor its token can go.
    let mut server = server().await;
    server.app_links().await;
    mode(&server, "secrets", 0o500);
    if std::fs::write(server.path("secrets/root can"), "").is_ok() {
        return;
    }
    let answer = server.brings("user_1").await;
    assert_eq!(answer.status, 500, "{answer:?}");
    for _ in 0..3 {
        server.clock.advance(LOOK).await;
        a_moment().await;
        assert_eq!(server.loan(), None);
        assert!(server.lent.held().borrow().is_none());
    }
    assert!(!server.path("connect/wanted.json").exists());
    assert_ne!(server.status(), Value::Null, "it is not all gone");
    mode(&server, "secrets", 0o700);
    server.clock.advance(LOOK).await;
    soon("it is ended", || server.status() == Value::Null).await;
    stays_closed(&server).await;

    // The new one cannot be written, where there was none.
    mode(&server, "secrets", 0o500);
    assert_eq!(server.brings("user_1").await.status, 500);
    mode(&server, "secrets", 0o700);
    server.clock.advance(LOOK).await;
    a_moment().await;
    stays_closed(&server).await;

    // Nor can the wish.
    mode(&server, "connect", 0o500);
    assert_eq!(server.brings("user_1").await.status, 500);
    assert_eq!(server.loan(), None);
    soon("the link goes again", || server.user().is_none()).await;
    mode(&server, "connect", 0o700);
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

/// The end by the command is the end of what was wanted of the link, too.
#[tokio::test]
async fn preferences_do_not_come_back_after_the_commands_unlink() {
    let mut server = server().await;
    server.app_links().await;
    let answer = json!({ "body": { "holdWebhooksWhileOffline": true } });
    server.service.answers([held(answer)]);
    let wanted = json!({ "publishAgentActivity": true, "holdWebhooksWhileOffline": true });
    let change = tokio::spawn(server.asks("preferences", &wanted));
    server.service.hears(1).await;
    commands_unlink(&server);
    server.service.let_go();
    assert_eq!(change.await.unwrap().status, 400);
    assert!(!server.path("connect/preferences.json").exists());
    server.clock.advance(LOOK).await;
    soon("it is ended", || server.status() == Value::Null).await;
    stays_closed(&server).await;
    assert!(!server.path("connect/preferences.json").exists());
    server.stop().await;
}

/// The command ended the link, and at once another was wanted by it. The app's
/// that waited since before is older than that.
#[tokio::test]
async fn the_last_word_counts() {
    let mut server = server().await;
    server.app_links().await;
    server.tunnel_is(State::Connected).await;
    server.lingers.send_replace(true);
    let link = tokio::spawn(server.brings("user_1"));
    soon("the tunnel is to end", || server.loan().is_none()).await;
    let mut answers = answers_of(&recorded(), MADE);
    answers[1]["body"]["cloudUserId"] = "user_1".into();
    server.service.answers(answers);
    server.connect("later");
    server.lingers.send_replace(false);
    assert_eq!(link.await.unwrap().status, 409);
    server.clock.advance(LOOK).await;
    soon("the command's link", || {
        let link = server.files.link().unwrap();
        link.is_some_and(|link| link.wish == "later")
    })
    .await;
    let link = server.files.link().unwrap().unwrap();
    assert!(matches!(link.tunnel, Some(Tunnel { .. })));
    server.stop().await;
}

/// `talia connect unlink`, or `logout`, beside the server.
pub fn runs(server: &Linked, command: Command) -> impl Future<Output = Result<String, String>> {
    let (person, state_dir) = (Person::default(), server.path(""));
    let (service, clock) = (&server.service, &server.clock);
    told(service, clock, state_dir, person, command, nothing_typed())
}

pub fn owner(server: &Linked) -> OwnerLock {
    OwnerLock::acquire(&StateDir::new(server.path(""))).unwrap()
}

/// There is neither wish nor link, and all the same something to end.
#[tokio::test]
async fn the_commands_end_a_link_that_only_waits() {
    for command in [|| Command::Unlink, || Command::Logout] {
        let mut server = server().await;
        let _runs = owner(&server);
        server.app_links().await;
        let broken = json!({ "body": { "status": "recovery_required" } });
        server.service.answers([broken, held(given("tunnel-2"))]);
        server.clock.advance(75 * MINUTE).await;
        soon("the question", || server.service.count() >= 1).await;
        a_moment().await;
        server.clock.advance(LOOK).await;
        server.service.hears(2).await;
        assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
        let waits = tokio::spawn(server.brings("user_1"));
        a_moment().await;
        let said = runs(&server, command()).await.unwrap();
        assert_eq!(said, "This machine is not linked.\n");
        server.service.answers([given("tunnel-3"), ready()]);
        server.service.let_go();
        assert_eq!(waits.await.unwrap().status, 409);
        stays_closed(&server).await;
        assert_eq!(server.service.count(), 0);

        // What comes after that is wanted.
        assert_eq!(server.brings("user_1").await.status, 200);
        assert!(server.loan().is_some());
        server.stop().await;
    }
}

/// While the first one still closes the tunnel, an app links it again.
#[tokio::test]
async fn a_second_unlink_ends_what_came_after_the_first() {
    let mut server = server().await;
    let _runs = owner(&server);
    server.app_links().await;
    server.lingers.send_replace(true);
    let first = tokio::spawn(server.asks("unlink", &Value::Null));
    soon("the tunnel is to end", || server.loan().is_none()).await;
    let waits = tokio::spawn(server.brings("user_1"));
    a_moment().await;
    let time = async {
        a_moment().await;
        server.lingers.send_replace(false);
        loop {
            a_moment().await;
            server.clock.advance(SECOND / 4).await;
        }
    };
    let said = tokio::select! {
        said = runs(&server, Command::Unlink) => said.unwrap(),
        () = time => unreachable!(),
    };
    assert!(said.contains("can no longer be reached"), "{said}");
    assert_eq!(first.await.unwrap().status, 200);
    assert_eq!(waits.await.unwrap().status, 409);
    stays_closed(&server).await;
    assert_eq!(server.service.count(), 0);
    server.stop().await;
}

/// The link is gone by then, and its tunnel is not.
#[tokio::test]
async fn a_second_unlink_does_not_call_an_open_tunnel_not_linked() {
    let mut server = server().await;
    let _runs = owner(&server);
    server.app_links().await;
    server.lingers.send_replace(true);
    let time = async || {
        loop {
            a_moment().await;
            server.clock.advance(SECOND).await;
        }
    };
    for _ in 0..2 {
        let said = tokio::select! {
            said = runs(&server, Command::Unlink) => said.unwrap_err(),
            () = time() => unreachable!(),
        };
        assert!(said.contains("still holds the tunnel open"), "{said}");
        assert!(!said.contains("no longer be reached"), "{said}");
        assert_eq!(server.user(), None);
    }
    server.lingers.send_replace(false);
    server.clock.advance(20 * SECOND).await;
    soon("it is ended", || server.status() == Value::Null).await;
    let said = runs(&server, Command::Unlink).await.unwrap();
    assert_eq!(said, "This machine is not linked.\n");
    server.stop().await;
}

/// Nobody is there any more to take it back.
#[tokio::test]
async fn a_link_whose_app_hung_up_does_not_wait_for_ever() {
    let mut server = server().await;
    server.app_links().await;
    let broken = json!({ "body": { "status": "recovery_required" } });
    server.service.answers([broken, held(given("tunnel-2"))]);
    server.clock.advance(75 * MINUTE).await;
    soon("the question", || server.service.count() >= 1).await;
    a_moment().await;
    server.clock.advance(LOOK).await;
    server.service.hears(2).await;
    let link = tokio::spawn(server.brings("user_1"));
    a_moment().await;
    link.abort();
    assert!(link.await.unwrap_err().is_cancelled());
    server.clock.advance(20 * SECOND).await;
    server.service.let_go();
    let id = || server.files.link().unwrap().unwrap().tunnel.unwrap().id;
    soon("the repair", || id() == "tunnel-2").await;
    a_moment().await;
    server.clock.advance(LOOK).await;
    a_moment().await;
    // That link would have been asked about.
    assert_eq!((id().as_str(), server.service.count()), ("tunnel-2", 0));
    server.stop().await;
}

/// `talia connect unlink`, and at once somebody else's app.
#[tokio::test]
async fn an_account_that_was_just_unlinked_is_in_nobodys_way() {
    let mut server = server().await;
    server.app_links().await;
    commands_unlink(&server);
    server.service.answers([given("tunnel-2"), ready()]);
    let answer = server.brings("user_2").await;
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(server.user().as_deref(), Some("user_2"));
    server.stop().await;
}

/// `sudo talia connect unlink` was the first that ended a link here.
#[tokio::test]
async fn an_end_is_followed_also_when_its_number_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt as _;

    for by_command in [true, false] {
        let mut server = server().await;
        server.app_links().await;
        let ends = server.path("connect/ends");
        std::fs::set_permissions(&ends, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&ends).is_ok() {
            // This is root, whom nothing keeps out.
            return server.stop().await;
        }
        if by_command {
            commands_unlink(&server);
            server.clock.advance(LOOK).await;
        } else {
            assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
        }
        soon("it is ended", || server.status() == Value::Null).await;
        stays_closed(&server).await;
        server.stop().await;
    }
}

/// A command that hangs while it has the lock.
#[tokio::test]
async fn an_app_can_end_the_link_while_a_command_hangs() {
    let mut server = server().await;
    server.app_links().await;
    let ends = std::fs::File::open(server.path("connect/ends")).unwrap();
    ends.lock().unwrap();
    let unlink = tokio::spawn(server.asks("unlink", &Value::Null));
    a_moment().await;
    server.clock.advance(4 * SECOND).await;
    a_moment().await;
    assert!(!unlink.is_finished());
    server.clock.advance(SECOND).await;
    assert_eq!(unlink.await.unwrap().status, 200);
    stays_closed(&server).await;
    server.stop().await;
}
