//! ChatGPT accounts whose login the server keeps, against upstream's
//! `CodexChatGptAuth.ts`: the steps and what came of them are in
//! `chatgpt.json`, made by `tests/upstream/regenerate.sh`.

use std::collections::BTreeMap;
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_kernel::Env;
use talia_kernel::testing::id;
use talia_prims::{ManualClock, SystemRandom};
use talia_sign_ins::chatgpt::secrets::{Folder, Secrets, name_of};
use talia_sign_ins::chatgpt::{
    Account, ChatGptSignIn, Credentials, Parts, Place, Transferred, answer_to, return_url,
};
use talia_sign_ins::flow::{
    Callback, CallbackMode, Controls, Flow, Owner, Refused, States, StopSessions, refused,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::{mpsc, oneshot};
use url::{Url, form_urlencoded};

use crate::oauth::{EVERYTHING, ISSUER, Server};
use crate::service;

const INSTANCE: &str = "codex-work";
const ENVIRONMENT: &str = "6f0a5a1e-0000-4000-8000-000000000001";
const OVER: [&str; 3] = ["succeeded", "failed", "cancelled"];

static RECORDED: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../chatgpt.json")).unwrap());

/// The files, for a test to look at.
#[derive(Default)]
struct Files(Mutex<BTreeMap<String, Vec<u8>>>, Mutex<Option<Slow>>);

/// The next write says that it has begun, and waits.
struct Slow {
    begun: oneshot::Sender<()>,
    goes_on: std::sync::mpsc::Receiver<()>,
}

impl Files {
    fn hold_next(&self) -> (oneshot::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (begun, has_begun) = oneshot::channel();
        let (go_on, goes_on) = std::sync::mpsc::channel();
        *self.1.lock().unwrap() = Some(Slow { begun, goes_on });
        (has_begun, go_on)
    }
}

impl Secrets for Files {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, content: &[u8]) -> io::Result<()> {
        let slow = self.1.lock().unwrap().take();
        if let Some(slow) = slow {
            slow.begun.send(()).unwrap();
            slow.goes_on.recv().unwrap();
        }
        let mut files = self.0.lock().unwrap();
        files.insert(name.to_owned(), content.to_owned());
        Ok(())
    }
    fn remove(&self, name: &str) -> io::Result<()> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}

/// What is told of the sign-in that is watched: by the flow, or by the server
/// that signs in for another one.
enum Watched {
    Flow(States),
    Handed(mpsc::UnboundedReceiver<Value>),
}

impl Watched {
    async fn recv(&mut self) -> Option<Value> {
        match self {
            Self::Flow(states) => states.recv().await,
            Self::Handed(states) => states.recv().await,
        }
    }

    fn try_recv(&mut self) -> Result<Value, TryRecvError> {
        match self {
            Self::Flow(states) => states.try_recv(),
            Self::Handed(states) => states.try_recv(),
        }
    }
}

struct World {
    clock: ManualClock,
    server: Arc<Server>,
    files: Arc<Files>,
    account: Arc<Account>,
    flow: Arc<Flow>,
    watched: Watched,
    seen: Vec<Value>,
    /// The id of the last attempt.
    attempt: String,
    sessions_end: bool,
    /// Of the sign-in for another server.
    helper: Option<service::World>,
}

fn opened(
    server: &Server,
    clock: &ManualClock,
    secrets: Arc<dyn Secrets>,
) -> (Arc<Account>, Arc<Flow>) {
    let env = Env {
        clock: Arc::new(clock.clone()),
        uuids: crate::codex::random_ids(),
    };
    let parts = Parts {
        secrets,
        place: server.place(),
        env: env.clone(),
        random: Arc::new(SystemRandom),
        environment_id: ENVIRONMENT.to_owned(),
        default_return_url: None,
    };
    let account = Account::new(INSTANCE, parts);
    let sign_in = ChatGptSignIn {
        account: Arc::clone(&account),
        hint: None,
        on_changed: Arc::new(|| Box::pin(async {})),
    };
    let flow = Flow::new(id(INSTANCE), Owner::T3, Arc::new(sign_in), env);
    (account, Arc::new(flow))
}

impl World {
    async fn new() -> Self {
        let server = Server::new(RECORDED["publicKey"].clone()).await;
        let (clock, files) = (ManualClock::default(), Arc::<Files>::default());
        let (account, flow) = opened(&server, &clock, Arc::clone(&files) as _);
        Self {
            watched: Watched::Flow(flow.subscribe("own").await),
            seen: Vec::new(),
            attempt: String::new(),
            clock,
            server,
            files,
            account,
            flow,
            sessions_end: true,
            helper: None,
        }
    }

    fn hears(&mut self, state: Value) {
        let of_flow = if state["phase"] == "auth" {
            &state["state"]
        } else {
            &state
        };
        if let Some(page) = of_flow["authorizationUrl"].as_str() {
            self.server.opened(page);
        }
        if let Some(id) = of_flow["flowId"].as_str() {
            id.clone_into(&mut self.attempt);
        }
        self.seen.push(state);
    }

    /// Waits until the client has seen one of `phases`.
    async fn until(&mut self, phases: &[&str]) {
        loop {
            let state = self.watched.recv().await.unwrap();
            let phase = match state["phase"].as_str().unwrap() {
                "auth" => state["state"]["phase"].as_str().unwrap(),
                "finished" => "succeeded",
                phase => phase,
            };
            let is_it = phases.contains(&phase);
            self.hears(state);
            if is_it {
                return;
            }
        }
    }

    async fn settled(&mut self) {
        self.clock.advance(Duration::ZERO).await;
        while let Ok(state) = self.watched.try_recv() {
            self.hears(state);
        }
    }

    fn stop_sessions(&self) -> StopSessions {
        let (server, ends) = (Arc::clone(&self.server), self.sessions_end);
        Box::pin(async move {
            server.asks(json!(["the sessions end"]));
            let failed = || refused("stopSessions", "They do not.");
            ends.then_some(()).ok_or_else(failed)
        })
    }

    /// The address the browser comes back to.
    fn returned(&self, change: &Map<String, Value>) -> String {
        let of = |name: &str| self.server.authorization(name);
        let redirect = Url::parse(&of("redirect_uri")).unwrap();
        let is_new = of("client_id") == "dynamic_agent_client";
        let mut query = json!({
            "code": "the-code", "state": of("state"),
            "client_id": is_new.then_some("oaiapp_first"),
        });
        let query = query.as_object_mut().unwrap();
        query.extend(change.clone());
        let path = query.shift_remove("path");
        let origin = query.shift_remove("origin");
        let own = redirect.origin().ascii_serialization();
        let origin = origin.map_or(own, |origin| origin.as_str().unwrap().to_owned());
        let path = path.map_or("/auth/callback".to_owned(), |path| {
            path.as_str().unwrap().to_owned()
        });
        let mut fields = form_urlencoded::Serializer::new(String::new());
        for (name, value) in query {
            if let Some(value) = value.as_str() {
                fields.append_pair(name, value);
            }
        }
        format!("{origin}{path}?{}", fields.finish())
    }

    /// Comes back as the browser does and reads the page.
    async fn comes_back(&mut self, change: &Map<String, Value>) -> Value {
        let url = Url::parse(&self.returned(change)).unwrap();
        let Ok(mut browser) = TcpStream::connect(("127.0.0.1", url.port().unwrap())).await else {
            return json!("nobody answers");
        };
        let target = &url[url::Position::BeforePath..];
        let request =
            format!("GET {target} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n");
        browser.write_all(request.as_bytes()).await.unwrap();
        let mut page = String::new();
        browser.read_to_string(&mut page).await.unwrap();
        let status: u16 = page.split(' ').nth(1).unwrap().parse().unwrap();
        if status == 200 {
            self.until(&OVER).await;
            let head = page.split("\r\n\r\n").next().unwrap();
            for header in ["cache-control: no-store", "referrer-policy: no-referrer"] {
                assert!(head.contains(header), "{head}");
            }
            let nonce = page.split("nonce-").nth(1).unwrap();
            let nonce = nonce.split('\'').next().unwrap();
            assert!(page.contains(&format!("<script nonce=\"{nonce}\">")));
        }
        let link = page.split("<a href=\"").nth(1);
        let link = link.map(|rest| rest.split('"').next().unwrap());
        let goes = page.contains("http-equiv=\"refresh\"");
        json!({"status": status, "link": link, "goes": goes})
    }

    fn records(&self) -> Value {
        let files = self.files.0.lock().unwrap();
        let read = |(name, content): (&String, &Vec<u8>)| {
            (name.clone(), serde_json::from_slice(content).unwrap())
        };
        json!(files.iter().map(read).collect::<Map<_, _>>())
    }

    fn save(&self, records: [&Value; 2]) {
        for (driver, record) in ["codex-chatgpt", "codex-chatgpt-registration"]
            .iter()
            .zip(records)
        {
            if !record.is_null() {
                let content = record.to_string();
                let name = name_of(driver, INSTANCE);
                self.files.set(&name, content.as_bytes()).unwrap();
            }
        }
    }

    async fn step(&mut self, step: &[Value]) -> Result<Value, Refused> {
        let given = |at: usize| step.get(at).unwrap_or(&Value::Null);
        let text = |at: usize| given(at).as_str().map(str::to_owned);
        let fields = |at: usize| given(at).as_object().cloned().unwrap_or_default();
        let id = self.attempt.clone();
        let (account, flow) = (Arc::clone(&self.account), Arc::clone(&self.flow));
        match step[0].as_str().unwrap() {
            "open" => {}
            "server" => self.server.change(given(1)),
            "sessions" => self.sessions_end = given(1) == "end",
            "advance" => {
                let time = Duration::from_millis(given(1).as_u64().unwrap());
                self.clock.advance(time).await;
            }
            "restart" => {
                let files = Arc::clone(&self.files) as _;
                (self.account, self.flow) = opened(&self.server, &self.clock, files);
                self.watched = Watched::Flow(self.flow.subscribe("own").await);
            }
            "save" => self.save([given(1), given(2)]),
            "records" => return Ok(self.records()),
            "access" => return Ok(json!(account.access(None).await?)),
            "logout" => return flow.logout(self.stop_sessions()).await,
            "remove" => return flow.remove_method(&text(1).unwrap()).await,
            "reconnect" => {
                let profile = account.reconnect_profile(&text(1).unwrap()).await?;
                return Ok(json!(profile));
            }
            "export" => return Ok(json!(account.export().await?)),
            "import" => {
                let token = &RECORDED["tokens"][text(1).unwrap()];
                let profile = transferred(token, fields(2), fields(3));
                let stop = self.stop_sessions();
                return account.import(profile, &flow, stop).await;
            }
            "start" => {
                let mode = text(2).map(|mode| match mode.as_str() {
                    "server" => CallbackMode::Server,
                    _ => CallbackMode::Client,
                });
                let return_url = text(3);
                let callback = Callback { mode, return_url };
                let stop = self.stop_sessions();
                let started = flow.start("own", text(1), callback, stop).await?;
                let waits = [OVER.as_slice(), &["waiting"]].concat();
                self.until(&waits).await;
                return Ok(started);
            }
            "cancel" => return flow.cancel("own", &id).await,
            "paste" => {
                let change = fields(1);
                let address = self.returned(&change);
                flow.complete("own", &id, address).await?;
                self.until(&OVER).await;
            }
            "return" => return Ok(self.comes_back(&fields(1)).await),
            "hand off" => {
                let helper = service::World::at(Vec::new(), self.server.place());
                self.watched = Watched::Handed(helper.hand_off(json!({
                    "instanceId": INSTANCE, "environmentId": ENVIRONMENT, "attemptId": "one",
                    "returnUrl": given(2), "profile": given(1),
                })));
                self.helper = Some(helper);
                self.until(&["waiting"]).await;
            }
            what => panic!("no step {what}"),
        }
        Ok(Value::Null)
    }
}

/// As in `chatgpt.mjs`.
fn transferred(
    token: &Value,
    registration: Map<String, Value>,
    credentials: Map<String, Value>,
) -> Transferred {
    let mut profile = json!({
        "registration": {
            "clientId": "oaiapp_moved", "subject": "user-moved",
            "email": "moved@example.test", "connectionLabel": "Connection 1",
            "redirectUri": "http://127.0.0.1:50000/auth/callback", "idTokenHint": "hint",
        },
        "credentials": {
            "clientId": "oaiapp_moved", "accessToken": "moved-access",
            "refreshToken": "moved-refresh", "idToken": token, "issuer": ISSUER,
            "expiresAt": 3_600_000, "earliestRefreshAt": null,
            "scopes": EVERYTHING.split(' ').collect::<Vec<_>>(),
            "subject": "user-moved", "email": "moved@example.test",
        },
    });
    for (part, change) in [("registration", registration), ("credentials", credentials)] {
        profile[part].as_object_mut().unwrap().extend(change);
    }
    serde_json::from_value(profile).unwrap()
}

/// Without what differs from run to run, as `plain` in `chatgpt.mjs`.
fn plain(value: &Value, key: &str) -> Value {
    let text = match value {
        Value::Array(all) => return all.iter().map(|one| plain(one, "")).collect(),
        Value::Object(fields) => {
            let fields = fields.iter();
            let fields = fields.map(|(key, value)| (key.clone(), plain(value, key)));
            return Value::Object(fields.collect());
        }
        Value::String(text) => text,
        Value::Number(number) if number.as_f64().is_some_and(|it| it.fract() == 0.0) => {
            // 0.0 and 0 are the same to JavaScript.
            return json!(number.as_f64().unwrap() as i64);
        }
        other => return other.clone(),
    };
    match key {
        "flowId" => return json!("flow"),
        "code_verifier" if text.len() > 20 => {
            return json!(format!("{} characters", text.len()));
        }
        "id" if !text.contains("chatgpt") => return json!("flow"),
        "idToken" | "idTokenHint" | "id_token_hint" if text.contains('.') => {
            let given = RECORDED["tokens"].as_object().unwrap();
            let is_given = given.values().any(|one| one == text);
            return json!(if is_given {
                "the token given"
            } else {
                "a token"
            });
        }
        "url" | "authorizationUrl" => {
            let url = Url::parse(text).unwrap();
            let mut fields =
                json!({"at": format!("{}{}", url.origin().ascii_serialization(), url.path())});
            for (name, value) in url.query_pairs() {
                let is_random = ["state", "nonce", "code_challenge"].contains(&&*name);
                fields[&*name] = if is_random {
                    json!(format!("{} characters", value.len()))
                } else {
                    plain(&json!(value), &name)
                };
            }
            return fields;
        }
        _ => {}
    }
    let local = "http://127.0.0.1:";
    let port = text
        .strip_prefix(local)
        .and_then(|rest| rest.split_once("/auth"));
    json!(match port {
        Some((_, rest)) => format!("{local}PORT/auth{rest}"),
        None => text.clone(),
    })
}

/// Without what is said twice: when a client hears that nothing new is known
/// depends on how things are timed.
fn told(states: &[Value], methods: &mut Value) -> Vec<Value> {
    let mut told: Vec<Value> = Vec::new();
    for state in states {
        let mut state = state.clone();
        let is_handed_off = state["phase"] == "auth";
        let inner = if is_handed_off {
            &mut state["state"]
        } else {
            &mut state
        };
        if let Some(own) = inner.get_mut("methods") {
            // Upstream finds the methods of a sign-in for another server later.
            if is_handed_off && *own == json!([]) {
                continue;
            }
            if *own == "as before" {
                *own = methods.clone();
            } else {
                *methods = own.clone();
            }
        }
        if told.last() != Some(&state) {
            told.push(state);
        }
    }
    told
}

async fn compare(is_wanted: impl Fn(&str) -> bool) {
    for case in RECORDED["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !is_wanted(name) {
            continue;
        }
        let mut world = World::new().await;
        let (mut theirs_known, mut ours_known) = (Value::Null, Value::Null);
        let mut last = Vec::new();
        for expected in case["steps"].as_array().unwrap() {
            let step = &expected["step"];
            let answer = world.step(step.as_array().unwrap()).await;
            world.settled().await;
            let answer = match answer {
                Ok(mut answer) => {
                    if answer.get("phase").is_some() {
                        answer.as_object_mut().unwrap().shift_remove("methods");
                    }
                    plain(&answer, "")
                }
                Err(error) => json!({"refused": error.operation, "detail": error.detail}),
            };
            assert_eq!(answer, plain(&expected["answer"], ""), "{name}, {step}");
            let seen: Vec<_> = std::mem::take(&mut world.seen)
                .iter()
                .map(|state| plain(state, ""))
                .collect();
            let mut ours = told(&seen, &mut ours_known);
            let mut theirs = told(expected["states"].as_array().unwrap(), &mut theirs_known);
            for states in [&mut ours, &mut theirs] {
                if states
                    .first()
                    .is_some_and(|first| last.last() == Some(first))
                {
                    states.remove(0);
                }
            }
            assert_eq!(ours, theirs, "{name}, {step}");
            last.extend(ours);
            let asked = plain(&json!(world.server.asked()), "");
            assert_eq!(asked, plain(&expected["asked"], ""), "{name}, {step}");
        }
    }
}

#[tokio::test]
async fn it_signs_in_as_upstream() {
    let elsewhere = ["renew", "server", "refused"];
    compare(|name| !elsewhere.iter().any(|word| name.contains(word))).await;
}

#[tokio::test]
async fn it_renews_tokens_as_upstream() {
    compare(|name| name.contains("renew")).await;
}

#[tokio::test]
async fn what_a_refusal_leads_to() {
    compare(|name| name.contains("refused") && !name.contains("renew")).await;
}

#[tokio::test]
async fn a_login_goes_from_server_to_server() {
    compare(|name| name.contains("server")).await;
}

/// The refresh token of whoever signs out is tried to be made worthless three
/// times, then it goes from here at least.
#[tokio::test]
async fn it_tries_again_to_have_a_token_revoked() {
    let mut world = World::new().await;
    for step in [json!(["start", null, "server"]), json!(["return", {}])] {
        world.step(step.as_array().unwrap()).await.unwrap();
    }
    world.server.change(&json!({"revocation": 503}));
    let flow = Arc::clone(&world.flow);
    let stop = world.stop_sessions();
    let logout = tokio::spawn(async move { flow.logout(stop).await });
    let waits_after = async |asked: usize| {
        // Nothing but the time until the next try runs then.
        while world.server.times("/revoke") < asked || world.clock.sleepers() != 1 {
            tokio::task::yield_now().await;
        }
    };
    for (asked, wait) in [(1, 250), (2, 1000)] {
        waits_after(asked).await;
        world.clock.advance(Duration::from_millis(wait - 1)).await;
        assert_eq!(world.server.times("/revoke"), asked);
        assert_eq!(world.clock.sleepers(), 1);
        world.clock.advance(Duration::from_millis(1)).await;
    }
    let state = logout.await.unwrap().unwrap();
    assert_eq!(world.server.times("/revoke"), 3);
    let said = state["message"].as_str().unwrap();
    assert!(said.starts_with("Signed out locally."), "{said}");
    assert!(!world.records().to_string().contains("refresh-0"));
}

/// Waits until nothing moves any more but what is held.
async fn quiet() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
}

/// Somebody signs out, the attempt runs out of time or the server stops while a
/// login is being written.
#[tokio::test]
async fn a_login_that_is_being_saved_does_not_outlive_signing_out() {
    for held in ["the registration", "the tokens"] {
        let mut world = World::new().await;
        let start = json!(["start", null, "client"]);
        world.step(start.as_array().unwrap()).await.unwrap();
        let (mut begun, mut go_on) = world.files.hold_next();
        let (flow, id) = (Arc::clone(&world.flow), world.attempt.clone());
        let address = world.returned(&Map::new());
        flow.complete("own", &id, address).await.unwrap();
        begun.await.unwrap();
        if held == "the tokens" {
            let next = world.files.hold_next();
            go_on.send(()).unwrap();
            (begun, go_on) = next;
            begun.await.unwrap();
        }
        let stop = world.stop_sessions();
        let logout = tokio::spawn(async move { flow.logout(stop).await });
        quiet().await;
        assert!(
            !logout.is_finished(),
            "{held}: signed out before it is saved"
        );
        go_on.send(()).unwrap();
        logout.await.unwrap().unwrap();
        let records = world.records();
        let tokens = &records[name_of("codex-chatgpt", INSTANCE)];
        assert_eq!(*tokens, Value::Null, "{held}: {records}");
        assert_eq!(world.server.times("/revoke"), 1, "{held}");
    }
}

/// Asks as the browser does, and reads until the connection ends.
async fn asks(port: u16, target: &str) -> String {
    let mut browser = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {target} HTTP/1.1\r\nhost: 127.0.0.1\r\n\r\n");
    browser.write_all(request.as_bytes()).await.unwrap();
    let mut page = String::new();
    browser.read_to_string(&mut page).await.unwrap();
    page
}

/// Whoever gives a sign-in up while it is checked still sees a page.
#[tokio::test]
async fn the_browser_hears_that_a_sign_in_was_given_up() {
    let mut world = World::new().await;
    let start = json!(["start", null, "server"]);
    world.step(start.as_array().unwrap()).await.unwrap();
    let _held = world.server.hold();
    let url = Url::parse(&world.returned(&Map::new())).unwrap();
    let target = url[url::Position::BeforePath..].to_owned();
    let browser = tokio::spawn(async move { asks(url.port().unwrap(), &target).await });
    while world.server.times("/token") == 0 {
        tokio::task::yield_now().await;
    }
    let id = world.attempt.clone();
    world.flow.cancel("own", &id).await.unwrap();
    let page = browser.await.unwrap();
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("Sign-in couldn"), "{page}");
    assert_eq!(world.records(), json!({}));
}

/// Connections that ask for nothing do not keep the browser out for long.
#[tokio::test]
async fn silent_connections_end() {
    let mut world = World::new().await;
    let start = json!(["start", null, "server"]);
    world.step(start.as_array().unwrap()).await.unwrap();
    let before = world.clock.sleepers();
    let url = Url::parse(&world.returned(&Map::new())).unwrap();
    let port = url.port().unwrap();
    let mut silent = Vec::new();
    for _ in 0..32 {
        silent.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    while world.clock.sleepers() < before + 32 {
        tokio::task::yield_now().await;
    }
    // One too many is closed at once.
    let mut late = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(late.read(&mut [0]).await.unwrap(), 0);
    world.clock.advance(Duration::from_secs(10)).await;
    for connection in &mut silent {
        assert_eq!(connection.read(&mut [0]).await.unwrap(), 0);
    }
    assert!(asks(port, "/elsewhere").await.starts_with("HTTP/1.1 404"));
}

/// Its tokens are about to end.
async fn signed_in() -> World {
    let mut world = World::new().await;
    for step in [
        json!(["start", null, "server"]),
        json!(["return", {}]),
        json!(["advance", 3_590_000]),
    ] {
        world.step(step.as_array().unwrap()).await.unwrap();
    }
    world.server.asked();
    world
}

/// While a test's sign-in stands in OpenAI's place, a login that is OpenAI's is
/// not read, so nothing can send it anywhere.
#[tokio::test]
async fn a_stand_in_has_logins_of_its_own() {
    let world = signed_in().await;
    let real = world.files.0.lock().unwrap().clone();
    let credentials = world.account.read().await.unwrap().unwrap();
    let registration = world.account.export().await.unwrap().registration;

    let parts = Parts {
        secrets: Arc::clone(&world.files) as _,
        place: Place {
            stand_in: true,
            ..world.server.place()
        },
        env: Env {
            clock: Arc::new(world.clock.clone()),
            uuids: crate::codex::random_ids(),
        },
        random: Arc::new(SystemRandom),
        environment_id: ENVIRONMENT.to_owned(),
        default_return_url: None,
    };
    let account = Account::new(INSTANCE, parts);
    assert_ne!(account.binding(), world.account.binding());
    assert!(account.read().await.unwrap().is_none());
    assert!(account.access(Some(credentials.key())).await.is_err());
    assert!(account.export().await.is_err());
    let method = "chatgpt";
    assert!(account.reconnect_profile(method).await.unwrap().is_none());
    account.remember(registration).await.unwrap();
    let after = world.files.0.lock().unwrap().clone();
    for (name, content) in &real {
        assert_eq!(after.get(name), Some(content), "{name}");
    }
    assert!(world.server.asked().is_empty());
}

#[tokio::test]
async fn two_that_need_a_new_token_get_the_same() {
    let world = signed_in().await;
    let (one, other) = tokio::join!(world.account.access(None), world.account.access(None));
    let (one, other) = (one.unwrap(), other.unwrap());
    assert_eq!(one.access_token, "access-1");
    assert_eq!(other.access_token, "access-1");
    assert_eq!(world.server.times("/token"), 1);
}

/// The old refresh token is spent once OpenAI was asked: a server that stops
/// then, with nobody waiting for the token, has to save the new one first.
#[tokio::test]
async fn a_renewed_token_is_saved_when_the_server_stops() {
    let world = signed_in().await;
    let held = world.server.hold();
    let account = Arc::clone(&world.account);
    let asks = tokio::spawn(async move { account.access(None).await.map(drop) });
    while world.server.times("/token") == 0 {
        tokio::task::yield_now().await;
    }
    asks.abort();
    assert!(asks.await.unwrap_err().is_cancelled());
    let account = Arc::clone(&world.account);
    let close = tokio::spawn(async move { account.close().await });
    quiet().await;
    assert!(!close.is_finished(), "it is not saved yet");
    held.cancel();
    close.await.unwrap();
    let records = world.records().to_string();
    assert!(records.contains("refresh-1") && !records.contains("refresh-0"));
}

/// Nobody would wait until the new token is saved.
#[tokio::test]
async fn a_server_that_has_stopped_renews_nothing() {
    let world = signed_in().await;
    world.account.close().await;
    let refused = world.account.access(None).await.map(drop).unwrap_err();
    assert_eq!(refused.detail, "The server is stopping.");
    assert_eq!(world.server.times("/token"), 0);
}

/// OpenAI does not answer: the server stops all the same.
#[tokio::test]
async fn a_server_does_not_wait_for_ever_to_stop() {
    let world = signed_in().await;
    let _held = world.server.hold();
    let account = Arc::clone(&world.account);
    let asks = tokio::spawn(async move { account.access(None).await.map(drop) });
    while world.server.times("/token") == 0 {
        tokio::task::yield_now().await;
    }
    let account = Arc::clone(&world.account);
    let close = tokio::spawn(async move { account.close().await });
    quiet().await;
    world.clock.advance(Duration::from_secs(20)).await;
    close.await.unwrap();
    // The token it has still holds for a few seconds or not at all.
    let _ = asks.await.unwrap();
}

#[test]
fn only_the_user_can_read_what_is_kept() {
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("state/secrets");
    // As something else may have made it.
    std::fs::create_dir_all(&path).unwrap();
    std::fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    let uuids = crate::codex::random_ids();
    let folder = Folder { path, uuids };
    let name = name_of("codex-chatgpt", INSTANCE);
    assert_eq!(folder.get(&name).unwrap(), None);
    for content in [b"one", b"two"] {
        folder.set(&name, content).unwrap();
        assert_eq!(folder.get(&name).unwrap().unwrap(), content);
    }
    assert_eq!(mode(&folder.path), 0o700);
    let files: Vec<_> = std::fs::read_dir(&folder.path).unwrap().collect();
    assert_eq!(files.len(), 1, "nothing is left of what was written first");
    let file = files[0].as_ref().unwrap().path();
    assert_eq!(file, folder.path.join(format!("{name}.bin")));
    assert_eq!(mode(&file), 0o600);
    // What a crash left of a write, and another account's.
    let other = format!("{}.bin", name_of("codex-chatgpt", "other"));
    for left in [format!("{name}.bin.one.tmp"), other.clone()] {
        std::fs::write(folder.path.join(left), "tokens").unwrap();
    }
    folder.remove(&name).unwrap();
    folder.remove(&name).unwrap();
    assert_eq!(folder.get(&name).unwrap(), None);
    let left = std::fs::read_dir(&folder.path).unwrap();
    let left: Vec<_> = left.map(|file| file.unwrap().file_name()).collect();
    assert_eq!(left, [other.as_str()]);
}

#[test]
fn pages_and_addresses() {
    let pairs = |of: &str| RECORDED[of].as_array().unwrap().clone();
    for pair in pairs("pages") {
        let page = return_url(pair[0].as_str().unwrap());
        assert_eq!(json!(page), pair[1], "{}", pair[0]);
        // The page of Talia Connect is one as upstream's hosted app is.
        let ours = |page: &Value| {
            page.to_string()
                .replace("app.t3.codes", "app.talialabs.dev")
        };
        let ours = |page: &Value| serde_json::from_str::<Value>(&ours(page)).unwrap();
        let page = return_url(ours(&pair[0]).as_str().unwrap());
        assert_eq!(json!(page), ours(&pair[1]), "{}", ours(&pair[0]));
    }
    let redirect = "http://127.0.0.1:51234/auth/callback";
    for pair in pairs("addresses") {
        let url = answer_to(pair[0].as_str().unwrap(), redirect, "s");
        assert_eq!(
            json!(url.as_ref().map(url::Url::as_str)),
            pair[1],
            "{}",
            pair[0]
        );
    }
}

#[test]
fn a_sign_in_has_a_key() {
    for expected in RECORDED["profileKeys"].as_array().unwrap() {
        let mut record = json!({
            "accessToken": "", "refreshToken": null, "expiresAt": 0, "earliestRefreshAt": null,
            "scopes": [], "email": null,
        });
        let record = record.as_object_mut().unwrap();
        record.extend(expected.as_object().unwrap().clone());
        let record: Credentials = serde_json::from_value(json!(record)).unwrap();
        assert_eq!(json!(record.key()), expected["key"]);
    }
}
