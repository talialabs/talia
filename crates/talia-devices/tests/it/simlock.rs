//! A Simlock host of the settings, through the panel's calls: listed, a device
//! leased, and every lease returned when the host is switched off.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use axum::http::Uri;
use serde_json::{Value, json};
use talia_app::{App, RpcRequest, assemble};
use talia_devices::{DeviceFeature, Os};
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
if [ "$command" = open ]; then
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

async fn call(app: &App, method: &str, input: Value) -> anyhow::Result<Value> {
    let answer = app.rpc.call(RpcRequest::local(method, input)).await;
    answer.map_err(|error| anyhow::anyhow!("{method}: {error:?}"))
}

#[tokio::test]
async fn a_pool_is_listed_leased_from_and_returned_to() -> anyhow::Result<()> {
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
    let app = assemble(&[&around, &devices]).map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
    let stop = CancellationToken::new();
    for (_, _, hook) in &app.start {
        hook(stop.clone())
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    }

    let state = call(&app, "device.list", json!({})).await?;
    let pool = |state: &Value| {
        let hosts = state["simlockHosts"].as_array().into_iter().flatten();
        hosts.into_iter().find(|host| host["id"] == "pool").cloned()
    };
    assert_eq!(pool(&state).context("not listed")?["kind"], "simlock");
    assert_eq!(state["hostStatuses"]["pool"]["status"], "ready");
    let device = "simlock:android:Pixel 9";
    assert_eq!(state["devices"][0]["id"], device);

    let input = json!({
        "threadId": "thread-1", "hostId": "pool", "deviceId": device, "platform": "android"
    });
    let session = call(&app, "device.open", input).await?;
    assert_eq!(session["deviceId"], "lease-1");

    talia_kernel::SettingsWriter::update(
        &*settings,
        json!({ "simlockDeviceHostsEnabled": false }),
    )
    .await
    .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let log = base.join("cli.log");
    let closed = || fs::read_to_string(&log).is_ok_and(|log| log.ends_with("close\n"));
    for _ in 0..1000 {
        if closed() {
            break;
        }
        // Waits for programs of the machine, so in real time.
        std::thread::sleep(Duration::from_millis(5));
        tokio::task::yield_now().await;
    }
    assert!(closed(), "the lease was not returned");
    let state = call(&app, "device.list", json!({})).await?;
    assert_eq!(pool(&state), None);
    stop.cancel();
    server.abort();
    Ok(())
}
