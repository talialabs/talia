use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::get;
use http_body_util::BodyExt as _;
use hyper::Method;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_app::{
    App, ClientSession, Environment, EnvironmentCapabilities, Feature, HookError, Need, Registry,
    RpcError, RpcRequest, RpcSink, ServerOptions, SinkClosed, assemble,
};
use talia_auth::{AuthFeature, StartupPairing};
use talia_kernel::testing::FakeReads;
use talia_kernel::{
    CommandCommit, CommandReceipt, Committed, DispatchError, DispatchOptions, Dispatched,
    Dispatcher, Env, EventSink, EventStream, LinkedEnvironments, Reads, RejectedCommand, SinkError,
    Subscription, ThreadGuard, Write, Written,
};
use talia_model::{Command, CommandId, ThreadId};
use talia_peers::PeersFeature;
use talia_prims::{Clock, Random, SystemRandom, Uuids};
use talia_store::{StateDir, Store};
use talia_thread_stream::ThreadStreamFeature;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

pub const DAY: i64 = 86_400_000;

/// Moves when a test says so. A pause of up to a second is over at once.
pub struct Still {
    now: watch::Sender<i64>,
    /// Every longer pause that was begun.
    begun: watch::Sender<Vec<Duration>>,
}

impl Still {
    fn at(now: i64) -> Self {
        Self {
            now: watch::Sender::new(now),
            begun: watch::Sender::default(),
        }
    }

    /// Until a pause of `length` has been begun for the `times`th time: what `pass` is to end has
    /// to wait by then.
    pub async fn begun(&self, length: Duration, times: usize) {
        let mut begun = self.begun.subscribe();
        let enough = |all: &Vec<Duration>| all.iter().filter(|of| **of == length).count() >= times;
        begun.wait_for(enough).await.expect("the clock is here");
    }

    pub fn pass(&self, millis: i64) {
        self.now.send_modify(|now| *now += millis);
    }
}

impl Clock for Still {
    fn now_millis(&self) -> i64 {
        *self.now.borrow()
    }
    fn monotonic(&self) -> Duration {
        Duration::from_millis(u64::try_from(self.now_millis()).unwrap())
    }
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        if duration <= Duration::from_secs(1) {
            return Box::pin(std::future::ready(()));
        }
        let end = self.now_millis() + i64::try_from(duration.as_millis()).unwrap();
        let mut now = self.now.subscribe();
        self.begun.send_modify(|all| all.push(duration));
        Box::pin(async move {
            // The clock outlives whoever waits for it.
            let _ = now.wait_for(|now| *now >= end).await;
        })
    }
}

/// The threads of these servers do not go on.
struct NoEvents;

#[async_trait]
impl Dispatcher for NoEvents {
    async fn dispatch(&self, _: Command, _: DispatchOptions) -> Result<Dispatched, DispatchError> {
        unreachable!()
    }
    async fn lock_thread(&self, _: &ThreadId) -> ThreadGuard {
        unreachable!()
    }
}

#[async_trait]
impl EventSink for NoEvents {
    async fn commit_command(&self, _: CommandCommit) -> Result<Committed, SinkError> {
        unreachable!()
    }
    async fn commit_rejected(&self, _: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        unreachable!()
    }
    async fn write(&self, _: Write) -> Result<Written, SinkError> {
        unreachable!()
    }
    async fn receipt(&self, _: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        unreachable!()
    }
    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        unreachable!()
    }
    fn subscribe(&self, _: Subscription) -> EventStream {
        Box::pin(futures_util::stream::pending())
    }
}

#[derive(Clone)]
struct Found {
    pairing: Need<dyn StartupPairing>,
    environment: Need<dyn Environment>,
    linked: Need<dyn LinkedEnvironments>,
}

struct Surroundings {
    name: String,
    store: Store,
    env: Env,
    options: ServerOptions,
    found: Arc<Mutex<Option<Found>>>,
}

struct Described {
    id: String,
    name: String,
    capabilities: Need<EnvironmentCapabilities>,
}

#[async_trait]
impl Environment for Described {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(json!({
            "environmentId": self.id,
            "label": self.name,
            "platform": { "os": "linux", "arch": "x64" },
            "serverVersion": "0.0.0",
            "capabilities": self.capabilities.get().0,
        }))
    }
}

impl Feature for Surroundings {
    fn name(&self) -> &'static str {
        "surroundings"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.store.clone()));
        app.provides(Arc::new(self.env.clone()));
        app.provides(Arc::new(self.options.clone()));
        app.provides::<dyn EventSink>(Arc::new(NoEvents));
        app.provides::<dyn Dispatcher>(Arc::new(NoEvents));
        app.provides::<dyn Reads>(Arc::new(FakeReads::default()));
        *self.found.lock().unwrap() = Some(Found {
            pairing: app.needs(),
            environment: app.needs(),
            linked: app.needs(),
        });
        let described = Arc::new(Described {
            id: format!("{}-environment", self.name),
            name: self.name.clone(),
            capabilities: app.needs(),
        });
        app.provides(Arc::clone(&described) as Arc<dyn Environment>);
        let handler = get(move || async move {
            let descriptor = described.descriptor().await.unwrap();
            (
                [("content-type", "application/json")],
                descriptor.to_string(),
            )
        });
        app.http(Method::GET, "/.well-known/t3/environment", handler);
        // What `talia-mcp` keeps, and says so.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["mcpModeLimitHeader", "linkFence"]);
    }
}

/// What came in and what went out.
#[derive(Clone, Debug)]
pub struct Exchange {
    pub method: String,
    pub path: String,
    pub kind: Option<String>,
    pub body: String,
    pub answer: Answer,
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: axum::http::HeaderMap,
    pub body: String,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<String> {
        Some(self.headers.get(name)?.to_str().unwrap().to_owned())
    }
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("{self:?}"))
    }
}

type Exchanges = Arc<Mutex<Vec<Exchange>>>;

async fn record(State(exchanges): State<Exchanges>, request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    let mut exchange = Exchange {
        method: parts.method.to_string(),
        path: parts.uri.to_string(),
        kind: parts
            .headers
            .get("content-type")
            .map(|kind| kind.to_str().unwrap().to_owned()),
        body: String::from_utf8(body.to_vec()).unwrap(),
        answer: Answer {
            status: 0,
            headers: Default::default(),
            body: String::new(),
        },
    };
    let response = next.run(Request::from_parts(parts, Body::from(body))).await;
    if response
        .headers()
        .get("content-type")
        .is_some_and(|kind| kind == "text/event-stream")
    {
        // It does not end by itself, and is not looked at.
        return response;
    }
    let (parts, body) = response.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    exchange.answer = Answer {
        status: parts.status.as_u16(),
        headers: parts.headers.clone(),
        body: String::from_utf8(body.to_vec()).unwrap(),
    };
    exchanges.lock().unwrap().push(exchange);
    Response::from_parts(parts, Body::from(body))
}

pub struct Side {
    pub port: u16,
    pub clock: Arc<Still>,
    pub store: Store,
    pub exchanges: Exchanges,
    pub descriptor: Value,
    /// Calls to the other side.
    pub linked: Arc<dyn LinkedEnvironments>,
    /// `name=token` of the browser that signed in here.
    pub cookie: String,
    name: &'static str,
    dir: Arc<tempfile::TempDir>,
    app: App,
    /// Its own, so that stopping it cuts every connection.
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for Side {
    fn drop(&mut self) {
        self.cut();
    }
}

/// Gives the items of a stream away.
struct Items(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Items {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

/// A stream a client listens to. Dropping it ends it.
pub struct Listening {
    pub items: mpsc::UnboundedReceiver<Value>,
    pub end: tokio::task::JoinHandle<Result<(), RpcError>>,
    _guard: tokio_util::sync::DropGuard,
}

/// One request by nobody in particular.
pub async fn ask(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: impl Into<Body>,
) -> Answer {
    let mut request = Request::builder().method(method).uri(url);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let client = Client::builder(TokioExecutor::new()).build_http();
    let request = request.body(body.into()).unwrap();
    let (parts, body) = client.request(request).await.unwrap().into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

impl Side {
    pub async fn start(name: &'static str) -> Self {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        let clock = Arc::new(Still::at(1_767_323_045_678));
        let (mut side, pairing) = Self::with(name, 0, clock, dir).await;
        let url = pairing.pairing_url("http://localhost:1").await.unwrap();
        let code = url.split_once("#token=").unwrap().1;
        let body = json!({ "credential": code });
        let answer = side.post("/api/auth/browser-session", &body, false).await;
        let cookie = answer.header("set-cookie").unwrap();
        side.cookie = cookie.split(';').next().unwrap().to_owned();
        side
    }

    /// Starts again as it was, at the same address.
    pub async fn again(self) -> Self {
        let mut old = self;
        old.down().await;
        let (dir, clock) = (Arc::clone(&old.dir), Arc::clone(&old.clock));
        let (mut side, _) = Self::with(old.name, old.port, clock, dir).await;
        side.cookie = std::mem::take(&mut old.cookie);
        side
    }

    pub async fn down(&mut self) {
        self.cut();
        self.store.close().await;
    }

    fn cut(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }

    async fn with(
        name: &'static str,
        port: u16,
        clock: Arc<Still>,
        dir: Arc<tempfile::TempDir>,
    ) -> (Self, Arc<dyn StartupPairing>) {
        // Taken over by the runtime that serves.
        let listener = bound(port).await;
        let port = listener.local_addr().unwrap().port();
        let state = dir.path().join("userdata");
        std::fs::create_dir_all(&state).unwrap();
        let store = Store::open(talia_store::Options::new(StateDir::new(&state)))
            .await
            .unwrap();
        let random: Arc<dyn Random> = Arc::new(SystemRandom);
        let found = Arc::default();
        let app = assemble(&[
            &AuthFeature::new(Arc::clone(&random)),
            &PeersFeature::new(Arc::clone(&random)),
            &ThreadStreamFeature,
            &Surroundings {
                name: name.to_owned(),
                store: store.clone(),
                env: Env {
                    clock: clock.clone(),
                    uuids: Arc::new(Uuids::new(random, clock.clone())),
                },
                options: ServerOptions {
                    host: Some("127.0.0.1".to_owned()),
                    port,
                    base_dir: dir.path().to_owned(),
                    state_dir: state,
                    cwd: dir.path().to_owned(),
                    static_dir: None,
                    no_browser: true,
                    auto_bootstrap_project_from_cwd: false,
                },
                found: Arc::clone(&found),
            },
        ])
        .unwrap();
        for (_, _, hook) in &app.start {
            hook(CancellationToken::new()).await.unwrap();
        }
        let exchanges = Exchanges::default();
        let mut router = Router::new();
        for route in &app.http {
            router = router.route(&route.path, route.handler.clone());
        }
        let layer = axum::middleware::from_fn_with_state(Arc::clone(&exchanges), record);
        let service = router
            .layer(layer)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.spawn(async move {
            let listener = TcpListener::from_std(listener).unwrap();
            axum::serve(listener, service).await.unwrap();
        });
        let found: Found = found.lock().unwrap().clone().unwrap();
        let side = Self {
            port,
            clock,
            store,
            exchanges,
            descriptor: found.environment.get().descriptor().await.unwrap(),
            linked: Arc::clone(found.linked.get()),
            cookie: String::new(),
            name,
            dir,
            app,
            runtime: Some(runtime),
        };
        (side, Arc::clone(found.pairing.get()))
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn secrets(&self) -> PathBuf {
        self.dir.path().join("userdata/secrets")
    }

    pub async fn post(&self, path: &str, body: &Value, signed_in: bool) -> Answer {
        let mut headers = vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("origin".to_owned(), self.origin()),
        ];
        if signed_in {
            headers.push(("cookie".to_owned(), self.cookie.clone()));
        }
        let url = self.origin() + path;
        ask("POST", &url, &headers, body.to_string()).await
    }

    /// A pairing code, made by the browser that signed in.
    pub async fn code(&self, body: Value) -> String {
        let answer = self.post("/api/auth/pairing-token", &body, true).await;
        let code = &answer.json()["credential"];
        code.as_str()
            .unwrap_or_else(|| panic!("{answer:?}"))
            .to_owned()
    }

    pub async fn link_code(&self, access: &str) -> String {
        self.code(json!({ "access": access, "purpose": "peer-link" }))
            .await
    }

    /// The value of a call, or the error as a client gets it.
    pub async fn call(&self, method: &str, payload: Value) -> Value {
        let mut request = RpcRequest::local(method, payload);
        let scopes = [
            "orchestration:read",
            "orchestration:operate",
            "access:read",
            "access:write",
        ];
        request.session = Arc::new(ClientSession {
            scopes: scopes.into_iter().map(str::to_owned).collect(),
            ..ClientSession::default()
        });
        match self.app.rpc.call(request).await {
            Ok(value) => value,
            Err(RpcError::Fail(error)) => json!({ "failed": [{ "_tag": "Fail", "error": error }] }),
            Err(other) => panic!("{method}: {other:?}"),
        }
    }

    pub fn listen(&self, method: &str, payload: Value) -> Listening {
        let request = RpcRequest::local(method, payload);
        let guard = request.cancelled.clone().drop_guard();
        let (sender, items) = mpsc::unbounded_channel();
        let rpc = self.app.rpc.clone();
        let end = tokio::spawn(async move { rpc.stream(request, &mut Items(sender)).await });
        Listening {
            items,
            end,
            _guard: guard,
        }
    }

    pub async fn first_of(&self, method: &str, payload: Value) -> Value {
        self.listen(method, payload).items.recv().await.unwrap()
    }

    /// Links to `other` with full access.
    pub async fn link(&self, other: &Self) -> Value {
        let code = other.link_code("full-access").await;
        let input = json!({ "url": other.origin(), "access": "full-access", "pairingCode": code });
        self.call("peerLinks.link", input).await
    }
}

/// The port of a server that just stopped is free once its runtime is gone.
async fn bound(port: u16) -> std::net::TcpListener {
    loop {
        match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => return listener.into_std().unwrap(),
            Err(_) => tokio::task::yield_now().await,
        }
    }
}

/// A fixture of `tests/upstream/expected`, by step.
pub struct Expected(Map<String, Value>);

impl Expected {
    pub fn read(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/upstream/expected")
            .join(name);
        let steps: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let steps = steps.into_iter().map(|mut step| {
            let step = step.as_object_mut().unwrap();
            let name = step.shift_remove("step").unwrap();
            (
                name.as_str().unwrap().to_owned(),
                Value::Object(step.clone()),
            )
        });
        Self(steps.collect())
    }

    /// The step, which is then done with.
    pub fn take(&mut self, step: &str) -> Value {
        let found = self.0.shift_remove(step);
        found.unwrap_or_else(|| panic!("no step {step}"))
    }

    pub fn left(&self) -> Vec<&String> {
        self.0.keys().collect()
    }
}

/// Takes out what differs between two runs, as the scripts do.
pub fn plain(text: &str, names: &[(String, &str)]) -> String {
    let mut text = text.to_owned();
    for (found, name) in names {
        text = text.replace(found, name);
    }
    for (pattern, name) in PATTERNS.iter() {
        text = pattern.replace_all(&text, *name).into_owned();
    }
    text
}

static PATTERNS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"\d{4}-\d\d-\d\dT[\d:.]+Z", "<time>"),
        (r#"(\\?")[23456789A-HJ-NP-Z]{12}(\\?")"#, "$1<code>$2"),
        (r"eyJ[\w-]+\.[\w-]{43}", "<token>"),
        (
            r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}",
            "<uuid>",
        ),
        (r#"(expires_in\\?":)\d+"#, "${1}0"),
        (r#"(state=|state\\?":\\?")[\w-]{22}"#, "$1<state>"),
        (r"(code=|code_verifier=)[\w-]{43}", "$1<grant>"),
        (r#"(code_challenge\\?":\\?")[\w-]{43}"#, "$1<challenge>"),
        (r#""traceId":"[0-9a-f]{32}""#, r#""traceId":"<trace>""#),
        (r"t3_session_\d+_[0-9a-f]{12}", "<cookie>"),
    ]
    .map(|(pattern, name)| (Regex::new(pattern).unwrap(), name))
    .into()
});
