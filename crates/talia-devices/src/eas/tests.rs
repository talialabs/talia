//! Upstream's `EasDeviceHost.test.ts` and one test for each way a billed
//! session ends, on an Expo that is a server on loopback: its API, the session's
//! preview host and its agent-device daemon.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_prims::{ManualClock, SeededRandom, Uuids};
use tokio::sync::watch;

use super::host::EasHost;
use super::sessions::EasContext;
use crate::agent_target::config_path;
use crate::env::{HostEnv, Os};
use crate::error::DeviceError;
use crate::expo;
use crate::host::{DeviceHost as _, HostDevice, OnPhase, OpenContext, Ready};
use crate::http::Http;
use crate::model::Platform;

const APP_ID: &str = "d763fcb8-d37c-41ea-a773-b54a0ab4a454";
const NOW: i64 = 1_800_000_000_000;
const SOMEONE_ELSE: &str = "T3 Code · Expo Simulators · 000000";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Create {
    #[default]
    Made,
    /// No answer to go by: the session may exist.
    Lost,
    /// Expo refused it.
    Refused,
}

struct Behaviour {
    status: &'static str,
    create: Create,
    stop_fails: bool,
    list_fails: bool,
    /// What the listing of running sessions holds besides someone else's.
    listed: Vec<(String, String)>,
    preview: bool,
    preview_fails: bool,
    /// Whether a running session says where its daemon is.
    daemon_address: bool,
    /// The operation whose answers wait for [`Expo::let_go`].
    hold: Option<&'static str>,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            status: "IN_PROGRESS",
            create: Create::Made,
            stop_fails: false,
            list_fails: false,
            listed: Vec::new(),
            preview: true,
            preview_fails: false,
            daemon_address: true,
            hold: None,
        }
    }
}

#[derive(Default)]
struct Expo {
    behaviour: Mutex<Behaviour>,
    /// Each request's operation and body.
    calls: Mutex<Vec<(String, Value)>>,
    /// Method and path of what the preview host and the daemon were asked, and
    /// the token sent.
    session_hosts: Mutex<Vec<(String, String)>>,
    released: Mutex<Vec<String>>,
    created: Mutex<Vec<String>>,
    held: Mutex<usize>,
    open: watch::Sender<bool>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Expo {
    fn set(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut locked(&self.behaviour));
    }

    fn named(&self, operation: &str) -> Vec<Value> {
        let calls = locked(&self.calls);
        let named = calls.iter().filter(|(name, _)| name == operation);
        named.map(|(_, body)| body.clone()).collect()
    }

    fn asked(&self, operation: &str) -> usize {
        self.named(operation).len()
    }

    /// The ids Expo was asked to stop, in order.
    fn stopped(&self) -> Vec<String> {
        let stops = self.named("T3StopEasSimulatorSession");
        let ids = stops.iter().map(|body| &body["variables"]["id"]);
        ids.filter_map(Value::as_str).map(str::to_owned).collect()
    }

    fn let_go(&self) {
        self.open.send_replace(true);
    }

    async fn wait_if_held(&self, operation: &str) {
        if locked(&self.behaviour).hold != Some(operation) {
            return;
        }
        *locked(&self.held) += 1;
        let mut open = self.open.subscribe();
        let _ = open.wait_for(|open| *open).await;
    }

    async fn graphql(&self, token: &str, body: Value) -> (u16, Value) {
        assert_eq!(token, "Bearer expo-token");
        let operation = body["operationName"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        locked(&self.calls).push((operation.clone(), body.clone()));
        if operation == "T3CreateEasSimulatorSession" {
            let name = body["variables"]["input"]["name"].as_str();
            locked(&self.created).push(name.unwrap_or_default().to_owned());
        }
        self.wait_if_held(&operation).await;
        let behaviour = locked(&self.behaviour);
        let lost = (502, json!("bad gateway"));
        let id = &body["variables"]["id"];
        let data = match operation.as_str() {
            "T3CreateEasSimulatorSession" => match behaviour.create {
                Create::Lost => return lost,
                Create::Refused => {
                    let error = json!({
                        "message": "Device run sessions are not enabled.",
                        "extensions": { "errorType": "USER" },
                    });
                    return (200, json!({ "errors": [error], "data": null }));
                }
                Create::Made => {
                    let id = format!("session-{}", locked(&self.created).len());
                    json!({ "deviceRunSession": { "createDeviceRunSession": { "id": id } } })
                }
            },
            "T3ActiveEasSimulatorSessions" => {
                if behaviour.list_fails {
                    return lost;
                }
                let others = [("someone-else".to_owned(), SOMEONE_ELSE.to_owned())];
                // Expo's sessions need no name.
                let unnamed = json!({ "node": { "id": "unnamed", "status": "NEW", "name": null } });
                let named = others.iter().chain(&behaviour.listed).map(
                    |(id, name)| json!({ "node": { "id": id, "status": "NEW", "name": name } }),
                );
                let edges: Vec<Value> = std::iter::once(unnamed).chain(named).collect();
                json!({ "app": { "byId": { "deviceRunSessionsPaginated": { "edges": edges } } } })
            }
            "T3EasSimulatorSession" => {
                let preview = behaviour.preview;
                json!({ "deviceRunSessions": { "byId": {
                    "id": id,
                    "status": behaviour.status,
                    "remoteConfig": {
                        "__typename": "AgentDeviceRunSessionRemoteConfig",
                        "agentDeviceRemoteSessionUrl": behaviour.daemon_address.then_some("$ORIGIN"),
                        "agentDeviceRemoteSessionToken": "agent-token",
                        "webPreviewToken": preview.then_some("preview-token"),
                        "previewApiUrl": preview.then_some("$ORIGIN?token=preview-token"),
                    },
                } } })
            }
            "T3StopEasSimulatorSession" => {
                if behaviour.stop_fails {
                    return lost;
                }
                json!({ "deviceRunSession": {
                    "ensureDeviceRunSessionStopped": { "id": id, "status": "STOPPED" },
                } })
            }
            _ => return (500, Value::Null),
        };
        (200, json!({ "data": data }))
    }

    /// The preview host and the daemon of a session, which never see the Expo
    /// token.
    async fn session_host(&self, path: &str, token: &str, body: &[u8]) -> (u16, Value) {
        locked(&self.session_hosts).push((path.to_owned(), token.to_owned()));
        assert!(!token.contains("expo-token"));
        if path == "/rpc" {
            assert_eq!(token, "Bearer agent-token");
            let rpc: Value = serde_json::from_slice(body).unwrap_or_default();
            if rpc["params"]["command"] == "close" {
                let session = rpc["params"]["session"].as_str().unwrap_or_default();
                locked(&self.released).push(session.to_owned());
            }
            return (200, json!({ "result": { "ok": true } }));
        }
        assert_eq!(token, "Bearer preview-token");
        self.wait_if_held("preview").await;
        if locked(&self.behaviour).preview_fails {
            return (502, json!("bad gateway"));
        }
        match path {
            "/api" => (200, json!({ "device": "UDID-1" })),
            "/vendor/serve-emu/api" => (200, json!({ "serial": "emulator-5554" })),
            _ => (200, json!("png")),
        }
    }
}

struct Rig {
    dir: tempfile::TempDir,
    url: String,
    expo: Arc<Expo>,
    clock: Arc<ManualClock>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Rig {
    async fn new() -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let expo = Arc::new(Expo::default());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let (state, origin) = (expo.clone(), url.clone());
        let app = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let (state, origin) = (state.clone(), origin.clone());
                async move {
                    let token = headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default();
                    let (status, answer) = if uri.path() == "/graphql" {
                        assert_eq!(method, Method::POST);
                        let body = serde_json::from_slice(&body).unwrap_or_default();
                        state.graphql(token, body).await
                    } else {
                        state.session_host(uri.path(), token, &body).await
                    };
                    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::IM_A_TEAPOT);
                    (status, answer.to_string().replace("$ORIGIN", &origin))
                }
            },
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            dir,
            url,
            expo,
            clock: Arc::new(ManualClock::at(NOW)),
            server,
        })
    }

    fn state_dir(&self) -> PathBuf {
        self.dir.path().join("userdata")
    }

    /// The names the record holds.
    fn recorded(&self) -> Vec<Value> {
        let path = self.state_dir().join("device/eas/eas.json");
        let text = fs::read_to_string(path).unwrap_or_else(|_| "[]".to_owned());
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn record(&self, entries: Value) -> anyhow::Result<()> {
        let path = self.state_dir().join("device/eas");
        fs::create_dir_all(&path)?;
        fs::write(path.join("eas.json"), entries.to_string())?;
        Ok(())
    }

    /// A server's host, of the config `changes` make of the usual one.
    fn host(&self, changes: Value) -> anyhow::Result<Arc<EasHost>> {
        let mut config = json!({
            "kind": "eas", "id": "eas", "label": "Expo Simulators", "appId": APP_ID,
            "accessToken": "expo-token", "maxSessionMinutes": 25, "idleMinutes": 5,
            "maxConcurrentSessions": 2,
        });
        if let (Some(config), Value::Object(changes)) = (config.as_object_mut(), changes) {
            config.extend(changes);
        }
        let settings: ServerSettings =
            serde_json::from_value(json!({ "easDeviceHosts": [config.clone()] }))?;
        let settings = Arc::new(settings);
        let random = Arc::new(SeededRandom::from_text("eas"));
        let home = self.dir.path().join("home");
        let context = EasContext {
            env: HostEnv {
                os: Os::Linux,
                vars: BTreeMap::from([("HOME".into(), home.into())]),
                cwd: self.dir.path().to_path_buf(),
            },
            state_dir: self.state_dir(),
            http: Http::default(),
            api_url: format!("{}/graphql", self.url),
            uuids: Arc::new(Uuids::new(random, self.clock.clone())),
            clock: self.clock.clone(),
            settings: Arc::new(move || settings.clone()),
        };
        Ok(Arc::new(EasHost::new(
            context,
            serde_json::from_value(config)?,
        )))
    }

    /// Programs and sockets are waited for, so in real time.
    async fn until(&self, what: impl Fn(&Self) -> bool) -> anyhow::Result<()> {
        for _ in 0..2000 {
            if what(self) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
            tokio::task::yield_now().await;
        }
        anyhow::bail!("it did not happen")
    }

    /// Lets `step` pass, again and again, until `task` is over.
    async fn passing<T>(
        &self,
        task: tokio::task::JoinHandle<T>,
        step: Duration,
    ) -> anyhow::Result<T> {
        for _ in 0..3000 {
            if task.is_finished() {
                return Ok(task.await?);
            }
            std::thread::sleep(Duration::from_millis(3));
            tokio::task::yield_now().await;
            self.clock.advance(step).await;
        }
        anyhow::bail!("it did not finish")
    }
}

const STEP: Duration = Duration::from_millis(200);

fn quiet() -> OnPhase {
    Arc::new(|_, _| {})
}

async fn ready(host: &EasHost) -> anyhow::Result<Ready> {
    let ready = host.ensure_ready(quiet()).await;
    ready.map_err(|error| anyhow::anyhow!(error.message()))
}

async fn device(ready: &Ready, id: &str) -> anyhow::Result<HostDevice> {
    let devices = ready.devices.list().await?.devices;
    let found = devices.into_iter().find(|one| one.id == id);
    found.ok_or_else(|| anyhow::anyhow!("{id} is not listed"))
}

async fn ids(ready: &Ready) -> anyhow::Result<Vec<String>> {
    let devices = ready.devices.list().await?.devices;
    Ok(devices.into_iter().map(|one| one.id).collect())
}

const NOWHERE: OpenContext = OpenContext {
    workspace_root: None,
};

/// Opens a simulator, letting time pass for as long as it takes.
async fn open(rig: &Rig, ready: &Ready, id: &str) -> anyhow::Result<Result<String, DeviceError>> {
    let device = device(ready, id).await?;
    let devices = ready.devices.clone();
    let task = tokio::spawn(async move { devices.boot(&device, &NOWHERE).await });
    rig.passing(task, STEP).await
}

async fn opened(rig: &Rig, ready: &Ready) -> anyhow::Result<String> {
    Ok(open(rig, ready, "eas-ios").await??)
}

async fn refused(rig: &Rig, ready: &Ready) -> anyhow::Result<DeviceError> {
    let outcome = open(rig, ready, "eas-ios").await?;
    outcome.err().ok_or_else(|| anyhow::anyhow!("it opened"))
}

fn expected(name: &str) -> anyhow::Result<Value> {
    let recorded: Value = serde_json::from_str(include_str!("../../tests/expected/eas.json"))?;
    Ok(recorded["errors"][name]["wire"].clone())
}

/// `error` on the wire, as the host upstream recorded it under.
fn wire(error: &DeviceError, as_recorded: &Value) -> Value {
    let mut wire = error.wire();
    if let (Some(id), Some(object)) = (as_recorded.get("hostId"), wire.as_object_mut()) {
        object.insert("hostId".to_owned(), id.clone());
    }
    wire
}

#[tokio::test]
async fn a_session_is_bounded_watched_driven_and_stopped() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(json!({}))?;
    let ready = ready(&host).await?;
    assert_eq!(ids(&ready).await?, ["eas-ios", "eas-android"]);
    // Looking costs nothing.
    assert_eq!(rig.expo.asked("T3CreateEasSimulatorSession"), 0);

    assert_eq!(opened(&rig, &ready).await?, "session-1");
    let recorded: Value = serde_json::from_str(include_str!("../../tests/expected/eas.json"))?;
    for (call, operation) in [
        ("create", "T3CreateEasSimulatorSession"),
        ("session", "T3EasSimulatorSession"),
    ] {
        let operations = recorded["operations"].as_array().into_iter().flatten();
        let mut upstream = operations
            .filter(|one| one["call"] == call)
            .map(|one| one["sent"]["body"].clone())
            .next()
            .unwrap_or_default();
        let ours = rig.expo.named(operation).remove(0);
        if call == "create" {
            let name = ours["variables"]["input"]["name"].clone();
            let text = name.as_str().unwrap_or_default();
            assert!(text.starts_with("T3 Code · Expo Simulators · "), "{text}");
            upstream["variables"]["input"]["name"] = name;
        }
        assert_eq!(ours, upstream);
    }
    assert_eq!(ids(&ready).await?, ["eas-ios", "eas-android", "session-1"]);
    // Opened again, it is the same session.
    let session = device(&ready, "session-1").await?;
    assert!(session.booted);
    assert_eq!(ready.devices.boot(&session, &NOWHERE).await?, "session-1");
    assert_eq!(rig.expo.asked("T3CreateEasSimulatorSession"), 1);

    let binding = ready.devices.agent_endpoint("session-1").await;
    let binding = binding.ok_or_else(|| anyhow::anyhow!("no daemon"))??;
    assert_eq!(binding.base_url, rig.url);
    assert_eq!(binding.token, "agent-token");
    assert_eq!(binding.agent_device_id.as_deref(), Some("UDID-1"));

    let router = ready.upstream.clone();
    let router = router.ok_or_else(|| anyhow::anyhow!("no router"))?;
    let helper = router
        .upstream("/vendor/serve-sim/helper/session-1/webrtc/offer", &[])
        .await;
    let helper = helper.ok_or_else(|| anyhow::anyhow!("no upstream"))?;
    assert_eq!(
        helper.url,
        format!("{}/helper/UDID-1/webrtc/offer", rig.url)
    );
    assert_eq!(
        helper.headers,
        [(
            "authorization".to_owned(),
            "Bearer preview-token".to_owned()
        )]
    );
    assert_eq!(helper.protocols, ["serve-sim.token.preview-token"]);
    let query = [("device".to_owned(), "session-1".to_owned())];
    let socket = router.upstream("/vendor/serve-sim/helper/ws", &query).await;
    // `ws` is read as a helper's id only when more follows it.
    let socket = socket.ok_or_else(|| anyhow::anyhow!("no upstream"))?;
    assert_eq!(socket.url, format!("{}/helper/ws?device=UDID-1", rig.url));
    // A session answers on its own platform only.
    let other = router.upstream("/vendor/serve-emu/api", &query).await;
    assert!(other.is_none());

    ready.devices.screenshot(&session).await?;
    let shot = (
        "/api/screenshot".to_owned(),
        "Bearer preview-token".to_owned(),
    );
    assert!(locked(&rig.expo.session_hosts).contains(&shot));

    let release = ready.release_agent_session.clone();
    let release = release.ok_or_else(|| anyhow::anyhow!("nothing releases"))?;
    release.release("t3-thread", "session-1").await?;
    assert_eq!(*locked(&rig.expo.released), ["t3-thread"]);
    assert_eq!(rig.expo.stopped(), [""; 0]);

    let agents = config_path(&rig.state_dir(), "eas", Some("session-1"));
    fs::create_dir_all(agents.parent().unwrap_or(&agents))?;
    fs::write(&agents, "{}")?;
    ready.devices.shutdown("session-1", Platform::Ios).await?;
    assert_eq!(rig.expo.stopped(), ["session-1"]);
    assert_eq!(ids(&ready).await?, ["eas-ios", "eas-android"]);
    assert!(!agents.exists());
    assert_eq!(rig.recorded(), [Value::Null; 0]);

    let gone = ready.devices.screenshot(&session).await;
    let upstream = expected("screenshotGone")?;
    assert_eq!(gone.err().map(|error| error.wire()), Some(upstream));
    let gone = ready.devices.agent_endpoint("session-1").await;
    let upstream = expected("agentGone")?;
    let gone = gone.and_then(Result::err);
    assert_eq!(gone.map(|error| wire(&error, &upstream)), Some(upstream));
    Ok(())
}

#[tokio::test]
async fn android_runs_through_serve_emu_beside_ios() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(json!({}))?;
    let ready = ready(&host).await?;
    opened(&rig, &ready).await?;
    let android = open(&rig, &ready, "eas-android").await??;
    assert_eq!(android, "session-2");
    let router = ready.upstream.clone();
    let router = router.ok_or_else(|| anyhow::anyhow!("no router"))?;
    let query = [
        ("device".to_owned(), "session-2".to_owned()),
        ("fps".to_owned(), "30 1".to_owned()),
        ("device".to_owned(), "session-1".to_owned()),
    ];
    let offer = router
        .upstream("/vendor/serve-emu/webrtc/offer", &query)
        .await;
    let offer = offer.ok_or_else(|| anyhow::anyhow!("no upstream"))?;
    assert_eq!(
        offer.url,
        format!(
            "{}/vendor/serve-emu/webrtc/offer?device=emulator-5554&fps=30+1",
            rig.url
        )
    );
    assert_eq!(offer.protocols, ["serve-emu.token.preview-token"]);
    // With two sessions, an unnamed request belongs to neither.
    let neither = router.upstream("/vendor/serve-emu/api", &[]).await;
    assert!(neither.is_none());
    let device = device(&ready, "session-2").await?;
    ready.devices.screenshot(&device).await?;
    let shot = (
        "/vendor/serve-emu/api/screenshot".to_owned(),
        "Bearer preview-token".to_owned(),
    );
    assert!(locked(&rig.expo.session_hosts).contains(&shot));
    Ok(())
}

#[tokio::test]
async fn no_session_starts_past_the_limit_or_without_a_project() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(json!({ "maxConcurrentSessions": 1 }))?;
    let ready = ready(&host).await?;
    opened(&rig, &ready).await?;
    let error = refused(&rig, &ready).await?;
    let upstream = expected("limit")?;
    assert_eq!(wire(&error, &upstream), upstream);
    assert_eq!(rig.expo.asked("T3CreateEasSimulatorSession"), 1);

    let unnamed = Rig::new().await?;
    let host = unnamed.host(json!({ "appId": null }))?;
    let ready = self::ready(&host).await?;
    let error = refused(&unnamed, &ready).await?;
    let upstream = expected("noProject")?;
    assert_eq!(wire(&error, &upstream), upstream);
    assert_eq!(unnamed.expo.asked("T3CreateEasSimulatorSession"), 0);
    assert_eq!(unnamed.recorded(), [Value::Null; 0]);
    Ok(())
}

#[tokio::test]
async fn a_secret_that_cannot_be_read_never_bills_another_login() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let secret = json!({ "source": "secret-provider", "provider": "vault", "reference": "expo" });
    let host = rig.host(json!({ "accessToken": secret }))?;
    let ready = ready(&host).await?;
    let error = refused(&rig, &ready).await?;
    assert!(
        matches!(error, DeviceError::HostUnavailable { .. }),
        "{error:?}"
    );
    assert!(locked(&rig.expo.calls).is_empty());
    Ok(())
}

#[tokio::test]
async fn a_stop_that_fails_stays_listed_counted_and_retried() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(json!({ "maxConcurrentSessions": 1 }))?;
    let ready = ready(&host).await?;
    opened(&rig, &ready).await?;
    rig.expo.set(|expo| expo.stop_fails = true);
    let failed = ready.devices.shutdown("session-1", Platform::Ios).await;
    let upstream = expected("shutdown")?;
    assert_eq!(failed.err().map(|error| error.wire()), Some(upstream));
    assert!(ids(&ready).await?.contains(&"session-1".to_owned()));
    assert!(refused(&rig, &ready).await.is_ok());
    assert_eq!(rig.recorded().len(), 1);

    rig.expo.set(|expo| expo.stop_fails = false);
    assert_eq!(ids(&ready).await?, ["eas-ios", "eas-android"]);
    assert!(rig.expo.stopped().len() >= 3);
    assert_eq!(rig.recorded(), [Value::Null; 0]);
    Ok(())
}

#[tokio::test]
async fn a_session_expo_ended_is_let_go_without_a_stop() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(json!({}))?;
    let ready = ready(&host).await?;
    opened(&rig, &ready).await?;
    rig.expo.set(|expo| expo.status = "STOPPED");
    // Once the status read while it started is stale.
    rig.clock.advance(Duration::from_secs(16)).await;
    assert_eq!(ids(&ready).await?, ["eas-ios", "eas-android"]);
    assert_eq!(rig.expo.stopped(), [""; 0]);
    assert_eq!(rig.recorded(), [Value::Null; 0]);
    Ok(())
}

/// What the server does on its own stop, and when device support is switched
/// off or the host is removed from the settings.
#[tokio::test]
async fn stopping_the_host_stops_every_session() -> anyhow::Result<()> {
    for gone in [false, true] {
        let rig = Rig::new().await?;
        let host = rig.host(json!({}))?;
        let ready = ready(&host).await?;
        opened(&rig, &ready).await?;
        open(&rig, &ready, "eas-android").await??;
        if gone {
            host.interrupt();
        }
        let stopping = host.clone();
        let task = tokio::spawn(async move { stopping.stop().await });
        rig.passing(task, STEP).await?;
        let mut stopped = rig.expo.stopped();
        stopped.sort();
        assert_eq!(stopped, ["session-1", "session-2"]);
        assert_eq!(rig.recorded(), [Value::Null; 0]);
        if gone {
            let device = HostDevice {
                id: "eas-ios".to_owned(),
                name: String::new(),
                version: String::new(),
                platform: Platform::Ios,
                booted: false,
                physical: false,
            };
            let late = ready.devices.boot(&device, &NOWHERE).await;
            assert!(late.is_err());
            assert_eq!(rig.expo.asked("T3CreateEasSimulatorSession"), 2);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_refused_create_frees_its_place_and_is_still_looked_for() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.expo.set(|expo| expo.create = Create::Refused);
    let host = rig.host(json!({ "maxConcurrentSessions": 1 }))?;
    let ready = ready(&host).await?;
    let error = refused(&rig, &ready).await?;
    let upstream = expected("refused")?;
    assert_eq!(wire(&error, &upstream), upstream);
    let recorded = rig.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["refused"], true);
    rig.expo.set(|expo| expo.create = Create::Made);
    opened(&rig, &ready).await?;
    Ok(())
}

#[tokio::test]
async fn a_create_with_no_answer_counts_until_it_is_found_and_stopped() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.expo.set(|expo| expo.create = Create::Lost);
    let host = rig.host(json!({ "maxConcurrentSessions": 1 }))?;
    let ready = ready(&host).await?;
    let error = refused(&rig, &ready).await?;
    let upstream = expected("uncertain")?;
    assert_eq!(wire(&error, &upstream), upstream);
    let error = refused(&rig, &ready).await?;
    let upstream = expected("uncertainLimit")?;
    assert_eq!(wire(&error, &upstream), upstream);
    assert_eq!(rig.expo.stopped(), [""; 0]);

    // Expo made it after all, and lists it now.
    let name = locked(&rig.expo.created).remove(0);
    rig.expo.set(|expo| {
        expo.create = Create::Made;
        expo.listed = vec![("orphan".to_owned(), name)];
    });
    ids(&ready).await?;
    assert_eq!(rig.expo.stopped(), ["orphan"]);
    assert_eq!(rig.recorded(), [Value::Null; 0]);
    opened(&rig, &ready).await?;
    Ok(())
}

type Change = fn(&mut Behaviour);

#[tokio::test]
async fn a_start_that_fails_stops_its_session() -> anyhow::Result<()> {
    let cases: [(&str, Change); 4] = [
        ("ended", |expo| expo.status = "ERRORED"),
        ("noPreview", |expo| expo.preview = false),
        // The preview host never says which device it serves.
        ("", |expo| expo.preview_fails = true),
        // Refused after a few tries, not waited on for the start's 15 minutes.
        ("", |expo| expo.daemon_address = false),
    ];
    for (name, behaviour) in cases {
        let rig = Rig::new().await?;
        rig.expo.set(behaviour);
        let host = rig.host(json!({}))?;
        let ready = ready(&host).await?;
        let error = refused(&rig, &ready).await?;
        if !name.is_empty() {
            let upstream = expected(name)?;
            assert_eq!(wire(&error, &upstream), upstream);
        }
        assert_eq!(rig.expo.stopped(), ["session-1"], "{name}");
        assert_eq!(rig.recorded(), [Value::Null; 0]);
        assert_eq!(ids(&ready).await?, ["eas-ios", "eas-android"]);
    }
    Ok(())
}

#[tokio::test]
async fn a_session_that_does_not_start_in_time_is_stopped() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.expo.set(|expo| expo.status = "QUEUED");
    let host = rig.host(json!({}))?;
    let ready = ready(&host).await?;
    let device = device(&ready, "eas-ios").await?;
    let devices = ready.devices.clone();
    let task = tokio::spawn(async move { devices.boot(&device, &NOWHERE).await });
    let error = rig.passing(task, Duration::from_secs(1)).await?;
    assert!(
        matches!(&error, Err(DeviceError::Boot { reason, .. }) if *reason == crate::error::BootReason::Timeout),
        "{error:?}"
    );
    assert_eq!(rig.expo.stopped(), ["session-1"]);
    Ok(())
}

#[tokio::test]
async fn a_start_whose_stop_fails_too_is_counted_and_retried() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.expo.set(|expo| {
        expo.preview = false;
        expo.stop_fails = true;
    });
    let host = rig.host(json!({ "maxConcurrentSessions": 1 }))?;
    let ready = ready(&host).await?;
    refused(&rig, &ready).await?;
    assert_eq!(host.pending(), 1);
    assert_eq!(rig.recorded().len(), 1);
    rig.expo.set(|expo| expo.stop_fails = false);
    ids(&ready).await?;
    assert_eq!(host.pending(), 0);
    assert_eq!(rig.recorded(), [Value::Null; 0]);
    Ok(())
}

#[tokio::test]
async fn a_client_that_goes_away_leaves_the_start_tracked() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.expo.set(|expo| expo.hold = Some("preview"));
    let host = rig.host(json!({}))?;
    let ready = ready(&host).await?;
    let device = device(&ready, "eas-ios").await?;
    let devices = ready.devices.clone();
    let task = tokio::spawn(async move { devices.boot(&device, &NOWHERE).await });
    rig.until(|rig| *locked(&rig.expo.held) > 0).await?;
    task.abort();
    let _ = task.await;
    rig.expo.let_go();
    for _ in 0..1000 {
        if ids(&ready).await?.contains(&"session-1".to_owned()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
        tokio::task::yield_now().await;
    }
    assert!(ids(&ready).await?.contains(&"session-1".to_owned()));
    assert_eq!(rig.expo.stopped(), [""; 0]);
    Ok(())
}

#[tokio::test]
async fn a_stop_during_a_start_stops_the_session_it_makes() -> anyhow::Result<()> {
    for held in ["T3CreateEasSimulatorSession", "preview"] {
        let rig = Rig::new().await?;
        rig.expo.set(|expo| expo.hold = Some(held));
        let host = rig.host(json!({}))?;
        let ready = ready(&host).await?;
        let device = device(&ready, "eas-ios").await?;
        let devices = ready.devices.clone();
        let boot = tokio::spawn(async move { devices.boot(&device, &NOWHERE).await });
        rig.until(|rig| *locked(&rig.expo.held) > 0).await?;
        let stopping = host.clone();
        let stop = tokio::spawn(async move { stopping.stop().await });
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(1));
            tokio::task::yield_now().await;
        }
        rig.expo.let_go();
        rig.passing(stop, STEP).await?;
        let error = boot.await?.err();
        assert_eq!(
            error.map(|error| error.message()).as_deref(),
            Some(
                "Expo Simulators is unavailable: \
                 Expo Simulators was stopped while the session started."
            ),
            "{held}"
        );
        assert_eq!(rig.expo.stopped(), ["session-1"], "{held}");
        assert_eq!(rig.recorded(), [Value::Null; 0]);
    }
    Ok(())
}

/// A create may take its whole time to answer, and a server that stops does not
/// have that long.
#[tokio::test]
async fn a_create_that_hangs_does_not_delay_the_other_stops() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(json!({}))?;
    let ready = ready(&host).await?;
    opened(&rig, &ready).await?;
    rig.expo
        .set(|expo| expo.hold = Some("T3CreateEasSimulatorSession"));
    let device = device(&ready, "eas-android").await?;
    let devices = ready.devices.clone();
    let boot = tokio::spawn(async move { devices.boot(&device, &NOWHERE).await });
    rig.until(|rig| *locked(&rig.expo.held) > 0).await?;
    let stopping = host.clone();
    let stop = tokio::spawn(async move { stopping.stop().await });
    rig.until(|rig| rig.expo.stopped() == ["session-1"]).await?;
    assert!(!stop.is_finished());
    rig.expo.let_go();
    rig.passing(stop, STEP).await?;
    assert!(boot.await?.is_err());
    assert_eq!(rig.expo.stopped(), ["session-1", "session-2"]);
    assert_eq!(rig.recorded(), [Value::Null; 0]);
    Ok(())
}

/// What upstream makes of each answer to a create decides whether a session may
/// be running and billed.
#[tokio::test]
async fn each_answer_to_a_create_is_read_as_upstream_reads_it() -> anyhow::Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../../tests/expected/eas.json"))?;
    let cases = recorded["answers"].as_array().cloned().unwrap_or_default();
    anyhow::ensure!(cases.len() >= 26, "the recording has lost cases");
    let env = HostEnv {
        os: Os::Linux,
        vars: BTreeMap::new(),
        cwd: PathBuf::new(),
    };
    let credential = expo::resolve("expo-token", &env);
    let credential = credential.map_err(|none| anyhow::anyhow!(none.message))?;
    for case in cases {
        let (name, answer) = (case["name"].clone(), case["answer"].clone());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let url = format!("http://127.0.0.1:{}/graphql", listener.local_addr()?.port());
        let server = if answer["unreachable"] == true {
            drop(listener);
            None
        } else {
            let status = u16::try_from(answer["status"].as_u64().unwrap_or(200))?;
            let status = StatusCode::from_u16(status)?;
            let body = match answer["raw"].as_str() {
                Some(raw) => raw.to_owned(),
                None => answer["body"].to_string(),
            };
            let app = Router::new().fallback(move || async move { (status, body) });
            Some(tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            }))
        };
        let api = expo::Api {
            http: Http::default(),
            url,
            clock: Arc::new(ManualClock::at(NOW)),
        };
        let new = expo::NewSession {
            app_id: APP_ID,
            android: false,
            name: "T3 Code · Expo Simulators · abcdef",
            agent_version: "0.22.0",
            max_run_minutes: 25,
            max_idle_minutes: 5,
        };
        match api.create(&credential, &new).await {
            Ok(id) => assert_eq!(Some(id.as_str()), case["ok"].as_str(), "{name}"),
            Err(error) => {
                let message = error.message("start a simulator session");
                assert_eq!(Some(message.as_str()), case["message"].as_str(), "{name}");
                assert_eq!(Some(error.rejected), case["rejected"].as_bool(), "{name}");
                assert_eq!(json!(error.status), case["status"], "{name}");
            }
        }
        if let Some(server) = server {
            server.abort();
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_server_that_is_gone_has_its_sessions_stopped_by_the_next() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let left = "T3 Code · Expo Simulators · abcdef";
    rig.record(json!([{ "name": left, "appId": APP_ID, "recordedAt": NOW - 60_000 }]))?;
    rig.expo
        .set(|expo| expo.listed = vec![("left".to_owned(), left.to_owned())]);
    let host = rig.host(json!({}))?;
    // Getting ready is enough: nobody has to ask for devices.
    ready(&host).await?;
    rig.until(|rig| rig.recorded().is_empty()).await?;
    assert_eq!(rig.expo.stopped(), ["left"]);
    Ok(())
}

#[tokio::test]
async fn a_record_expo_does_not_list_holds_its_place_only_so_long() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let minutes = |minutes: i64| NOW - minutes * 60_000;
    rig.record(json!([
        { "name": "fresh", "appId": APP_ID, "recordedAt": minutes(1) },
        { "name": "queued", "appId": APP_ID, "recordedAt": minutes(60) },
        { "name": "over", "appId": APP_ID, "recordedAt": minutes(181) },
    ]))?;
    let host = rig.host(json!({ "maxConcurrentSessions": 1 }))?;
    let ready = ready(&host).await?;
    let names = |rig: &Rig| -> Vec<String> {
        let entries = rig.recorded();
        let names = entries.iter().filter_map(|one| one["name"].as_str());
        names.map(str::to_owned).collect()
    };
    rig.until(|rig| names(rig) == ["fresh", "queued"]).await?;
    let error = refused(&rig, &ready).await?;
    assert!(error.message().contains("limited to 1"), "{error:?}");
    // Past the time Expo takes to list a session it made, a place is free.
    rig.clock.advance(Duration::from_secs(5 * 60)).await;
    ids(&ready).await?;
    opened(&rig, &ready).await?;
    assert_eq!(names(&rig).len(), 3);
    Ok(())
}

#[tokio::test]
async fn an_unreadable_record_starts_nothing() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.record(json!({ "not": "a list" }))?;
    let host = rig.host(json!({}))?;
    let ready = ready(&host).await?;
    let error = refused(&rig, &ready).await?;
    assert!(error.message().contains("could not be read"), "{error:?}");
    assert_eq!(rig.expo.asked("T3CreateEasSimulatorSession"), 0);
    Ok(())
}
