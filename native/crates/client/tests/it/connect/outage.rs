//! The account service is out, with a real server: that it says that it can let this device go on, finds
//! out itself, does so, and for how long. The rules one by one are in the tests of `talia-auth` and of
//! this crate, each with a stand-in for the other half.

use std::sync::atomic::{AtomicU32, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::Ed25519KeyPair;
use serde_json::{Value, json};
use talia_native_testing::token_of;

use super::by_address::{DAY, is_connected, own, says};
use super::*;

/// The seed of the key that the account service signs with here, and that key.
const SEED: [u8; 32] = [1; 32];
const KEY: &str = "-----BEGIN PUBLIC KEY-----\n\
    MCowBQYDK2VwAyEAiojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w=\n-----END PUBLIC KEY-----\n";
/// Whether the account service is there, for whoever asks without a sign-in.
const HEALTH: &str = "/health";
const TOKEN: &str = "/v1/client/dpop-token";

fn now() -> i64 {
    let since = std::time::SystemTime::UNIX_EPOCH.elapsed();
    i64::try_from(since.expect("a clock").as_millis()).expect("a time")
}

/// A real server that is linked with the account, and an app that is signed in there.
struct Linked {
    home: Home,
    server: Server,
    there: Arc<StandIn>,
    id: String,
    key: String,
    /// Through its tunnel, or at an address that it told itself.
    by_tunnel: bool,
    /// How often the service has said yes.
    yeses: AtomicU32,
}

impl Linked {
    async fn new(by_tunnel: bool) -> Self {
        let home = Home::new();
        let server = Server::start(&home, 0).await;
        let (there, account) = signed_in(&home, &server).await;
        let key = account.device_key().thumbprint().await.expect("a key");
        assert!(finish(account).await);
        let id = http::environment(&server.origin).await.expect("a server");
        let this = Self {
            home,
            server,
            there,
            id: id.environment_id,
            key,
            by_tunnel,
            yeses: AtomicU32::new(0),
        };
        this.link().await;
        this
    }

    /// As an app links it (`crates/talia-connect/src/files.rs`), but for the service's `https`, and
    /// without a tunnel, which the server would have to open. The wish is first, and the link only once
    /// the server has seen that: it takes away a link that nobody wants, also one that came just after
    /// it had looked for the wish. In life it writes both itself, and does not look meanwhile.
    async fn link(&self) {
        let state = self.home.path().join("base/userdata");
        let since = "2026-12-26T10:00:00.000Z";
        let link = json!({
            "service": self.there.service, "issuer": self.there.service, "user": "user_1",
            "credential": "made-up", "serviceKey": KEY, "wish": since,
        });
        let write = |path: &str, content: Value| {
            let path = state.join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            // Whole at once: the server looks at any time.
            let new = path.with_extension("new");
            std::fs::write(&new, talia_json::stringify(&content)).expect("written");
            std::fs::rename(new, path).expect("in its place");
        };
        write("connect/wanted.json", json!({"since": since}));
        let told = state.join("connect/status.json");
        let seen = async {
            loop {
                let told = std::fs::read(&told).ok();
                let told = told.and_then(|told| serde_json::from_slice::<Value>(&told).ok());
                if told.is_some_and(|told| told["wish"] == since) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let seen = tokio::time::timeout(PATIENCE, seen).await;
        seen.expect("the server sees the wish");
        write("secrets/connect-link.bin", link);
    }

    /// The service will say yes once: it has asked this server for a code for the device.
    async fn vouches(&self) {
        let seconds = now() / 1000;
        let once = self.yeses.fetch_add(1, Ordering::Relaxed);
        let claims = json!({
            "iss": self.there.service, "aud": format!("t3-env:{}", self.id), "sub": "user_1",
            "environmentId": self.id, "jti": format!("jti-{once}"), "nonce": format!("once-{once}"),
            "iat": seconds, "exp": seconds + 300, "scope": ["environment:connect"],
            "clientProofKeyThumbprint": self.key, "cnf": {"jkt": self.key},
        });
        let head = json!({"alg": "EdDSA", "typ": "t3-cloud-mint+jwt"});
        let [head, claims] =
            [head, claims].map(|part| URL_SAFE_NO_PAD.encode(talia_json::stringify(&part)));
        let signed = format!("{head}.{claims}");
        let key = Ed25519KeyPair::from_seed_unchecked(&SEED).expect("a key");
        let signature = URL_SAFE_NO_PAD.encode(key.sign(signed.as_bytes()));
        let note = json!({"proof": format!("{signed}.{signature}")});
        let path = "/api/t3-connect/mint-credential";
        let (status, said) = says(&self.server.origin, path, "", Some(note)).await;
        assert_eq!(status, "200", "{said}");
        let code = said["credential"].as_str().expect("a code").to_owned();
        let mut real = self.there.real.lock().expect("a server");
        real.as_mut().expect("a real one").code = code;
    }

    fn connect(&self) -> String {
        format!("/v1/environments/{}/connect", self.id)
    }

    /// The app gets no answer of the service. That is its own line, for all that the server knows.
    fn app_hears_nothing(&self) {
        let mut cut = self.there.cut.lock().expect("the cuts");
        cut.extend([TOKEN.to_owned(), self.connect()]);
    }

    /// Nobody does. With `silent` not even that the line is dead.
    fn is_out(&self, silent: bool) {
        self.app_hears_nothing();
        if silent {
            self.there.holds(HEALTH);
        } else {
            { self.there.cut.lock().expect("the cuts") }.insert(HEALTH.to_owned());
        }
    }

    /// The app starts: it has no session in its memory.
    async fn starts(&self) -> (Account, Client) {
        // The stand-in looks at the time of each proof.
        self.there.now.store(now(), Ordering::SeqCst);
        let place = Place::read(|name| self.there.variable(name)).expect("a place");
        let store = Store::in_home(&self.home.path().join("home"));
        let account = Account::open_at(store, place, 0).expect("a thread");
        account.reaches(|now| *now != SignIn::Loading).await;
        let machine = account.machine(&self.id).expect("signed in");
        let route = if self.by_tunnel {
            Route::over_connect("", machine)
        } else {
            let near = self.server.origin.replace("127.0.0.1", "0.0.0.0");
            Route::told(&near, &machine)
        };
        let client = Client::start_over(route, Vec::new(), None, || {}).expect("a thread");
        (account, client)
    }

    /// The app starts and is let in, and closes. Gives how its session there is called.
    async fn is_let_in(&self) -> String {
        let (account, mut client) = self.starts().await;
        is_connected(&mut client).await;
        let its = own(&mut client).await;
        assert_eq!(account.let_in_until(&self.id), None);
        drop(client);
        assert!(finish(account).await);
        its["sessionId"].as_str().expect("its name").to_owned()
    }

    /// The app starts and is not let in, and closes.
    async fn is_kept_out(&self) {
        let (account, mut client) = self.starts().await;
        is_away(&mut client).await;
        assert_eq!(account.let_in_until(&self.id), None);
        drop(client);
        assert!(finish(account).await);
    }

    /// Lets a day pass, for the server: the service's yes is as old as that then.
    fn a_day_later(&self) {
        let data = self.home.path().join("base/userdata/statev2.sqlite");
        let data = rusqlite::Connection::open(data).expect("the data");
        data.busy_timeout(PATIENCE).expect("a wait");
        let change = "UPDATE talia_connect_yes SET said_at = said_at - ?1, ends_at = ends_at - ?1";
        assert_eq!(data.execute(change, [DAY]).expect("changed"), 1);
    }
}

/// The app closes. It waits beside this thread, which is the one that the stand-in answers on.
async fn finish(account: Account) -> bool {
    let waited = tokio::task::spawn_blocking(move || account.finish(PATIENCE));
    waited.await.expect("no panic")
}

async fn is_away(client: &mut Client) {
    until(client, "that it is not let in", |view| {
        matches!(
            view.connection,
            State::Waiting { .. } | State::Blocked { .. }
        )
    })
    .await;
}

#[tokio::test]
async fn a_real_server_lets_this_device_go_on_while_the_service_is_out_and_for_a_day() {
    let _turn = ONE_AT_A_TIME.lock().await;
    for by_tunnel in [false, true] {
        let linked = Linked::new(by_tunnel).await;
        linked.vouches().await;
        let vouched = now();
        linked.is_let_in().await;
        assert_eq!(linked.there.count(HEALTH), 0);

        // The service says no to whoever comes without a sign-in, and so it is there.
        linked.app_hears_nothing();
        let (account, mut client) = linked.starts().await;
        is_away(&mut client).await;
        assert_eq!(account.let_in_until(&linked.id), None);
        assert_eq!(linked.there.count(HEALTH), 1, "the server asks itself");

        linked.is_out(!by_tunnel);
        // A try can come too early, while the last answer counts, and the next one takes seven
        // seconds of silence.
        let goes_on = client.until(|view| matches!(view.connection, State::Connected { .. }));
        let goes_on = tokio::time::timeout(PATIENCE * 2, goes_on).await;
        assert!(goes_on.is_ok_and(|view| view.is_some()), "it goes on");
        let until = account.let_in_until(&linked.id).expect("without it");
        let end = vouched + DAY;
        assert!((until - end).abs() < 60_000, "{until}, not {end}");
        // Its session is a good one.
        let its = own(&mut client).await;
        assert_eq!(its["authenticated"], true, "{its}");
        drop(client);
        assert!(finish(account).await);

        linked.a_day_later();
        linked.is_kept_out().await;

        // The service is there again.
        if !by_tunnel {
            linked.there.lets_go(HEALTH);
        }
        { linked.there.cut.lock().expect("the cuts") }.clear();
        linked.vouches().await;
        linked.is_let_in().await;
    }
}

/// Of the account, or at the machine. The service is out only after that.
#[tokio::test]
async fn a_real_server_lets_no_device_go_on_that_was_taken_out_before() {
    let _turn = ONE_AT_A_TIME.lock().await;
    for by_tunnel in [false, true] {
        let linked = Linked::new(by_tunnel).await;
        let owner = linked.server.pair().await;
        let by_owner = format!("Bearer {}", token_of(&owner));

        // Of the account: the service says so to the app, whose session at the server is a good one.
        linked.vouches().await;
        linked.is_let_in().await;
        let no = json!({
            "_tag": "RelayEnvironmentConnectNotAuthorizedError", "code": "x", "traceId": "t",
            "reason": "environment_link_not_found",
        });
        { linked.there.instead.lock().expect("instead") }.insert(linked.connect(), (403, no));
        linked.is_kept_out().await;
        linked.is_out(false);
        linked.is_kept_out().await;
        assert_eq!(linked.there.count(HEALTH), 0, "the server is not asked");
        linked.there.instead.lock().expect("instead").clear();
        linked.there.cut.lock().expect("the cuts").clear();

        // At the server, of which the app hears nothing.
        linked.vouches().await;
        let session: Value = linked.is_let_in().await.into();
        let one = json!({"sessionId": session});
        let revoke = "/api/auth/clients/revoke";
        let said = says(&linked.server.origin, revoke, &by_owner, Some(one)).await;
        assert_eq!(said, ("200".to_owned(), json!({"revoked": true})));
        linked.is_out(false);
        linked.is_kept_out().await;
        assert_eq!(linked.there.count(HEALTH), 0, "nobody asks for it");
    }
}
