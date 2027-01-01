//! `talia connect` and its sign-in, with a stand-in for the account service.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use http_body_util::{BodyExt as _, Empty};
use hyper::body::Bytes;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_connect::Screen;
use talia_connect::command::{Around, Background, Browser, Command, Doing, Host, run};
use talia_kernel::Env;
use talia_opencode::ledger::Ledger;
use talia_prims::{ManualClock, SystemRandom, Uuids};
use talia_store::{OwnerLock, StateDir};
use talia_tunnel::State;
use tempfile::TempDir;
use tokio::sync::mpsc;
use url::Url;

use crate::service::{Got, LOOK, Linked, OF_COMMAND, Patient, Service, a_moment, descriptor, soon};
use crate::support::START;

pub const ID: &str = "7a11a000-0000-4000-8000-000000000001";

/// What a person at the terminal sees and does.
#[derive(Clone, Default)]
pub struct Person {
    said: Arc<Mutex<String>>,
    opened: Arc<Mutex<Vec<String>>>,
    has_no_browser: bool,
    /// What happens elsewhere while the command reads its variables.
    meanwhile: Option<Arc<dyn Fn() + Send + Sync>>,
    /// What comes of starting a server in the background: none can be, usually.
    pub background: Option<Arc<dyn Fn() -> Background + Send + Sync>>,
    /// Why this person gets no server.
    refused: Option<&'static str>,
    /// Why there is no program for the tunnel.
    pub no_program: Option<&'static str>,
    /// Requests, too, end by the time of the test.
    hurries: bool,
}

impl Person {
    pub fn who_hurries() -> Self {
        Self {
            hurries: true,
            ..Self::default()
        }
    }
}

impl Host for Person {
    fn may_run(&self) -> Result<(), String> {
        self.refused.map_or(Ok(()), |why| Err(why.to_owned()))
    }

    fn background(&self) -> Doing<'_, Background> {
        let started = self.background.as_ref().map(|starts| starts());
        let started = started.unwrap_or(Background::Unavailable);
        Box::pin(std::future::ready(started))
    }

    fn tunnel_program(&self) -> Doing<'_, Result<(), String>> {
        let why = self.no_program.map(str::to_owned);
        Box::pin(std::future::ready(why.map_or(Ok(()), Err)))
    }
}

impl Person {
    pub fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }
}

/// A machine on which nothing of Talia Connect was used.
struct Machine {
    service: Service,
    clock: ManualClock,
    dir: TempDir,
}

fn variables(service: &Service) -> BTreeMap<&'static str, String> {
    let host = service.address.strip_prefix("http://").unwrap();
    let key = STANDARD.encode(format!("{host}$"));
    BTreeMap::from([
        ("TALIA_CONNECT_URL", service.address.clone()),
        ("TALIA_CONNECT_PAGE_URL", "https://page.example".to_owned()),
        ("TALIA_CONNECT_CLERK_KEY", format!("pk_test_{key}")),
        ("TALIA_CONNECT_CLI_CLIENT_ID", "the-client".to_owned()),
    ])
}

/// Runs `command`, where `typed` is what the person types.
pub async fn told(
    service: &Service,
    clock: &ManualClock,
    state_dir: PathBuf,
    person: Person,
    command: Command,
    mut typed: mpsc::UnboundedReceiver<String>,
) -> Result<String, String> {
    let variables = variables(service);
    let requests = if person.hurries { &[] } else { OF_COMMAND };
    let clock = Arc::new(Patient(clock.clone(), requests, Arc::default()));
    let (say, browse) = (person.clone(), person.clone());
    let mut around = Around {
        host: &person,
        state_dir,
        env: Env {
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone())),
            clock,
        },
        random: Arc::new(SystemRandom),
        variable: &|name| {
            if let Some(meanwhile) = &person.meanwhile {
                meanwhile();
            }
            variables.get(name).cloned()
        },
        browser: Browser::Elsewhere,
        callback_port: 0,
        host_name: " box ".to_owned(),
        version: "1.0.0",
        screen: Screen {
            say: &|what| *say.said.lock().unwrap() += &format!("{what}\n"),
            browse: &|address| {
                browse.opened.lock().unwrap().push(address.to_owned());
                !browse.has_no_browser
            },
            lines: &mut typed,
        },
        draws: Some(|_| Some("a code".to_owned())),
        is_watched: true,
    };
    let done = run(command, &mut around).await;
    done.map_err(|error| error.to_string())
}

pub fn nothing_typed() -> mpsc::UnboundedReceiver<String> {
    mpsc::unbounded_channel().1
}

impl Machine {
    async fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let state = dir.path().join("userdata");
        std::fs::create_dir_all(state.join("secrets")).unwrap();
        std::fs::write(state.join("environment-id"), ID).unwrap();
        let clock = ManualClock::at(START);
        Self {
            service: Service::open(&clock).await,
            clock,
            dir,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join("userdata").join(name)
    }

    fn read(&self, name: &str) -> Value {
        let text = std::fs::read_to_string(self.path(name)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn signed_in(&self, lasts: Duration) {
        let lasts = i64::try_from(lasts.as_millis()).unwrap();
        let signed_in = json!({
            "accessToken": "the-access-token",
            "refreshToken": "the-refresh-token",
            "expiresAtEpochMs": START + lasts,
            "identity": "me@example.org",
            "place": self.service.place(),
        });
        let path = self.path("secrets/connect-sign-in.bin");
        std::fs::write(path, signed_in.to_string()).unwrap();
    }

    async fn run(&self, command: Command) -> Result<String, String> {
        self.run_as(Person::default(), command, nothing_typed())
            .await
    }

    async fn run_as(
        &self,
        person: Person,
        command: Command,
        typed: mpsc::UnboundedReceiver<String>,
    ) -> Result<String, String> {
        let state_dir = self.path("");
        told(
            &self.service,
            &self.clock,
            state_dir,
            person,
            command,
            typed,
        )
        .await
    }
}

fn granted(refresh: Option<&str>) -> Value {
    let claims = json!({ "sub": "user_1", "email": "me@example.org" });
    let claims = URL_SAFE_NO_PAD.encode(claims.to_string());
    json!({ "body": {
        "access_token": "a-new-access-token",
        "refresh_token": refresh,
        "id_token": refresh.map(|_| format!("head.{claims}.signature")),
        "expires_in": 86400,
        "token_type": "bearer",
    } })
}

fn failed(status: u16, error: &str) -> Value {
    json!({ "status": status, "body": { "error": error } })
}

async fn visit(address: &str) -> (u16, String) {
    let connector = hyper_util::client::legacy::connect::HttpConnector::new();
    let client = hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
        .build::<_, Empty<Bytes>>(connector);
    let answer = client.get(address.parse().unwrap()).await.unwrap();
    let status = answer.status().as_u16();
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn a_browser_here_signs_the_machine_in_and_comes_back_to_it() {
    let machine = Machine::new().await;
    let (person, (typed, lines)) = (Person::default(), mpsc::unbounded_channel());
    machine
        .service
        .answers([granted(Some("a-new-refresh-token"))]);
    let login = machine.run_as(person.clone(), Command::Login(Some(Browser::Here)), lines);
    let browser = async {
        soon("the address", || person.said().contains("/connect#")).await;
        typed.send(String::new()).unwrap();
        soon("a browser", || !person.opened.lock().unwrap().is_empty()).await;
        let address = person.opened.lock().unwrap()[0].clone();
        let said = person.said();
        let places = [
            "ON THIS MACHINE",
            "any other computer type h and Enter",
            &address,
        ]
        .map(|part| said.find(part).unwrap_or_else(|| panic!("{part}: {said}")));
        assert!(places.is_sorted(), "the address comes last: {said}");
        let address = Url::parse(&address).unwrap();
        assert_eq!(
            address.origin().ascii_serialization(),
            "https://page.example"
        );
        assert_eq!((address.path(), address.query()), ("/connect", None));
        let asked = url::form_urlencoded::parse(address.fragment().unwrap().as_bytes());
        let asked: BTreeMap<String, String> = asked.into_owned().collect();
        let names: Vec<&String> = asked.keys().collect();
        assert_eq!(names, ["challenge", "port", "state"]);
        let back = format!("http://127.0.0.1:{}/callback", asked["port"]);
        for wrong in ["", "?code=x", "?code=x&state=y", "?state=", "?code=&state="] {
            let state = if wrong.ends_with("state=") {
                asked["state"].as_str()
            } else {
                ""
            };
            let (status, said) = visit(&format!("{back}{wrong}{state}")).await;
            let expected = "Invalid Talia Connect authorization callback.";
            assert_eq!((status, said.as_str()), (400, expected), "{wrong}");
        }
        let state = &asked["state"];
        let (status, page) = visit(&format!("{back}?code=the-code&state={state}")).await;
        assert_eq!(status, 200);
        assert!(page.contains("This machine is signed in"));
        (asked["challenge"].clone(), back)
    };
    let (login, (challenge, back)) = tokio::join!(login, browser);
    assert_eq!(login.unwrap(), "✓ Signed in as me@example.org\n");

    let got = machine.service.got();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].path, "/oauth/token");
    let mut form = got[0].body.clone();
    let verifier = form
        .as_object_mut()
        .unwrap()
        .remove("code_verifier")
        .unwrap();
    let hash = Sha256::digest(verifier.as_str().unwrap());
    assert_eq!(URL_SAFE_NO_PAD.encode(hash), challenge);
    let expected = json!({
        "grant_type": "authorization_code", "code": "the-code", "redirect_uri": back,
        "client_id": "the-client",
    });
    assert_eq!(form, expected);

    let name = "secrets/connect-sign-in.bin";
    let kept = machine.read(name);
    assert_eq!(kept["accessToken"], "a-new-access-token");
    assert_eq!(kept["refreshToken"], "a-new-refresh-token");
    assert_eq!(kept["expiresAtEpochMs"], START + 86_400_000);
    let mode = std::fs::metadata(machine.path(name))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    // Signing in is not yet letting anybody in.
    assert_eq!(machine.read("connect/wanted.json"), Value::Null);
}

#[test]
fn the_browser_of_this_machine_is_only_for_who_sits_at_it() {
    use Browser::{Elsewhere, Here};
    let x = ("DISPLAY", ":0");
    let tmux = ("TERM_PROGRAM", "tmux");
    for (variables, terminal, on_linux, on_a_mac) in [
        // A console, and tmux on a server.
        (vec![], true, Elsewhere, Here),
        (vec![tmux, ("TMUX", "/tmp/x")], true, Elsewhere, Here),
        (vec![("TERM_PROGRAM", "vscode")], true, Elsewhere, Here),
        (vec![x], true, Here, Here),
        (vec![("WAYLAND_DISPLAY", "wayland-0")], true, Here, Here),
        (vec![("DISPLAY", "")], true, Elsewhere, Here),
        (vec![("WSL_DISTRO_NAME", "Ubuntu")], true, Here, Here),
        (vec![("WSL_INTEROP", "/run/WSL/1")], true, Here, Here),
        (vec![x], false, Elsewhere, Elsewhere),
        // With X11 forwarding, too.
        (vec![x, ("SSH_CONNECTION", "a")], true, Elsewhere, Elsewhere),
        (
            vec![x, ("SSH_TTY", "/dev/pts/1")],
            true,
            Elsewhere,
            Elsewhere,
        ),
        // The terminal in a client, and tmux in it.
        (
            vec![x, ("TERM_PROGRAM", "t3code")],
            true,
            Elsewhere,
            Elsewhere,
        ),
        (
            vec![x, tmux, ("T3CODE_THREAD_ID", "t")],
            true,
            Elsewhere,
            Elsewhere,
        ),
        // What a person exports says nothing of that.
        (vec![x, ("T3CODE_HOME", "/data")], true, Here, Here),
    ] {
        for (is_mac, expected) in [(false, on_linux), (true, on_a_mac)] {
            let variable = |name: &str| {
                let mut all = variables.iter();
                all.find(|(it, _)| *it == name)
                    .map(|(_, value)| (*value).to_owned())
            };
            let found = Browser::at_hand(variable, terminal, is_mac);
            assert_eq!(
                found, expected,
                "{variables:?}, {terminal}, a Mac: {is_mac}"
            );
        }
    }
}

#[tokio::test]
async fn a_code_signs_in_from_any_device() {
    let code = json!({ "body": {
        "device_code": "the-device-code",
        "user_code": "ABCD-EFGH",
        "verification_uri": "https://page.example/device",
        "verification_uri_complete": "https://page.example/device?user_code=ABCD-EFGH",
        "expires_in": 600,
        "interval": 4,
    } });
    let machine = Machine::new().await;
    let person = Person {
        has_no_browser: true,
        ..Person::default()
    };
    machine.service.answers([
        code.clone(),
        failed(400, "authorization_pending"),
        failed(400, "slow_down"),
        json!({ "status": 502 }),
        granted(Some("a-new-refresh-token")),
    ]);
    let (typed, lines) = mpsc::unbounded_channel();
    // The browser here does not open, so the person goes on elsewhere.
    typed.send(String::new()).unwrap();
    typed.send("H".to_owned()).unwrap();
    let login = machine.run_as(person.clone(), Command::Login(Some(Browser::Here)), lines);
    let approval = async {
        let got = machine.service.hears(1).await;
        assert_eq!(got[0].path, "/oauth/device_authorization");
        let asked = json!({
            "client_id": "the-client", "scope": "openid profile email offline_access",
        });
        assert_eq!(got[0].body, asked);
        soon("the code", || person.said().contains("Code: ABCD-EFGH")).await;
        for pause in [4, 4, 9, 14].map(Duration::from_secs) {
            a_moment().await;
            machine
                .clock
                .advance(pause - Duration::from_millis(1))
                .await;
            a_moment().await;
            assert_eq!(machine.service.count(), 0, "{pause:?}");
            machine.clock.advance(Duration::from_millis(1)).await;
            let got: Vec<Got> = machine.service.hears(1).await;
            let asked = json!({
                "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                "device_code": "the-device-code",
                "client_id": "the-client",
            });
            assert_eq!(got[0].body, asked);
        }
    };
    let (login, ()) = tokio::join!(login, approval);
    assert_eq!(login.unwrap(), "✓ Signed in as me@example.org\n");
    let said = person.said();
    assert!(said.contains("No browser could be opened here"), "{said}");
    assert!(
        said.contains("https://page.example/device?user_code=ABCD-EFGH"),
        "{said}"
    );
    assert!(said.contains("Expires in 10 min"), "{said}");
    assert!(said.ends_with("\n✓ Approved.\n"), "{said}");

    for (answer, why) in [
        (failed(400, "access_denied"), "denied"),
        (failed(400, "expired_token"), "in time"),
        (failed(400, "invalid_client"), "invalid_client (HTTP 400)"),
        (json!({ "body": {} }), "talia cannot read"),
    ] {
        let (machine, person) = (Machine::new().await, Person::default());
        machine.service.answers([code.clone(), answer]);
        let login = machine.run_as(person.clone(), Command::Login(None), nothing_typed());
        let time = async {
            machine.service.hears(1).await;
            a_moment().await;
            machine.clock.advance(Duration::from_secs(4)).await;
        };
        let (login, ()) = tokio::join!(login, time);
        let refused = login.unwrap_err();
        assert!(refused.contains(why), "{refused}");
        assert!(!person.said().contains("Approved"), "{}", person.said());
        assert_eq!(machine.read("secrets/connect-sign-in.bin"), Value::Null);
    }
}

#[tokio::test]
async fn a_token_near_its_end_is_renewed_once_for_everybody() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::from_secs(299));
    machine.service.answers([granted(None)]);
    let people = [Person::default(), Person::default()];
    let link =
        |person: &Person| machine.run_as(person.clone(), Command::Link(None), nothing_typed());
    let (one, two) = tokio::join!(link(&people[0]), link(&people[1]));
    for (person, said) in people.iter().zip([one.unwrap(), two.unwrap()]) {
        // The renewal does not say who it is; the sign-in did.
        assert_eq!(person.said(), "✓ Signed in as me@example.org\n");
        assert!(said.contains("linked when talia starts"), "{said}");
    }
    let got = machine.service.got();
    assert_eq!(got.len(), 1);
    let form = json!({
        "grant_type": "refresh_token", "refresh_token": "the-refresh-token",
        "client_id": "the-client",
    });
    assert_eq!(
        (got[0].path.as_str(), &got[0].body),
        ("/oauth/token", &form)
    );
    let kept = machine.read("secrets/connect-sign-in.bin");
    assert_eq!(kept["accessToken"], "a-new-access-token");
    assert_eq!(kept["refreshToken"], "the-refresh-token");
}

#[tokio::test]
async fn a_sign_in_that_ended_asks_for_another_and_a_service_that_is_down_does_not() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::ZERO);
    machine.service.answers([failed(503, "server_error")]);
    let refused = machine.run(Command::Link(None)).await.unwrap_err();
    assert!(refused.contains("server_error (HTTP 503)"), "{refused}");
    assert_eq!(machine.read("connect/wanted.json"), Value::Null);

    machine.service.got();
    machine
        .service
        .answers([failed(400, "invalid_grant"), failed(400, "invalid_client")]);
    let person = Person::default();
    let link = machine.run_as(person.clone(), Command::Link(None), nothing_typed());
    assert!(link.await.is_err());
    assert!(person.said().contains("has ended. Sign in again"));
    let got = machine.service.got();
    let paths: Vec<&str> = got.iter().map(|got| got.path.as_str()).collect();
    assert_eq!(paths, ["/oauth/token", "/oauth/device_authorization"]);
}

/// No server runs: one is started, and then the machine is linked by it. Where
/// that cannot be, the command to run is named.
#[tokio::test]
async fn a_server_is_started_in_the_background_for_the_link() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::from_secs(3600));
    let said = machine.run(Command::Link(None)).await.unwrap();
    let keep = "Keep this command running: `talia serve`\nThis machine is linked when talia starts";
    let expected = format!("Background service unavailable.\n{keep}");
    assert!(said.starts_with(&expected), "{said}");
    let person = Person {
        background: Some(Arc::new(|| Background::Failed("It is full.".to_owned()))),
        ..Person::default()
    };
    let said = machine.run_as(person, Command::Link(None), nothing_typed());
    let said = said.await.unwrap();
    let expected = format!("Service setup failed: It is full.\n{keep}");
    assert!(said.starts_with(&expected), "{said}");

    // The server that starts takes up the wish and says how it goes.
    let (wanted, status) = (
        machine.path("connect/wanted.json"),
        machine.path("connect/status.json"),
    );
    let person = Person {
        background: Some(Arc::new(move || {
            let wish = std::fs::read(&wanted).expect("it is wanted before that");
            let wish: Value = serde_json::from_slice(&wish).unwrap();
            let told = json!({
                "pid": 1, "wish": wish["since"], "state": "failed", "since": "then",
                "why": "The account is full.",
            });
            std::fs::write(&status, told.to_string()).unwrap();
            Background::Runs("Service installed · talia 1 · Log: /x".to_owned())
        })),
        ..Person::default()
    };
    let link = machine.run_as(person.clone(), Command::Link(None), nothing_typed());
    assert_eq!(
        link.await.unwrap_err(),
        "The account is full.\nMore info: https://github.com/talialabs/talia/blob/main/docs/\
         connect-troubleshooting.md#when-a-machine-cannot-be-reached-through-talia-connect"
    );
    assert_eq!(
        person.said(),
        "✓ Signed in as me@example.org\nService installed · talia 1 · Log: /x\nLinking this \
         machine ...\n"
    );
}

/// As with `sudo`, whose server would be root's: no sign-in, no wish, no request.
#[tokio::test]
async fn whoever_may_not_run_a_server_changes_nothing() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::from_secs(3600));
    let person = Person {
        refused: Some("Run this as yourself."),
        ..Person::default()
    };
    let ask = Command::Ask {
        address: "theo@example.com".parse().unwrap(),
        json: false,
    };
    for command in [Command::Link(None), ask] {
        let run = machine.run_as(person.clone(), command, nothing_typed());
        assert_eq!(run.await.unwrap_err(), "Run this as yourself.");
    }
    assert_eq!(machine.service.count(), 0);
    assert_eq!(person.said(), "");
    assert!(!machine.path("connect/wanted.json").exists());
    assert!(!machine.path("secrets/connect-request.bin").exists());
    // What starts nothing is for everybody.
    let status = Command::Status { json: false };
    let status = machine.run_as(person, status, nothing_typed()).await;
    assert!(status.is_ok(), "{status:?}");
}

/// The service that is there may start by itself: two servers would want the
/// same data.
#[tokio::test]
async fn nobody_is_told_to_run_a_server_beside_a_service_that_does_not_start() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::from_secs(3600));
    let person = Person {
        background: Some(Arc::new(|| Background::Stuck("It is broken.".to_owned()))),
        ..Person::default()
    };
    let link = || machine.run_as(person.clone(), Command::Link(None), nothing_typed());
    let not_there = json!({ "body": { "ok": false } });
    machine.service.answers([not_there]);
    let said = link().await.unwrap_err();
    assert!(
        said.starts_with("Service setup failed: It is broken.\nTalia Connect was turned on"),
        "{said}"
    );
    assert!(said.contains("is off again"), "{said}");
    assert!(said.ends_with("then run `talia connect` again."), "{said}");
    assert!(!said.contains("serve"), "{said}");
    assert!(!machine.path("connect/wanted.json").exists());

    // What was wanted before that stays, and is named.
    machine.run(Command::Link(None)).await.unwrap();
    let said = link().await.unwrap_err();
    assert!(said.contains("Talia Connect is on"), "{said}");
    assert!(
        said.contains("`talia connect unlink` turns it off"),
        "{said}"
    );
    assert!(!said.contains("serve"), "{said}");
    assert!(machine.path("connect/wanted.json").exists());
}

#[tokio::test]
async fn without_a_server_the_wish_is_written_down_and_taken_back() {
    let machine = Machine::new().await;
    let status = async || {
        let status = machine.run(Command::Status { json: true }).await.unwrap();
        serde_json::from_str::<Value>(&status).unwrap()
    };
    assert_eq!(status().await["desired"], false);
    let none = machine.run(Command::Unlink).await.unwrap();
    assert_eq!(none, "This machine is not linked.\n");
    assert_eq!(machine.service.count(), 0);

    machine.signed_in(Duration::from_secs(3600));
    let said = machine.run(Command::Link(None)).await.unwrap();
    assert!(
        said.contains("This machine is linked when talia starts"),
        "{said}"
    );
    let wish = machine.read("connect/wanted.json");
    assert_eq!(wish["place"], json!(machine.service.place()));
    let now = status().await;
    assert_eq!(
        (&now["desired"], &now["linked"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(now["identity"], "me@example.org");
    let words = machine.run(Command::Status { json: false }).await.unwrap();
    assert!(words.contains("signed in as me@example.org"), "{words}");
    assert!(words.contains("talia does not run"), "{words}");

    // It could be in the account already: the service was not asked here. The
    // first time it does not answer.
    let said = machine.run(Command::Unlink).await.unwrap();
    assert!(said.contains("can no longer be reached"), "{said}");
    assert!(said.contains("run `talia connect unlink` again"), "{said}");
    assert_eq!(machine.service.got().len(), 1);
    machine.service.answers([
        json!({ "body": { "ok": true } }),
        json!({ "body": { "ok": false } }),
    ]);
    let said = machine.run(Command::Unlink).await.unwrap();
    assert!(said.contains("It is taken out of the account"), "{said}");
    let got = machine.service.got();
    assert_eq!(got[0].method, "DELETE");
    assert_eq!(got[0].path, format!("/v1/client/environment-links/{ID}"));
    assert_eq!(
        got[0].authorization.as_deref(),
        Some("Bearer the-access-token")
    );
    let none = machine.run(Command::Unlink).await.unwrap();
    assert_eq!(none, "This machine is not linked.\n");
    assert_eq!(machine.service.got().len(), 1);
    let now = status().await;
    assert_eq!(
        (&now["desired"], &now["signedIn"]),
        (&json!(false), &json!(true))
    );

    // The account is asked, should the last `unlink` not have reached it.
    machine
        .service
        .answers([json!({ "body": { "ok": false } })]);
    let said = machine.run(Command::Logout).await.unwrap();
    assert_eq!(said, "✓ Signed out on this machine.\n");
    assert_eq!(status().await["signedIn"], false);
    assert_eq!(machine.service.got().len(), 1);
}

impl Machine {
    /// Linked, as a server leaves it that is not there any more.
    fn linked(&self, revoked: bool) {
        self.signed_in(Duration::from_secs(3600));
        std::fs::create_dir_all(self.path("connect")).unwrap();
        let wish = json!({ "since": "then", "place": self.service.place() });
        std::fs::write(self.path("connect/wanted.json"), wish.to_string()).unwrap();
        let link = json!({
            "service": self.service.address, "issuer": self.service.address, "user": "user_1",
            "credential": "the-credential", "serviceKey": "a key", "host": "a.connect.example",
            "tunnel": { "id": "tunnel-1", "port": 3773, "since": "then" }, "wish": "then",
            "revoked": revoked,
        });
        std::fs::write(self.path("secrets/connect-link.bin"), link.to_string()).unwrap();
    }

    async fn says(&self) -> String {
        self.run(Command::Status { json: false }).await.unwrap()
    }
}

#[tokio::test]
async fn a_machine_that_another_account_has_is_not_silently_left_there() {
    let machine = Machine::new().await;
    let not_there = json!({ "body": { "ok": false } });
    machine.linked(false);
    machine.service.answers([not_there.clone()]);
    let said = machine.run(Command::Unlink).await.unwrap();
    let whose = "The account of me@example.org does not have this machine. If another one lists it";
    assert!(said.contains(whose), "{said}");
    assert!(said.contains("https://page.example"), "{said}");

    // Somebody took it out, which is why it is not there.
    machine.linked(true);
    let status = machine.says().await;
    assert!(status.contains("taken out of the account"), "{status}");
    machine.service.answers([not_there]);
    let said = machine.run(Command::Unlink).await.unwrap();
    assert!(!said.contains("does not have"), "{said}");
}

#[tokio::test]
async fn a_link_with_another_account_is_named_as_long_as_it_is_there() {
    let machine = Machine::new().await;
    machine.linked(false);
    let open = "still linked with another account, whose devices can come in";
    assert!(!machine.says().await.contains(open));
    let sign_in = "secrets/connect-sign-in.bin";
    let mut signed_in = machine.read(sign_in);
    signed_in["user"] = "user_1".into();
    let write = |value: &Value| std::fs::write(machine.path(sign_in), value.to_string()).unwrap();
    write(&signed_in);
    assert!(!machine.says().await.contains(open));
    signed_in["user"] = "user_2".into();
    write(&signed_in);
    let status = machine.says().await;
    assert!(status.contains(open), "{status}");
    let status = machine.run(Command::Status { json: true }).await.unwrap();
    assert!(status.contains("\"otherAccount\":true"), "{status}");
    machine.linked(true);
    write(&signed_in);
    assert!(!machine.says().await.contains(open));

    // Signing in as somebody else says it at once. The link was made for a
    // service at another address, which is as good as another account.
    machine.linked(false);
    let mut link = machine.read("secrets/connect-link.bin");
    link["service"] = "https://another.example".into();
    let link_there = link;
    let path = machine.path("secrets/connect-link.bin");
    std::fs::write(path, link_there.to_string()).unwrap();
    let code = json!({ "body": {
        "device_code": "the-device-code", "user_code": "ABCD-EFGH", "expires_in": 600,
        "interval": 1, "verification_uri": "https://page.example/device",
    } });
    machine.service.answers([code, granted(None)]);
    let login = machine.run(Command::Login(Some(Browser::Elsewhere)));
    let time = async {
        loop {
            a_moment().await;
            machine.clock.advance(Duration::from_secs(1)).await;
        }
    };
    let said = tokio::select! {
        said = login => said.unwrap(),
        () = time => unreachable!(),
    };
    assert!(said.contains("✓ Signed in"), "{said}");
    assert!(said.contains(open), "{said}");

    // So does linking it with this one.
    let person = Person::default();
    let link = machine.run_as(person.clone(), Command::Link(None), nothing_typed());
    link.await.unwrap();
    let said = person.said();
    assert!(said.contains("through https://another.example"), "{said}");
    // `unlink` would ask this service about it, and not the other.
    assert!(!said.contains("unlink"), "{said}");
    machine
        .service
        .answers([json!({ "body": { "ok": false } })]);
    let said = machine.run(Command::Unlink).await.unwrap();
    assert!(said.contains("If another one lists it"), "{said}");
    assert!(!said.contains("page.example"), "{said}");

    // While it is signed in there, it can be taken out there first.
    machine.linked(false);
    let mut signed_in = machine.read(sign_in);
    signed_in["place"]["service"] = "https://another.example".into();
    write(&signed_in);
    std::fs::write(
        machine.path("secrets/connect-link.bin"),
        link_there.to_string(),
    )
    .unwrap();
    let no = json!({ "status": 400, "body": { "error": "invalid_client" } });
    machine.service.answers([no]);
    let person = Person::default();
    let link = machine.run_as(person.clone(), Command::Link(None), nothing_typed());
    link.await.unwrap_err();
    let said = person.said();
    assert!(said.contains("run `talia connect unlink` first"), "{said}");
}

#[tokio::test]
async fn no_page_is_named_for_a_link_whose_page_is_not_known() {
    let machine = Machine::new().await;
    for (service, names_it) in [("https://another.example", false), ("", true)] {
        machine.linked(false);
        std::fs::remove_file(machine.path("connect/wanted.json")).unwrap();
        std::fs::remove_file(machine.path("secrets/connect-sign-in.bin")).unwrap();
        let mut link = machine.read("secrets/connect-link.bin");
        if !service.is_empty() {
            link["service"] = service.into();
        }
        let path = machine.path("secrets/connect-link.bin");
        std::fs::write(path, link.to_string()).unwrap();
        let said = machine.run(Command::Unlink).await.unwrap();
        assert!(said.contains("still lists this machine"), "{said}");
        assert_eq!(said.contains("https://page.example"), names_it, "{said}");
    }
    assert_eq!(machine.service.count(), 0);
}

#[tokio::test]
async fn what_a_killed_server_said_counts_no_more() {
    let machine = Machine::new().await;
    machine.linked(false);
    let told = json!({ "pid": 1, "wish": "then", "state": "open", "since": "then" });
    std::fs::write(machine.path("connect/status.json"), told.to_string()).unwrap();
    assert!(machine.says().await.contains("talia does not run"));
    let _runs = OwnerLock::acquire(&StateDir::new(machine.path(""))).unwrap();
    let running = |running: Value| {
        let path = machine.path("server-runtime.json");
        std::fs::write(path, running.to_string()).unwrap();
    };
    running(json!({ "pid": 1 }));
    assert!(
        machine
            .says()
            .await
            .contains("its tunnel is open, since then")
    );
    running(json!({ "pid": 2 }));
    assert!(machine.says().await.contains("talia has not begun"));

    // One with a test session never begins, and nobody waits for it.
    running(json!({ "pid": 2, "testSession": true }));
    assert!(machine.says().await.contains("has a test session"));
    let said = machine.run(Command::Link(None)).await.unwrap();
    assert!(said.contains("has a test session"), "{said}");
    machine.service.answers([json!({ "body": { "ok": true } })]);
    let said = machine.run(Command::Unlink).await.unwrap();
    assert!(said.contains("can no longer be reached"), "{said}");
    assert!(!machine.path("secrets/connect-link.bin").exists());
}

/// Its `cloudflared` lives on, and leads to whatever takes the port next.
#[tokio::test]
async fn the_tunnel_of_a_killed_server_is_ended_before_anything_is_said() {
    use std::os::unix::process::CommandExt as _;

    let machine = Machine::new().await;
    machine.linked(false);
    let mut program = std::process::Command::new("sleep");
    let mut program = program.arg("1000").process_group(0).spawn().unwrap();
    let clock = Arc::new(machine.clock.clone());
    // That talia named its folder in another way.
    let folder = machine.path("the-same");
    std::os::unix::fs::symlink(machine.path(""), &folder).unwrap();
    let ledger = Ledger::of(&folder, "relay-clients", "a relay client", clock);
    let entry = ledger.track(program.id(), 3773, &["1000".to_owned()]).await;
    let entry = entry.unwrap();
    let text = std::fs::read_to_string(&entry).unwrap();
    let mut recorded: Value = serde_json::from_str(&text).unwrap();
    // This process is not the talia that was killed.
    recorded["owner"]["startTime"] = "long ago".into();
    std::fs::write(&entry, recorded.to_string()).unwrap();

    let time = async {
        loop {
            a_moment().await;
            machine.clock.advance(Duration::from_secs(1)).await;
        }
    };
    let said = tokio::select! {
        said = machine.says() => said,
        () = time => unreachable!(),
    };
    assert!(said.contains("talia does not run"), "{said}");
    let ended = program.wait().unwrap();
    assert!(!ended.success());
    assert!(!entry.exists());
}

#[tokio::test]
async fn signing_out_works_when_the_service_does_not() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::from_secs(3600));
    machine.run(Command::Link(None)).await.unwrap();
    // The stand-in has no answer: it says 500.
    let said = machine.run(Command::Logout).await.unwrap();
    assert!(said.contains("✓ Signed out on this machine."), "{said}");
    assert!(said.contains("still lists this machine"), "{said}");
    assert!(said.contains("https://page.example"), "{said}");
    assert!(!machine.path("secrets/connect-sign-in.bin").exists());
    assert!(!machine.path("connect/wanted.json").exists());
}

#[tokio::test]
async fn signing_out_ends_when_the_service_never_answers() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::from_secs(3600));
    machine.run(Command::Link(None)).await.unwrap();
    machine.service.got();
    machine.service.answers([json!({ "held": true })]);
    let done = machine.run_as(Person::who_hurries(), Command::Logout, nothing_typed());
    let mut done = std::pin::pin!(done);
    let said = loop {
        tokio::select! {
            said = &mut done => break said.unwrap(),
            () = a_moment() => {}
        }
        // Once it has asked: from then on the time that a request may take runs out.
        if machine.service.count() > 0 {
            machine.clock.advance(Duration::from_secs(5)).await;
        }
    };
    assert!(said.contains("✓ Signed out on this machine."), "{said}");
    assert!(said.contains("still lists this machine"), "{said}");
    assert!(!machine.path("secrets/connect-sign-in.bin").exists());
}

#[tokio::test]
async fn the_users_own_tunnel_is_not_pushed_aside() {
    let machine = Machine::new().await;
    machine.signed_in(Duration::from_secs(3600));
    std::fs::create_dir(machine.path("tunnel")).unwrap();
    let own = json!({ "host": "talia.example.org", "setUpAt": "then" });
    std::fs::write(machine.path("tunnel/setting.json"), own.to_string()).unwrap();
    let refused = machine.run(Command::Link(None)).await.unwrap_err();
    assert!(refused.contains("https://talia.example.org"), "{refused}");
    assert_eq!(machine.read("connect/wanted.json"), Value::Null);
}

#[tokio::test]
async fn another_service_that_is_set_by_half_is_refused() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(ManualClock::at(START));
    let mut around = Around {
        host: &Person::default(),
        state_dir: dir.path().join("userdata"),
        env: Env {
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone())),
            clock,
        },
        random: Arc::new(SystemRandom),
        variable: &|name| {
            (name == "TALIA_CONNECT_URL").then(|| "https://relay.example.org".to_owned())
        },
        browser: Browser::Elsewhere,
        callback_port: 0,
        host_name: " box ".to_owned(),
        version: "1.0.0",
        screen: Screen {
            say: &|_| {},
            browse: &|_| false,
            lines: &mut nothing_typed(),
        },
        draws: None,
        is_watched: true,
    };
    let refused = run(Command::Link(None), &mut around).await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("TALIA_CONNECT_PAGE_URL is not set")
    );
    let status = run(Command::Status { json: false }, &mut around).await;
    assert!(status.unwrap().contains("not linked"));
    let left = run(Command::Logout, &mut around).await;
    assert_eq!(left.unwrap(), "This machine is not linked.\n");
    assert!(!dir.path().join("userdata").exists());
}

#[tokio::test]
async fn with_a_server_the_command_waits_for_the_tunnel_and_for_its_end() {
    let mut server = Linked::new(ID, &[3; 32], descriptor(ID)).await;
    let ids = (0..9).map(|id| id.to_string());
    server.script.uuids.lock().unwrap().extend(ids);
    server.connect("before");
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
    server.start().await;
    let _listens = server.listens().await;

    let recorded = include_str!("../upstream/expected/link.json");
    let recorded: Value = serde_json::from_str(recorded).unwrap();
    let answers = recorded["steps"][0]["answers"].as_array().unwrap();
    server.service.answers(answers.clone());
    let person = Person::default();
    let link = told(
        &server.service,
        &server.clock,
        server.path(""),
        person.clone(),
        Command::Link(None),
        nothing_typed(),
    );
    let time = async {
        soon("it waits", || {
            person.said().contains("Linking this machine")
        })
        .await;
        server.clock.advance(LOOK).await;
        server.service.hears(2).await;
        server.says("opening").await;
        server.tunnel_is(State::Connected).await;
        server.clock.advance(LOOK).await;
        server.says("open").await;
        // Its tunnel has no program that would be connected.
        let mut long = Duration::ZERO;
        while long < Duration::from_secs(70) {
            a_moment().await;
            server.clock.advance(LOOK).await;
            long += LOOK;
        }
    };
    let said = tokio::select! {
        said = link => said.unwrap_err(),
        said = async { time.await; std::future::pending().await } => said,
    };
    assert!(
        said.contains("The tunnel client (cloudflared) is not running."),
        "{said}"
    );

    // Whatever the server asks meanwhile, this is the answer to the command.
    server
        .service
        .always([(ID, json!({ "body": { "ok": true } }))]);
    let unlink = told(
        &server.service,
        &server.clock,
        server.path(""),
        Person::default(),
        Command::Unlink,
        nothing_typed(),
    );
    let time = async {
        loop {
            a_moment().await;
            server.clock.advance(LOOK / 4).await;
        }
    };
    let said = tokio::select! {
        said = unlink => said.unwrap(),
        said = async { time.await; std::future::pending().await } => said,
    };
    assert!(said.contains("can no longer be reached"), "{said}");
    assert!(said.contains("taken out of the account"), "{said}");
    assert!(server.files.link().unwrap().is_none());
    assert_eq!(server.loan(), None);
    server.stop().await;
}

/// Nobody has signed in on it: the app has, on its own device.
#[tokio::test]
async fn a_machine_that_an_app_linked_says_so_and_is_let_go() {
    let machine = Machine::new().await;
    let app_links = || {
        machine.linked(false);
        std::fs::remove_file(machine.path("secrets/connect-sign-in.bin")).unwrap();
        let wish = json!({ "since": "then" });
        std::fs::write(machine.path("connect/wanted.json"), wish.to_string()).unwrap();
    };
    app_links();
    let files = talia_connect::Files::of(&machine.path(""));
    assert!(files.standing().enabled);
    let said = machine.says().await;
    assert!(said.contains("which a machine that an app linked need not be"));
    assert!(said.contains("https://a.connect.example"), "{said}");
    let status = machine.run(Command::Status { json: true }).await.unwrap();
    let status: Value = serde_json::from_str(&status).unwrap();
    for (name, value) in [
        ("desired", json!(true)),
        ("byApp", json!(true)),
        ("signedIn", json!(false)),
        ("linked", json!(true)),
        ("service", json!(machine.service.address)),
        ("page", json!("https://page.example")),
    ] {
        assert_eq!(status[name], value, "{name}");
    }

    let told = |said: &str| {
        assert!(said.contains("can no longer be reached"), "{said}");
        assert!(said.contains("still lists this machine"), "{said}");
        assert!(said.contains("page, https://page.example"), "{said}");
    };
    let said = machine.run(Command::Unlink).await.unwrap();
    told(&said);
    assert!(said.contains("`talia connect login` and then"), "{said}");
    assert!(!machine.path("secrets/connect-link.bin").exists());
    assert!(!files.standing().enabled);
    // And that is what helps.
    machine.signed_in(Duration::from_secs(3600));
    machine.service.answers([json!({ "body": { "ok": true } })]);
    let said = machine.run(Command::Unlink).await.unwrap();
    assert!(said.contains("taken out of the account"), "{said}");

    app_links();
    let said = machine.run(Command::Logout).await.unwrap();
    told(&said);
    assert!(!machine.path("connect/wanted.json").exists());
    assert_eq!(machine.service.got().len(), 1);
}

/// An app was quicker than `unlink` could say that the machine is closed.
#[tokio::test]
async fn a_machine_that_is_linked_again_meanwhile_is_not_called_closed() {
    let machine = Machine::new().await;
    machine.linked(false);
    let _runs = OwnerLock::acquire(&StateDir::new(machine.path(""))).unwrap();
    let wish = machine.path("connect/wanted.json");
    let meanwhile = async {
        soon("the wish is gone", || !wish.exists()).await;
        std::fs::write(&wish, json!({ "since": "later" }).to_string()).unwrap();
        loop {
            a_moment().await;
            machine.clock.advance(Duration::from_secs(1)).await;
        }
    };
    let said = tokio::select! {
        said = machine.run(Command::Unlink) => said.unwrap_err(),
        () = meanwhile => unreachable!(),
    };
    assert!(said.contains("was linked again"), "{said}");
    assert!(!said.contains("no longer be reached"), "{said}");
    // The account has the link of the app now.
    assert_eq!(machine.service.count(), 0);
}

/// No server ran as `unlink` began. One starts while the service is told that the request is over, and an
/// app links this machine with it: that is not the link that was to end.
#[tokio::test]
async fn a_link_that_comes_while_the_service_is_asked_stays() {
    for command in [Command::Unlink, Command::Logout] {
        for (was_linked, signed_in) in [(true, true), (true, false), (false, true), (false, false)]
        {
            let machine = Machine::new().await;
            let (link, wish) = (
                machine.path("secrets/connect-link.bin"),
                machine.path("connect/wanted.json"),
            );
            machine.linked(false);
            if !was_linked {
                std::fs::remove_file(&link).unwrap();
                std::fs::remove_file(&wish).unwrap();
            }
            // With `connect --for` nobody signs in on the machine.
            if !signed_in {
                std::fs::remove_file(machine.path("secrets/connect-sign-in.bin")).unwrap();
            }
            let request = json!({
                "requestId": "hr_aaaaaaaaaaaaaaaa", "service": machine.service.address,
                "hostKeyThumbprint": "a print", "maskedAddress": "t***@example.com",
                "status": "pending", "expiresAt": "2099-01-09T03:04:05.678Z", "lastError": null,
                "ends": 0,
            });
            let path = machine.path("secrets/connect-request.bin");
            std::fs::write(path, request.to_string()).unwrap();
            machine.service.answers([json!({ "held": true, "body": {
                "requestId": "hr_aaaaaaaaaaaaaaaa", "status": "linked",
                "expiresAt": "2099-01-09T03:04:05.678Z", "challenge": null,
            } })]);

            let runs = Mutex::new(None);
            let brought = json!({
                "service": machine.service.address, "issuer": machine.service.address,
                "user": "user_2", "credential": "another", "serviceKey": "a key", "wish": "later",
            });
            let meanwhile = async {
                machine.service.hears(1).await;
                assert!(!link.exists(), "the one that was there has ended");
                let state = StateDir::new(machine.path(""));
                *runs.lock().unwrap() = Some(OwnerLock::acquire(&state).unwrap());
                std::fs::write(&link, brought.to_string()).unwrap();
                std::fs::write(&wish, json!({ "since": "later" }).to_string()).unwrap();
                machine.service.let_go();
                std::future::pending::<()>().await;
            };
            let said = tokio::select! {
                said = machine.run(command.clone()) => said.unwrap_err(),
                () = meanwhile => unreachable!(),
            };
            assert_eq!(machine.read("secrets/connect-link.bin"), brought);
            assert!(said.contains("was linked again"), "{said}");
            // What the service said of the request is not lost by that.
            assert!(said.contains("It was approved just before that"), "{said}");
            let signed_out = signed_in && matches!(command, Command::Logout);
            assert!(!signed_out || said.contains("Signed out"), "{said}");
            // The account has that link now.
            assert_eq!(machine.service.count(), 0);
        }
    }
}

/// It starts after `unlink` has begun and before the wish is gone.
#[tokio::test]
async fn a_server_that_starts_meanwhile_is_waited_for() {
    let machine = Machine::new().await;
    machine.linked(false);
    // So that the command looks for the page, and with that at its variables.
    std::fs::remove_file(machine.path("secrets/connect-sign-in.bin")).unwrap();
    std::fs::write(machine.path("connect/wanted.json"), r#"{"since":"then"}"#).unwrap();
    let runs: Arc<Mutex<Option<OwnerLock>>> = Arc::default();
    let (starts, state) = (Arc::clone(&runs), machine.path(""));
    let person = Person {
        meanwhile: Some(Arc::new(move || {
            let mut starts = starts.lock().unwrap();
            starts.get_or_insert_with(|| OwnerLock::acquire(&StateDir::new(&state)).unwrap());
        })),
        ..Person::default()
    };
    let link = machine.path("secrets/connect-link.bin");
    let unlink = machine.run_as(person, Command::Unlink, nothing_typed());
    let time = async {
        soon("the wish is gone", || {
            !machine.path("connect/wanted.json").exists()
        })
        .await;
        for _ in 0..3 {
            a_moment().await;
            machine.clock.advance(Duration::from_secs(1)).await;
        }
        assert!(link.exists(), "only the server lets it go");
        std::fs::remove_file(&link).unwrap();
        loop {
            a_moment().await;
            machine.clock.advance(Duration::from_secs(1)).await;
        }
    };
    let said = tokio::select! {
        said = unlink => said.unwrap(),
        () = time => unreachable!(),
    };
    assert!(runs.lock().unwrap().is_some());
    assert!(said.contains("can no longer be reached"), "{said}");
    assert!(!link.exists());
}

/// Whatever is wrong there, the link is not wanted any more.
#[tokio::test]
async fn a_link_is_ended_also_when_nobody_can_say_whether_a_server_runs() {
    let machine = Machine::new().await;
    machine.linked(false);
    drop(OwnerLock::acquire(&StateDir::new(machine.path(""))).unwrap());
    let lock = StateDir::new(machine.path("")).owner_lock();
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let refused = machine.run(Command::Unlink).await.unwrap_err();
    assert!(refused.contains("whether talia runs"), "{refused}");
    assert!(!machine.path("connect/wanted.json").exists());
}

/// The sign-in is renewed first, which takes a while.
#[tokio::test]
async fn a_machine_that_is_linked_again_at_the_last_moment_stays_in_the_account() {
    let machine = Machine::new().await;
    machine.linked(false);
    machine.signed_in(Duration::ZERO);
    let mut renewed = granted(None);
    renewed["held"] = true.into();
    machine.service.answers([renewed]);
    let wish = machine.path("connect/wanted.json");
    let meanwhile = async {
        machine.service.hears(1).await;
        std::fs::write(&wish, json!({ "since": "later" }).to_string()).unwrap();
        machine.service.let_go();
        std::future::pending::<()>().await;
    };
    let said = tokio::select! {
        said = machine.run(Command::Unlink) => said.unwrap_err(),
        () = meanwhile => unreachable!(),
    };
    assert!(said.contains("was linked again"), "{said}");
    assert_eq!(machine.service.count(), 0);
}

/// Whoever has the lock hangs.
#[tokio::test]
async fn an_end_does_not_wait_for_a_lock_for_ever() {
    let machine = Machine::new().await;
    machine.linked(false);
    let lock = std::fs::File::create(machine.path("connect/ends")).unwrap();
    lock.lock().unwrap();
    let time = async {
        for _ in 0..3 {
            a_moment().await;
            assert!(machine.path("connect/wanted.json").exists());
            machine.clock.advance(Duration::from_secs(1)).await;
        }
        loop {
            a_moment().await;
            machine.clock.advance(Duration::from_secs(1)).await;
        }
    };
    machine.service.answers([json!({ "body": { "ok": true } })]);
    let said = tokio::select! {
        said = machine.run(Command::Unlink) => said.unwrap(),
        () = time => unreachable!(),
    };
    assert!(said.contains("can no longer be reached"), "{said}");
}
