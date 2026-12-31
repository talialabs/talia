//! A server with nothing in it but `talia-connect`, a clock that stands still
//! and stand-ins for sessions, the settings and the tunnel.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::handler::Handler;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any_service;
use serde_json::{Value, json};
use talia_app::{
    App, ClientSession, Environment, Feature, HookError, Phase, Registry, RpcError, ServerOptions,
    Want, assemble,
};
use talia_auth::{
    ConnectCode, ConnectCodes, ConnectDevice, ConnectOutage, Connection, NoConnectCode,
    SessionCheck, TicketUse,
};
use talia_connect::{ConnectFeature, Endpoint, Files, Outside, PushSignatures};
use talia_contracts::{AuthEnvironmentScope, ServerSettings};
use talia_kernel::{Env, RelayHooks, SettingsReader};
use talia_prims::{Clock, DateTimeUtc, ManualClock, SystemRandom, UuidSource};
use talia_tunnel::Lent;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

pub const START: i64 = 1_767_323_045_678;
pub const PORT: u16 = 3773;

/// What the stand-ins answer, and what they were asked.
pub struct Script {
    pub uuids: Mutex<VecDeque<String>>,
    pub codes: Mutex<VecDeque<(String, DateTimeUtc)>>,
    /// The key of each device a code was asked for, and whether it has to be
    /// approved.
    pub devices: Mutex<Vec<(String, bool)>>,
    /// By which link each code was asked for.
    pub asked_by: Mutex<Vec<String>>,
    /// Every link that sessions were said to go by, in turn.
    pub linked_by: Mutex<Vec<Option<String>>>,
    /// What talia-auth asks when a device cannot reach the account service.
    pub outage: OnceLock<Want<dyn ConnectOutage>>,
    pub settings: Mutex<Arc<ServerSettings>>,
    /// How this server answers from the internet.
    pub endpoint: Mutex<Endpoint>,
    /// Whether its name is known there, each time that is asked. Then it is.
    pub names: Mutex<VecDeque<bool>>,
    descriptor: Value,
}

impl Script {
    pub fn new(descriptor: Value) -> Self {
        Self {
            uuids: Mutex::default(),
            codes: Mutex::default(),
            devices: Mutex::default(),
            asked_by: Mutex::default(),
            linked_by: Mutex::default(),
            outage: OnceLock::new(),
            settings: Mutex::new(settings(false)),
            endpoint: Mutex::new(Endpoint::Failed),
            names: Mutex::default(),
            descriptor,
        }
    }
}

pub fn settings(approval: bool) -> Arc<ServerSettings> {
    let settings = json!({ "requireConnectDeviceApproval": approval });
    Arc::new(serde_json::from_value(settings).unwrap())
}

impl UuidSource for Script {
    fn v4(&self) -> String {
        let next = self.uuids.lock().unwrap().pop_front();
        next.expect("upstream made no id here")
    }
    fn v7(&self) -> String {
        unreachable!("talia-connect uses random ids")
    }
}

#[async_trait]
impl ConnectCodes for Script {
    async fn connect_code(&self, device: ConnectDevice<'_>) -> Result<ConnectCode, NoConnectCode> {
        assert_eq!(device.label, "Talia Connect");
        let mut devices = self.devices.lock().unwrap();
        devices.push((device.key.to_owned(), device.ask));
        self.asked_by.lock().unwrap().push(device.link.to_owned());
        let code = self.codes.lock().unwrap().pop_front();
        let (credential, expires_at) = code.ok_or(NoConnectCode)?;
        Ok(ConnectCode {
            credential,
            expires_at,
        })
    }

    async fn linked_by(&self, link: Option<&str>) {
        let link = link.map(str::to_owned);
        self.linked_by.lock().unwrap().push(link);
    }
}

#[async_trait]
impl Environment for Script {
    /// With what the account service must not hear: every answer and proof of the
    /// tests is compared with one that is without it.
    async fn descriptor(&self) -> Result<Value, HookError> {
        let mut descriptor = self.descriptor.clone();
        descriptor["alwaysOn"] = json!(false);
        Ok(descriptor)
    }
}

#[async_trait]
impl Outside for Script {
    async fn endpoint(&self, _host: &str) -> Endpoint {
        *self.endpoint.lock().unwrap()
    }
    async fn edge(&self) -> bool {
        true
    }
    async fn has_name(&self, _host: &str) -> Option<bool> {
        Some(self.names.lock().unwrap().pop_front().unwrap_or(true))
    }
}

/// The header that says what a client may do, in place of its session.
pub const SCOPES: &str = "x-scopes";
/// The header that says that its session goes on without the account service.
pub const WITHOUT_SERVICE: &str = "x-without-service";

/// Without that header it is nobody.
#[async_trait]
impl SessionCheck for Script {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        let scopes = parts.headers.get(SCOPES);
        let scopes = scopes.ok_or_else(|| StatusCode::UNAUTHORIZED.into_response())?;
        let scopes = scopes.to_str().unwrap().split(',');
        let mut session = ClientSession {
            scopes: scopes.map(str::to_owned).collect(),
            ..ClientSession::default()
        };
        session.set_lets_nobody_in(parts.headers.contains_key(WITHOUT_SERVICE));
        Ok(session)
    }
    async fn authenticate_for(
        &self,
        _: &Parts,
        _: AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        unreachable!("the body is read between the session and its scope")
    }
    async fn authenticate_upgrade(
        &self,
        _: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        unreachable!("talia-connect has no socket")
    }
    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        unreachable!("talia-connect has no methods")
    }
    async fn connected(&self, _: &ClientSession) -> Connection {
        unreachable!("talia-connect has no socket")
    }
}

impl SettingsReader for Script {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.settings.lock().unwrap())
    }
}

/// What the crate needs of the rest of the server.
pub struct Surroundings {
    pub script: Arc<Script>,
    pub clock: Arc<dyn Clock>,
    pub options: ServerOptions,
    pub lent: Arc<Lent>,
}

pub fn options(base: &Path) -> ServerOptions {
    ServerOptions {
        host: None,
        port: PORT,
        base_dir: base.to_owned(),
        state_dir: base.join("userdata"),
        cwd: base.to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    }
}

impl Feature for Surroundings {
    fn name(&self) -> &'static str {
        "surroundings"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.options.clone()));
        app.provides(Arc::new(Env {
            clock: self.clock.clone(),
            uuids: self.script.clone(),
        }));
        app.provides(self.lent.clone());
        app.provides::<dyn ConnectCodes>(self.script.clone());
        app.provides::<dyn Environment>(self.script.clone());
        app.provides::<dyn SettingsReader>(self.script.clone());
        app.provides::<dyn SessionCheck>(self.script.clone());
        // Another one when the server starts again on the same script.
        let _ = self.script.outage.set(app.wants());
    }
}

/// Takes what the crate gives to the webhooks, in place of these.
#[derive(Default)]
pub struct Webhooks(Mutex<Option<Want<dyn RelayHooks>>>);

impl Webhooks {
    pub fn taken(self) -> Arc<dyn RelayHooks> {
        let hooks = self.0.into_inner().unwrap().unwrap();
        Arc::clone(hooks.get().unwrap())
    }
}

impl Feature for Webhooks {
    fn name(&self) -> &'static str {
        "webhooks"
    }
    fn register(&self, app: &mut Registry) {
        *self.0.lock().unwrap() = Some(app.wants());
    }
}

/// The same for the notices on phones.
#[derive(Default)]
pub struct Notices(Mutex<Option<Want<dyn PushSignatures>>>);

impl Notices {
    pub fn taken(self) -> Arc<dyn PushSignatures> {
        let signatures = self.0.into_inner().unwrap().unwrap();
        Arc::clone(signatures.get().unwrap())
    }
}

impl Feature for Notices {
    fn name(&self) -> &'static str {
        "notices"
    }
    fn register(&self, app: &mut Registry) {
        *self.0.lock().unwrap() = Some(app.wants());
    }
}

pub struct Server {
    pub hooks: Arc<dyn RelayHooks>,
    pub script: Arc<Script>,
    pub clock: ManualClock,
    pub files: Files,
    router: Router,
    dir: TempDir,
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
}

pub fn router(app: &App) -> Router {
    app.http.iter().fold(Router::new(), |router, route| {
        router.route(&route.path, route.handler.clone())
    })
}

pub async fn send(router: Router, request: Request<Body>) -> Answer {
    let handler = any_service(router);
    let response = Handler::<(), ()>::call(handler, request, ()).await;
    let (parts, body) = response.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

impl Server {
    pub async fn start(environment_id: &str, seed: &[u8], descriptor: Value) -> Self {
        let dir = TempDir::new().unwrap();
        let state = dir.path().join("userdata");
        std::fs::create_dir_all(state.join("secrets")).unwrap();
        std::fs::write(state.join("environment-id"), environment_id).unwrap();
        std::fs::write(state.join("secrets/connect-key.bin"), seed).unwrap();
        let script = Arc::new(Script::new(descriptor));
        Self::in_dir(dir, script, ManualClock::at(START)).await
    }

    /// Another server on the same files.
    pub async fn restart(self) -> Self {
        Self::in_dir(self.dir, self.script, self.clock).await
    }

    async fn in_dir(dir: TempDir, script: Arc<Script>, clock: ManualClock) -> Self {
        let state = dir.path().join("userdata");
        let surroundings = Surroundings {
            script: script.clone(),
            clock: Arc::new(clock.clone()),
            options: options(dir.path()),
            lent: Arc::default(),
        };
        let connect = ConnectFeature::new(Arc::new(SystemRandom));
        let webhooks = Webhooks::default();
        let app = assemble(&[&connect, &surroundings, &webhooks]).unwrap();
        // Without what it does by itself, which another test looks at.
        for (_, _, hook) in app.start.iter().filter(|it| it.0 == Phase::Configure) {
            hook(CancellationToken::new()).await.unwrap();
        }
        Self {
            hooks: webhooks.taken(),
            script,
            clock,
            files: Files::of(&state),
            router: router(&app),
            dir,
        }
    }

    pub fn secrets(&self) -> PathBuf {
        self.dir.path().join("userdata/secrets")
    }

    pub async fn send(&self, request: Request<Body>) -> Answer {
        send(self.router.clone(), request).await
    }
}
