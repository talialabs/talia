//! A stand-in for the account service and its sign-in, on 127.0.0.1, and a
//! server that is linked with it.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::map_request;
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use talia_app::{App, Feature, Phase, assemble};
use talia_connect::{ConnectFeature, Files, NoPlace, Place, PushSignatures};
use talia_kernel::RelayHooks;
use talia_prims::clock::Sleep;
use talia_prims::{Clock, DateTimeUtc, ManualClock, SeededRandom};
use talia_store::{StateDir, Store};
use talia_tunnel::{Held, Lent, Loan, Program, State};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

use crate::home::Door;
use crate::rights::Rights;
use crate::support::{
    Answer, Notices, SCOPES, START, Script, Surroundings, Webhooks, options, router, send,
};

/// How often the server looks at its files.
pub const LOOK: Duration = Duration::from_secs(2);
const PATIENCE: Duration = Duration::from_secs(20);

/// One request that the service got.
#[derive(Clone, Debug, PartialEq)]
pub struct Got {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    pub content_type: Option<String>,
    /// JSON, or the fields of a form.
    pub body: Value,
}

struct Desk {
    answers: Mutex<VecDeque<Value>>,
    /// By the end of the path, when there is no other answer.
    always: Mutex<BTreeMap<&'static str, Value>>,
    got: Mutex<Vec<Got>>,
    clock: ManualClock,
    let_go: Semaphore,
}

/// Answers each request with the next answer it was given, `{status, headers,
/// body}`, and with 500 when there is none. One that is `held` waits for
/// [`Service::let_go`]. Its clock is the test's, unless the headers say so.
pub struct Service {
    pub address: String,
    desk: Arc<Desk>,
}

async fn answer(desk: Arc<Desk>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let header = |name: &str| {
        let value = parts.headers.get(name)?;
        Some(value.to_str().unwrap().to_owned())
    };
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let content_type = header("content-type");
    let body = match content_type.as_deref() {
        Some("application/x-www-form-urlencoded") => {
            let fields = url::form_urlencoded::parse(&body);
            let fields: BTreeMap<String, String> = fields.into_owned().collect();
            json!(fields)
        }
        _ if body.is_empty() => Value::Null,
        _ => serde_json::from_slice(&body).unwrap(),
    };
    desk.got.lock().unwrap().push(Got {
        method: parts.method.to_string(),
        path: parts.uri.path().to_owned(),
        authorization: header("authorization"),
        content_type,
        body,
    });
    let next = desk.answers.lock().unwrap().pop_front();
    let last = parts.uri.path().rsplit('/').next().unwrap();
    let always = || desk.always.lock().unwrap().get(last).cloned();
    let Some(answer) = next.or_else(always) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if answer["held"] == true {
        desk.let_go.acquire().await.unwrap().forget();
    }
    let status = answer["status"].as_u64().unwrap_or(200);
    let mut response = Response::builder().status(u16::try_from(status).unwrap());
    if answer["headers"]["date"].is_null() {
        response = response.header("date", DateTimeUtc::now(&desk.clock).format_iso());
    }
    for (name, value) in answer["headers"].as_object().into_iter().flatten() {
        response = response.header(name, value.as_str().unwrap());
    }
    let body = answer["body"].to_string();
    response.body(body.into()).unwrap()
}

impl Service {
    pub async fn open(clock: &ManualClock) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let desk = Arc::new(Desk {
            answers: Mutex::default(),
            always: Mutex::default(),
            got: Mutex::default(),
            clock: clock.clone(),
            let_go: Semaphore::new(0),
        });
        let at_desk = Arc::clone(&desk);
        let app = Router::new().fallback(any(move |request| answer(at_desk.clone(), request)));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { address, desk }
    }

    pub fn place(&self) -> Place {
        Place {
            service: self.address.clone(),
            page: "https://page.example".to_owned(),
            sign_in: self.address.clone(),
            client: "the-client".to_owned(),
        }
    }

    pub fn answers(&self, answers: impl IntoIterator<Item = Value>) {
        self.desk.answers.lock().unwrap().extend(answers);
    }

    pub fn always(&self, answers: impl IntoIterator<Item = (&'static str, Value)>) {
        self.desk.always.lock().unwrap().extend(answers);
    }

    /// Has the answer come that was held.
    pub fn let_go(&self) {
        self.desk.let_go.add_permits(1);
    }

    /// The requests since the last time this was asked.
    pub fn got(&self) -> Vec<Got> {
        std::mem::take(&mut self.desk.got.lock().unwrap())
    }

    pub fn count(&self) -> usize {
        self.desk.got.lock().unwrap().len()
    }

    /// Waits until there have been `count` requests since the last [`Self::got`].
    pub async fn hears(&self, count: usize) -> Vec<Got> {
        soon("a request", || self.count() >= count).await;
        self.got()
    }
}

/// The time of the test, but for requests, which are always waited for:
/// otherwise a busy machine would look like a service that does not answer. A
/// request is known by how long it may take, in seconds.
#[derive(Clone)]
pub struct Patient(pub ManualClock, pub &'static [u64], pub Waits);

/// Every wait that was asked of a clock, so that a test can wait until one has begun before it
/// moves the time: a timer that is set afterwards never comes.
pub type Waits = Arc<Mutex<Vec<Duration>>>;

/// What the server asks. It has a wait of 40 seconds too, which ends.
const OF_SERVER: &[u64] = &[10, 120];
/// A command also has the server look.
pub const OF_COMMAND: &[u64] = &[10, 40, 120];

impl Clock for Patient {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }
    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }
    fn sleep(&self, duration: Duration) -> Sleep {
        if self.1.iter().any(|it| Duration::from_secs(*it) == duration) {
            return Box::pin(std::future::pending());
        }
        // The next try for a lock that somebody has, by the real time. A program that another test
        // starts has this one's locks too until it runs, so a lock that was just dropped can look
        // taken, and nothing here would move the time for the next try.
        if duration == Duration::from_millis(50) {
            return Box::pin(tokio::time::sleep(duration));
        }
        // Noted once it waits.
        let sleep = self.0.sleep(duration);
        self.2.lock().unwrap().push(duration);
        sleep
    }
}

/// Waits for what goes on outside the test's own time.
pub async fn soon(what: &str, holds: impl Fn() -> bool) {
    let waiting = async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let waited = tokio::time::timeout(PATIENCE, waiting).await;
    assert!(waited.is_ok(), "{what}");
}

/// Long enough for a request that must not come.
pub async fn a_moment() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// A server that can be asked over HTTP, and that has data for the sessions of commands.
pub struct Listens {
    task: tokio::task::JoinHandle<()>,
    pub store: Store,
}

impl Listens {
    /// Nobody answers there any more, though the server holds its data.
    pub fn ends(&self) {
        self.task.abort();
    }
}

impl Drop for Listens {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A token says what it is for, where the stand-in for sessions wants a header.
fn by_token(mut request: Request) -> Request {
    let token = request.headers().get("authorization").cloned();
    if let Some(token) = token {
        let token = token.to_str().unwrap().strip_prefix("Bearer ").unwrap();
        let claims = token.split('.').next().unwrap();
        let claims = URL_SAFE_NO_PAD.decode(claims).unwrap();
        let claims: Value = serde_json::from_slice(&claims).unwrap();
        let scopes = claims["scopes"].as_array().unwrap().iter();
        let scopes: Vec<&str> = scopes.map(|scope| scope.as_str().unwrap()).collect();
        let scopes = scopes.join(",").parse().unwrap();
        request.headers_mut().insert(SCOPES, scopes);
    }
    request
}

/// A server that follows its files.
pub struct Linked {
    pub service: Service,
    pub clock: ManualClock,
    pub script: Arc<Script>,
    pub lent: Arc<Lent>,
    pub files: Files,
    pub dir: TempDir,
    /// What runs as soon as a tunnel is lent.
    pub program: Arc<Mutex<Option<Program>>>,
    /// Whether it does not end when it should.
    pub lingers: watch::Sender<bool>,
    /// What the server has waited for.
    pub waits: Waits,
    /// What the webhooks get, once it runs.
    pub hooks: Option<Arc<dyn RelayHooks>>,
    /// What the notices on phones get.
    pub signatures: Option<Arc<dyn PushSignatures>>,
    /// Says what a session could be given, in place of talia-auth. With it the program is in the
    /// data folder.
    pub rights: Option<Rights>,
    /// The port for the devices of the account at home, in place of talia-server's.
    pub door: Option<Door>,
    /// The account service that the environment names, if it names one.
    pub place: Option<Result<Place, NoPlace>>,
    app: Option<App>,
    router: Router,
    /// Holds a lent tunnel open, in place of talia-tunnel.
    holds: Option<tokio::task::JoinHandle<()>>,
}

pub fn descriptor(id: &str) -> Value {
    json!({ "environmentId": id, "label": "recorded" })
}

impl Linked {
    pub async fn new(environment_id: &str, seed: &[u8], descriptor: Value) -> Self {
        let dir = TempDir::new().unwrap();
        let state = dir.path().join("userdata");
        for folder in ["secrets", "connect"] {
            std::fs::create_dir_all(state.join(folder)).unwrap();
        }
        std::fs::write(state.join("environment-id"), environment_id).unwrap();
        std::fs::write(state.join("secrets/connect-key.bin"), seed).unwrap();
        let clock = ManualClock::at(START);
        Self {
            service: Service::open(&clock).await,
            clock,
            script: Arc::new(Script::new(descriptor)),
            lent: Arc::default(),
            files: Files::of(&state),
            dir,
            program: Arc::default(),
            lingers: watch::channel(false).0,
            waits: Waits::default(),
            hooks: None,
            signatures: None,
            rights: None,
            door: None,
            place: None,
            app: None,
            router: Router::new(),
            holds: None,
        }
    }

    /// As `talia connect` leaves it: signed in, and wanting a link.
    pub fn connect(&self, since: &str) {
        self.connect_as(since, None);
    }

    pub fn connect_as(&self, since: &str, user: Option<&str>) {
        let place = self.service.place();
        self.write(
            "secrets/connect-sign-in.bin",
            &json!({
                "accessToken": "the-access-token",
                "refreshToken": "the-refresh-token",
                "expiresAtEpochMs": START + 3_600_000_000,
                "identity": "me@example.org",
                "user": user,
                "place": place,
            }),
        );
        self.write(
            "connect/wanted.json",
            &json!({ "since": since, "place": place }),
        );
    }

    /// For requests whose ids do not matter.
    pub fn has_ids(&self) {
        let ids = (0..99).map(|id| id.to_string());
        self.script.uuids.lock().unwrap().extend(ids);
    }

    /// How often it has begun to wait this long.
    pub fn waited(&self, duration: Duration) -> usize {
        let waits = self.waits.lock().unwrap();
        waits.iter().filter(|it| **it == duration).count()
    }

    /// Moves the time on by `step` until `holds`: for where the timer that leads there cannot be
    /// told from others.
    pub async fn moves_until(&self, step: Duration, what: &str, holds: impl Fn() -> bool) {
        let moving = async {
            while !holds() {
                self.clock.advance(step).await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let waited = tokio::time::timeout(PATIENCE, moving).await;
        assert!(waited.is_ok(), "{what}");
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join("userdata").join(name)
    }

    pub fn write(&self, name: &str, value: &Value) {
        std::fs::write(self.path(name), value.to_string()).unwrap();
    }

    pub async fn start(&mut self) {
        let surroundings = Surroundings {
            script: self.script.clone(),
            clock: Arc::new(Patient(
                self.clock.clone(),
                OF_SERVER,
                Arc::clone(&self.waits),
            )),
            options: options(self.dir.path()),
            lent: Arc::clone(&self.lent),
        };
        // It picks the pauses, too: half of the longest one before the first
        // request about a link that is there.
        let random = Arc::new(SeededRandom::from_number(1));
        let mut connect = ConnectFeature::new(random).on_this_machine(self.script.clone());
        if self.rights.is_some() {
            connect = connect.naming(Arc::new(|text, base_dir| {
                text.replace(
                    "`talia ",
                    &format!("`{} ", base_dir.join("talia").display()),
                )
            }));
        }
        if let Some(place) = self.place.take() {
            connect = connect.of(place);
        }
        let webhooks = Webhooks::default();
        let notices = Notices::default();
        let mut features: Vec<&dyn Feature> = vec![&connect, &surroundings, &webhooks, &notices];
        features.extend(self.rights.as_ref().map(|rights| rights as &dyn Feature));
        features.extend(self.door.as_ref().map(|door| door as &dyn Feature));
        let app = assemble(&features).unwrap();
        self.hooks = Some(webhooks.taken());
        self.signatures = Some(notices.taken());
        for phase in [Phase::Configure, Phase::Background] {
            for (_, _, hook) in app.start.iter().filter(|it| it.0 == phase) {
                hook(CancellationToken::new()).await.unwrap();
            }
        }
        self.router = router(&app);
        self.app = Some(app);
        let (lent, program) = (Arc::clone(&self.lent), Arc::clone(&self.program));
        let mut wanted = lent.wanted();
        wanted.mark_changed();
        let mut lingers = self.lingers.subscribe();
        self.holds = Some(tokio::spawn(async move {
            while wanted.changed().await.is_ok() {
                let id = wanted
                    .borrow_and_update()
                    .as_ref()
                    .map(|loan| loan.id.clone());
                let was = lent.held().borrow().as_ref().map(|held| held.id.clone());
                if was.is_some() && was != id {
                    lingers.wait_for(|lingers| !lingers).await.unwrap();
                }
                let loan = wanted.borrow_and_update().clone();
                lent.tell(loan.map(|loan| Held {
                    id: loan.id,
                    state: State::Starting,
                    program: program.lock().unwrap().clone(),
                }));
            }
        }));
    }

    /// Has the server that has started answer where `server-runtime.json` says.
    pub async fn listens(&self) -> Listens {
        std::fs::write(self.path("secrets/server-signing-key.bin"), [7; 32]).unwrap();
        let state = StateDir::new(self.path(""));
        let store = Store::open(talia_store::Options::new(state)).await;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let record = json!({ "version": 1, "pid": std::process::id(), "origin": origin });
        self.write("server-runtime.json", &record);
        let router = self
            .router
            .clone()
            .layer(map_request(|request| std::future::ready(by_token(request))));
        Listens {
            task: tokio::spawn(async move { axum::serve(listener, router).await.unwrap() }),
            store: store.unwrap(),
        }
    }

    /// As an app does that is signed in to this server.
    pub fn send(&self, request: axum::http::Request<Body>) -> impl Future<Output = Answer> + use<> {
        send(self.router.clone(), request)
    }

    pub async fn stop(&mut self) {
        let app = self.app.take().expect("it runs");
        for (_, hook) in &app.stop {
            hook().await.unwrap();
        }
        if let Some(holds) = self.holds.take() {
            holds.abort();
        }
    }

    /// The tunnel that is lent to the server.
    pub fn loan(&self) -> Option<Loan> {
        self.lent.wanted().borrow().clone()
    }

    /// Has the lent tunnel be in `state`.
    pub async fn tunnel_is(&self, state: State) {
        let held = self.lent.held();
        // The link is written first, and its tunnel lent after that.
        soon("the tunnel of the link is lent", || {
            let tunnel = self.files.link().unwrap().and_then(|link| link.tunnel);
            self.loan().map(|loan| loan.id) == tunnel.map(|tunnel| tunnel.since)
        })
        .await;
        let loan = self.loan().expect("a tunnel is lent");
        soon("the tunnel is taken up", || {
            held.borrow()
                .as_ref()
                .is_some_and(|held| held.id == loan.id)
        })
        .await;
        let program = self.program.lock().unwrap().clone();
        self.lent.tell(Some(Held {
            id: loan.id,
            state,
            program,
        }));
    }

    pub fn status(&self) -> Value {
        std::fs::read_to_string(self.path("connect/status.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Waits until the server says it is in `state`.
    pub async fn says(&self, state: &str) -> Value {
        soon(state, || self.status()["state"] == state).await;
        self.status()
    }
}
