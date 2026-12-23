//! An Expo host of the settings, through the panel's calls: listed, a simulator
//! opened from a thread's project and shut down, and every session stopped when
//! the host leaves the settings, device support is switched off or the server
//! stops.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use axum::http::{StatusCode, Uri};
use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, Want, assemble};
use talia_devices::{DeviceFeature, Os};
use talia_kernel::ThreadDeviceClaims;
use talia_model::ThreadId;
use tokio_util::sync::CancellationToken;

use crate::fakes::{Around, Settings};
use crate::simlock::{call, thread};

const APP_ID: &str = "54d70eaf-b0a3-477a-a9cd-2cf81a5c84c9";

/// Expo's API and the preview host of every session.
#[derive(Default)]
struct Expo {
    /// The app of each session made, in order.
    created: Mutex<Vec<String>>,
    stopped: Mutex<Vec<String>>,
    /// The session's agent-device daemon does not answer.
    daemon_down: AtomicBool,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Expo {
    fn answer(&self, path: &str, body: &Value, origin: &str) -> Value {
        if path == "/api" {
            return json!({ "device": "UDID-1" });
        }
        // The session's agent-device daemon, asked to close a claim.
        if path == "/rpc" {
            return json!({ "result": { "ok": true } });
        }
        let id = &body["variables"]["id"];
        let data = match body["operationName"].as_str().unwrap_or_default() {
            "T3CreateEasSimulatorSession" => {
                let app = body["variables"]["input"]["appId"].as_str();
                let mut created = locked(&self.created);
                created.push(app.unwrap_or_default().to_owned());
                let id = format!("session-{}", created.len());
                json!({ "deviceRunSession": { "createDeviceRunSession": { "id": id } } })
            }
            "T3EasSimulatorSession" => json!({ "deviceRunSessions": { "byId": {
                "id": id, "status": "IN_PROGRESS",
                "remoteConfig": {
                    "__typename": "AgentDeviceRunSessionRemoteConfig",
                    "agentDeviceRemoteSessionUrl": origin,
                    "agentDeviceRemoteSessionToken": "agent-token",
                    "webPreviewToken": "preview-token",
                    "previewApiUrl": origin,
                },
            } } }),
            "T3StopEasSimulatorSession" => {
                let id = id.as_str().unwrap_or_default().to_owned();
                locked(&self.stopped).push(id);
                json!({ "deviceRunSession": {
                    "ensureDeviceRunSessionStopped": { "status": "STOPPED" },
                } })
            }
            _ => json!({ "app": { "byId": { "deviceRunSessionsPaginated": { "edges": [
                { "node": { "id": "left", "status": "NEW", "name": "left-behind" } },
            ] } } } }),
        };
        json!({ "data": data })
    }
}

/// Stands in for the cleanup of a deleted thread, which asks for the claims.
#[derive(Default)]
struct Cleanup(Mutex<Option<Want<dyn ThreadDeviceClaims>>>);

impl Feature for Cleanup {
    fn name(&self) -> &'static str {
        "cleanup"
    }

    fn register(&self, app: &mut Registry) {
        *locked(&self.0) = Some(app.wants::<dyn ThreadDeviceClaims>());
    }
}

struct Server {
    dir: tempfile::TempDir,
    app: App,
    expo: Arc<Expo>,
    settings: Arc<Settings>,
    stop: CancellationToken,
    fake: tokio::task::JoinHandle<()>,
    claims: Want<dyn ThreadDeviceClaims>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.cancel();
        self.fake.abort();
    }
}

fn host() -> Value {
    json!([{ "kind": "eas", "id": "expo", "label": "Expo", "accessToken": "expo-token" }])
}

impl Server {
    /// A server with one Expo host, over a state folder that holds `record`.
    async fn start(record: Option<Value>) -> anyhow::Result<Self> {
        let expo = Arc::new(Expo::default());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let (state, origin) = (expo.clone(), url.clone());
        let fake = Router::new().fallback(move |uri: Uri, body: String| {
            let body = serde_json::from_str(&body).unwrap_or_default();
            let down = uri.path() == "/rpc" && state.daemon_down.load(Ordering::Relaxed);
            let status = match down {
                true => StatusCode::SERVICE_UNAVAILABLE,
                false => StatusCode::OK,
            };
            let answer = state.answer(uri.path(), &body, &origin).to_string();
            async move { (status, answer) }
        });
        let fake = tokio::spawn(async move {
            let _ = axum::serve(listener, fake).await;
        });

        let dir = tempfile::tempdir()?;
        let base = dir.path().canonicalize()?;
        fs::create_dir_all(base.join("userdata/device/eas"))?;
        fs::create_dir_all(base.join("checkout"))?;
        let app_json = json!({ "expo": { "extra": { "eas": { "projectId": APP_ID } } } });
        fs::write(base.join("checkout/app.json"), app_json.to_string())?;
        if let Some(record) = record {
            fs::write(
                base.join("userdata/device/eas/expo.json"),
                record.to_string(),
            )?;
        }

        let settings = Settings::new(&json!({
            "enableDeviceSupport": true, "easDeviceHosts": host(),
        }));
        let around = Around {
            options: talia_app::ServerOptions {
                host: None,
                port: 0,
                state_dir: base.join("userdata"),
                cwd: base.clone(),
                base_dir: base.clone(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            settings: settings.clone(),
        };
        let devices = DeviceFeature {
            environment: vec![
                ("HOME".into(), base.join("home").into()),
                ("PATH".into(), base.join("bin").into()),
            ],
            os: Os::Linux,
            ports: Arc::new(|| Ok(1)),
            working_directory: base.clone(),
            expo_url: format!("{url}/graphql"),
        };
        let threads = thread(&base.join("checkout"))?;
        let cleanup = Cleanup::default();
        let app = assemble(&[&around, &threads, &devices, &cleanup])
            .map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
        let stop = CancellationToken::new();
        for (_, _, hook) in &app.start {
            hook(stop.clone())
                .await
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        }
        let claims = locked(&cleanup.0).take();
        let claims = claims.context("the cleanup asks for no devices")?;
        Ok(Self {
            claims,
            dir,
            app,
            expo,
            settings,
            stop,
            fake,
        })
    }

    fn record(&self) -> PathBuf {
        self.dir.path().join("userdata/device/eas/expo.json")
    }

    async fn state(&self) -> anyhow::Result<Value> {
        call(&self.app, "device.list", json!({})).await
    }

    async fn open(&self) -> anyhow::Result<Value> {
        let input = json!({
            "threadId": "thread-1", "hostId": "expo",
            "deviceId": "eas-ios", "platform": "ios"
        });
        call(&self.app, "device.open", input).await
    }

    async fn change(&self, patch: Value) -> anyhow::Result<()> {
        talia_kernel::SettingsWriter::update(&*self.settings, patch)
            .await
            .map(drop)
            .map_err(|error| anyhow::anyhow!("{error:?}"))
    }

    /// Requests and files are waited for, so in real time.
    async fn until_stopped(&self, session: &str) -> anyhow::Result<()> {
        for _ in 0..1000 {
            if locked(&self.expo.stopped).iter().any(|one| one == session) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
            tokio::task::yield_now().await;
        }
        anyhow::bail!("{session} was never stopped")
    }

    async fn stop_server(&self) -> anyhow::Result<()> {
        for (_, hook) in &self.app.stop {
            hook().await.map_err(|error| anyhow::anyhow!("{error:?}"))?;
        }
        self.stop.cancel();
        Ok(())
    }
}

fn listed(state: &Value) -> Vec<&str> {
    let devices = state["devices"].as_array().into_iter().flatten();
    devices.filter_map(|device| device["id"].as_str()).collect()
}

#[tokio::test]
async fn an_expo_simulator_is_listed_opened_and_shut_down() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let state = server.state().await?;
    let host = state["easHosts"].as_array().and_then(|hosts| hosts.first());
    assert_eq!(host.context("not listed")?["id"], "expo");
    assert_eq!(state["hostStatuses"]["expo"]["status"], "ready");
    assert_eq!(listed(&state), ["eas-ios", "eas-android"]);
    // Looking costs nothing.
    assert!(locked(&server.expo.created).is_empty());

    let session = server.open().await?;
    assert_eq!(session["deviceId"], "session-1");
    // The thread's project names the app the session runs under.
    assert_eq!(*locked(&server.expo.created), [APP_ID]);
    let state = server.state().await?;
    assert_eq!(listed(&state), ["eas-ios", "eas-android", "session-1"]);

    let input = json!({ "hostId": "expo", "deviceId": "session-1", "platform": "ios" });
    call(&server.app, "device.shutdown", input).await?;
    assert_eq!(*locked(&server.expo.stopped), ["session-1"]);
    let state = server.state().await?;
    assert_eq!(listed(&state), ["eas-ios", "eas-android"]);
    Ok(())
}

/// The threads that hold a device.
fn claimed(state: &Value) -> Vec<&str> {
    let sessions = state["sessions"].as_array().into_iter().flatten();
    sessions
        .filter_map(|session| session["threadId"].as_str())
        .collect()
}

#[tokio::test]
async fn a_cleanup_releases_the_claim_and_leaves_the_session_running() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    server.state().await?;
    server.open().await?;
    let claims = server.claims.get().context("no claims are provided")?;
    let thread: ThreadId = serde_json::from_value(json!("thread-1"))?;

    server.expo.daemon_down.store(true, Ordering::Relaxed);
    assert!(claims.release(&thread).await.is_err());
    assert_eq!(claimed(&server.state().await?), ["thread-1"]);

    server.expo.daemon_down.store(false, Ordering::Relaxed);
    let released = claims.release(&thread).await;
    released.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert!(claimed(&server.state().await?).is_empty());
    // As upstream, releasing a claim ends nothing at Expo.
    assert!(locked(&server.expo.stopped).is_empty());
    server.stop_server().await
}

#[tokio::test]
async fn a_host_that_leaves_the_settings_stops_its_sessions() -> anyhow::Result<()> {
    for patch in [
        json!({ "easDeviceHosts": [] }),
        json!({ "enableDeviceSupport": false }),
    ] {
        let server = Server::start(None).await?;
        server.open().await?;
        server.change(patch).await?;
        server.until_stopped("session-1").await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_server_that_stops_stops_its_sessions() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    server.open().await?;
    server.stop_server().await?;
    assert_eq!(*locked(&server.expo.stopped), ["session-1"]);
    assert_eq!(fs::read_to_string(server.record())?.trim(), "[]");
    Ok(())
}

fn left_behind() -> Value {
    json!([{ "name": "left-behind", "appId": APP_ID, "recordedAt": 0 }])
}

#[tokio::test]
async fn a_new_server_stops_what_the_last_one_left_running() -> anyhow::Result<()> {
    let server = Server::start(Some(left_behind())).await?;
    server.state().await?;
    server.until_stopped("left").await?;
    Ok(())
}

/// Upstream's hosts are made with the server, so a stop of one reaches what a
/// dead server left even if nobody ever opened the panel.
#[tokio::test]
async fn leftovers_nobody_looked_at_are_stopped_with_their_host() -> anyhow::Result<()> {
    let server = Server::start(Some(left_behind())).await?;
    server.stop_server().await?;
    assert_eq!(*locked(&server.expo.stopped), ["left"]);

    let server = Server::start(Some(left_behind())).await?;
    // Let the server make its hosts.
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(5));
        tokio::task::yield_now().await;
    }
    server.change(json!({ "easDeviceHosts": [] })).await?;
    server.until_stopped("left").await?;
    Ok(())
}
