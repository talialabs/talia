//! The whole way against a stand-in on this computer (`stand_in.rs`).

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyper::body::Bytes;
use hyper::{Method, Request};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::sign_in::Asker;
use super::{Account, Kind, Linked, Machine, Place, Refusal, SignIn, Step, World, service};
use crate::Client;
use crate::connection::State;
use crate::keys::{Gate, Unopened};
use crate::store::Store;
use crate::transport::Trust;

#[allow(dead_code, reason = "the tests with a real server use the rest of it")]
#[path = "stand_in.rs"]
mod stand_in;

use stand_in::{MACHINE, START, StandIn};

/// Nothing here takes this long; one that waits longer has failed.
const PATIENCE: Duration = Duration::from_secs(20);

struct Stage {
    there: Arc<StandIn>,
    folder: TempDir,
}

/// A port nobody listens on now. The way back is written into the address before the browser opens.
async fn free_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let address = listener.expect("a port").local_addr();
    address.expect("an address").port()
}

impl Stage {
    async fn new() -> Self {
        Self {
            there: StandIn::start().await,
            folder: tempfile::tempdir().expect("a folder"),
        }
    }

    fn store(&self) -> Store {
        Store::new(self.folder.path().join("app"))
    }

    fn file(&self) -> String {
        let file = self.folder.path().join("app/connect.json");
        std::fs::read_to_string(file).unwrap_or_default()
    }

    /// The app as it starts, with the way back on `port`.
    async fn app_on(&self, port: u16) -> Account {
        let place = Place::read(|name| self.there.variable(name)).expect("a place");
        let there = Arc::clone(&self.there);
        let world = World {
            now: Arc::new(move || there.now.load(Ordering::SeqCst)),
            ..World::real()
        };
        let asker = Asker {
            place,
            trust: Trust::default(),
            world,
            port,
        };
        let account = Account::start(self.store(), asker, || {}).expect("a thread");
        account.reaches(|now| *now != SignIn::Loading).await;
        account
    }

    async fn app(&self) -> Account {
        self.app_on(0).await
    }

    /// The app with somebody signed in, by the browser.
    async fn signed_in(&self) -> Account {
        let account = self.app().await;
        self.sign_in(&account).await;
        account
    }

    async fn sign_in(&self, account: &Account) {
        let (browse, address) = browser();
        account.sign_in(browse);
        let address = until(&address).await;
        assert!(
            get(&self.there.came_back(&address))
                .await
                .contains("200 OK")
        );
        let now = settled(account).await;
        assert!(matches!(now, SignIn::In { .. }), "{now:?}");
    }

    async fn machine(&self, account: &Account) -> Machine {
        let machines = account.machines().await.expect("the machines");
        account.machine(&machines[0]).expect("signed in")
    }

    fn times(&self, what: &str) -> usize {
        self.there.count(what)
    }
}

type Seen = Arc<Mutex<Option<String>>>;

/// A browser that opens, and the address it was given.
fn browser() -> (impl Fn(&str) -> bool + Send + Sync + 'static, Seen) {
    let seen = Seen::default();
    let kept = Arc::clone(&seen);
    let browse = move |address: &str| {
        *kept.lock().expect("the address") = Some(address.to_owned());
        true
    };
    (browse, seen)
}

async fn until(seen: &Seen) -> String {
    let waiting = async {
        loop {
            if let Some(found) = seen.lock().expect("the address").clone() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("a page")
}

/// How it ended.
async fn settled(account: &Account) -> SignIn {
    let ended = account.reaches(|now| matches!(now, SignIn::In { .. } | SignIn::Out { .. }));
    tokio::time::timeout(PATIENCE, ended).await.expect("an end")
}

/// What a browser gets there.
async fn get(address: &str) -> String {
    let url = url::Url::parse(address).expect("an address");
    let at = (url.host_str().expect("a host"), url.port().expect("a port"));
    let mut stream = tokio::net::TcpStream::connect(at)
        .await
        .expect("a listener");
    let path = &url[url::Position::BeforePath..];
    let asked = format!("GET {path} HTTP/1.1\r\nHost: here\r\nConnection: close\r\n\r\n");
    stream.write_all(asked.as_bytes()).await.expect("sent");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("an answer");
    answer
}

fn why(state: &SignIn) -> &str {
    match state {
        SignIn::Out { why: Some(why) } => why,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_person_signs_in_by_the_browser_and_stays_signed_in() {
    let stage = Stage::new().await;
    let account = stage.app().await;
    assert_eq!(account.sign_in_state(), SignIn::Out { why: None });
    // Nothing is written for somebody who does not use it.
    assert!(!stage.folder.path().join("app").exists());

    let (browse, address) = browser();
    account.sign_in(browse);
    let address = until(&address).await;
    let right = stage.there.came_back(&address);
    // Any page and any program here can ask this port.
    let (at, _) = right.split_once("/callback").expect("the way back");
    for wrong in [
        format!("{at}/callback?code=stolen&state=guessed"),
        format!("{at}/callback?code=stolen"),
        format!("{at}/?{}", right.split_once('?').expect("a query").1),
        right.replace("code=code-1", "code="),
    ] {
        let answer = get(&wrong).await;
        assert!(answer.starts_with("HTTP/1.1 400"), "{wrong}: {answer}");
    }
    assert!(matches!(
        account.sign_in_state(),
        SignIn::Under(Step::Browser { .. })
    ));
    let answer = get(&right).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let answer = answer.to_ascii_lowercase();
    assert!(answer.contains("cache-control: no-store"));
    assert!(answer.contains("referrer-policy: no-referrer"));
    let signed_in = SignIn::In {
        user: Some("user_1".to_owned()),
        identity: Some("user_1@example.org".to_owned()),
    };
    assert_eq!(settled(&account).await, signed_in);
    assert!(account.finish(PATIENCE));

    let again = stage.app().await;
    assert_eq!(again.sign_in_state(), signed_in);
    assert_eq!(again.machines().await.expect("the machines").len(), 1);
}

#[tokio::test]
async fn without_a_browser_or_its_way_back_there_is_a_code_for_any_device() {
    let stage = Stage::new().await;
    let code = |state: &SignIn| {
        let SignIn::Under(Step::Code {
            address,
            code,
            minutes,
        }) = state
        else {
            return false;
        };
        assert!(address.ends_with("/device"));
        assert_eq!((code.as_str(), *minutes), ("ABCD-EFGH", 10));
        true
    };
    // The service has not heard of the code being typed until the test says so.
    let waits = usize::MAX;

    // The port is another program's: it gets no browser either.
    let taken = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let account = stage.app_on(taken.local_addr().expect("it").port()).await;
    stage.there.pending.store(waits, Ordering::SeqCst);
    account.sign_in(|_| panic!("the browser would come back to somebody else"));
    account.reaches(code).await;
    stage.there.pending.store(2, Ordering::SeqCst);
    assert!(matches!(settled(&account).await, SignIn::In { .. }));

    // There is no browser.
    account.sign_out();
    assert!(account.finish(PATIENCE));
    stage.there.pending.store(waits, Ordering::SeqCst);
    let account = stage.app().await;
    account.sign_in(|_| false);
    account.reaches(code).await;
    account.cancel();
    assert_eq!(account.sign_in_state(), SignIn::Out { why: None });

    // The person would rather use another device.
    let (browse, address) = browser();
    account.sign_in(browse);
    until(&address).await;
    account.sign_in_elsewhere();
    account.reaches(code).await;
    stage.there.pending.store(0, Ordering::SeqCst);
    assert!(matches!(settled(&account).await, SignIn::In { .. }));
}

#[tokio::test]
async fn a_cancelled_sign_in_leaves_nothing() {
    let stage = Stage::new().await;
    let port = free_port().await;
    let account = stage.app_on(port).await;
    let (browse, address) = browser();
    account.sign_in(browse);
    let back = stage.there.came_back(&until(&address).await);
    account.cancel();
    assert_eq!(account.sign_in_state(), SignIn::Out { why: None });
    // The way back is closed, and free for the next try.
    let freed = async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, freed).await.expect("closed");
    let (browse, address) = browser();
    account.sign_in(browse);
    until(&address).await;
    // What the first page still sends is not of this try.
    assert!(get(&back).await.starts_with("HTTP/1.1 400"));
    account.cancel();
    assert!(account.finish(PATIENCE));
    assert_eq!(stage.times("/oauth/token authorization_code"), 0);
    assert!(!stage.folder.path().join("app/connect.json").exists());
}

#[tokio::test]
async fn a_token_is_renewed_once_ahead_of_its_end_and_the_next_one_is_kept() {
    const RENEWED: &str = "/oauth/token refresh_token";
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    account.machines().await.expect("the machines");
    assert_eq!(stage.times(RENEWED), 0);

    // Two running apps, each asking several times at once.
    let other = stage.app().await;
    stage.there.later(56 * 60);
    let asked = [&account, &other, &account, &other, &account].map(Account::machines);
    for answer in futures_util::future::join_all(asked).await {
        answer.expect("the machines");
    }
    assert_eq!(stage.times(RENEWED), 1);
    // The one after is had with what the first renewal gave.
    stage.there.later(56 * 60);
    let again = stage.app().await;
    again.machines().await.expect("the machines");
    account.machines().await.expect("the machines");
    assert_eq!(stage.times(RENEWED), 2);

    // The service cannot: the token is good for some minutes more.
    let broken = |status, body| {
        *stage.there.renewal.lock().expect("the renewal") = Some((status, body));
    };
    broken(503, json!({}));
    stage.there.later(56 * 60);
    account.machines().await.expect("the machines");
    stage.there.later(5 * 60);
    let refusal = account.machines().await.expect_err("too late");
    assert_eq!(refusal.kind(), Kind::Later);
    // Nor does any other refusal end the sign-in.
    broken(400, json!({"error": "invalid_client"}));
    assert_eq!(
        account.machines().await.expect_err("no").kind(),
        Kind::Later
    );
    assert!(matches!(account.sign_in_state(), SignIn::In { .. }));
    *stage.there.renewal.lock().expect("the renewal") = None;
    account.machines().await.expect("the machines");

    broken(400, json!({"error": "invalid_grant"}));
    stage.there.later(56 * 60);
    let refusal = account.machines().await.expect_err("the end");
    assert_eq!(refusal.kind(), Kind::SignedOut);
    let words = "Your Talia Connect sign-in has ended. Sign in again.";
    assert_eq!(why(&account.sign_in_state()), words);
    assert!(!stage.file().contains("made-up-"));
    // The other one hears of it when it asks.
    assert_eq!(
        other.machines().await.expect_err("no").kind(),
        Kind::SignedOut
    );
    assert_eq!(other.sign_in_state(), SignIn::Out { why: None });
}

#[cfg(unix)]
#[tokio::test]
async fn a_renewal_that_cannot_be_written_is_written_later() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |folder: &Path, mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(folder, mode).expect("a folder");
    };
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    // In the way of the new file: a folder with something in it cannot be removed as one.
    let blocked = stage.folder.path().join("app/connect.json.new");
    std::fs::create_dir(&blocked).expect("a folder");
    mode(&blocked, 0o700);
    let before = stage.file();
    stage.there.later(56 * 60);
    account.machines().await.expect("the machines");
    assert_eq!(stage.file(), before);
    std::fs::remove_dir(&blocked).expect("gone");
    account.machines().await.expect("the machines");
    assert_ne!(stage.file(), before);
    stage.there.later(56 * 60);
    let again = stage.app().await;
    again.machines().await.expect("the machines");
}

#[tokio::test]
async fn signing_out_ends_everything_at_once_and_on_the_disk() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    machine.pass().await.expect("a session");
    let other = stage.app().await;
    let file = stage.file();
    let given = stage.there.given.lock().expect("given").clone();
    let kept = |word: &&String| file.contains(word.as_str());
    // The account's two, for their owner; what the service and the machine gave is in memory.
    assert_eq!(given.iter().filter(kept).count(), 2);

    account.sign_out();
    assert_eq!(account.sign_in_state(), SignIn::Out { why: None });
    let ended = |refusal: Refusal| assert_eq!(refusal.kind(), Kind::SignedOut);
    ended(machine.pass().await.err().expect("no session"));
    ended(account.machines().await.expect_err("nobody"));
    machine.over().await;
    assert!(account.finish(PATIENCE));
    assert!(!stage.file().contains("made-up-"));
    ended(other.machines().await.expect_err("nobody"));
    assert!(stage.app().await.sign_in_state() == SignIn::Out { why: None });

    // Somebody else signs in: what was given before stays over.
    "user_2".clone_into(&mut stage.there.user.lock().expect("the user"));
    stage.sign_in(&account).await;
    ended(machine.pass().await.err().expect("no session"));
    let theirs = stage.machine(&account).await;
    theirs.pass().await.expect("a session");
    // The app's key is the same one: a machine that approved it knows it.
    assert_eq!(stage.file().matches("\"key\"").count(), 1);
}

#[tokio::test]
async fn an_answer_that_comes_after_signing_out_is_dropped() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let turn = account.inner().turn();
    account.sign_out();
    let late = account.inner().token(turn).await;
    assert_eq!(late.expect_err("dropped").kind(), Kind::SignedOut);
    assert!(account.finish(PATIENCE));
    assert!(account.inner().bound.lock().expect("bound").is_empty());
}

#[tokio::test]
async fn the_service_is_asked_as_upstream_asks_it() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machines = account.machines().await.expect("the machines");
    // The one whose address is not encrypted is left out.
    let machine = Linked {
        environment_id: MACHINE.to_owned(),
        label: "A machine".to_owned(),
        origin: stage.there.machine.clone(),
        linked_at: crate::time::millis("2026-12-26T10:00:00Z"),
    };
    assert_eq!(machines, std::slice::from_ref(&machine));
    let status = account.status(&machine).await.expect("its state");
    let expected = service::Status {
        online: true,
        why: None,
        label: Some("Renamed".to_owned()),
        protocol: None,
    };
    assert_eq!(status, expected);
    account.status(&machine).await.expect("its state");
    // Its token is good for an hour.
    assert_eq!(stage.times("/v1/client/dpop-token"), 1);
    // One that the service takes back before is had anew, once.
    stage.there.end_bound();
    account.status(&machine).await.expect("its state");
    assert_eq!(stage.times("/v1/client/dpop-token"), 2);

    let path = format!("/v1/environments/{MACHINE}/status");
    let instead = |body: Value, status: u16| {
        let mut instead = stage.there.instead.lock().expect("instead");
        instead.insert(path.clone(), (status, body));
    };
    let invalid = json!({"_tag": "RelayAuthInvalidError", "reason": "invalid_bearer"});
    instead(invalid, 401);
    let asked = stage.times(&path);
    let refusal = account.status(&machine).await.expect_err("no");
    assert_eq!(
        refusal.to_string(),
        "Relay rejected the cloud session token."
    );
    assert_eq!(stage.times(&path), asked + 2);

    let endpoint = |at: &str| json!({"httpBaseUrl": at, "wsBaseUrl": at, "providerKind": "x"});
    let here = endpoint(&stage.there.machine);
    let away = json!({
        "environmentId": MACHINE, "endpoint": here, "status": "offline", "checkedAt": "x",
        "offlineReason": "tunnel_released",
    });
    instead(away, 200);
    let status = account.status(&machine).await.expect("its state");
    assert!(!status.online);
    assert!(status.why.expect("why").starts_with("Offline for a while"));
    let descriptor = json!({"environmentId": "environment-9", "label": "x"});
    for (id, endpoint, descriptor) in [
        ("environment-9", here.clone(), Value::Null),
        (MACHINE, endpoint("http://127.0.0.1:1"), Value::Null),
        (MACHINE, here, descriptor),
    ] {
        let body = json!({
            "environmentId": id, "endpoint": endpoint, "status": "online", "descriptor": descriptor,
        });
        instead(body, 200);
        let refusal = account.status(&machine).await.expect_err("mixed up");
        assert_eq!(refusal.kind(), Kind::Blocked);
    }

    account.deregister(MACHINE).await.expect("taken out");
    assert!(account.deregister("environment/../x").await.is_err());
    assert_eq!(
        stage.times("/v1/client/environment-links/environment%2F..%2Fx"),
        1
    );
}

fn gate(machine: &Machine) -> Gate {
    Gate::over_connect(machine.clone(), Trust::default())
}

/// `POST`s this with the session and gives what came back.
async fn post(gate: &Gate, body: &'static str) -> (u16, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/x?after=3");
    let sent = gate
        .keys()
        .transfer(PATIENCE, request, Bytes::from(body), true);
    let (status, body) = sent.await.expect("an answer");
    let body = serde_json::from_slice(&body).unwrap_or_default();
    (status.as_u16(), body)
}

#[tokio::test]
async fn every_request_to_a_machine_carries_a_session_for_this_device() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let gate = gate(&machine);
    let opened = gate.connect().await;
    let (_socket, _) = opened.map_err(Unopened::words).expect("a socket");
    gate.set(true);
    let several = futures_util::future::join_all([post(&gate, "one"), post(&gate, "two")]).await;
    assert_eq!(several[1], (200, json!({"body": "two"})));
    // One session for all of it.
    assert_eq!(stage.times("machine/oauth/token"), 1);

    let open = Request::builder().uri("/open");
    let open = gate
        .keys()
        .transfer(PATIENCE, open, Bytes::new(), false)
        .await;
    assert_eq!(&open.expect("an answer").1[..], b"{\"signed\":false}");

    // A ticket is bound to the key as well.
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/websocket-ticket/media");
    let ticket = gate
        .keys()
        .transfer(PATIENCE, request, Bytes::new(), true)
        .await;
    let ticket: Value = serde_json::from_slice(&ticket.expect("a ticket").1).expect("JSON");
    let path = format!(
        "/ws/voice?wsTicket={}",
        ticket["ticket"].as_str().expect("a ticket")
    );
    let voice = gate.keys().socket(&path, false).await;
    voice.map_err(Unopened::words).expect("a socket");

    // An hour later there is another session, with the whole body sent again.
    stage.there.later(59 * 60 + 1);
    assert_eq!(post(&gate, "later").await, (200, json!({"body": "later"})));
    assert_eq!(stage.times("machine/oauth/token"), 2);
    // And one that the machine took back is replaced once.
    stage.there.later(11);
    stage.there.end_sessions();
    assert_eq!(post(&gate, "again").await, (200, json!({"body": "again"})));
    assert_eq!(stage.times("machine/oauth/token"), 3);
    stage.there.end_sessions();
    assert_eq!(post(&gate, "too soon").await.0, 401);
    assert_eq!(stage.times("machine/oauth/token"), 3);
}

#[tokio::test]
async fn a_machine_that_is_another_one_or_binds_nothing_gets_and_gives_nothing() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    *stage.there.claims.lock().expect("the claim") = Some("environment-9".to_owned());
    let refusal = machine.pass().await.err().expect("no session");
    assert_eq!(refusal.kind(), Kind::Blocked);
    assert_eq!(refusal.to_string(), crate::keys::OTHER_SERVER);
    // It did not get the way in.
    assert_eq!(stage.times("machine/oauth/token"), 0);
    *stage.there.claims.lock().expect("the claim") = None;
    *stage.there.kind.lock().expect("the kind") = Some("Bearer".to_owned());
    let refusal = machine.pass().await.err().expect("no session");
    assert_eq!(refusal.kind(), Kind::Blocked);
}

#[tokio::test]
async fn an_unapproved_device_says_its_code_until_it_is_approved() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    stage.there.unapproved.store(true, Ordering::SeqCst);
    let Err(Unopened::Unapproved(words)) = gate(&machine).connect().await else {
        panic!("it is not approved");
    };
    let key = account.inner().key().await.expect("a key");
    let code = super::proof::device_code(key.thumbprint());
    let expected = format!("Approve this device on A machine. It shows code {code}.");
    assert_eq!(words, expected);
    stage.there.unapproved.store(false, Ordering::SeqCst);
    assert!(gate(&machine).connect().await.is_ok());
}

#[tokio::test]
async fn a_client_is_connected_until_the_person_signs_out() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let shown = format!("{machine:?}");
    assert!(
        shown.contains(MACHINE) && !shown.contains("made-up"),
        "{shown}"
    );
    let client = Client::start_over_connect(machine, || {}).expect("a thread");
    let reached = |wanted: fn(&State) -> bool| {
        let client = &client;
        async move {
            let waiting = async {
                loop {
                    let now = client.view().connection.clone();
                    if wanted(&now) {
                        return now;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::time::timeout(PATIENCE, waiting)
                .await
                .expect("in time")
        }
    };
    reached(|now| matches!(now, State::Connected { .. })).await;
    account.sign_out();
    let blocked = reached(|now| matches!(now, State::Blocked { .. })).await;
    let State::Blocked { reason, pair_again } = blocked else {
        panic!("{blocked:?}");
    };
    assert!(!pair_again);
    assert!(reason.contains("Sign in again"), "{reason}");
}

/// Whatever goes wrong, nobody reads a secret of it.
#[tokio::test]
async fn no_refusal_says_what_was_sent() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    machine.pass().await.expect("a session");
    let mut said = Vec::new();
    let connect = format!("/v1/environments/{MACHINE}/connect");
    for (path, status) in [
        ("/v1/environments", 500),
        (connect.as_str(), 502),
        (&connect, 200),
    ] {
        let given = stage.there.given.lock().expect("given").join(" ");
        let odd = json!({"_tag": "RelayInternalError", "reason": given, "message": given});
        { stage.there.instead.lock().expect("instead") }.insert(path.to_owned(), (status, odd));
        said.push(format!("{:?}", account.machines().await));
        stage.there.later(60 * 60);
        said.push(format!("{:?}", machine.pass().await.err()));
    }
    assert!(
        said.iter().all(|said| !said.contains("made-up-")),
        "{said:?}"
    );
    assert!(stage.there.now.load(Ordering::SeqCst) > START);
}
