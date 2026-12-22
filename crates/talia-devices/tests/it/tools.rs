//! What installs, starts and stops: upstream's `LocalDeviceHost.test.ts`
//! (its startup cases) on a `node`, an `npm` and an emulator that are shell
//! scripts, and what the access review asked for.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::{Value, json};
use talia_app::{RpcRequest, ServerOptions, assemble};
use talia_devices::{
    DeviceFeature, DeviceHost, HostEnv, HostError, Http, LocalConfig, LocalHost, OnPhase, Os, Phase,
};
use tokio::time::timeout;

use crate::fakes::{Around, Settings, lock};

const PATIENCE: Duration = Duration::from_secs(20);
const HUB: &str = "expo-device-hub";
const HUB_VERSION: &str = "0.26.1";
const AGENT: &str = "agent-device";
const AGENT_VERSION: &str = "0.22.0";

/// `$D` is the rig's folder. What is in it decides what the programs do.
const NODE: &str = r#"
case "$1" in
  -e) case "$2" in *'pruneTools('*) printf '%s\n' "$2" | /usr/bin/tail -n 1 >> "$D/log";; esac; exit 0;;
  *cli.mjs)
    echo '  Local: http://localhost/?token=hub-token'
    echo hub >> "$D/log"
    [ -e "$D/slow-hub" ] || exec /bin/sleep 600
    /bin/sleep 600 &
    echo $! > "$D/child"
    trap ': > "$D/terminating"; while [ ! -e "$D/release" ]; do /bin/sleep 0.02; done; : > "$D/left"; exit 0' TERM
    : > "$D/trapped"
    wait;;
  *agent-device.mjs)
    case "$2" in
      devices)
        echo 'daemon devices' >> "$D/log"
        [ -e "$D/daemon.next" ] && /bin/cp "$D/daemon.next" "$AGENT_DEVICE_STATE_DIR/daemon.json"
        [ -e "$D/daemon.stdout" ] && /bin/cat "$D/daemon.stdout"
        [ -e "$D/daemon.stderr" ] && /bin/cat "$D/daemon.stderr" >&2
        [ -e "$D/daemon.code" ] && exit "$(/bin/cat "$D/daemon.code")"
        exit 0;;
      daemon) echo "daemon $3 $4 $5" >> "$D/log"; exit 0;;
    esac;;
esac
exit 1
"#;

const NPM: &str = r#"
echo "npm $1 $4 $5 $6 in $(/bin/pwd -P)" >> "$D/log"
if [ -e "$D/npm-hangs" ]; then
  echo $$ > "$D/npm.pid"
  exec /bin/sleep 60
fi
if [ -e "$D/npm-fails" ]; then
  echo 'registry rejected https://private:credential@example.test/package' >&2
  exit 1
fi
/bin/mkdir -p "$3/node_modules/${6%@*}/dist/server" "$3/node_modules/${6%@*}/bin"
: > "$3/node_modules/${6%@*}/dist/server/cli.mjs"
: > "$3/node_modules/${6%@*}/bin/agent-device.mjs"
"#;

const EMULATOR: &str = r#"
echo "emulator $*" >> "$D/log"
"#;

fn script(rig: &Path, name: &Path, text: &str) -> anyhow::Result<()> {
    fs::create_dir_all(name.parent().unwrap_or(rig))?;
    let path = rig.to_string_lossy().replace('\'', r"'\''");
    fs::write(name, format!("#!/bin/sh\nD='{path}'{text}"))?;
    fs::set_permissions(name, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

struct Rig {
    dir: tempfile::TempDir,
    /// The hub's and the daemon's port.
    port: u16,
    healthy: Arc<AtomicBool>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.abort();
        // The child a slow hub leaves running is left running on purpose.
        if let Some(pid) = self.child() {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

impl Rig {
    async fn new() -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().canonicalize()?;
        script(&base, &base.join("bin/node"), NODE)?;
        script(&base, &base.join("bin/npm"), NPM)?;
        for folder in ["home", "userdata", "started-in"] {
            fs::create_dir_all(base.join(folder))?;
        }
        let healthy = Arc::new(AtomicBool::new(true));
        let health = healthy.clone();
        let app = Router::new()
            .route("/readyz", get(|| async { "ok" }))
            .route(
                "/health",
                get(move || async move {
                    if health.load(Ordering::SeqCst) {
                        StatusCode::OK
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            dir,
            port,
            healthy,
            server,
        })
    }

    fn base(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap_or_default()
    }

    fn set(&self, name: &str, text: &str) -> anyhow::Result<()> {
        Ok(fs::write(self.base().join(name), text)?)
    }

    fn has(&self, name: &str) -> bool {
        self.base().join(name).exists()
    }

    async fn until(&self, what: impl Fn(&Self) -> bool) -> anyhow::Result<()> {
        timeout(PATIENCE, async {
            while !what(self) {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        Ok(())
    }

    fn child(&self) -> Option<Pid> {
        let text = fs::read_to_string(self.base().join("child")).ok()?;
        Pid::from_raw(text.trim().parse().ok().filter(|pid| *pid > 0)?)
    }

    /// The programs run since the last look, in the order they noted it.
    fn take_log(&self) -> Vec<String> {
        let log = self.base().join("log");
        let text = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(log);
        text.lines().map(str::to_owned).collect()
    }

    fn env(&self) -> HostEnv {
        let path = format!("{}:/usr/bin:/bin", self.base().join("bin").display());
        HostEnv {
            os: Os::Linux,
            vars: [
                ("HOME".into(), self.base().join("home").into()),
                ("PATH".into(), path.into()),
            ]
            .into(),
            cwd: self.base().join("started-in"),
        }
    }

    fn host(&self) -> LocalHost {
        let port = self.port;
        LocalHost::new(
            LocalConfig {
                env: self.env(),
                base_dir: self.base(),
                state_dir: self.base().join("userdata"),
                ports: Arc::new(move || Ok(port)),
            },
            Http::default(),
        )
    }

    fn agent_state(&self) -> PathBuf {
        self.base().join("userdata/device/agent-device")
    }

    fn entry(&self, tool: &str, version: &str) -> PathBuf {
        let install = self.base().join("tools").join(tool).join(version);
        let entry = if tool == HUB {
            "dist/server/cli.mjs"
        } else {
            "bin/agent-device.mjs"
        };
        install.join("node_modules").join(tool).join(entry)
    }

    fn installed(&self, tool: &str, version: &str) -> anyhow::Result<()> {
        let entry = self.entry(tool, version);
        fs::create_dir_all(entry.parent().unwrap_or(&entry))?;
        fs::write(entry, "")?;
        let install = self.base().join("tools").join(tool).join(version);
        fs::write(install.join(".install-complete"), version)?;
        Ok(())
    }

    fn folders(&self, tool: &str) -> Vec<String> {
        let folder = self.base().join("tools").join(tool);
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut names: Vec<String> = entries
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The record of a running daemon.
    fn daemon(&self, token: &str, more: Value) -> String {
        let mut record = json!({ "httpPort": self.port, "token": token });
        for (key, value) in more.as_object().into_iter().flatten() {
            record[key] = value.clone();
        }
        record.to_string()
    }

    fn record_daemon(&self, record: &str) -> anyhow::Result<()> {
        fs::create_dir_all(self.agent_state())?;
        Ok(fs::write(self.agent_state().join("daemon.json"), record)?)
    }

    fn pruned(&self, tool: &str, version: &str) -> String {
        format!(
            "pruneTools({}, {}, false).catch(error => {{ console.error(error.message); \
             process.exitCode = 1; }});",
            json!(self.base().join("tools").to_string_lossy()),
            json!([[tool, version]])
        )
    }
}

fn quiet() -> OnPhase {
    Arc::new(|_, _| {})
}

async fn agent_token(host: &LocalHost) -> anyhow::Result<String> {
    let ready = timeout(PATIENCE, host.ensure_agent_ready(quiet()))
        .await?
        .map_err(|error| anyhow::anyhow!(error.message()))?;
    Ok(ready.agent.map(|agent| agent.token).unwrap_or_default())
}

#[tokio::test]
async fn a_first_use_installs_the_pinned_tool_and_prunes() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let host = rig.host();
    let phases = Arc::new(std::sync::Mutex::new(Vec::new()));
    let told = phases.clone();
    let on_phase: OnPhase = Arc::new(move |phase, text| lock(&told).push((phase, text)));
    timeout(PATIENCE, host.ensure_ready(on_phase))
        .await?
        .map_err(|error| anyhow::anyhow!(error.message()))?;

    assert_eq!(
        rig.take_log(),
        [
            format!(
                "npm install --no-fund --no-audit {HUB}@{HUB_VERSION} in {}",
                rig.base().join("started-in").display()
            ),
            "hub".to_owned(),
            rig.pruned(HUB, HUB_VERSION),
        ]
    );
    assert_eq!(rig.folders(HUB), [HUB_VERSION]);
    let sentinel = rig.base().join("tools").join(HUB).join(HUB_VERSION);
    assert_eq!(
        fs::read_to_string(sentinel.join(".install-complete"))?,
        format!("{HUB_VERSION}\n")
    );
    assert_eq!(
        *lock(&phases),
        [
            (
                Phase::Installing,
                Some(format!("Installing device hub {HUB_VERSION}…"))
            ),
            (Phase::Starting, None),
        ]
    );
    host.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_failed_install_leaves_nothing_and_says_nothing_private() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.set("npm-fails", "")?;
    let host = rig.host();
    let Err(error) = timeout(PATIENCE, host.ensure_ready(quiet())).await? else {
        anyhow::bail!("the install did not fail");
    };
    assert_eq!(
        error.detail(),
        "Device host local failed while installing device support."
    );
    assert_eq!(rig.folders(HUB), Vec::<String>::new());
    // Only npm ran: no hub was started and nothing pruned.
    assert_eq!(rig.take_log().len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_daemon_that_no_longer_answers_is_started_again() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.installed(HUB, HUB_VERSION)?;
    rig.installed(AGENT, AGENT_VERSION)?;
    rig.set("daemon.next", &rig.daemon("token-1", json!({})))?;
    let host = rig.host();
    assert_eq!(agent_token(&host).await?, "token-1");
    let log = rig.take_log();
    assert!(log.contains(&rig.pruned(AGENT, AGENT_VERSION)), "{log:?}");
    assert_eq!(agent_token(&host).await?, "token-1");
    assert_eq!(rig.take_log(), Vec::<String>::new());

    rig.healthy.store(false, Ordering::SeqCst);
    rig.set("daemon.next", &rig.daemon("token-2", json!({})))?;
    assert_eq!(agent_token(&host).await?, "token-2");
    assert_eq!(rig.take_log(), ["daemon devices"]);
    host.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_daemon_of_another_version_is_handed_to_the_pinned_client() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.installed(HUB, HUB_VERSION)?;
    rig.installed(AGENT, AGENT_VERSION)?;
    rig.record_daemon(&rig.daemon("previous-token", json!({ "version": "0.21.36" })))?;
    let next = rig.daemon("next-token", json!({ "version": AGENT_VERSION }));
    rig.set("daemon.next", &next)?;
    let host = rig.host();
    assert_eq!(agent_token(&host).await?, "next-token");
    let started = rig.take_log();
    let devices = started.iter().filter(|line| *line == "daemon devices");
    assert_eq!(devices.count(), 1, "{started:?}");
    host.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_daemon_that_does_not_start_says_why_without_its_output() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.installed(HUB, HUB_VERSION)?;
    rig.installed(AGENT, AGENT_VERSION)?;
    rig.set("daemon.code", "2")?;
    rig.set("daemon.stdout", "invalid JSON")?;
    rig.set("daemon.stderr", "private credentials")?;
    let host = rig.host();
    let Err(error) = timeout(PATIENCE, host.ensure_agent_ready(quiet())).await? else {
        anyhow::bail!("the daemon started");
    };
    let message = error.message();
    assert!(message.contains("exit code 2"), "{message}");
    assert!(
        message.contains(&*rig.agent_state().to_string_lossy()),
        "{message}"
    );
    assert!(!message.contains("private credentials"), "{message}");

    let unproven = json!({ "error": { "details": { "reason": "daemon_registration_unproven" } } });
    rig.set("daemon.stdout", &unproven.to_string())?;
    let Err(error) = timeout(PATIENCE, host.ensure_agent_ready(quiet())).await? else {
        anyhow::bail!("the daemon started");
    };
    assert!(
        matches!(
            &error,
            HostError::AgentStart {
                exit_code: Some(2),
                ..
            }
        ),
        "{error:?}"
    );
    assert!(
        error
            .message()
            .contains("Daemon registration ownership could not be verified."),
        "{}",
        error.message()
    );
    host.stop().await;
    Ok(())
}

#[tokio::test]
async fn an_earlier_servers_daemon_is_stopped_once_with_the_pinned_client() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.installed(AGENT, AGENT_VERSION)?;
    let own = json!({ "pid": std::process::id(), "version": "0.0.1" });
    rig.record_daemon(&rig.daemon("previous-token", own))?;
    let host = rig.host();
    timeout(PATIENCE, host.stop()).await?;
    timeout(PATIENCE, host.stop()).await?;
    assert_eq!(
        rig.take_log(),
        [format!(
            "daemon stop --state-dir {}",
            rig.agent_state().display()
        )]
    );
    Ok(())
}

#[tokio::test]
async fn a_hub_is_left_to_leave_and_what_it_started_runs_on() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.set("slow-hub", "")?;
    rig.installed(HUB, HUB_VERSION)?;
    rig.installed(AGENT, AGENT_VERSION)?;
    rig.set("daemon.next", &rig.daemon("token", json!({})))?;
    let host = Arc::new(rig.host());
    agent_token(&host).await?;
    rig.until(|rig| rig.has("trapped")).await?;
    rig.take_log();

    let stopping = tokio::spawn({
        let host = host.clone();
        async move { host.stop().await }
    });
    // The daemon is stopped while the hub is still on its way out.
    let daemon_stop = format!("daemon stop --state-dir {}", rig.agent_state().display());
    rig.until(|rig| rig.has("terminating") && rig.has("log"))
        .await?;
    // Longer than a hub used to be given.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5)).await;
    tokio::time::resume();
    assert!(!stopping.is_finished());
    rig.set("release", "")?;
    timeout(PATIENCE, stopping).await??;

    assert!(rig.has("left"), "the hub was not let finish");
    assert_eq!(rig.take_log(), [daemon_stop]);
    assert!(!rig.agent_state().join("hub.json").exists());
    let child = rig.child().ok_or_else(|| anyhow::anyhow!("no child"))?;
    assert!(
        test_kill_process(child).is_ok(),
        "the hub's child was stopped"
    );
    Ok(())
}

#[tokio::test]
async fn an_updated_emulator_is_asked_of_its_cameras_once() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    rig.installed(HUB, HUB_VERSION)?;
    let emulator = rig.base().join("home/Android/Sdk/emulator/emulator");
    script(&rig.base(), &emulator, EMULATOR)?;
    let host = rig.host();
    let asked = ["emulator -help-camera-front", "emulator -help-camera-back"];
    let ready = async || {
        timeout(PATIENCE, host.ensure_ready(quiet()))
            .await?
            .map_err(|error| anyhow::anyhow!(error.message()))?;
        let mut log = rig.take_log();
        log.retain(|line| line.starts_with("emulator"));
        anyhow::Ok(log)
    };
    assert_eq!(ready().await?, asked);
    script(&rig.base(), &emulator, &format!("{EMULATOR}# updated\n"))?;
    assert_eq!(ready().await?, asked);
    assert_eq!(ready().await?, Vec::<String>::new());
    host.stop().await;
    Ok(())
}

/// The feature on the rig, as the server has it.
fn server(rig: &Rig, settings: &Value) -> anyhow::Result<talia_app::App> {
    let base = rig.base();
    let around = Around {
        options: ServerOptions {
            host: None,
            port: 0,
            state_dir: base.join("userdata"),
            cwd: base.clone(),
            base_dir: base.clone(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
        settings: Settings::new(settings),
    };
    let env = rig.env();
    let port = rig.port;
    let devices = DeviceFeature {
        environment: env.vars.into_iter().collect(),
        os: Os::Linux,
        ports: Arc::new(move || Ok(port)),
        working_directory: env.cwd,
        expo_url: String::new(),
    };
    assemble(&[&around, &devices]).map_err(|problems| anyhow::anyhow!("{problems:?}"))
}

async fn stop(app: &talia_app::App) -> anyhow::Result<()> {
    for hook in &app.stop {
        timeout(PATIENCE, (hook.1)())
            .await?
            .map_err(|error| anyhow::anyhow!("{error}"))?;
    }
    Ok(())
}

#[tokio::test]
async fn a_server_that_was_never_asked_stops_a_daemon_left_behind() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    let app = server(&rig, &json!({}))?;
    stop(&app).await?;
    assert_eq!(rig.take_log(), Vec::<String>::new());

    rig.installed(AGENT, AGENT_VERSION)?;
    let own = json!({ "pid": std::process::id(), "version": AGENT_VERSION });
    rig.record_daemon(&rig.daemon("previous-token", own))?;
    let app = server(&rig, &json!({}))?;
    stop(&app).await?;
    assert_eq!(
        rig.take_log(),
        [format!(
            "daemon stop --state-dir {}",
            rig.agent_state().display()
        )]
    );
    Ok(())
}

#[tokio::test]
async fn the_tools_run_where_the_server_was_started() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    // Without an SDK nothing is made ready, so nothing is installed.
    for name in [
        "home/Android/Sdk/platform-tools/adb",
        "home/Android/Sdk/emulator/emulator",
    ] {
        script(&rig.base(), &rig.base().join(name), EMULATOR)?;
    }
    let app = server(&rig, &json!({ "enableDeviceSupport": true }))?;
    let request = RpcRequest::local("device.list", json!({}));
    // The fake hub lists nothing, which is no matter here.
    let _ = timeout(PATIENCE, app.rpc.call(request)).await?;
    let started_in = rig.base().join("started-in");
    let log = rig.take_log();
    let installs: Vec<&String> = log.iter().filter(|line| line.starts_with("npm ")).collect();
    let there = format!(" in {}", started_in.display());
    assert!(
        !installs.is_empty() && installs.iter().all(|line| line.ends_with(&there)),
        "{log:?}"
    );
    stop(&app).await
}

/// The server's stop does not end an agent's call, and the call holds the lock
/// the stop takes: the install is given up.
#[tokio::test]
async fn a_server_stop_ends_an_install_in_progress() -> anyhow::Result<()> {
    let rig = Rig::new().await?;
    for name in [
        "home/Android/Sdk/platform-tools/adb",
        "home/Android/Sdk/emulator/emulator",
    ] {
        script(&rig.base(), &rig.base().join(name), EMULATOR)?;
    }
    rig.set("npm-hangs", "")?;
    let app = Arc::new(server(&rig, &json!({ "enableDeviceSupport": true }))?);
    let listing = tokio::spawn({
        let app = app.clone();
        async move {
            let request = RpcRequest::local("device.list", json!({}));
            app.rpc.call(request).await
        }
    });
    let npm = || {
        let text = fs::read_to_string(rig.base().join("npm.pid")).ok()?;
        Pid::from_raw(text.trim().parse().ok()?)
    };
    rig.until(|_| npm().is_some()).await?;
    let npm = npm().ok_or_else(|| anyhow::anyhow!("no npm"))?;
    stop(&app).await?;
    // Gone by the time the stop returns, with what it had unpacked.
    assert!(test_kill_process(npm).is_err(), "npm is still running");
    let left = rig.folders(HUB);
    assert!(left.is_empty(), "{left:?}");
    timeout(PATIENCE, listing)
        .await??
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok(())
}
