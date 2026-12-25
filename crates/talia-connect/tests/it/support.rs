//! A server with nothing in it but `talia-connect`, a clock that stands still
//! and stand-ins for sessions, the settings and the tunnel.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::handler::Handler;
use axum::http::{HeaderMap, Request};
use axum::routing::any_service;
use serde_json::{Value, json};
use talia_app::{Environment, Feature, HookError, Phase, Registry, ServerOptions, assemble};
use talia_auth::{ConnectCode, ConnectCodes, ConnectDevice, NoConnectCode};
use talia_connect::{ConnectFeature, Files};
use talia_contracts::ServerSettings;
use talia_kernel::{Env, SettingsReader};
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
    pub settings: Mutex<Arc<ServerSettings>>,
    descriptor: Value,
}

impl Script {
    pub fn new(descriptor: Value) -> Self {
        Self {
            uuids: Mutex::default(),
            codes: Mutex::default(),
            devices: Mutex::default(),
            settings: Mutex::new(settings(false)),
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
        let code = self.codes.lock().unwrap().pop_front();
        let (credential, expires_at) = code.ok_or(NoConnectCode)?;
        Ok(ConnectCode {
            credential,
            expires_at,
        })
    }
}

#[async_trait]
impl Environment for Script {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(self.descriptor.clone())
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
    }
}

pub struct Server {
    pub script: Arc<Script>,
    pub clock: ManualClock,
    pub files: Files,
    router: Router,
    dir: TempDir,
}

pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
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
        let app = assemble(&[&connect, &surroundings]).unwrap();
        // Without what it does by itself, which another test looks at.
        for (_, _, hook) in app.start.iter().filter(|it| it.0 == Phase::Configure) {
            hook(CancellationToken::new()).await.unwrap();
        }
        let mut router = Router::new();
        for route in &app.http {
            router = router.route(&route.path, route.handler.clone());
        }
        Self {
            script,
            clock,
            files: Files::of(&state),
            router,
            dir,
        }
    }

    pub fn secrets(&self) -> PathBuf {
        self.dir.path().join("userdata/secrets")
    }

    pub async fn send(&self, request: Request<Body>) -> Answer {
        let handler = any_service(self.router.clone());
        let response = Handler::<(), ()>::call(handler, request, ()).await;
        let (parts, body) = response.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        Answer {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: String::from_utf8(body.to_vec()).unwrap(),
        }
    }
}
