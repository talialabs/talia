//! A Simlock host of the settings, through the panel's calls: listed, a device
//! leased, and every lease returned when the host is switched off.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;
use axum::Router;
use axum::http::Uri;
use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcRequest, assemble};
use talia_devices::{DeviceFeature, Os};
use talia_kernel::{Cause, ThreadShells};
use talia_model::{ThreadId, ThreadShell};
use tokio_util::sync::CancellationToken;

use crate::fakes::{Around, Settings};

/// agent-device, which `node` runs: it notes its command and records a lease.
const NODE: &str = r#"
shift
echo "$1" >> "$D/cli.log"
command=$1
while [ $# -gt 0 ]; do
  case $1 in --session) session=$2 ;; --config) config=$2 ;; esac
  shift
done
if [ "$command" = close ]; then
  /bin/sleep 0.5
  echo closed >> "$D/cli.log"
fi
if [ "$command" = open ]; then
  /bin/pwd -P >> "$D/cwd.log"
  records="${config%/*}/remote-connections"
  /bin/mkdir -p "$records"
  printf '{"leaseId":"lease-1"}' > "$records/$session.json"
fi
echo '{}'
"#;

/// agent-device as installed, at the version talia pins.
fn install_agent(base: &Path) -> anyhow::Result<()> {
    let version = "0.22.0";
    let install = base.join("tools/agent-device").join(version);
    let bin = install.join("node_modules/agent-device/bin");
    fs::create_dir_all(&bin)?;
    fs::write(bin.join("agent-device.mjs"), "")?;
    fs::write(install.join(".install-complete"), version)?;
    Ok(())
}

pub(crate) async fn call(app: &App, method: &str, input: Value) -> anyhow::Result<Value> {
    let answer = app.rpc.call(RpcRequest::local(method, input)).await;
    answer.map_err(|error| anyhow::anyhow!("{method}: {error:?}"))
}

/// The rest of the server: one thread, which works in `folder`.
pub(crate) struct Threads(ThreadShell);

#[async_trait]
impl ThreadShells for Threads {
    async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        let found = ids.iter().filter(|id| **id == self.0.id);
        Ok(found.map(|_| self.0.clone()).collect())
    }
}

impl Feature for Threads {
    fn name(&self) -> &'static str {
        "threads"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ThreadShells>(Arc::new(Self(self.0.clone())));
    }
}

pub(crate) fn thread(folder: &Path) -> anyhow::Result<Threads> {
    let recorded: Value = serde_json::from_str(include_str!("../expected/tools.json"))?;
    let mut shell = recorded["shell"].clone();
    shell["id"] = json!("thread-1");
    shell["worktreePath"] = json!(folder.to_string_lossy());
    Ok(Threads(serde_json::from_value(shell)?))
}

/// A gateway with one Android model, and a server with it as its pool.
struct Pool {
    dir: tempfile::TempDir,
    app: App,
    settings: Arc<Settings>,
    stop: CancellationToken,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop.cancel();
        self.server.abort();
    }
}

impl Pool {
    fn base(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap_or_default()
    }

    fn said(&self, line: &str) -> bool {
        let log = fs::read_to_string(self.base().join("cli.log")).unwrap_or_default();
        log.lines().any(|one| one == line)
    }

    async fn start() -> anyhow::Result<Self> {
        let gateway = Router::new().fallback(|uri: Uri| async move {
            let answer = match uri.path() {
                "/v1/catalog" => json!({ "platforms": [
                    { "platform": "android", "modelRuntimes": { "Pixel 9": ["36"] } }
                ] }),
                _ => json!({}),
            };
            answer.to_string()
        });
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, gateway).await;
        });

        let dir = tempfile::tempdir()?;
        let base = dir.path().canonicalize()?;
        fs::create_dir_all(base.join("bin"))?;
        fs::create_dir_all(base.join("userdata"))?;
        fs::create_dir_all(base.join("checkout"))?;
        let node = base.join("bin/node");
        fs::write(
            &node,
            format!("#!/bin/sh\nD='{}'\n{NODE}", base.to_string_lossy()),
        )?;
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755))?;
        install_agent(&base)?;

        let settings = Settings::new(&json!({
            "enableDeviceSupport": true,
            "simlockDeviceHostsEnabled": true,
            "simlockDeviceHosts": [{
                "kind": "simlock", "id": "pool", "label": "Pool",
                "gatewayUrl": url, "agentToken": "agent-token",
            }],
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
            expo_url: String::new(),
        };
        let threads = thread(&base.join("checkout"))?;
        let app = assemble(&[&around, &threads, &devices])
            .map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
        let stop = CancellationToken::new();
        for (_, _, hook) in &app.start {
            hook(stop.clone())
                .await
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        }
        Ok(Self {
            dir,
            app,
            settings,
            stop,
            server,
        })
    }

    async fn open(&self) -> anyhow::Result<Value> {
        let input = json!({
            "threadId": "thread-1", "hostId": "pool",
            "deviceId": "simlock:android:Pixel 9", "platform": "android"
        });
        call(&self.app, "device.open", input).await
    }

    async fn switch_off(&self) -> anyhow::Result<()> {
        let off = json!({ "simlockDeviceHostsEnabled": false });
        talia_kernel::SettingsWriter::update(&*self.settings, off)
            .await
            .map(drop)
            .map_err(|error| anyhow::anyhow!("{error:?}"))
    }

    /// Waits for programs of the machine, so in real time.
    async fn until(&self, line: &str) -> anyhow::Result<()> {
        for _ in 0..1000 {
            if self.said(line) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
            tokio::task::yield_now().await;
        }
        anyhow::bail!("agent-device never said {line}")
    }
}

#[tokio::test]
async fn a_pool_is_listed_leased_from_and_returned_to() -> anyhow::Result<()> {
    let pool = Pool::start().await?;
    let state = call(&pool.app, "device.list", json!({})).await?;
    let listed = |state: &Value| {
        let hosts = state["simlockHosts"].as_array().into_iter().flatten();
        hosts.into_iter().find(|host| host["id"] == "pool").cloned()
    };
    assert_eq!(listed(&state).context("not listed")?["kind"], "simlock");
    assert_eq!(state["hostStatuses"]["pool"]["status"], "ready");
    assert_eq!(state["devices"][0]["id"], "simlock:android:Pixel 9");

    let session = pool.open().await?;
    assert_eq!(session["deviceId"], "lease-1");
    // The thread's checkout is where the lease is opened from, which is where
    // an agent may install from.
    let cwd = fs::read_to_string(pool.base().join("cwd.log"))?;
    assert_eq!(cwd.trim(), pool.base().join("checkout").to_string_lossy());

    pool.switch_off().await?;
    pool.until("closed").await?;
    let state = call(&pool.app, "device.list", json!({})).await?;
    assert_eq!(listed(&state), None);
    Ok(())
}

/// The server's stop ends the task that applies settings; a lease of a host that
/// was just removed is returned all the same.
#[tokio::test]
async fn a_server_that_stops_waits_for_a_removed_hosts_leases() -> anyhow::Result<()> {
    let pool = Pool::start().await?;
    pool.open().await?;
    pool.switch_off().await?;
    pool.until("close").await?;
    for (_, hook) in &pool.app.stop {
        hook().await.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    }
    pool.stop.cancel();
    assert!(
        pool.said("closed"),
        "the server left while a lease was held"
    );
    Ok(())
}
