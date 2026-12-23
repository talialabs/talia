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
use talia_prims::{Clock, ManualClock, SeededRandom, SystemClock, Uuids};

use super::host::{SimlockContext, SimlockHost};
use crate::agent_target::config_path;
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
    if [ -e "$D/open-slow" ]; then
      trap '/bin/sleep 0.3; echo open-gone >> "$D/cli.log"; exit 1' TERM
      echo open-waiting >> "$D/cli.log"
      /bin/sleep 60 & wait
    fi
    echo x >> "$D/leases"
    records="${config%/*}/remote-connections"
    /bin/mkdir -p "$records"
    printf '{"leaseId":"lease-%s"}' "$(/usr/bin/wc -l < "$D/leases" | /usr/bin/tr -d ' ')" > "$records/$session.json" ;;
  screenshot) printf '\001\002\003' > "$file" ;;
  close)
    if [ -e "$D/close-fails" ]; then exit 1; fi
    if [ -e "$D/close-slow" ]; then /bin/sleep 0.5; echo close-done >> "$D/cli.log"; fi ;;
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
        let config = self.config(leases, minutes);
        let saved = config.clone();
        let clock = Arc::new(SystemClock::new());
        self.host_with(config, saved, &[], clock, renew_every)
    }

    fn config(&self, leases: u64, minutes: u64) -> Value {
        json!({
            "kind": "simlock", "id": "pool", "label": "Device pool",
            "gatewayUrl": format!("{}/", self.url), "agentToken": "agent-token",
            "maxLeases": leases, "maxLeaseMinutes": minutes,
        })
    }

    /// A host of `config`, while the settings have `saved`, on a machine that
    /// has `variables` besides.
    fn host_with(
        &self,
        config: Value,
        saved: Value,
        variables: &[(&str, &str)],
        clock: Arc<dyn Clock>,
        renew_every: Duration,
    ) -> anyhow::Result<SimlockHost> {
        let settings: ServerSettings =
            serde_json::from_value(json!({ "simlockDeviceHosts": [saved] }))?;
        let settings = Arc::new(settings);
        let random = Arc::new(SeededRandom::from_text("simlock"));
        let mut vars = BTreeMap::from([
            ("HOME".into(), self.base().join("home").into()),
            ("PATH".into(), self.base().join("bin").into()),
        ]);
        // The user's own, which must not reach T3's agent-device.
        for name in [
            "DAEMON_BASE_URL",
            "DAEMON_AUTH_TOKEN",
            "CONFIG",
            "STATE_DIR",
            "SESSION",
        ] {
            vars.insert(format!("AGENT_DEVICE_{name}").into(), "theirs".into());
        }
        for (name, value) in variables {
            vars.insert((*name).into(), (*value).into());
        }
        let context = SimlockContext {
            env: HostEnv {
                os: Os::Linux,
                vars,
                cwd: self.base(),
            },
            state_dir: self.base().join("userdata"),
            base_dir: self.base(),
            http: Http::default(),
            uuids: Arc::new(Uuids::new(random, clock.clone())),
            settings: Arc::new({
                let settings = settings.clone();
                move || settings.clone()
            }),
            secrets: None,
            renew_every,
            clock,
        };
        let gateway = self.gateway.clone();
        let ended = Arc::new(move || {
            gateway.ended.fetch_add(1, Ordering::SeqCst);
        });
        let config = serde_json::from_value(config)?;
        Ok(SimlockHost::new(context, config, ended))
    }

    fn requests(&self) -> usize {
        locked(&self.gateway.requests).len()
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
    let token_file = fs::metadata(dir.join("agent-device.json"))?;
    assert_eq!(token_file.permissions().mode() & 0o777, 0o600);
    // What the launchers write for this lease's daemon goes with it too.
    let agents = config_path(&rig.base().join("userdata"), "pool", Some(&lease));
    fs::create_dir_all(agents.parent().unwrap_or(&agents))?;
    fs::write(&agents, "agent-token")?;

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
    assert!(!agents.exists());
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
    let config = rig.config(2, 5);
    let clock = ManualClock::default();
    let host = rig.host_with(config.clone(), config, &[], Arc::new(clock.clone()), SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    ready
        .devices
        .boot(&catalog[0], &OpenContext::default())
        .await?;
    rig.until(|_| clock.sleepers() == 1).await?;
    clock.advance(Duration::from_secs(299)).await;
    rig.until(|_| clock.sleepers() == 1).await?;
    assert!(!rig.commands().iter().any(|one| one == "close"));
    assert_eq!(rig.gateway.ended.load(Ordering::SeqCst), 0);
    clock.advance(Duration::from_secs(1)).await;
    rig.until(|rig| rig.gateway.ended.load(Ordering::SeqCst) == 1)
        .await?;
    assert_eq!(rig.commands().last().map(String::as_str), Some("close"));
    assert_eq!(listed(&ready).await?.len(), 2);
    Ok(())
}

async fn availability(host: &SimlockHost) -> (bool, String) {
    let found = host.platform_availability(Platform::Ios).await;
    (found.available, found.reason.unwrap_or_default())
}

const NO_TOKEN: &str = "Add an agent token for Device pool in Settings.";

#[tokio::test]
async fn the_machines_token_goes_only_to_its_own_gateway() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let mut config = rig.config(2, 60);
    config["agentToken"] = json!("");
    let own = format!("{}/v1/agent-device", rig.url);
    for (base, expected) in [
        (own.as_str(), (true, String::new())),
        (
            "https://elsewhere.example:4700/v1/agent-device",
            (false, NO_TOKEN.to_owned()),
        ),
    ] {
        let machine = [
            ("AGENT_DEVICE_DAEMON_BASE_URL", base),
            ("AGENT_DEVICE_DAEMON_AUTH_TOKEN", "agent-token"),
        ];
        let clock = Arc::new(SystemClock::new());
        let host = rig.host_with(config.clone(), config.clone(), &machine, clock, SELDOM)?;
        let before = rig.requests();
        assert_eq!(availability(&host).await, expected, "{base}");
        assert_eq!(rig.requests() > before, expected.0, "{base}");
    }
    Ok(())
}

#[tokio::test]
async fn a_token_saved_for_a_gateway_that_replaced_its_own_is_not_sent() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let config = rig.config(2, 60);
    let mut saved = config.clone();
    saved["gatewayUrl"] = json!("https://elsewhere.example:4700");
    let clock = Arc::new(SystemClock::new());
    let host = rig.host_with(config, saved, &[], clock, SELDOM)?;
    assert_eq!(availability(&host).await, (false, NO_TOKEN.to_owned()));
    assert_eq!(rig.requests(), 0);
    Ok(())
}

#[tokio::test]
async fn a_secret_that_cannot_be_read_is_not_replaced_by_the_machines_token() -> anyhow::Result<()>
{
    let rig = Rig::new().await?;
    let mut config = rig.config(2, 60);
    config["agentToken"] = json!({ "provider": "homelab", "reference": "simlock#token" });
    let own = format!("{}/v1/agent-device", rig.url);
    let machine = [
        ("AGENT_DEVICE_DAEMON_BASE_URL", own.as_str()),
        ("AGENT_DEVICE_DAEMON_AUTH_TOKEN", "agent-token"),
    ];
    let clock = Arc::new(SystemClock::new());
    let host = rig.host_with(config.clone(), config, &machine, clock, SELDOM)?;
    let (available, reason) = availability(&host).await;
    assert!(!available);
    assert!(reason.contains("secret provider \"homelab\""), "{reason}");
    assert_eq!(rig.requests(), 0);
    Ok(())
}

/// The command in progress is waited for, or a slow `open` could still take a
/// lease after `close` had run.
#[tokio::test]
async fn an_open_that_is_given_up_is_over_before_its_session_closes() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    fs::write(rig.base().join("open-slow"), "")?;
    let host = rig.host(1, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    let opening = tokio::spawn({
        let devices = ready.devices.clone();
        let device = catalog[0].clone();
        async move { devices.boot(&device, &OpenContext::default()).await }
    });
    // Not before the script listens for the signal.
    rig.until(|rig| rig.commands().iter().any(|one| one == "open-waiting"))
        .await?;
    host.interrupt();
    host.stop().await;
    assert!(opening.await?.is_err());
    rig.until(|rig| rig.commands().iter().any(|one| one == "open-gone"))
        .await?;
    let commands = rig.commands();
    let at = |what: &str| commands.iter().position(|one| one == what);
    assert!(at("open-gone") < at("close"), "{commands:?}");
    Ok(())
}

#[tokio::test]
async fn a_stop_that_overtakes_an_open_gets_the_lease_back() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(1, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    let context = OpenContext::default();
    // The open has its place but has run nothing when the stop comes.
    let (opened, ()) = tokio::join!(
        biased;
        ready.devices.boot(&catalog[0], &context),
        host.stop(),
    );
    assert!(opened.is_err());
    assert_eq!(rig.commands().last().map(String::as_str), Some("close"));
    assert_eq!(listed(&ready).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_shutdown_nobody_waits_for_still_returns_the_lease() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(1, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    let lease = ready
        .devices
        .boot(&catalog[0], &OpenContext::default())
        .await?;
    fs::write(rig.base().join("close-slow"), "")?;
    let shutting = ready.devices.shutdown(&lease, Platform::Android);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), shutting)
            .await
            .is_err()
    );
    rig.until(|rig| rig.commands().iter().any(|one| one == "close-done"))
        .await?;
    for _ in 0..1000 {
        if listed(&ready).await?.len() == 2 {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(5));
        tokio::task::yield_now().await;
    }
    anyhow::bail!("the lease is still held")
}

#[tokio::test]
async fn a_lease_whose_session_cannot_close_is_released_at_the_gateway() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host(1, 60, SELDOM)?;
    let ready = ready(&host).await?;
    let catalog = listed(&ready).await?;
    let lease = ready
        .devices
        .boot(&catalog[0], &OpenContext::default())
        .await?;
    fs::write(rig.base().join("close-fails"), "")?;
    ready.devices.shutdown(&lease, Platform::Android).await?;
    assert_eq!(rig.asked("DELETE /v1/leases/lease-1"), 1);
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
