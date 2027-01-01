//! The whole way against a stand-in on this computer (`tests/stand_in.rs`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use hyper::body::Bytes;
use hyper::{Method, Request};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::computer::Computer;
use super::sign_in::Asker;
use super::{
    Account, Kind, Linked, Machine, Place, Reach, Refusal, Roster, SignIn, Step, World, is_of,
    over_connect, saved, service,
};
use crate::Client;
use crate::connection::{State, WayOut};
use crate::failure::Via;
use crate::keys::{Gate, Landed, Route, Unopened};
use crate::routes::Plan;
use crate::store::connect::{Kept, Lasting};
use crate::store::{Store, Vault};
use crate::transport::Trust;

mod by_address;
mod links;
/// The account service is out, and the machine lets this device in without it.
mod outage;
mod requests;
/// Connections that are used for more than one request.
mod reused;
/// The app was signed out from another device.
mod signed_out;
#[allow(dead_code, reason = "the tests with a real server use the rest of it")]
mod stand_in;

use stand_in::{COMMAND, MACHINE, START, StandIn};

/// A machine that was paired as well.
mod ways;

const RENEWED: &str = "/oauth/token refresh_token";
const REVOKED: &str = "/oauth/token/revoke";

/// Nothing here takes this long; one that waits longer has failed.
const PATIENCE: Duration = Duration::from_secs(20);

struct Stage {
    there: Arc<StandIn>,
    folder: TempDir,
    trust: Trust,
    /// How often the app was told that there is something new to read.
    woken: Arc<AtomicUsize>,
}

/// Listens on a port of this computer.
async fn a_port() -> (tokio::net::TcpListener, u16) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    (listener, port)
}

/// A machine of an account that somebody is signed in to, for the tests of the client. It is there as
/// long as the first of the two is.
pub(crate) async fn machine() -> (impl Sized, Machine) {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    ((stage, account), machine)
}

/// The key of a device where nobody is signed in, and what it is kept in.
pub(crate) async fn device_key() -> (impl Sized, super::DeviceKey) {
    let stage = Stage::new().await;
    let account = stage.app().await;
    let key = account.device_key();
    ((stage, account), key)
}

impl Stage {
    async fn new() -> Self {
        Self {
            there: StandIn::start().await,
            folder: tempfile::tempdir().expect("a folder"),
            trust: Trust::default(),
            woken: Arc::default(),
        }
    }

    fn store(&self) -> Store {
        Store::new(self.folder.path().join("app"))
    }

    fn file(&self) -> String {
        let file = self.folder.path().join("app/connect.json");
        std::fs::read_to_string(file).unwrap_or_default()
    }

    fn key_file(&self) -> String {
        let file = self.folder.path().join("app/device-key.json");
        std::fs::read_to_string(file).unwrap_or_default()
    }

    /// The app as it starts, with the way back on one of `ports`.
    async fn app_on(&self, ports: &[u16]) -> Account {
        self.app_with(self.store(), ports).await
    }

    async fn app_with(&self, store: Store, ports: &[u16]) -> Account {
        let there = Arc::clone(&self.there);
        let now = move || there.now.load(Ordering::SeqCst);
        self.app_in(store, ports, now).await
    }

    async fn app_in(
        &self,
        store: Store,
        ports: &[u16],
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Account {
        let place = Place::read(|name| self.there.variable(name)).expect("a place");
        self.app_at(place, store, ports, now).await
    }

    async fn app_at(
        &self,
        place: Place,
        store: Store,
        ports: &[u16],
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Account {
        let world = World {
            now: Arc::new(now),
            computer: Arc::new(|| Computer {
                name: Some("Made-up laptop".to_owned()),
                system: "Linux",
            }),
            ..World::real()
        };
        let asker = Asker {
            place,
            trust: self.trust.clone(),
            world,
            ports: ports.to_vec(),
        };
        let woken = Arc::clone(&self.woken);
        let wake = move || {
            woken.fetch_add(1, Ordering::SeqCst);
        };
        let account = Account::start(store, asker, wake).expect("a thread");
        account.reaches(|now| *now != SignIn::Loading).await;
        account
    }

    async fn app(&self) -> Account {
        self.app_on(&[0]).await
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
        { account.machine(&machines[0].environment_id) }.expect("signed in")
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

/// The app closes. It waits beside this thread, which is the one that the stand-in answers on.
async fn finish(account: &Account, patience: Duration) -> bool {
    let account = account.clone();
    let waited = tokio::task::spawn_blocking(move || account.finish(patience));
    waited.await.expect("no panic")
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
    assert!(!account.takes_return(), "nobody has come back");
    let answer = get(&right).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let answer = answer.to_ascii_lowercase();
    assert!(answer.contains("cache-control: no-store"));
    assert!(answer.contains("referrer-policy: no-referrer"));
    let signed_in = settled(&account).await;
    let SignIn::In { user, identity, .. } = &signed_in else {
        panic!("{signed_in:?}");
    };
    assert_eq!(user.as_deref(), Some("user_1"));
    assert_eq!(identity.as_deref(), Some("user_1@example.org"));
    assert!(account.takes_return());
    assert!(!account.takes_return(), "it is said once");
    assert!(finish(&account, PATIENCE).await);

    let again = stage.app().await;
    assert_eq!(again.sign_in_state(), signed_in);
    assert_eq!(again.machines().await.expect("the machines").len(), 1);
}

#[tokio::test]
async fn the_page_is_told_when_the_person_wants_another_account() {
    let stage = Stage::new().await;
    let account = stage.app().await;
    let (browse, address) = browser();
    account.sign_in(browse);
    let address = until(&address).await;
    assert!(address.ends_with("&client=app"), "{address}");
    account.cancel();

    let (browse, address) = browser();
    account.sign_in_as_another(browse);
    let address = until(&address).await;
    assert!(address.ends_with("&client=app&choose=1"), "{address}");
    get(&stage.there.came_back(&address)).await;
    assert!(matches!(settled(&account).await, SignIn::In { .. }));
}

#[tokio::test]
async fn the_browser_comes_back_to_the_first_port_that_is_free() {
    let stage = Stage::new().await;
    let ((_one, one), (_two, two), (free, third)) =
        (a_port().await, a_port().await, a_port().await);
    // All three are other programs': nobody is sent to a page that cannot come back.
    let account = stage.app_on(&[one, two, third]).await;
    account.sign_in(|_| panic!("the browser would come back to somebody else"));
    let ended = settled(&account).await;
    assert!(why(&ended).contains("34338, 34339 and 34340"), "{ended:?}");
    drop(free);
    let (browse, address) = browser();
    account.sign_in(browse);
    let address = until(&address).await;
    assert!(address.contains(&format!("&port={third}&")), "{address}");
    get(&stage.there.came_back(&address)).await;
    assert!(matches!(settled(&account).await, SignIn::In { .. }));
}

#[tokio::test]
async fn without_a_browser_the_person_has_the_address_to_copy() {
    let stage = Stage::new().await;
    let account = stage.app().await;
    account.sign_in(|_| false);
    let not_opened = |now: &SignIn| {
        matches!(
            now,
            SignIn::Under(Step::Browser { opened: false, .. }) | SignIn::Out { .. }
        )
    };
    let shown = tokio::time::timeout(PATIENCE, account.reaches(not_opened)).await;
    let SignIn::Under(Step::Browser { address, .. }) = shown.expect("in time") else {
        panic!("{:?}", account.sign_in_state());
    };
    // It works in the browser they open themselves.
    get(&stage.there.came_back(&address)).await;
    assert!(matches!(settled(&account).await, SignIn::In { .. }));
}

#[tokio::test]
async fn a_person_who_does_not_allow_it_can_try_again() {
    let stage = Stage::new().await;
    let account = stage.app().await;
    for (error, words) in [
        ("access_denied", "The sign-in was not allowed."),
        ("server_error", "The sign-in service refused: server_error"),
        (
            "%3Cb%3E",
            "The sign-in service gave an answer that talia cannot read.",
        ),
    ] {
        let (browse, address) = browser();
        account.sign_in(browse);
        let back = stage.there.came_back(&until(&address).await);
        let denied = back.replace("code=code-1", &format!("error={error}"));
        // Another page cannot end it.
        let foreign = denied.replace("state=", "state=x");
        assert!(get(&foreign).await.starts_with("HTTP/1.1 400"));
        assert!(matches!(account.sign_in_state(), SignIn::Under(_)));
        let page = get(&denied).await;
        assert!(
            page.contains("was not allowed") && !page.contains(error),
            "{page}"
        );
        assert_eq!(why(&settled(&account).await), words);
        assert!(account.takes_return(), "the browser is done with a no too");
    }
    stage.sign_in(&account).await;
}

/// The service opens no machine for a sign-in of the command `talia connect`, which lies on
/// servers. The app would be as one that is set up with the command's name.
#[tokio::test]
async fn a_sign_in_of_the_command_opens_no_machine() {
    let stage = Stage::new().await;
    stage.there.is_command.store(true, Ordering::SeqCst);
    let account = stage.signed_in().await;
    let named = stage.there.variable("TALIA_CONNECT_APP_CLIENT_ID");
    assert_eq!(named.as_deref(), Some(COMMAND));
    let machines = account.machines().await.expect("the list");
    for _ in 0..2 {
        let refusal = account.status(&machines[0]).await.expect_err("refused");
        assert_eq!(refusal.kind(), Kind::Blocked);
        let words = "Relay rejected the cloud session token.";
        assert_eq!(refusal.to_string(), words);
    }
    let refusal = stage.machine(&account).await.pass().await.err();
    assert_eq!(refusal.expect("no way in").kind(), Kind::Blocked);
    // It was tried with another token once, not each time, and nobody is signed out for it.
    assert_eq!(stage.times(RENEWED), 1);
    assert!(matches!(account.sign_in_state(), SignIn::In { .. }));
}

#[tokio::test]
async fn a_cancelled_sign_in_leaves_nothing() {
    let stage = Stage::new().await;
    let (free, port) = a_port().await;
    drop(free);
    let account = stage.app_on(&[port]).await;
    let (browse, address) = browser();
    account.sign_in(browse);
    let back = stage.there.came_back(&until(&address).await);
    account.cancel();
    assert_eq!(account.sign_in_state(), SignIn::Out { why: None });
    assert!(!account.takes_return());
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
    assert!(finish(&account, PATIENCE).await);
    assert_eq!(stage.times("/oauth/token authorization_code"), 0);
    assert!(!stage.folder.path().join("app/connect.json").exists());
}

#[tokio::test]
async fn a_token_is_renewed_once_ahead_of_its_end_and_the_next_one_is_kept() {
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

#[tokio::test]
async fn a_renewal_that_cannot_be_written_is_written_later() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    // In the way of the new file: a folder is not removed as a file is.
    let blocked = stage.folder.path().join("app/connect.json.new");
    std::fs::create_dir(&blocked).expect("a folder");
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

    // An app that closes tries once more, and says when what it has is lost.
    let before = stage.file();
    std::fs::create_dir(&blocked).expect("a folder");
    stage.there.later(56 * 60);
    again.machines().await.expect("the machines");
    assert!(!finish(&again, PATIENCE).await);
    assert_eq!(stage.file(), before);
    std::fs::remove_dir(&blocked).expect("gone");
    assert!(finish(&again, PATIENCE).await);
    assert_ne!(stage.file(), before);
}

/// The clock was wrong when somebody signed in, and is set right: every end is too far away.
#[tokio::test]
async fn a_clock_that_was_set_back_keeps_nothing_alive() {
    let stage = Stage::new().await;
    stage.there.later(30 * 24 * 60 * 60);
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let mut gate = gate(&machine);
    gate.open(gate.routes()[0].clone());
    assert_eq!(post(&gate, "before").await.0, 200);
    stage.there.later(-30 * 24 * 60 * 60);
    let end = || {
        stage.there.end_access();
        stage.there.end_bound();
        stage.there.end_sessions();
    };
    end();
    assert_eq!(post(&gate, "after").await, (200, json!({"body": "after"})));
    assert_eq!(stage.times(RENEWED), 1);
    account.machines().await.expect("the machines");

    // The same when the list is what notices it.
    stage.there.later(11 * 60);
    end();
    account.machines().await.expect("the machines");
    assert_eq!(stage.times(RENEWED), 2);
    // A service that takes none is not asked for one each time.
    stage.there.end_access();
    account.machines().await.expect_err("refused");
    stage.there.end_access();
    account.machines().await.expect_err("refused");
    assert_eq!(stage.times(RENEWED), 2);

    // One that did not come about is not counted: the next use gets it.
    stage.there.later(11 * 60);
    end();
    let renewal = |said| *stage.there.renewal.lock().expect("the renewal") = said;
    renewal(Some((503, json!({}))));
    let refusal = account.machines().await.expect_err("no renewal");
    assert_eq!(refusal.kind(), Kind::Later);
    let (status, _) = post(&gate, "without").await;
    assert_eq!(status, 401);
    renewal(None);
    assert_eq!(post(&gate, "again").await, (200, json!({"body": "again"})));
    account.machines().await.expect("the machines");
}

/// What could not be written is of a sign-in that another copy of the app has replaced since.
#[tokio::test]
async fn a_renewal_changes_nothing_of_somebody_else() {
    for ended in [false, true] {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        let blocked = stage.folder.path().join("app/connect.json.new");
        std::fs::create_dir(&blocked).expect("a folder");
        stage.there.later(56 * 60);
        account.machines().await.expect("the machines");
        std::fs::remove_dir(&blocked).expect("gone");

        let other = stage.app().await;
        other.sign_out();
        assert!(finish(&other, PATIENCE).await);
        "user_2".clone_into(&mut stage.there.user.lock().expect("the user"));
        stage.sign_in(&other).await;
        let before = stage.file();
        stage.there.later(56 * 60);
        if ended {
            let said = Some((400, json!({"error": "invalid_grant"})));
            *stage.there.renewal.lock().expect("the renewal") = said;
        }
        let turn = account.inner().turn();
        let refusal = account.inner().token(turn, None).await;
        assert_eq!(refusal.expect_err("not theirs").kind(), Kind::SignedOut);
        assert_eq!(stage.file(), before);
        assert_eq!(account.sign_in_state(), other.sign_in_state());
    }
}

/// The other app signs somebody in after this one has looked who is, and before it has the files to
/// itself: in between it asks for the time.
#[tokio::test]
async fn a_renewal_that_waited_for_another_app_leaves_its_sign_in_alone() {
    for ended in [false, true] {
        let stage = Stage::new().await;
        let place = Place::read(|name| stage.there.variable(name)).expect("a place");
        let (store, name) = (stage.store(), place.name());
        let (there, comes) = (Arc::clone(&stage.there), Arc::new(AtomicBool::new(false)));
        let now = {
            let comes = Arc::clone(&comes);
            move || {
                if comes.swap(false, Ordering::SeqCst) {
                    let other = Kept {
                        id: "another sign-in".to_owned(),
                        user: Some("user_2".to_owned()),
                        identity: None,
                    };
                    let held = store.hold_connect(PATIENCE).expect("nobody has it");
                    held.keep(&name, &other, "theirs").expect("kept");
                }
                there.now.load(Ordering::SeqCst)
            }
        };
        let account = stage.app_in(stage.store(), &[0], now).await;
        stage.sign_in(&account).await;
        let blocked = stage.folder.path().join("app/connect.json.new");
        std::fs::create_dir(&blocked).expect("a folder");
        stage.there.later(56 * 60);
        account.machines().await.expect("the machines");
        std::fs::remove_dir(&blocked).expect("gone");

        stage.there.later(56 * 60);
        if ended {
            let said = Some((400, json!({"error": "invalid_grant"})));
            *stage.there.renewal.lock().expect("the renewal") = said;
        }
        comes.store(true, Ordering::SeqCst);
        let turn = account.inner().turn();
        let refusal = account.inner().token(turn, None).await;
        assert_eq!(refusal.expect_err("not theirs").kind(), Kind::SignedOut);
        assert!(!comes.load(Ordering::SeqCst));
        let file = stage.file();
        assert!(file.contains("another sign-in") && file.contains("theirs"));
        let now = account.sign_in_state();
        assert!(matches!(now, SignIn::In { user: Some(user), .. } if user == "user_2"));
    }
}

/// Two copies of the app in one folder, one of which may not use the Keychain.
#[tokio::test]
async fn an_app_that_may_not_use_the_keychain_ends_no_sign_in_that_is_there() {
    let stage = Stage::new().await;
    let ring = Arc::new(Ring::default());
    let signed = || stage.store().kept_in(Arc::clone(&ring) as Arc<dyn Vault>);
    let account = stage.app_with(signed(), &[0]).await;
    stage.sign_in(&account).await;
    let machine = stage.machine(&account).await;
    machine.pass().await.expect("a session");
    let look = || (stage.file(), ring.0.lock().expect("the entries").clone());
    let before = look();
    assert!(!before.0.contains("made-up-"));
    assert_eq!(before.1.len(), 2);

    let plain = stage.app().await;
    let state = plain.sign_in_state();
    assert!(why(&state).contains("Keychain of the signed talia"));
    // A press opens no browser for what could not be kept.
    plain.sign_in(|_| panic!("it cannot be kept"));
    assert!(why(&settled(&plain).await).contains("Keychain of the signed talia"));
    plain.machines().await.expect_err("nobody");
    plain.sign_out();
    assert!(finish(&plain, PATIENCE).await);
    assert_eq!(look(), before);
    assert_eq!(stage.times(REVOKED), 0);

    account.machines().await.expect("the machines");
    let again = stage.app_with(signed(), &[0]).await;
    let machine = stage.machine(&again).await;
    machine.pass().await.expect("a session, with the same key");
    assert_eq!(look(), before);
}

/// The same machine in a sign-in and in the next one.
pub(crate) async fn machine_of_two_sign_ins() -> (impl Sized, Machine, Machine) {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let before = account.machine(MACHINE).expect("signed in");
    account.sign_out();
    assert!(finish(&account, PATIENCE).await);
    stage.sign_in(&account).await;
    let now = account.machine(MACHINE).expect("signed in again");
    ((stage, account), before, now)
}

/// A Keychain of a test's own.
#[derive(Debug, Default)]
struct Ring(Mutex<BTreeMap<String, String>>, AtomicBool);

impl Vault for Ring {
    fn get(&self, account: &str) -> std::io::Result<Option<String>> {
        Ok(self.0.lock().expect("the entries").get(account).cloned())
    }

    fn set(&self, account: &str, token: &str) -> std::io::Result<()> {
        let mut entries = self.0.lock().expect("the entries");
        entries.insert(account.to_owned(), token.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> std::io::Result<bool> {
        if self.1.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("it is locked"));
        }
        self.0.lock().expect("the entries").remove(account);
        Ok(true)
    }
}

/// The same with a person who is asked each time, from `asks` on.
#[derive(Debug, Default)]
pub(crate) struct Person {
    ring: Ring,
    asks: AtomicBool,
    asked: AtomicUsize,
    says_yes: AtomicBool,
    /// They do not answer as long as this is so.
    thinks: Mutex<bool>,
    answers: Condvar,
}

impl Vault for Person {
    fn get(&self, account: &str) -> std::io::Result<Option<String>> {
        if self.asks.load(Ordering::SeqCst) {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let thinks = self.thinks.lock().expect("the person");
            drop(self.answers.wait_while(thinks, |thinks| *thinks));
            if !self.says_yes.load(Ordering::SeqCst) {
                return Err(std::io::Error::other("Denied"));
            }
        }
        self.ring.get(account)
    }

    fn set(&self, account: &str, token: &str) -> std::io::Result<()> {
        self.ring.set(account, token)
    }

    fn delete(&self, account: &str) -> std::io::Result<bool> {
        self.ring.delete(account)
    }
}

impl Person {
    pub(crate) fn times(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    pub(crate) fn thinks(&self, thinks: bool) {
        *self.thinks.lock().expect("the person") = thinks;
        self.answers.notify_all();
    }

    pub(crate) async fn is_asked(&self, times: usize) {
        holds(|| self.times() >= times).await;
    }
}

/// Waits until this is so.
pub(crate) async fn holds(so: impl Fn() -> bool) {
    let waiting = async {
        while !so() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting).await.expect("so");
}

/// A machine of an account whose Keychain asks the person from now on. Nothing of it is in memory, as
/// after a start.
async fn behind_a_keychain() -> (Stage, Account, Machine, Arc<Person>) {
    let stage = Stage::new().await;
    let person = Arc::new(Person::default());
    let store = || { stage.store() }.kept_in(Arc::clone(&person) as Arc<dyn Vault>);
    let account = stage.app_with(store(), &[0]).await;
    stage.sign_in(&account).await;
    drop(account);
    let account = stage.app_with(store(), &[0]).await;
    person.asks.store(true, Ordering::SeqCst);
    let machine = account.machine(MACHINE).expect("signed in");
    (stage, account, machine, person)
}

pub(crate) async fn machine_behind_a_keychain() -> (impl Sized, Machine, Arc<Person>) {
    let (stage, account, machine, person) = behind_a_keychain().await;
    ((stage, account), machine, person)
}

/// The key of a device whose Keychain asks the person from now on.
pub(crate) async fn device_key_behind_a_keychain() -> (impl Sized, super::DeviceKey, Arc<Person>) {
    let (stage, account, _, person) = behind_a_keychain().await;
    let key = account.device_key();
    ((stage, account), key, person)
}

/// Without the sessions for an outage Talia Connect works as well, and a disk asks nobody.
#[tokio::test]
async fn only_the_keychain_itself_counts_as_its_no_to_the_sessions() {
    use super::reads::{Entry, Reads};
    let stage = Stage::new().await;
    let person = Arc::new(Person::default());
    let store = { stage.store() }.kept_in(Arc::clone(&person) as Arc<dyn Vault>);
    let (place, id) = ("a place", "a sign-in".to_owned());
    let kept = Kept {
        id: id.clone(),
        user: None,
        identity: None,
    };
    let session = Lasting {
        environment_id: MACHINE.to_owned(),
        origin: "http://192.0.2.10:4773".to_owned(),
        of_account: false,
        key: "a thumbprint".to_owned(),
        token: "made-up".into(),
        until: 1,
    };
    let held = store.hold_connect(PATIENCE).expect("nobody has it");
    held.keep(place, &kept, "made-up").expect("kept");
    held.keep_lasting(place, &id, &[session]).expect("kept");
    drop(held);

    let reads = Reads::default();
    let read = || reads.read(&store, Entry::Sessions, || store.lasting(place, &id));
    assert_eq!(read().ok().map(|all| all.len()), Some(1));
    person.asks.store(true, Ordering::SeqCst);
    assert!(
        read().is_err() && reads.is_any_refused(),
        "the person said no"
    );
    reads.forget();

    // The file cannot be read any more.
    let file = stage.folder.path().join("app/connect.json");
    std::fs::remove_file(&file).expect("gone");
    std::fs::create_dir(&file).expect("a folder in its place");
    assert!(
        read().is_err() && !reads.is_any_refused(),
        "nobody was asked"
    );
    assert_eq!(person.times(), 1);
    // What opens the account goes by the rule of before.
    let read = reads.read(&store, Entry::SignIn, || store.lasting(place, &id));
    assert!(read.is_err() && reads.is_any_refused());
}

/// The dialog can stand there for longer than anything waits for it.
#[tokio::test]
async fn what_the_person_says_after_the_try_is_over_counts() {
    for (has_key, says_yes) in [(false, false), (true, false), (true, true)] {
        let (_stage, account, machine, person) = behind_a_keychain().await;
        if has_key {
            person.asks.store(false, Ordering::SeqCst);
            let key = account.inner().key().await;
            assert!(key.is_ok());
            person.asks.store(true, Ordering::SeqCst);
        }
        person.says_yes.store(says_yes, Ordering::SeqCst);
        person.thinks(true);
        let tries = || {
            let machine = machine.clone();
            tokio::spawn(async move { machine.pass().await.is_ok() })
        };
        let first = tries();
        person.is_asked(1).await;
        tokio::time::pause();
        tokio::time::advance(super::machine::PATIENCE * 2).await;
        assert!(!first.await.expect("no panic"), "its time is over");
        tokio::time::resume();
        assert!(machine.is_keychain_asked() && !machine.waits_for_a_press());

        // One that gives up too, and one that still waits when the person answers.
        let gone = tries();
        tokio::time::sleep(Duration::from_millis(20)).await;
        gone.abort();
        let _ = gone.await;
        let waits = tries();
        tokio::time::sleep(Duration::from_millis(20)).await;
        person.thinks(false);
        assert_eq!(waits.await.expect("no panic"), says_yes);
        holds(|| !machine.is_keychain_asked()).await;
        assert_eq!(person.times(), 1, "{has_key} {says_yes}");
        assert_eq!(machine.waits_for_a_press(), !says_yes);
        machine.hears_press();
        assert!(!machine.waits_for_a_press());
    }
}

#[tokio::test]
async fn a_keychain_that_keeps_the_sign_in_keeps_nothing_of_worth() {
    let stage = Stage::new().await;
    let ring = Arc::new(Ring::default());
    let store = || { stage.store() }.kept_in(Arc::clone(&ring) as Arc<dyn Vault>);
    let account = stage.app_with(store(), &[0]).await;
    stage.sign_in(&account).await;
    drop(account);
    // After another start they are in the Keychain and nowhere else.
    let account = stage.app_with(store(), &[0]).await;
    ring.1.store(true, Ordering::SeqCst);
    account.sign_out();
    finish(&account, PATIENCE).await;
    assert!(why(&account.sign_in_state()).contains("could not be removed"));
    assert_eq!((stage.times(REVOKED), stage.there.renewable()), (1, 0));
}

/// The sign-in with another account that begins right after it does not cover that up.
#[tokio::test]
async fn a_sign_out_that_stays_on_the_disk_is_told_over_the_next_sign_in() {
    let stage = Stage::new().await;
    let ring = Arc::new(Ring::default());
    let store = { stage.store() }.kept_in(Arc::clone(&ring) as Arc<dyn Vault>);
    let account = stage.app_with(store, &[0]).await;
    stage.sign_in(&account).await;
    ring.1.store(true, Ordering::SeqCst);
    // The sign-out waits for this at the disk until the next sign-in is on its way.
    let held = stage.store().hold_connect(PATIENCE).expect("nobody has it");
    account.sign_out();
    let (browse, address) = browser();
    account.sign_in_as_another(browse);
    until(&address).await;
    drop(held);
    let told = account.reaches(|now| matches!(now, SignIn::Out { why: Some(_) }));
    let told = tokio::time::timeout(PATIENCE, told).await.expect("in time");
    assert!(why(&told).contains("could not be removed"), "{told:?}");
}

#[tokio::test]
async fn signing_out_ends_everything_at_once_and_on_the_disk() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    machine.pass().await.expect("a session");
    let other = stage.app().await;
    let (file, key) = (stage.file(), stage.key_file());
    assert!(!key.is_empty());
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
    assert!(finish(&account, PATIENCE).await);
    assert!(!stage.file().contains("made-up-"));
    // The service was told as well: what renews is worth nothing to whoever had a copy.
    assert_eq!((stage.times(REVOKED), stage.there.renewable()), (1, 0));
    ended(other.machines().await.expect_err("nobody"));
    assert!(stage.app().await.sign_in_state() == SignIn::Out { why: None });

    // Somebody else signs in: what was given before stays over.
    "user_2".clone_into(&mut stage.there.user.lock().expect("the user"));
    stage.sign_in(&account).await;
    ended(machine.pass().await.err().expect("no session"));
    let theirs = stage.machine(&account).await;
    theirs.pass().await.expect("a session");
    // The app's key is the same one: a machine that approved it knows it.
    assert_eq!(stage.key_file(), key);
    assert!(!stage.file().contains("\"key\""));
}

#[tokio::test]
async fn a_service_that_does_not_answer_holds_no_sign_out_up() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.there.deaf.store(true, Ordering::SeqCst);
    account.sign_out();
    // The disk is what counts: it says yes, and has waited for the service only as long as told.
    assert!(finish(&account, Duration::from_secs(1)).await);
    assert!(!stage.file().contains("made-up-"));
    stage.sign_in(&account).await;
}

/// Signing out while a sign-in is being written: whatever comes first, nobody is signed in.
#[tokio::test]
async fn a_sign_out_is_not_lost_to_a_sign_in_that_ends_at_that_moment() {
    let stage = Stage::new().await;
    for round in 0..40 {
        let account = stage.app().await;
        let (browse, address) = browser();
        account.sign_in(browse);
        let back = stage.there.came_back(&until(&address).await);
        let coming = tokio::spawn(async move { get(&back).await });
        for _ in 0..round * 20 {
            tokio::task::yield_now().await;
        }
        account.sign_out();
        let _ = coming.await;
        assert!(finish(&account, PATIENCE).await);
        let state = account.sign_in_state();
        assert_eq!(state, SignIn::Out { why: None }, "round {round}");
        assert!(!stage.file().contains("made-up-"), "round {round}");
    }
}

#[tokio::test]
async fn a_forwarded_port_ends_with_the_sign_in() {
    use crate::details_card::forward::{self, Forward, Told};
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    // A connection has had a session, and with it the machine's address.
    machine.pass().await.expect("a session");
    let mut gate = gate(&machine);
    gate.open(gate.routes()[0].clone());
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let tell = Arc::new(move |seen| drop(tell.send(seen)));
    let (_inbox, inbox) = tokio::sync::mpsc::unbounded_channel();
    let run = tokio::spawn(forward::run(gate.keys(), Forward::Unprobed(0), inbox, tell));
    let Some(crate::browser::stream::Seen::Said(said)) = told.recv().await else {
        panic!("it said nothing");
    };
    let Some(Told::Listening(port)) = Told::read(&said) else {
        panic!("{said}");
    };
    let mut open = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("a listener");
    let tunnel = async {
        while stage.times("machine/api/preview/tunnel") == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, tunnel)
        .await
        .expect("a tunnel");
    // A connection that is lost alone ends nothing.
    gate.close();
    assert!(!run.is_finished());

    account.sign_out();
    let ended = tokio::time::timeout(PATIENCE, run).await;
    ended.expect("in time").expect("no panic");
    let read = tokio::time::timeout(PATIENCE, open.read(&mut [0])).await;
    assert!(matches!(read.expect("in time"), Ok(0) | Err(_)));
    let another = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
    assert!(another.is_err());
}

/// A machine that is paired as well keeps its door, and not what went over the account.
#[tokio::test]
async fn a_pages_connection_over_the_account_ends_with_the_sign_in() {
    use crate::browser::{door::Door, stream::Seen};
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    machine.pass().await.expect("a session");
    let session = crate::Session {
        origin: "http://127.0.0.1:9".to_owned(),
        environment_id: MACHINE.to_owned(),
        label: String::new(),
        token: "made-up-paired".into(),
    };
    let paired = Route::paired("paired", session);
    let mut gate = Gate::by(
        Route::over_connect("", machine),
        vec![paired],
        Trust::default(),
    );
    gate.open(gate.routes()[0].clone());
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let tell = Arc::new(move |seen| drop(tell.send(seen)));
    let (_inbox, inbox) = tokio::sync::mpsc::unbounded_channel();
    let door = Door::default();
    let run = tokio::spawn(door.clone().run(gate.keys(), inbox, tell));
    assert_eq!(told.recv().await, Some(Seen::Open));
    let address = door.address().expect("it listens");
    let (key, at) = { address.strip_prefix("socks5://talia:") }
        .and_then(|rest| rest.split_once('@'))
        .expect("a key and a place");
    let mut page = tokio::net::TcpStream::connect(at).await.expect("a door");
    let length = u8::try_from(key.len()).expect("a short key");
    let mut says = [&[5, 1, 2, 1, 5][..], b"talia", &[length], key.as_bytes()].concat();
    says.extend([5, 1, 0, 1, 127, 0, 0, 1, 0x1f, 0x90]);
    page.write_all(&says).await.expect("said");
    let mut answer = [0; 14];
    let heard = tokio::time::timeout(PATIENCE, page.read_exact(&mut answer)).await;
    heard.expect("in time").expect("an answer");
    assert_eq!(answer[..6], [5, 2, 1, 0, 5, 0]);

    account.sign_out();
    let read = tokio::time::timeout(PATIENCE, page.read(&mut [0])).await;
    assert!(matches!(read.expect("in time"), Ok(0) | Err(_)));
    assert!(!run.is_finished() && door.address().is_some());
}

/// The other running copy of the app has a machine open.
#[tokio::test]
async fn another_running_app_hears_of_a_sign_out_within_a_minute() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let other = stage.app().await;
    let machine = stage.machine(&other).await;
    machine.pass().await.expect("a session");
    account.sign_out();
    assert!(finish(&account, PATIENCE).await);
    assert!(matches!(other.sign_in_state(), SignIn::In { .. }));
    // A minute that takes no time, and then the time it needs to look.
    tokio::time::pause();
    let watched = machine.clone();
    let watching = tokio::spawn(async move { watched.keep_fresh().await });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    let ended = tokio::time::timeout(PATIENCE, watching).await;
    ended.expect("within a minute").expect("no panic");
    assert_eq!(other.sign_in_state(), SignIn::Out { why: None });
    machine.over().await;
}

/// The same while the machine refuses this device.
#[tokio::test]
async fn a_sign_out_is_heard_of_after_a_refusal_too() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let other = stage.app().await;
    let machine = stage.machine(&other).await;
    stage.there.unapproved.store(true, Ordering::SeqCst);
    let watching = tokio::spawn(async move { machine.keep_fresh().await });
    let turns = async |done: &dyn Fn() -> bool| {
        let turning = async {
            while !done() {
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(60)).await;
                tokio::time::resume();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(24 * 60 * 60), turning).await
    };
    let asked = || stage.times("machine/oauth/token") > 0;
    turns(&asked).await.expect("it asks for a session");
    account.sign_out();
    assert!(finish(&account, PATIENCE).await);
    let ended = || watching.is_finished();
    turns(&ended).await.expect("it looks");
    assert_eq!(other.sign_in_state(), SignIn::Out { why: None });
}

#[tokio::test]
async fn an_answer_that_comes_after_signing_out_is_dropped() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let turn = account.inner().turn();
    account.sign_out();
    let late = account.inner().token(turn, None).await;
    assert_eq!(late.expect_err("dropped").kind(), Kind::SignedOut);
    assert!(finish(&account, PATIENCE).await);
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
        tunnel: true,
    };
    assert_eq!(machines, std::slice::from_ref(&machine));
    let status = account.status(&machine).await.expect("its state");
    let expected = service::Status {
        online: true,
        why: None,
        label: Some("Renamed".to_owned()),
        protocol: Some(2),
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
    Gate::by(
        Route::over_connect("", machine.clone()),
        Vec::new(),
        Trust::default(),
    )
}

async fn open(gate: &Gate) -> Result<Landed, Unopened> {
    gate.connect(Plan::default()).await.0
}

/// What goes on over a connection keeps its session while another connection is tried beside it.
#[tokio::test]
async fn a_spare_that_does_not_reach_the_machine_leaves_the_session_as_it_is() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let gate = gate(&machine);
    assert!(open(&gate).await.is_ok());
    let service = format!("/v1/environments/{MACHINE}/connect");
    let asked = stage.times(&service);
    let away = "machine/.well-known/t3/environment".to_owned();
    { stage.there.instead.lock().expect("instead") }.insert(away.clone(), (503, json!({})));
    for _ in 0..4 {
        let plan = Plan {
            beside: true,
            ..Plan::default()
        };
        let (opened, _) = gate.connect(plan).await;
        assert!(matches!(opened, Err(Unopened::Failed(_))));
    }
    assert_eq!(stage.times(&service), asked);
    // An attempt of its own asks the service where the machine is by now.
    assert!(open(&gate).await.is_err());
    { stage.there.instead.lock().expect("instead") }.remove(&away);
    assert!(open(&gate).await.is_ok());
    assert_eq!(stage.times(&service), asked + 1);
}

/// `POST`s this with the session and gives what came back.
async fn post(gate: &Gate, body: &'static str) -> (u16, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/x?after=3");
    let keys = gate.keys();
    let sent = keys.transfer(PATIENCE, request, Bytes::from(body), true);
    let (status, body) = sent.await.expect("an answer");
    let body = serde_json::from_slice(&body).unwrap_or_default();
    (status.as_u16(), body)
}

#[tokio::test]
async fn every_request_to_a_machine_carries_a_session_for_this_device() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let mut gate = gate(&machine);
    let opened = open(&gate).await;
    let landed = opened.map_err(Unopened::words).expect("a socket");
    gate.open(landed.route.clone());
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
async fn a_machine_that_was_taken_out_of_the_account_says_so() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let refused = json!({
        "_tag": "RelayEnvironmentConnectNotAuthorizedError", "code": "x", "traceId": "t",
        "reason": "environment_link_not_found",
    });
    let path = format!("/v1/environments/{MACHINE}/connect");
    { stage.there.instead.lock().expect("instead") }.insert(path, (403, refused));
    let opened = open(&gate(&machine)).await;
    assert!(matches!(opened, Err(Unopened::Blocked(_, WayOut::Link))));
}

#[tokio::test]
async fn an_unapproved_device_says_its_code_until_it_is_approved() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    stage.there.unapproved.store(true, Ordering::SeqCst);
    let Err(Unopened::Unapproved(why)) = open(&gate(&machine)).await else {
        panic!("it is not approved");
    };
    let key = account.inner().key().await.expect("a key");
    let code = super::proof::device_code(key.thumbprint());
    let expected = format!("Approve this device on A machine. It shows code {code}.");
    assert_eq!(why.to_string(), expected);
    assert!(why.awaits_approval() && why.via == Via::Connect, "{why:?}");
    let logged = format!("{why:?}");
    assert!(!logged.contains(&code) && !why.words.contains(&code));
    stage.there.unapproved.store(false, Ordering::SeqCst);
    assert!(open(&gate(&machine)).await.is_ok());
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
    let mut client = Client::start_over(Route::over_connect("", machine), Vec::new(), None, || {})
        .expect("a thread");
    let connected = client.until(|view| matches!(view.connection, State::Connected { .. }));
    let connected = tokio::time::timeout(PATIENCE, connected).await;
    connected.expect("in time").expect("a connection");
    account.sign_out();
    let blocked = client.until(|view| matches!(view.connection, State::Blocked { .. }));
    let blocked = tokio::time::timeout(PATIENCE, blocked).await;
    let blocked = blocked.expect("in time").expect("the end of it").connection;
    let State::Blocked { reason, way_out } = blocked else {
        panic!("{blocked:?}");
    };
    assert_eq!(way_out, WayOut::SignIn);
    assert!(reason.words.contains("Sign in again"), "{reason}");
}

/// Waits until nothing is asked any more.
async fn asked(account: &Account) -> Arc<Roster> {
    let waiting = async {
        loop {
            let roster = account.roster();
            if !roster.asking {
                return roster;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let ended = tokio::time::timeout(PATIENCE, waiting).await;
    ended.expect("an end")
}

#[tokio::test]
async fn the_list_of_the_machines_says_how_each_is_and_is_of_one_sign_in() {
    let stage = Stage::new().await;
    let account = stage.app().await;
    account.refresh();
    assert_eq!(*account.roster(), Roster::default(), "nobody is signed in");
    stage.sign_in(&account).await;
    let SignIn::In { id, .. } = account.sign_in_state() else {
        panic!("nobody");
    };

    account.refresh();
    let roster = asked(&account).await;
    assert_eq!(roster.sign_in.as_ref(), Some(&id));
    let [one] = &roster.machines[..] else {
        panic!("{roster:?}");
    };
    assert_eq!(
        (one.label(), &one.reach, one.other_version),
        ("Renamed", &Reach::Online, None)
    );
    assert_eq!(roster.tunnels, Some(5));
    // One more is in the account, at an address that is of no use here.
    assert_eq!(roster.unusable, ["environment-2"]);

    // A look a moment later asks nothing. One after half a minute does.
    let list = "/v1/environments";
    account.look_again();
    asked(&account).await;
    assert_eq!(stage.times(list), 1);
    stage.there.later(31);
    let path = format!("/v1/environments/{MACHINE}/status");
    let said = |status: u16, body: Value| {
        let mut instead = stage.there.instead.lock().expect("instead");
        instead.insert(path.clone(), (status, body));
    };
    said(500, json!({}));
    account.look_again();
    let roster = asked(&account).await;
    assert_eq!(stage.times(list), 2);
    // What it called itself is still known, and how it is is not.
    assert_eq!(roster.machines[0].label(), "Renamed");
    assert!(matches!(roster.machines[0].reach, Reach::Unknown { .. }));

    // After a failure a look asks at once.
    let endpoint = json!({"httpBaseUrl": stage.there.machine});
    let old = json!({"environmentId": MACHINE, "label": "Old"});
    said(
        200,
        json!({
            "environmentId": MACHINE, "endpoint": endpoint, "status": "offline",
            "checkedAt": "2026-12-26T10:00:00.000Z", "descriptor": old,
        }),
    );
    account.look_again();
    let roster = asked(&account).await;
    assert!(matches!(roster.machines[0].reach, Reach::Offline { .. }));
    let older = Some(crate::failure::Cause::Outdated);
    assert_eq!(
        roster.machines[0].other_version, older,
        "one from before versions"
    );

    // A list that is not given leaves the one there is.
    { stage.there.instead.lock().expect("instead") }.insert(list.to_owned(), (503, json!({})));
    account.refresh();
    let failed = asked(&account).await;
    assert!(failed.problem.is_some());
    assert_eq!(failed.machines, roster.machines);
    stage.there.instead.lock().expect("instead").clear();

    // The number of tunnels is the service's. One that does not say it has upstream's, and one
    // that does not answer changes nothing and hides no machine.
    let limit = "/v1/client/t3chat-link";
    for (status, body, tunnels) in [
        (200, json!({"available": false, "link": null}), 3),
        (503, json!({}), 3),
        (
            200,
            json!({"available": false, "link": null, "maxTunnelsOverride": 8}),
            8,
        ),
    ] {
        { stage.there.instead.lock().expect("instead") }.insert(limit.to_owned(), (status, body));
        account.refresh();
        let roster = asked(&account).await;
        assert_eq!((roster.tunnels, roster.machines.len()), (Some(tunnels), 1));
        assert_eq!(roster.problem, None);
    }
    stage.there.instead.lock().expect("instead").clear();

    // Taken out of the account.
    let (told, hears) = tokio::sync::oneshot::channel();
    account.deregister_then(MACHINE.to_owned(), move |done| {
        let _ = told.send(done);
    });
    let done = tokio::time::timeout(PATIENCE, hears)
        .await
        .expect("in time");
    done.expect("an answer").expect("it is out");
    assert!(account.roster().machines.is_empty());

    account.refresh();
    account.sign_out();
    assert_eq!(*account.roster(), Roster::default());
    assert!(finish(&account, PATIENCE).await);
    assert_eq!(*account.roster(), Roster::default(), "also what comes late");
}

/// A saved machine of the account is connected to at the start, before the files were read.
#[tokio::test]
async fn a_saved_machine_waits_for_the_sign_in_to_be_read_and_needs_no_keychain() {
    let stage = Stage::new().await;
    let ring = Arc::new(Ring::default());
    let store = || { stage.store() }.kept_in(Arc::clone(&ring) as Arc<dyn Vault>);
    let account = stage.app_with(store(), &[0]).await;
    stage.sign_in(&account).await;
    let SignIn::In { id, .. } = account.sign_in_state() else {
        panic!("nobody");
    };
    let linked = &account.machines().await.expect("the machines")[0];
    let session = saved(&id, linked);
    assert!(over_connect(&session.origin) && is_of(&session.origin, &id));
    assert!(!is_of(&session.origin, "another sign-in"));
    let entries = || ring.0.lock().expect("the entries").clone();
    let before = entries();
    store().save(&session).expect("saved");
    assert!(!store().settle().expect("settled"));
    assert_eq!(store().open(MACHINE), Some(Ok(session.clone())));
    assert_eq!(entries(), before);
    drop(account);

    // Not `app_with`, which waits.
    let place = Place::read(|name| stage.there.variable(name)).expect("a place");
    let there = Arc::clone(&stage.there);
    let asker = Asker {
        place,
        trust: Trust::default(),
        world: World {
            now: Arc::new(move || there.now.load(Ordering::SeqCst)),
            ..World::real()
        },
        ports: vec![0],
    };
    let account = Account::start(store(), asker, || {}).expect("a thread");
    let machine = account.machine(MACHINE).expect("one that waits");
    let pass = machine.pass().await.expect("a session");
    assert_eq!(pass.origin, stage.there.machine);

    ring.1.store(true, Ordering::SeqCst);
    store()
        .remove(MACHINE)
        .expect("a locked Keychain is not asked");
    assert!(store().machines().is_empty());
}

/// Nobody knows who is signed in: the machine is there, says why it is not reached, and is once the
/// file can be read.
#[tokio::test]
async fn a_saved_machine_says_that_the_sign_in_cannot_be_read_and_goes_on_when_it_can() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let SignIn::In { id, .. } = account.sign_in_state() else {
        panic!("nobody");
    };
    assert!(finish(&account, PATIENCE).await);
    drop(account);
    let file = stage.folder.path().join("app/connect.json");
    let good = stage.file();
    std::fs::write(&file, "{ no").expect("damaged");

    let account = stage.app().await;
    assert!(matches!(
        account.sign_in_state(),
        SignIn::Out { why: Some(_) }
    ));
    assert!(!account.is_out());
    let machine = account.machine(MACHINE).expect("it is there");
    let refused = machine.pass().await.err().expect("no session");
    assert_eq!(refused.kind(), super::refusal::Kind::Later);
    let words = refused.to_string();
    assert!(words.contains("could not be read"), "{words}");

    std::fs::write(&file, good).expect("whole again");
    let pass = machine.pass().await.expect("a session");
    assert_eq!(pass.origin, stage.there.machine);
    let now = account.sign_in_state();
    assert!(matches!(now, SignIn::In { id: now, .. } if now == id));

    // Not where it was somebody's who has signed out since.
    std::fs::write(&file, "{ no").expect("damaged");
    let account = stage.app().await;
    let machine = account.machine(MACHINE).expect("it is there");
    std::fs::remove_file(&file).expect("signed out");
    assert!(machine.pass().await.is_err());
    assert!(account.is_out());
    assert!(account.machine(MACHINE).is_none());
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
        (connect.as_str(), 200),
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
