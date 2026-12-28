//! A machine that asks to join an account: what it sends and what it makes of
//! the answers against upstream (`tests/upstream/expected/requests.json`), and
//! that a request which was ended never becomes a link.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use talia_connect::command::{Background, Command};
use talia_connect::{Link, Tunnel};
use talia_tunnel::State;

use crate::apps::held;
use crate::closing::{owner, runs};
use crate::commands::{Person, nothing_typed, told};
use crate::linking::{answers_of, compare_sent, like, opened, recorded, text};
use crate::service::{Got, LOOK, Linked, a_moment, soon};

const ID: &str = "hr_aaaaaaaaaaaaaaaa";
const OTHER: &str = "hr_bbbbbbbbbbbbbbbb";
const UNTIL: &str = "2026-01-09T03:04:05.678Z";
const FILE: &str = "secrets/connect-request.bin";
const FAST: Duration = Duration::from_secs(10);
const MINUTE: Duration = Duration::from_mins(1);

fn requests() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/requests.json");
    let recorded: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    recorded["requests"].as_array().unwrap().clone()
}

fn view_of(id: &str, status: &str) -> Value {
    let challenge = (status == "approved").then_some("challenge");
    json!({ "body": {
        "requestId": id, "status": status, "expiresAt": UNTIL, "challenge": challenge,
    } })
}

fn view(status: &str) -> Value {
    view_of(ID, status)
}

/// What the service says to a machine whose request was approved.
fn made(recorded: &Value) -> Value {
    answers_of(recorded, "link: a challenge that is not a note")[1].clone()
}

fn ask(address: &str) -> Command {
    Command::Ask {
        address: address.parse().unwrap(),
        json: false,
    }
}

const STATUS: Command = Command::RequestStatus { json: false };
const CANCEL: Command = Command::RequestCancel { json: false };

/// A machine that nobody is signed in to, with the ids for what it sends.
async fn machine(recorded: &Value) -> Linked {
    let server = like(recorded).await;
    std::fs::remove_file(server.path("secrets/connect-sign-in.bin")).unwrap();
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
    server.has_ids();
    server
}

/// One that has asked, without anything running that follows it.
async fn asked(recorded: &Value) -> Linked {
    let server = machine(recorded).await;
    server.service.answers([view("pending")]);
    runs(&server, ask("theo@example.com")).await.unwrap();
    server.service.got();
    server
}

fn kept(server: &Linked) -> Value {
    let text = std::fs::read_to_string(server.path(FILE)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

async fn stands(server: &Linked, status: &str) -> Value {
    soon(status, || kept(server)["status"] == status).await;
    kept(server)
}

/// The server looks again, and again after its pause.
async fn later(server: &Linked, pause: Duration) {
    a_moment().await;
    server.clock.advance(pause).await;
    a_moment().await;
    server.clock.advance(LOOK).await;
}

/// That it neither has a link nor asks for one any more.
async fn is_over(server: &Linked) {
    server.service.got();
    server.service.always([("poll", view("approved"))]);
    for _ in 0..3 {
        later(server, MINUTE).await;
    }
    a_moment().await;
    let got = server.service.got();
    assert!(got.is_empty(), "{got:?}");
    assert!(server.files.link().unwrap().is_none());
    assert!(server.files.wish().unwrap().is_none());
    assert!(server.loan().is_none());
}

/// As it was when upstream was asked.
fn before(server: &Linked) -> Value {
    json!({
        "requestId": ID, "service": server.service.address, "hostKeyThumbprint": THUMBPRINT,
        "maskedAddress": "t***@example.com", "status": "pending",
        "expiresAt": "2026-01-03T00:00:00.000Z", "lastError": null, "ends": 0,
    })
}

/// Of the key that the test's machine has.
const THUMBPRINT: &str = "jO8GW3r4NmkVC30ycE09PnXD6a7g1PZ0BUTGjoGzd6o";

/// In a command the ids are not the test's, and the machine is this one.
fn as_here(got: &mut [Got], sent: &mut [Value]) {
    let (platform, arch) = talia_tunnel::platform();
    let theirs = r#""platform":"linux","arch":"x64""#;
    let ours = format!(r#""platform":"{platform}","arch":"{arch}""#);
    for (got, sent) in got.iter_mut().zip(sent) {
        let [_, claims] = opened(text(&got.body["proof"]));
        let id: Value = serde_json::from_str(&claims).unwrap();
        let proof = text(&sent["body"]["proof"]).to_owned();
        let [head, expected] = opened(&proof);
        let there: Value = serde_json::from_str(&expected).unwrap();
        let expected = expected
            .replace(text(&there["jti"]), text(&id["jti"]))
            .replace(theirs, &ours);
        sent["body"]["proof"] = json!(sealed(&head, &expected));
    }
}

fn sealed(head: &str, claims: &str) -> String {
    let [head, claims] = [head, claims].map(|part| URL_SAFE_NO_PAD.encode(part));
    format!("{head}.{claims}.")
}

#[tokio::test]
async fn it_asks_and_understands_as_upstream_does() {
    let recorded = recorded();
    for case in requests() {
        let note = text(&case["note"]);
        let mut server = machine(&recorded).await;
        let ids = case["uuids"].as_array().unwrap().iter();
        *server.script.uuids.lock().unwrap() = ids.map(|id| text(id).to_owned()).collect();
        if note != "create" {
            server.write(FILE, &before(&server));
        }
        let is_linked = case["isLinked"] == true;
        if is_linked {
            server.write("connect/wanted.json", &json!({ "since": "then" }));
            server.files.set_link(&link(&server)).unwrap();
        }
        server
            .service
            .answers(case["answers"].as_array().unwrap().clone());
        let is_command = matches!(note, "create" | "cancel");
        match note {
            "create" => drop(runs(&server, ask(" theo@example.com ")).await.unwrap()),
            "cancel" => drop(runs(&server, CANCEL).await.unwrap()),
            _ => server.start().await,
        }
        let mut sent = case["sent"].as_array().unwrap().clone();
        let mut got = server.service.hears(sent.len()).await;
        if is_command {
            as_here(&mut got, &mut sent);
        }
        compare_sent(&server, &recorded, &got, &sent, note);

        let mut after = case["after"].clone();
        if note == "cancel" {
            // Upstream's command writes that down in another step.
            after["status"] = json!("cancelled");
        }
        let settled = |now: &Value| {
            let is_same = |name: &str| now[name] == after[name];
            is_same("status")
                && is_same("expiresAt")
                && now["lastError"].is_null() == after["lastError"].is_null()
        };
        soon(note, || settled(&kept(&server))).await;
        a_moment().await;
        let now = kept(&server);
        assert!(settled(&now), "{note}: {now}");
        for name in ["requestId", "hostKeyThumbprint", "maskedAddress"] {
            assert_eq!(now[name], after[name], "{note}");
        }
        let has_link = server.files.link().unwrap().is_some();
        assert_eq!(has_link, after["status"] == "linked" || is_linked, "{note}");
        assert_eq!(server.service.count(), 0, "{note}");
        if !is_command {
            server.stop().await;
        }
    }
}

/// One that was made in another way.
fn link(server: &Linked) -> Link {
    Link {
        service: server.service.address.clone(),
        issuer: "https://connect.example".to_owned(),
        user: "user_other".to_owned(),
        credential: "another-credential".to_owned(),
        service_key: "unused".to_owned(),
        host: None,
        tunnel: None::<Tunnel>,
        wish: "then".to_owned(),
        revoked: false,
    }
}

#[tokio::test]
async fn a_yes_counts_whenever_it_comes_and_whoever_has_said_it_gets_the_machine() {
    let recorded = recorded();
    let mut server = asked(&recorded).await;
    server.service.always([("poll", view("pending"))]);
    server.start().await;
    server.service.hears(1).await;
    // Every 10 seconds for half an hour, and then once a minute.
    a_moment().await;
    server.clock.advance(FAST - LOOK).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    later(&server, LOOK).await;
    server.service.hears(1).await;
    for _ in 0..5 {
        server.has_ids();
    }
    server.clock.advance(30 * MINUTE).await;
    // What was due is asked now, and from then on it is the longer pause.
    a_moment().await;
    server.service.got();
    while server.service.count() == 0 {
        later(&server, Duration::ZERO).await;
        a_moment().await;
    }
    server.service.got();
    server.clock.advance(MINUTE - 2 * LOOK).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    later(&server, LOOK).await;
    server.service.hears(1).await;

    // Another server, days later, and the account of whoever said yes. This
    // machine's clock says that the time is over; the service's counts.
    server.stop().await;
    let mut answer = made(&recorded);
    answer["body"]["cloudUserId"] = json!("user_who_said_yes");
    server
        .service
        .always([("poll", view("approved")), ("link", answer)]);
    server.clock.advance(8 * 24 * 60 * MINUTE).await;
    server.start().await;
    let said = server.says("opening").await;
    let link = server.files.link().unwrap().unwrap();
    assert_eq!(link.user, "user_who_said_yes");
    assert_eq!(said["wish"], json!(link.wish));
    server.tunnel_is(State::Connected).await;
    server.says("open").await;
    assert_eq!(stands(&server, "linked").await["lastError"], Value::Null);

    // It is a link like any other from then on.
    server.service.got();
    server.stop().await;
    // Nothing of a tunnel that was held open outlives the process.
    server.lent = Arc::default();
    server.start().await;
    server.tunnel_is(State::Connected).await;
    server.says("open").await;
    later(&server, FAST).await;
    let polls = server.service.got();
    assert!(polls.iter().all(|got| !got.path.ends_with("/poll")));
    let _runs = owner(&server);
    let status = runs(&server, Command::Status { json: true }).await.unwrap();
    let status: Value = serde_json::from_str(&status).unwrap();
    let of = |name: &str| status[name].clone();
    assert_eq!(
        [of("desired"), of("byRequest"), of("byApp"), of("signedIn")],
        [true, true, false, false].map(Value::Bool)
    );
    assert_eq!((of("state"), of("request")), (json!("open"), Value::Null));
    server.stop().await;
}

/// The ways to end a request on this machine.
#[derive(Clone, Copy, Debug)]
enum End {
    Cancel,
    Unlink,
    Logout,
    App,
}

const ENDS: [End; 4] = [End::Cancel, End::Unlink, End::Logout, End::App];

impl End {
    /// What the person reads.
    async fn come(self, server: &Linked) -> String {
        let command = match self {
            Self::Cancel => CANCEL,
            Self::Unlink => Command::Unlink,
            Self::Logout => Command::Logout,
            Self::App => {
                let answer = server.asks("unlink", &Value::Null).await;
                assert_eq!(answer.status, 200, "{answer:?}");
                return String::new();
            }
        };
        let said = runs(server, command).await.unwrap();
        assert!(
            said.contains("cancelled") || said.contains("ended"),
            "{said}"
        );
        said
    }
}

#[tokio::test]
async fn a_request_that_was_ended_is_never_linked() {
    let recorded = recorded();
    for end in ENDS {
        // While the server runs.
        let mut server = asked(&recorded).await;
        server
            .service
            .always([("poll", view("pending")), ("cancel", view("cancelled"))]);
        server.start().await;
        server.service.hears(1).await;
        let runs_here = owner(&server);
        end.come(&server).await;
        soon("it is withdrawn", || server.service.count() >= 1).await;
        let got = server.service.got();
        assert!(got[0].path.ends_with("/cancel"), "{end:?}: {got:?}");
        is_over(&server).await;
        server.stop().await;
        drop(runs_here);
        // And one that starts later finds nothing to do either.
        server.start().await;
        is_over(&server).await;
        server.stop().await;
    }
    for end in [End::Cancel, End::Unlink, End::Logout] {
        // Without a server, and the yes comes before it is there.
        let mut server = asked(&recorded).await;
        server.service.always([("cancel", view("cancelled"))]);
        end.come(&server).await;
        server.start().await;
        is_over(&server).await;
        server.stop().await;
    }
}

#[tokio::test]
async fn an_end_that_comes_while_the_link_is_made_wins() {
    let recorded = recorded();
    for end in [End::Unlink, End::Logout, End::App] {
        let mut server = asked(&recorded).await;
        // As the service answers when it is too late.
        server.service.always([("cancel", view("linked"))]);
        server
            .service
            .answers([view("approved"), held(made(&recorded))]);
        server.start().await;
        server.service.hears(2).await;
        let _runs = owner(&server);
        // It does not wait for the service, which goes on with the link.
        let said = end.come(&server).await;
        let is_told = said.contains("may still list this machine. Remove it there.");
        assert_eq!(is_told, !matches!(end, End::App), "{said}");
        server.service.let_go();
        a_moment().await;
        is_over(&server).await;
        server.stop().await;
    }
}

/// `cancel` cannot take back a yes that was used: what the service has begun
/// with becomes a link, and the person is told so.
#[tokio::test]
async fn a_cancel_that_comes_too_late_says_so() {
    let recorded = recorded();
    let mut server = asked(&recorded).await;
    server.service.always([("cancel", view("linked"))]);
    server
        .service
        .answers([view("approved"), held(made(&recorded))]);
    server.start().await;
    server.service.hears(2).await;
    let said = runs(&server, CANCEL).await.unwrap();
    assert_eq!(said, "The request was already linked.\n");
    server.service.let_go();
    stands(&server, "linked").await;
    assert!(server.files.link().unwrap().is_some());
    server.stop().await;
}

/// Whatever is found of a request after an end is from before it: a file that
/// came back, or one that an older talia does not know of.
#[tokio::test]
async fn what_is_left_of_an_ended_request_counts_for_nothing() {
    let recorded = recorded();
    let mut server = asked(&recorded).await;
    server.service.always([("cancel", view("cancelled"))]);
    let file = kept(&server);
    End::Unlink.come(&server).await;
    assert_eq!(kept(&server), Value::Null);
    server.write(FILE, &file);
    server.start().await;
    is_over(&server).await;
    server.stop().await;
    let refused = runs(&server, STATUS).await.unwrap_err();
    assert_eq!(refused, "No Talia Connect request on this machine.");

    // The older one only takes the wish away that there was.
    let mut server = machine(&recorded).await;
    server.write("connect/wanted.json", &json!({ "since": "then" }));
    server.service.answers([view("pending")]);
    runs(&server, ask("theo@example.com")).await.unwrap();
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
    server.start().await;
    is_over(&server).await;
    server.stop().await;

    // And one that cannot be told from another is not taken for good.
    let mut server = asked(&recorded).await;
    std::fs::remove_file(server.path("connect/ends")).unwrap();
    std::fs::create_dir(server.path("connect/ends")).unwrap();
    server.start().await;
    is_over(&server).await;
    server.stop().await;
}

#[tokio::test]
async fn a_second_request_takes_the_place_of_the_first() {
    let recorded = recorded();
    let mut server = asked(&recorded).await;
    // The first one gets its yes just when the second one is made.
    server.service.answers([held(view("approved"))]);
    server.start().await;
    server.service.hears(1).await;
    server
        .service
        .answers([view_of(OTHER, "pending"), view("cancelled")]);
    let said = runs(&server, ask("ann@example.org")).await.unwrap();
    assert!(said.contains("a***@example.org"), "{said}");
    let paths: Vec<String> = server
        .service
        .got()
        .into_iter()
        .map(|got| got.path)
        .collect();
    let cancelled = format!("/v1/host-requests/{ID}/cancel");
    assert_eq!(paths, ["/v1/host-requests", cancelled.as_str()]);
    server.service.always([
        ("poll", view_of(OTHER, "pending")),
        ("link", made(&recorded)),
    ]);
    server.service.let_go();
    later(&server, FAST).await;
    let got = server.service.hears(1).await;
    let of_other = |got: &Got| got.path == format!("/v1/host-requests/{OTHER}/poll");
    assert!(got.iter().all(of_other), "{got:?}");
    assert!(server.files.link().unwrap().is_none());

    // Also when the first one's link is being made.
    server
        .service
        .answers([view_of(OTHER, "approved"), held(made(&recorded))]);
    later(&server, FAST).await;
    soon("the link", || server.service.count() >= 2).await;
    server.service.got();
    server
        .service
        .answers([view("pending"), view_of(OTHER, "linked")]);
    runs(&server, ask("theo@example.com")).await.unwrap();
    server.service.always([("poll", view("pending"))]);
    server.service.let_go();
    later(&server, FAST).await;
    a_moment().await;
    assert!(server.files.link().unwrap().is_none());
    assert_eq!(kept(&server)["requestId"], ID);
    assert_eq!(kept(&server)["status"], "pending");
    server.stop().await;
}

#[tokio::test]
async fn a_request_that_is_ended_while_it_is_made_is_withdrawn() {
    let recorded = recorded();
    let mut server = machine(&recorded).await;
    server.service.answers([held(view("pending"))]);
    server.service.always([("cancel", view("cancelled"))]);
    let asks = runs(&server, ask("theo@example.com"));
    let ends = async {
        server.service.hears(1).await;
        let said = runs(&server, Command::Unlink).await.unwrap();
        assert_eq!(said, "This machine is not linked.\n");
        server.service.let_go();
    };
    let (asked, ()) = tokio::join!(asks, ends);
    let refused = asked.unwrap_err();
    assert!(
        refused.contains("ended on this machine meanwhile"),
        "{refused}"
    );
    let got = server.service.got();
    assert_eq!(got.len(), 1);
    assert!(got[0].path.ends_with("/cancel"));
    assert_eq!(kept(&server), Value::Null);
    server.start().await;
    is_over(&server).await;
    server.stop().await;
}

#[tokio::test]
async fn without_the_service_a_cancel_fails_and_an_unlink_does_not() {
    let recorded = recorded();
    let mut server = asked(&recorded).await;
    let closed = json!({
        "status": 503, "headers": { "retry-after": "900" },
        "body": { "_tag": "RelayEnvironmentLinkUnavailableError", "traceId": "trace-1" },
    });
    server
        .service
        .always([("cancel", closed.clone()), ("poll", closed)]);
    let refused = runs(&server, CANCEL).await.unwrap_err();
    assert!(refused.contains("Talia Connect"), "{refused}");
    assert_eq!(kept(&server)["status"], "pending");
    server.service.got();

    // It is not asked before the time that it said.
    server.start().await;
    server.service.hears(1).await;
    later(&server, 14 * MINUTE).await;
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    later(&server, MINUTE).await;
    server.service.hears(1).await;
    assert_eq!(kept(&server)["lastError"], Value::Null);

    let _runs = owner(&server);
    let said = runs(&server, Command::Unlink).await.unwrap();
    assert!(said.contains("cannot link this machine any more"), "{said}");
    is_over(&server).await;
    server.stop().await;
}

#[tokio::test]
async fn a_link_stays_and_the_users_own_tunnel_too() {
    let recorded = recorded();
    let mut server = machine(&recorded).await;
    server.write("connect/wanted.json", &json!({ "since": "then" }));
    server.files.set_link(&link(&server)).unwrap();
    let said = runs(&server, ask("theo@example.com")).await.unwrap();
    let already = "This machine is already linked to Talia Connect. Nothing changed.";
    assert_eq!(said, format!("{already}\n"));
    let json = Command::Ask {
        address: "theo@example.com".parse().unwrap(),
        json: true,
    };
    let said: Value = serde_json::from_str(&runs(&server, json).await.unwrap()).unwrap();
    assert_eq!(
        said,
        json!({ "status": "already_linked", "message": already })
    );
    assert_eq!(server.service.count(), 0);

    // One that was taken out of the account may ask.
    let gone = Link {
        revoked: true,
        ..link(&server)
    };
    server.files.set_link(&gone).unwrap();
    server.service.answers([view("pending")]);
    runs(&server, ask("theo@example.com")).await.unwrap();
    server.service.answers([view("approved"), made(&recorded)]);
    server.start().await;
    stands(&server, "linked").await;
    let link = server.files.link().unwrap().unwrap();
    assert_eq!((link.user.as_str(), link.revoked), ("user_recorded", false));
    server.stop().await;
}

#[tokio::test]
async fn it_says_how_a_request_stands_and_keeps_what_is_secret() {
    use std::os::unix::fs::PermissionsExt as _;

    let recorded = recorded();
    let server = machine(&recorded).await;
    server.service.answers([view("pending")]);
    let said = runs(&server, ask("theo@example.com")).await.unwrap();
    // As upstream's `hostRequestCode`, which the page shows.
    let file = kept(&server);
    assert_eq!(file["hostKeyThumbprint"], THUMBPRINT);
    let shown = Command::RequestStatus { json: true };
    let shown: Value = serde_json::from_str(&runs(&server, shown).await.unwrap()).unwrap();
    let code = text(&shown["code"]).to_owned();
    assert_eq!(
        shown,
        json!({
            "requestId": ID, "status": "pending", "code": code, "for": "t***@example.com",
            "expiresAt": UNTIL, "lastError": null,
        })
    );
    assert!(
        said.contains(&format!("Verification code  {code}\n")),
        "{said}"
    );
    assert!(
        said.contains(
            "This command can exit now.\nNo background service on this machine. Keep `talia serve` \
             running so it can link after approval.\nCheck: `talia connect request status`\n"
        ),
        "{said}"
    );
    let status = runs(&server, STATUS).await.unwrap();
    assert_eq!(
        status,
        format!(
            "Talia Connect request for t***@example.com\n  Status             Waiting for \
             approval.\n  Verification code  {code}\n  Expires            {UNTIL}\n"
        )
    );
    let all = runs(&server, Command::Status { json: false })
        .await
        .unwrap();
    for part in ["t***@example.com", UNTIL, &code] {
        assert!(all.contains(part), "{all}");
    }
    let texts = [said, status, all, file.to_string()];
    assert!(texts.iter().all(|text| !text.contains("theo")), "{texts:?}");
    let mode = std::fs::metadata(server.path(FILE)).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);

    server.clock.advance(7 * 24 * 60 * MINUTE).await;
    let over = runs(&server, STATUS).await.unwrap();
    assert!(
        over.contains("Expired. Run `talia connect --for <email>`"),
        "{over}"
    );
    let all = runs(&server, Command::Status { json: false })
        .await
        .unwrap();
    assert!(!all.contains(&code), "{all}");
}

#[tokio::test]
async fn a_yes_waits_until_the_users_own_tunnel_is_gone() {
    let recorded = recorded();
    let mut server = asked(&recorded).await;
    server
        .service
        .always([("poll", view("approved")), ("link", made(&recorded))]);
    let own = server.path("tunnel");
    std::fs::create_dir(&own).unwrap();
    server.write(
        "tunnel/setting.json",
        &json!({ "host": "talia.example", "setUpAt": "then" }),
    );
    server.start().await;
    let why = "The tunnel of `talia tunnel` goes first";
    soon(why, || {
        let kept = kept(&server);
        kept["lastError"]
            .as_str()
            .is_some_and(|said| said.contains(why))
    })
    .await;
    let got = server.service.got();
    assert!(got.iter().all(|got| got.path.ends_with("/poll")), "{got:?}");
    std::fs::remove_dir_all(&own).unwrap();
    later(&server, FAST).await;
    stands(&server, "linked").await;
    server.stop().await;
}

/// The service uses up the yes before it links, and only this machine knows
/// that it did not get that far.
#[tokio::test]
async fn a_yes_that_was_used_for_nothing_says_so() {
    let recorded = recorded();
    let mut server = asked(&recorded).await;
    server
        .service
        .answers([view("approved"), held(made(&recorded))]);
    server.start().await;
    server.service.hears(2).await;
    server.stop().await;
    server.service.let_go();
    server.service.always([("poll", view("linked"))]);
    server.start().await;
    let why = stands(&server, "failed").await["lastError"].clone();
    assert!(text(&why).contains("did not finish linking. Run"), "{why}");
    is_over(&server).await;

    // Another request is as good as the first.
    server.service.answers([view_of(OTHER, "pending")]);
    server.service.always([
        ("poll", view_of(OTHER, "approved")),
        ("link", made(&recorded)),
    ]);
    runs(&server, ask("theo@example.com")).await.unwrap();
    server.clock.advance(LOOK).await;
    stands(&server, "linked").await;
    server.stop().await;
}

/// What cannot be written down is not begun with, and not asked more often.
#[tokio::test]
async fn a_full_disk_uses_up_no_yes() {
    use std::os::unix::fs::PermissionsExt as _;

    let recorded = recorded();
    let mut server = asked(&recorded).await;
    server
        .service
        .always([("poll", view("approved")), ("link", made(&recorded))]);
    let secrets = server.path("secrets");
    let mode = |mode| {
        std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    if std::fs::write(secrets.join("root can"), "").is_ok() {
        return;
    }
    server.start().await;
    server.service.hears(1).await;
    for _ in 0..3 {
        a_moment().await;
        server.clock.advance(LOOK).await;
    }
    a_moment().await;
    assert_eq!(server.service.count(), 0);
    later(&server, FAST).await;
    let got = server.service.hears(1).await;
    assert!(got.iter().all(|got| got.path.ends_with("/poll")), "{got:?}");
    mode(0o700);
    let linked = || kept(&server)["status"] == "linked";
    server.moves_until(LOOK, "linked", linked).await;
    server.stop().await;
}

/// Once the account was asked, a server is started and the program for the
/// tunnel is fetched.
#[tokio::test]
async fn whoever_asks_has_a_server_that_goes_on() {
    let recorded = recorded();
    let server = machine(&recorded).await;
    let kept = server.path(FILE);
    let person = |comes: Background, no_program| {
        let kept = kept.clone();
        let mut person = Person::default();
        let heard = person.clone();
        person.background = Some(Arc::new(move || {
            assert!(kept.exists(), "asked first");
            // Who does not wait for the rest has the code.
            let heard = heard.said();
            assert!(
                heard.contains("t***@example.com. Verification code: "),
                "{heard}"
            );
            comes.clone()
        }));
        person.no_program = no_program;
        person
    };
    let asks = async |person: &Person, json| {
        server.service.answers([view("pending")]);
        let command = Command::Ask {
            address: "theo@example.com".parse().unwrap(),
            json,
        };
        let (person, state) = (person.clone(), server.path(""));
        let typed = nothing_typed();
        let said = told(
            &server.service,
            &server.clock,
            state,
            person,
            command,
            typed,
        );
        said.await.unwrap()
    };
    let installed = "Service installed · talia 1 · Log: /x";
    let runs = person(Background::Runs(installed.to_owned()), None);
    let said = asks(&runs, true).await;
    let said: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(
        (&said["status"], &said["service"]),
        (&json!("pending"), &json!(installed))
    );
    let code = said["code"].as_str().unwrap();
    assert!(runs.said().contains(code), "{}", runs.said());
    assert!(!runs.said().contains("theo"), "{}", runs.said());

    let stuck = person(Background::Stuck("It is broken.".to_owned()), None);
    let said = asks(&stuck, false).await;
    let expected = "\nBackground service not ready: It is broken. This machine is linked once";
    assert!(said.contains(expected) && !said.contains("serve"), "{said}");

    let failed = person(
        Background::Failed("It is full.".to_owned()),
        Some("The network is down."),
    );
    let said = asks(&failed, false).await;
    assert!(
        said.contains(
            "\nBackground service not ready: It is full. Start `talia serve` to finish linking.\n"
        ),
        "{said}"
    );
    let why = "could not be fetched yet: The network is down. talia tries again";
    assert!(failed.said().contains(why), "{}", failed.said());
}

#[tokio::test]
async fn a_server_that_knows_no_requests_is_not_said_to_link() {
    let recorded = recorded();
    let mut server = machine(&recorded).await;
    let asks = async |server: &Linked| {
        server.service.answers([view("pending")]);
        let mut said = std::pin::pin!(runs(server, ask("theo@example.com")));
        loop {
            tokio::select! {
                said = &mut said => break said.unwrap(),
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
            // Only once the account is asked. From then on until it is done: it starts to wait at
            // no time that can be seen from here, and no timer set after the last step ends.
            if server.service.count() > 0 {
                server.clock.advance(Duration::from_millis(250)).await;
            }
        }
    };
    // Something runs, and does not take it up.
    let _runs = owner(&server);
    let said = asks(&server).await;
    assert!(said.contains("has not taken this up yet"), "{said}");
    server.service.always([("poll", view("pending"))]);
    // Only the server's own are waited for: a late one would take an answer.
    server.service.got();
    server.start().await;
    server.service.hears(1).await;
    let said = asks(&server).await;
    assert!(said.contains("talia runs here and links it."), "{said}");
    server.stop().await;
}
