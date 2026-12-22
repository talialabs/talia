//! Upstream's `SimlockDeviceHost.test.ts`, on a gateway that is a server on
//! loopback and an agent-device that is a shell script.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_prims::{SeededRandom, SystemClock, Uuids};

use super::host::{SimlockContext, SimlockHost};
use crate::env::{HostEnv, Os};
use crate::error::DeviceError;
use crate::host::{DeviceHost, HostDevice, OnPhase, OpenContext, Ready};
use crate::http::Http;
use crate::model::Platform;
use crate::toolchain::{self, Tool};

/// `$D` is the rig's folder. It notes what it is asked and does what `open` and
/// `screenshot` leave behind.
const NODE: &str = r#"
shift
echo "$*" >> "$D/cli.log"
/usr/bin/env | /bin/grep '^AGENT_DEVICE_' >> "$D/env.log"
command=$1
file=$2
while [ $# -gt 0 ]; do
  case $1 in --session) session=$2 ;; --config) config=$2 ;; esac
  shift
done
case $command in
  open)
    /bin/pwd -P >> "$D/cwd.log"
    if [ -e "$D/open-hangs" ]; then exec /bin/sleep 60; fi
    if [ -e "$D/open-fails" ]; then /bin/cat "$D/open-fails"; exit 1; fi
    echo x >> "$D/leases"
    records="${config%/*}/remote-connections"
    /bin/mkdir -p "$records"
    printf '{"leaseId":"lease-%s"}' "$(/usr/bin/wc -l < "$D/leases" | /usr/bin/tr -d ' ')" > "$records/$session.json" ;;
  screenshot) printf '\001\002\003' > "$file" ;;
esac
echo '{}'
"#;

#[derive(Default)]
struct Gateway {
    /// Method, path and the bearer token.
    requests: Mutex<Vec<(String, String)>>,
    renew_status: AtomicU16,
    status: Mutex<Value>,
    ended: AtomicUsize,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn catalog() -> Value {
    json!({ "platforms": [
        { "platform": "ios",
          "modelRuntimes": { "iPhone 17 Pro": ["27.0"], "Apple TV 4K": ["27.0"], "iPhone 12": [] },
          "modelClasses": { "iPhone 17 Pro": "phone", "Apple TV 4K": "tv", "iPhone 12": "phone" } },
        { "platform": "android",
          "modelRuntimes": { "Pixel 9": ["36"], "Pixel 8": ["36"] },
          "modelWorkers": { "Pixel 9": ["worker-a"], "Pixel 8": [] } },
    ] })
}

struct Rig {
    dir: tempfile::TempDir,
    url: String,
    gateway: Arc<Gateway>,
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
        let base = dir.path().canonicalize()?;
        let node = base.join("bin/node");
        fs::create_dir_all(base.join("bin"))?;
        fs::create_dir_all(base.join("workspace"))?;
        fs::write(
            &node,
            format!("#!/bin/sh\nD='{}'\n{NODE}", base.to_string_lossy()),
        )?;
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755))?;
        let tool = toolchain::paths(&base, Tool::Agent, Tool::Agent.version());
        fs::create_dir_all(tool.entry_path.parent().unwrap_or(&base))?;
        fs::write(&tool.entry_path, "")?;
        fs::write(&tool.sentinel_path, Tool::Agent.version())?;

        let gateway = Arc::new(Gateway::default());
        gateway.renew_status.store(200, Ordering::SeqCst);
        *locked(&gateway.status) = json!({});
        let state = gateway.clone();
        let app = Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap| {
            let path = uri.path().to_owned();
            let token = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            locked(&state.requests).push((format!("{method} {path}"), token.clone()));
            let (status, body) = if token != "Bearer agent-token" {
                (401, json!({}))
            } else if path == "/v1/catalog" {
                (200, catalog())
            } else if path == "/v1/status" {
                (200, locked(&state.status).clone())
            } else if path.ends_with("/renew") {
                (state.renew_status.load(Ordering::SeqCst), json!({}))
            } else {
                (200, json!({}))
            };
            async move {
                let status = StatusCode::from_u16(status).unwrap_or(StatusCode::IM_A_TEAPOT);
                (status, body.to_string())
            }
        });
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            dir,
            url,
            gateway,
            server,
        })
    }

    fn base(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap_or_default()
    }

    fn host(
        &self,
        leases: u64,
        minutes: u64,
        renew_every: Duration,
    ) -> anyhow::Result<SimlockHost> {
        let config = json!({
            "kind": "simlock", "id": "pool", "label": "Device pool",
            "gatewayUrl": format!("{}/", self.url), "agentToken": "agent-token",
            "maxLeases": leases, "maxLeaseMinutes": minutes,
        });
        let settings: ServerSettings =
            serde_json::from_value(json!({ "simlockDeviceHosts": [config] }))?;
        let settings = Arc::new(settings);
        let clock = Arc::new(SystemClock::new());
        let random = Arc::new(SeededRandom::from_text("simlock"));
        let env = HostEnv {
            os: Os::Linux,
            vars: BTreeMap::from([
                ("HOME".into(), self.base().join("home").into()),
                ("PATH".into(), self.base().join("bin").into()),
                // The user's own, which must not reach T3's agent-device.
                ("AGENT_DEVICE_SESSION".into(), "theirs".into()),
            ]),
            cwd: self.base(),
        };
        let context = SimlockContext {
            env,
            state_dir: self.base().join("userdata"),
            base_dir: self.base(),
            http: Http::default(),
            uuids: Arc::new(Uuids::new(random, clock)),
            settings: Arc::new({
                let settings = settings.clone();
                move || settings.clone()
            }),
            renew_every,
        };
        let gateway = self.gateway.clone();
        let ended = Arc::new(move || {
            gateway.ended.fetch_add(1, Ordering::SeqCst);
        });
        let config = serde_json::from_value(config)?;
        Ok(SimlockHost::new(context, config, ended))
    }

    /// What agent-device was asked to do, session and config aside.
    fn commands(&self) -> Vec<String> {
        let log = fs::read_to_string(self.base().join("cli.log")).unwrap_or_default();
        log.lines()
            .map(|line| {
                let words = line.split(" --session ").next();
                words.unwrap_or_default().to_owned()
            })
            .collect()
    }

    fn asked(&self, request: &str) -> usize {
        let requests = locked(&self.gateway.requests);
        requests.iter().filter(|(one, _)| one == request).count()
    }

    /// Programs and timers are waited for, so in real time.
    async fn until(&self, what: impl Fn(&Self) -> bool) -> anyhow::Result<()> {
        for _ in 0..1000 {
            if what(self) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
            tokio::task::yield_now().await;
        }
        anyhow::bail!("it did not happen")
    }
}

const SELDOM: Duration = Duration::from_secs(120);

fn quiet() -> OnPhase {
    Arc::new(|_, _| {})
}

async fn ready(host: &SimlockHost) -> anyhow::Result<Ready> {
    let ready = host.ensure_ready(quiet()).await;
    ready.map_err(|error| anyhow::anyhow!(error.message()))
}

async fn listed(ready: &Ready) -> anyhow::Result<Vec<HostDevice>> {
    Ok(ready.devices.list().await?.devices)
}

fn ids(devices: &[HostDevice]) -> Vec<(&str, &str)> {
    devices
        .iter()
        .map(|one| (one.id.as_str(), one.version.as_str()))
        .collect()
}

#[tokio::test]
async fn a_pool_device_is_leased_for_agents_and_its_screen_served() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(2, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    // Only models a worker can make now, and only phones and tablets.
    assert_eq!(
        ids(&catalog),
        [
            ("simlock:ios:iPhone 17 Pro", "iOS 27.0"),
            ("simlock:android:Pixel 9", "Android 36")
        ]
    );
    assert!(
        host.summary()
            .await
            .platforms
            .iter()
            .all(|one| one.available)
    );

    let workspace = rig.base().join("workspace");
    let context = OpenContext {
        workspace_root: Some(workspace.to_string_lossy().into_owned()),
    };
    let lease = ready.devices.boot(&catalog[1], &context).await?;
    assert_eq!(lease, "lease-1");
    let gateway = format!("{}/v1/agent-device", rig.url);
    assert_eq!(
        rig.commands(),
        [
            format!("connect proxy --daemon-base-url {gateway}"),
            "open --platform android --device Pixel 9".to_owned(),
        ]
    );
    let cwd = fs::read_to_string(rig.base().join("cwd.log"))?;
    assert_eq!(cwd.trim(), workspace.to_string_lossy());
    let told = fs::read_to_string(rig.base().join("env.log"))?;
    assert!(
        told.lines()
            .all(|line| line == "AGENT_DEVICE_NO_UPDATE_NOTIFIER=1"),
        "{told}"
    );
    // Booting a lease again is the lease.
    let devices = listed(&ready).await?;
    let held = devices.last().ok_or_else(|| anyhow::anyhow!("none"))?;
    assert_eq!((held.id.as_str(), held.booted), ("lease-1", true));
    assert_eq!(ready.devices.boot(held, &context).await?, "lease-1");

    let binding = ready.devices.agent_endpoint(&lease).await;
    let binding = binding.ok_or_else(|| anyhow::anyhow!("no binding"))??;
    assert_eq!(binding.base_url, gateway);
    assert_eq!(binding.token, "agent-token");
    assert!(
        binding
            .session
            .is_some_and(|session| session.starts_with("t3-"))
    );
    let dir = PathBuf::from(binding.state_dir.unwrap_or_default());
    // The token's folders are the user's alone.
    for folder in dir.ancestors().take(4) {
        let mode = fs::metadata(folder)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", folder.display());
    }

    let router = ready
        .upstream
        .clone()
        .ok_or_else(|| anyhow::anyhow!("none"))?;
    let bearer = vec![("authorization".to_owned(), "Bearer agent-token".to_owned())];
    let stream = router
        .upstream("/vendor/serve-sim/helper/lease-1/stream.avcc", &[])
        .await
        .ok_or_else(|| anyhow::anyhow!("no stream"))?;
    assert_eq!(stream.url, format!("{}/v1/leases/lease-1/stream", rig.url));
    assert_eq!(stream.headers, bearer);
    let device = [("device".to_owned(), "lease-1".to_owned())];
    let input = router
        .upstream("/vendor/serve-sim/helper/ws", &device)
        .await
        .ok_or_else(|| anyhow::anyhow!("no input"))?;
    assert_eq!(input.url, format!("{}/v1/leases/lease-1/input", rig.url));
    let other = [("device".to_owned(), "lease-2".to_owned())];
    for (path, query) in [
        ("/vendor/serve-sim/helper/lease-1/config", &[][..]),
        ("/vendor/serve-sim/helper/ws", &other[..]),
        ("/vendor/serve-sim/helper/a/b/stream.avcc", &[][..]),
    ] {
        assert_eq!(router.upstream(path, query).await, None, "{path}");
    }

    let shot = ready.devices.screenshot(held).await?;
    assert_eq!(shot, [1, 2, 3]);

    ready.devices.shutdown(&lease, Platform::Android).await?;
    assert_eq!(rig.commands().last().map(String::as_str), Some("close"));
    assert!(!dir.exists());
    assert_eq!(listed(&ready).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn leases_are_capped_and_a_stop_returns_them() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(1, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    let context = OpenContext::default();
    ready.devices.boot(&catalog[0], &context).await?;
    let Err(DeviceError::HostUnavailable { reason, .. }) =
        ready.devices.boot(&catalog[1], &context).await
    else {
        anyhow::bail!("a second lease was opened");
    };
    assert_eq!(
        reason,
        "Device pool is limited to 1 device at once. Close one in the Device panel first."
    );
    host.stop().await;
    assert_eq!(rig.commands().last().map(String::as_str), Some("close"));
    assert_eq!(listed(&ready).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_failed_open_closes_its_session() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let failure = json!({ "error": {
        "message": "No device.", "hint": "Try later.", "logPath": "/tmp/log",
        "details": { "line": "busy" },
    } });
    fs::write(rig.base().join("open-fails"), failure.to_string())?;
    let host = rig.host(1, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    let context = OpenContext::default();
    for _ in 0..2 {
        let Err(DeviceError::Boot { diagnostics, .. }) =
            ready.devices.boot(&catalog[0], &context).await
        else {
            anyhow::bail!("it opened");
        };
        assert_eq!(
            diagnostics.as_deref(),
            Some("No device. Try later. The daemon answered: busy Log: /tmp/log")
        );
        assert_eq!(rig.commands().last().map(String::as_str), Some("close"));
    }
    let left = fs::read_dir(rig.base().join("userdata/device/simlock/pool"))?;
    assert_eq!(left.count(), 0);
    Ok(())
}

#[tokio::test]
async fn a_lease_is_renewed_until_simlock_ends_it() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(2, 60, Duration::from_millis(20))?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    ready
        .devices
        .boot(&catalog[0], &OpenContext::default())
        .await?;
    let renew = "POST /v1/leases/lease-1/renew";
    rig.until(|rig| rig.asked(renew) >= 2).await?;
    assert_eq!(listed(&ready).await?.len(), 3);
    rig.gateway.renew_status.store(404, Ordering::SeqCst);
    rig.until(|rig| rig.gateway.ended.load(Ordering::SeqCst) == 1)
        .await?;
    assert_eq!(listed(&ready).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_lease_at_its_maximum_age_is_returned() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(2, 0, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    ready
        .devices
        .boot(&catalog[0], &OpenContext::default())
        .await?;
    rig.until(|rig| rig.gateway.ended.load(Ordering::SeqCst) == 1)
        .await?;
    assert_eq!(rig.commands().last().map(String::as_str), Some("close"));
    assert_eq!(listed(&ready).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn enrolled_phones_on_usable_workers_are_offered() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let phone = |model: &str, state: &str, worker: &str| {
        json!({
            "spec": { "platform": "ios", "model": model, "osVersion": "26.0" },
            "state": state, "physical": true, "class": "phone", "workerId": worker,
        })
    };
    *locked(&rig.gateway.status) = json!({
        "devices": [
            phone("iPhone 15", "ready", "up"),
            phone("iPhone 14", "absent", "up"),
            phone("iPhone 13", "ready", "down"),
        ],
        "workers": [
            { "id": "up", "connection": "connected", "drained": false },
            { "id": "down", "connection": "connected", "drained": true },
        ],
    });
    let host = rig.host(2, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let devices = listed(&ready).await?;
    let held = devices.last().ok_or_else(|| anyhow::anyhow!("none"))?;
    assert_eq!(
        (held.id.as_str(), held.physical),
        ("simlock:ios@26.0:iPhone 15", true)
    );
    assert_eq!(devices.len(), 3);
    ready.devices.boot(held, &OpenContext::default()).await?;
    assert_eq!(
        rig.commands().last().map(String::as_str),
        Some("open --platform ios --device iPhone 15 --physical --os 26.0")
    );
    Ok(())
}

/// The server leaves once its hosts have stopped, so an open that is given up
/// closes its session before that.
#[tokio::test]
async fn a_stop_that_is_for_good_waits_for_an_open_to_close_its_session() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    fs::write(rig.base().join("open-hangs"), "")?;
    let host = rig.host(1, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    let opening = tokio::spawn({
        let devices = ready.devices.clone();
        let device = catalog[0].clone();
        async move { devices.boot(&device, &OpenContext::default()).await }
    });
    rig.until(|rig| rig.commands().iter().any(|one| one.starts_with("open ")))
        .await?;
    host.interrupt();
    host.stop().await;
    assert_eq!(rig.commands().last().map(String::as_str), Some("close"));
    assert!(opening.await?.is_err());
    Ok(())
}
