//! A server with nothing in it but `talia-auth`, a clock that stands still and
//! scripted ids and codes.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::handler::Handler;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any_service, get};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use talia_app::{App, ClientSession, Feature, Registry, ServerOptions, assemble};
use talia_auth::{
    AuthFeature, ConnectCodes, LinkRefused, LinkSessions, SessionCheck, SessionOwners,
    StartupPairing, TicketUse,
};
use talia_kernel::Env;
use talia_prims::{ManualClock, Random, UuidSource};
use talia_store::{StateDir, Store};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

/// When every recording starts.
pub const START: i64 = 1_767_323_045_678;
const KEY: &str = "talia-auth recordings, not a key";
const ENVIRONMENT_ID: &str = "7a11a000-0000-4000-8000-000000000001";

/// Hands out what a test put in. Trace ids (16 bytes) are not scripted.
#[derive(Default)]
pub struct Script {
    pub uuids: Mutex<VecDeque<String>>,
    pub codes: Mutex<VecDeque<Vec<u8>>>,
    /// How many ids and codes were made up, once a test lets that happen.
    pub made_up: Mutex<Option<u8>>,
}

impl Script {
    fn make_up(&self) -> Option<u8> {
        let mut count = self.made_up.lock().unwrap();
        *count = Some((*count)? + 1);
        *count
    }
}

impl UuidSource for Script {
    fn v4(&self) -> String {
        if let Some(number) = self.make_up() {
            return format!("00000000-0000-4000-8000-0000000000{number:02x}");
        }
        let next = self.uuids.lock().unwrap().pop_front();
        next.expect("upstream made no id here")
    }
    fn v7(&self) -> String {
        unreachable!("talia-auth uses random ids")
    }
}

impl Random for Script {
    fn next_f64(&self) -> f64 {
        unreachable!("talia-auth draws bytes")
    }
    fn fill(&self, bytes: &mut [u8]) {
        if bytes.len() == 16 {
            return;
        }
        if let Some(number) = self.make_up() {
            bytes.fill(number);
            // A code has 32 signs to choose from: from the 32nd on two would be the same.
            bytes[0] ^= number / 32;
            return;
        }
        let next = self.codes.lock().unwrap().pop_front();
        bytes.copy_from_slice(&next.expect("upstream drew no bytes here"));
    }
}

struct Surroundings {
    store: Store,
    env: Env,
    options: ServerOptions,
    found: Arc<Mutex<Option<Provided>>>,
}

#[derive(Clone)]
struct Provided {
    sessions: talia_app::Need<dyn SessionCheck>,
    links: talia_app::Need<dyn LinkSessions>,
    pairing: talia_app::Need<dyn StartupPairing>,
    connect: talia_app::Need<dyn ConnectCodes>,
    owners: talia_app::Need<dyn SessionOwners>,
}

impl Feature for Surroundings {
    fn name(&self) -> &'static str {
        "surroundings"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.store.clone()));
        app.provides(Arc::new(self.env.clone()));
        app.provides(Arc::new(self.options.clone()));
        *self.found.lock().unwrap() = Some(Provided {
            sessions: app.needs(),
            links: app.needs(),
            pairing: app.needs(),
            connect: app.needs(),
            owners: app.needs(),
        });
    }
}

pub struct Server {
    pub store: Store,
    pub clock: ManualClock,
    pub script: Arc<Script>,
    pub sessions: Arc<dyn SessionCheck>,
    pub links: Arc<dyn LinkSessions>,
    pub pairing: Arc<dyn StartupPairing>,
    pub connect: Arc<dyn ConnectCodes>,
    pub owners: Arc<dyn SessionOwners>,
    pub app: App,
    router: Router,
    host: Option<String>,
    dir: TempDir,
}

pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
}

pub fn write_private_files(state: &Path) {
    std::fs::create_dir_all(state.join("secrets")).unwrap();
    std::fs::write(state.join("secrets/server-signing-key.bin"), KEY).unwrap();
    std::fs::write(state.join("environment-id"), ENVIRONMENT_ID).unwrap();
}

impl Server {
    pub async fn start(host: Option<&str>) -> Self {
        let server = Self::assembled(host).await;
        server.run_hooks().await;
        server
    }

    async fn run_hooks(&self) {
        for (_, _, hook) in &self.app.start {
            hook(CancellationToken::new()).await.unwrap();
        }
    }

    /// Stops the server and starts it again on the same files, with the same
    /// clock and script.
    pub async fn restart(self) -> Self {
        self.restart_with(None).await
    }

    /// The same, with `others` beside the auth feature.
    pub async fn restart_with(self, others: Option<&dyn Feature>) -> Self {
        self.store.close().await;
        let Self {
            host,
            clock,
            script,
            dir,
            ..
        } = self;
        let server = Self::in_dir(dir, host.as_deref(), clock, script, others).await;
        server.run_hooks().await;
        server
    }

    /// Its state directory.
    pub fn state(&self) -> PathBuf {
        self.dir.path().join("userdata")
    }

    /// A server that makes up its ids and codes.
    pub async fn unscripted() -> Self {
        let server = Self::start(None).await;
        *server.script.made_up.lock().unwrap() = Some(0);
        server
    }

    /// With `others` beside the auth feature, started.
    pub async fn start_with(host: Option<&str>, others: &dyn Feature) -> Self {
        let server = Self::assembled_with(host, Some(others)).await;
        for (_, _, hook) in &server.app.start {
            hook(CancellationToken::new()).await.unwrap();
        }
        *server.script.made_up.lock().unwrap() = Some(0);
        server
    }

    /// All in place, but no start hook has run.
    pub async fn assembled(host: Option<&str>) -> Self {
        Self::assembled_with(host, None).await
    }

    async fn assembled_with(host: Option<&str>, others: Option<&dyn Feature>) -> Self {
        let dir = TempDir::new().unwrap();
        write_private_files(&dir.path().join("userdata"));
        let clock = ManualClock::at(START);
        Self::in_dir(dir, host, clock, Arc::default(), others).await
    }

    async fn in_dir(
        dir: TempDir,
        host: Option<&str>,
        clock: ManualClock,
        script: Arc<Script>,
        others: Option<&dyn Feature>,
    ) -> Self {
        crate::log::listen();
        let state = dir.path().join("userdata");
        let store = Store::open(talia_store::Options::new(StateDir::new(&state)))
            .await
            .unwrap();
        let found = Arc::default();
        let auth = AuthFeature::new(script.clone());
        let surroundings = Surroundings {
            store: store.clone(),
            env: Env {
                clock: Arc::new(clock.clone()),
                uuids: script.clone(),
            },
            options: ServerOptions {
                host: host.map(str::to_owned),
                port: 3773,
                base_dir: dir.path().to_owned(),
                state_dir: state,
                cwd: dir.path().to_owned(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            found: Arc::clone(&found),
        };
        let mut features: Vec<&dyn Feature> = vec![&auth, &surroundings];
        features.extend(others);
        let app = assemble(&features).unwrap();
        let provided = found.lock().unwrap().clone().unwrap();
        let sessions = Arc::clone(provided.sessions.get());
        let mut router = Router::new();
        for route in &app.http {
            router = router.route(&route.path, route.handler.clone());
        }
        for (path, usage) in [
            ("/probe/rpc", TicketUse::Rpc),
            ("/probe/media", TicketUse::Media),
        ] {
            let sessions = Arc::clone(&sessions);
            router = router.route(
                path,
                get(move |request: Request| probe(Arc::clone(&sessions), request, usage)),
            );
        }
        let links = Arc::clone(provided.links.get());
        router = router.route(
            "/probe/mcp",
            get({
                let links = Arc::clone(&links);
                move |request: Request| probe_mcp(Arc::clone(&links), request)
            }),
        );
        Self {
            store,
            clock,
            script,
            sessions,
            links,
            pairing: Arc::clone(provided.pairing.get()),
            connect: Arc::clone(provided.connect.get()),
            owners: Arc::clone(provided.owners.get()),
            app,
            router,
            host: host.map(str::to_owned),
            dir,
        }
    }

    pub async fn send(&self, request: axum::http::Request<Body>) -> Answer {
        self.sending(request).await
    }

    /// As [`Self::send`], for a request that is made while another one waits.
    pub fn sending(
        &self,
        mut request: axum::http::Request<Body>,
    ) -> impl Future<Output = Answer> + Send + use<> {
        let peer = SocketAddr::from(([127, 0, 0, 1], 50_000));
        request.extensions_mut().insert(ConnectInfo(peer));
        let headers = request.headers_mut();
        if !headers.contains_key("host") {
            headers.insert("host", HeaderValue::from_static("127.0.0.1:3773"));
        }
        let handler = any_service(self.router.clone());
        async move {
            let response: Response = Handler::<(), ()>::call(handler, request, ()).await;
            let (parts, body) = response.into_parts();
            let body = body.collect().await.unwrap().to_bytes();
            Answer {
                status: parts.status.as_u16(),
                headers: parts.headers,
                body: String::from_utf8(body.to_vec()).unwrap(),
            }
        }
    }

    /// Returns when all that was written so far is, and is published.
    pub async fn settled(&self) {
        let nothing = self.store.write(|_| Ok::<_, talia_store::Error>(()));
        nothing.await.unwrap();
        self.clock.advance(std::time::Duration::ZERO).await;
    }

    pub fn session(id: &str) -> ClientSession {
        ClientSession {
            session_id: id.to_owned(),
            client_id: String::new(),
            scopes: Default::default(),
            query: Default::default(),
        }
    }
}

/// Stands for `/mcp`, which `talia-mcp` answers.
async fn probe_mcp(links: Arc<dyn LinkSessions>, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    match links.authenticate_mcp(&parts).await {
        Err(LinkRefused::Credential) => StatusCode::UNAUTHORIZED.into_response(),
        Err(LinkRefused::Internal) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Ok(client) => {
            let caller = client.caller;
            let mut body = json!({
                "sessionId": caller.session_id,
                "label": caller.label,
                "access": caller.access,
                "linked": client.linked,
            });
            if client.linked {
                body["linkExpiresAt"] = json!(caller.expires_at);
            }
            ([("content-type", "application/json")], body.to_string()).into_response()
        }
    }
}

/// Stands for `/ws` and the media routes.
async fn probe(sessions: Arc<dyn SessionCheck>, request: Request, usage: TicketUse) -> Response {
    let (parts, _) = request.into_parts();
    match sessions.authenticate_upgrade(&parts, usage).await {
        Err(refusal) => refusal,
        Ok(session) => {
            let mut body: Value = json!({
                "sessionId": session.session_id,
                "scopes": session.scopes,
            });
            // Upstream's has no such thing. It is in no answer of the server's own.
            if session.is_via_home() {
                body["viaHome"] = true.into();
            }
            ([("content-type", "application/json")], body.to_string()).into_response()
        }
    }
}

pub fn post(path: &str, body: &Value, headers: &[(&str, &str)]) -> axum::http::Request<Body> {
    let mut request = axum::http::Request::post(path).header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.body(Body::from(body.to_string())).unwrap()
}

pub fn get_with(path: &str, headers: &[(&str, &str)]) -> axum::http::Request<Body> {
    let mut request = axum::http::Request::get(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.body(Body::empty()).unwrap()
}

/// What a client that signed in holds.
pub struct SignedIn {
    pub id: String,
    /// `name=token`
    pub cookie: String,
}

impl SignedIn {
    pub fn token(&self) -> &str {
        self.cookie.split_once('=').unwrap().1
    }
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.token())
    }
}

impl Server {
    pub async fn code(&self) -> String {
        let url = self.pairing.pairing_url("http://localhost:3773").await;
        let url = url.unwrap();
        url.split_once("#token=").unwrap().1.to_owned()
    }

    pub async fn sign_in(&self) -> SignedIn {
        let code = self.code().await;
        let request = post(
            "/api/auth/browser-session",
            &json!({ "credential": code }),
            &[],
        );
        let answer = self.send(request).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let cookie = answer.headers["set-cookie"].to_str().unwrap();
        let cookie = cookie.split(';').next().unwrap().to_owned();
        let me = self.who_is(&[("cookie", &cookie)]).await;
        SignedIn {
            id: me["sessionId"].as_str().unwrap().to_owned(),
            cookie,
        }
    }

    pub async fn who_is(&self, headers: &[(&str, &str)]) -> Value {
        let answer = self.send(get_with("/api/auth/session", headers)).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        serde_json::from_str(&answer.body).unwrap()
    }

    pub async fn ticket(&self, who: &SignedIn, usage: &str) -> String {
        let path = format!("/api/auth/websocket-ticket/{usage}");
        let request = post(&path, &json!({}), &[("cookie", &who.cookie)]);
        let answer: Value = serde_json::from_str(&self.send(request).await.body).unwrap();
        answer["ticket"].as_str().unwrap().to_owned()
    }

    /// The status `/ws` answers with.
    pub async fn upgrade(&self, query: &str, headers: &[(&str, &str)]) -> u16 {
        let request = get_with(&format!("/probe/rpc?{query}"), headers);
        self.send(request).await.status
    }
}
