//! This machine as a device host (`LocalDeviceHost.ts`): what its toolchain can
//! do, the device hub on a loopback port, and the agent-device daemon. The hub
//! runs at the origin root; the server strips its own prefix.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::agent_target::DaemonRelease;
use crate::env::{HostEnv, Os, Ran, RunOptions};
use crate::host::{
    AgentEndpoint, AgentReady, AgentRelease, AgentStartReason, DeviceHost, Helpers, HostError,
    HostRun, HubEndpoint, OnPhase, Phase, Ready,
};
use crate::http::Http;
use crate::hub::{HostFacts, HubOperations};
use crate::model::{
    Availability, HostKind, HostSummary, LOCAL_HOST_ID, LOCAL_HOST_LABEL, Platform,
};
use crate::process::{self, Helper};
use crate::toolchain::{self, Tool};
use crate::{directory, maintenance};

const HUB_READY_TIMEOUT: Duration = Duration::from_secs(30);
const HUB_READY_INTERVAL: Duration = Duration::from_millis(100);
const HUB_PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const DAEMON_READY_TIMEOUT: Duration = Duration::from_secs(30);
const DAEMON_POLL: Duration = Duration::from_millis(100);
const HUB_RESTART_STABLE_UPTIME: Duration = Duration::from_secs(60);
const HUB_RESTART_MAX_DELAY_MS: u64 = 30_000;

const EMULATOR_EXTRA_ARGS: &str = "EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS";

static HUB_TOKEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\btoken=([A-Za-z0-9_.~-]+)").ok());

/// The port the hub is told to listen on.
pub type PortSource = Arc<dyn Fn() -> io::Result<u16> + Send + Sync>;

/// A free loopback port, taken as upstream's `reserveLoopbackPort` does.
pub fn reserve_loopback_port() -> io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdk {
    pub root: Option<PathBuf>,
    pub adb: bool,
    pub emulator: bool,
}

/// Where the Android SDK is: a complete one, then one with adb (enough for
/// connected phones), then an emulator alone.
pub fn android_sdk(env: &HostEnv) -> Sdk {
    let home = env.home();
    let explicit: Vec<PathBuf> = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(|name| env.var(name))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .collect();
    let inspect = |root: &Path| Sdk {
        adb: root.join("platform-tools").join("adb").exists(),
        emulator: root.join("emulator").join("emulator").exists(),
        root: Some(root.to_path_buf()),
    };
    let mut candidates = explicit.clone();
    candidates.push(Path::new(&home).join("Library/Android/sdk"));
    candidates.push(Path::new(&home).join("Android/Sdk"));
    candidates.push(
        env.var("LOCALAPPDATA")
            .map_or_else(|| Path::new(&home).join("AppData/Local"), PathBuf::from)
            .join("Android/Sdk"),
    );
    let mut adb_only = None;
    let mut emulator_only = None;
    for root in candidates {
        let sdk = inspect(&root);
        if sdk.adb && sdk.emulator {
            return sdk;
        }
        if sdk.adb {
            adb_only.get_or_insert(sdk);
        } else if sdk.emulator {
            emulator_only.get_or_insert(sdk);
        }
    }
    if let Some(sdk) = adb_only {
        return sdk;
    }
    // `PATH` entries can be slow to look at, so only after the usual places.
    for directory in env.var("PATH").unwrap_or_default().split(':') {
        if directory.is_empty() {
            continue;
        }
        let adb = Path::new(directory).join("adb");
        if !adb.exists() {
            continue;
        }
        let resolved = std::fs::canonicalize(&adb).unwrap_or(adb);
        if let Some(root) = resolved.parent().and_then(Path::parent) {
            let sdk = inspect(root);
            if sdk.adb || sdk.emulator {
                return sdk;
            }
        }
    }
    if let Some(sdk) = emulator_only {
        return sdk;
    }
    explicit.first().map_or(
        Sdk {
            root: None,
            adb: false,
            emulator: false,
        },
        |root| inspect(root),
    )
}

/// Why this machine cannot run devices of a platform, `None` when it can.
pub fn platform_reason(env: &HostEnv, platform: Platform) -> Option<String> {
    if platform == Platform::Ios {
        if env.os != Os::Darwin {
            return Some("iOS Simulators need macOS with Xcode.".to_owned());
        }
        if env.which("xcrun").is_none() {
            return Some("Xcode command line tools were not found.".to_owned());
        }
        return None;
    }
    let sdk = android_sdk(env);
    let Some(root) = sdk.root else {
        return Some(
            "Android SDK was not found. Install it with Android Studio or set ANDROID_HOME to \
             your SDK directory."
                .to_owned(),
        );
    };
    (!sdk.adb).then(|| {
        format!(
            "Android SDK Platform-Tools are missing from {}. Install them in Android Studio's SDK \
             Manager.",
            root.display()
        )
    })
}

/// The environment with the SDK's programs first on `PATH`.
pub fn host_environment(env: &HostEnv, sdk_root: Option<&Path>) -> BTreeMap<OsString, OsString> {
    let mut vars = env.vars.clone();
    let Some(root) = sdk_root else {
        return vars;
    };
    vars.insert("ANDROID_HOME".into(), root.as_os_str().to_owned());
    let path = format!(
        "{}:{}:{}",
        root.join("platform-tools").display(),
        root.join("emulator").display(),
        env.var("PATH").unwrap_or_default()
    );
    vars.insert("PATH".into(), path.into());
    vars
}

fn emulator_binary(root: &Path) -> PathBuf {
    root.join("emulator").join("emulator")
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DaemonFile {
    http_port: u16,
    token: String,
    #[serde(default)]
    pid: Option<i64>,
    #[serde(default)]
    process_start_time: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubState {
    pid: i64,
    port: u16,
    entry_path: String,
}

struct Hub {
    process: Helper,
    node_path: String,
    origin: String,
    token: String,
    started: Instant,
    extra_args: Option<String>,
    /// The emulator the camera modes were last asked of.
    stamp: Mutex<Option<String>>,
}

#[derive(Clone)]
struct Running {
    hub: Arc<Hub>,
    agent: Option<AgentEndpoint>,
    helpers: Helpers,
}

pub struct LocalConfig {
    pub env: HostEnv,
    pub base_dir: PathBuf,
    pub state_dir: PathBuf,
    pub ports: PortSource,
}

struct Inner {
    config: LocalConfig,
    http: Http,
    start_lock: tokio::sync::Mutex<()>,
    running: Mutex<Option<Running>>,
    restart_delay_ms: Mutex<u64>,
    stopped: AtomicBool,
    /// Cancelled when the server is stopping: nothing more is installed.
    interrupted: CancellationToken,
}

pub struct LocalHost(Arc<Inner>);

impl LocalHost {
    pub fn new(config: LocalConfig, http: Http) -> Self {
        Self(Arc::new(Inner {
            config,
            http,
            start_lock: tokio::sync::Mutex::new(()),
            running: Mutex::new(None),
            restart_delay_ms: Mutex::new(0),
            stopped: AtomicBool::new(false),
            interrupted: CancellationToken::new(),
        }))
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn state_error(step: &'static str) -> HostError {
    HostError::step(LOCAL_HOST_ID, step)
}

impl Inner {
    fn running(&self) -> Option<Running> {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_running(&self, running: Option<Running>) -> Option<Running> {
        let mut slot = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut slot, running)
    }

    fn env(&self) -> &HostEnv {
        &self.config.env
    }

    fn current_host_environment(&self) -> BTreeMap<OsString, OsString> {
        let sdk = android_sdk(self.env());
        host_environment(self.env(), sdk.root.as_deref())
    }

    fn state_dir(&self) -> PathBuf {
        toolchain::agent_state_dir(&self.config.state_dir)
    }

    fn hub_state_path(&self) -> PathBuf {
        self.state_dir().join("hub.json")
    }

    fn daemon_path(&self) -> PathBuf {
        self.state_dir().join("daemon.json")
    }

    fn daemon_file(&self) -> Option<DaemonFile> {
        let text = std::fs::read_to_string(self.daemon_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn remove_daemon_file(&self) {
        let _ = std::fs::remove_file(self.daemon_path());
    }

    /// The hub environment: the server's, without colours, with camera modes an
    /// older emulator understands, and the runtime folder of the user.
    async fn hub_environment(&self) -> BTreeMap<OsString, OsString> {
        let mut env = self.current_host_environment();
        env.insert("FORCE_COLOR".into(), "0".into());
        env.insert("NO_COLOR".into(), "1".into());
        if let Some(root) = env.get(&OsString::from("ANDROID_HOME")).cloned() {
            let emulator = emulator_binary(Path::new(&root));
            let mut overrides = Vec::new();
            for facing in ["front", "back"] {
                let ran = self
                    .env()
                    .run(
                        &env,
                        &emulator.to_string_lossy(),
                        &[&format!("-help-camera-{facing}")],
                        RunOptions {
                            timeout: Some(Duration::from_secs(5)),
                            ..RunOptions::default()
                        },
                    )
                    .await;
                let help = format!("{}\n{}", ran.stdout, ran.stderr);
                if ran.code == 0 && has_word(&help, "emulated") && !has_word(&help, "imagefile") {
                    overrides.push(format!("-camera-{facing} emulated"));
                }
            }
            if !overrides.is_empty() {
                let mut all = vec![overrides.join(" ")];
                all.extend(
                    env.get(&OsString::from(EMULATOR_EXTRA_ARGS))
                        .map(|v| v.to_string_lossy().into_owned())
                        .filter(|v| !v.is_empty()),
                );
                env.insert(EMULATOR_EXTRA_ARGS.into(), all.join(" ").into());
            }
        }
        if self.env().os == Os::Linux && !env.contains_key(&OsString::from("XDG_RUNTIME_DIR")) {
            let uid = rustix::process::getuid().as_raw();
            let runtime = format!("/run/user/{uid}");
            if std::fs::metadata(&runtime).is_ok_and(|info| info.is_dir() && info.uid() == uid) {
                env.insert("XDG_RUNTIME_DIR".into(), runtime.into());
            }
        }
        env
    }

    fn emulator_stamp(&self) -> Option<String> {
        let root = android_sdk(self.env()).root?;
        let info = std::fs::metadata(emulator_binary(&root)).ok()?;
        Some(format!(
            "{}:{}",
            info.mtime() * 1000 + info.mtime_nsec() / 1_000_000,
            info.len()
        ))
    }

    fn prepare(&self, directory_path: &Path) -> Result<(), HostError> {
        directory::ensure(&self.config.state_dir, directory_path)
            .map_err(|_| state_error("preparing the device state directory"))
    }

    /// Stops a hub an earlier server left behind, if the recorded process is
    /// still that hub.
    async fn reap_stale_hub(&self) {
        let path = self.hub_state_path();
        let Some(previous) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<HubState>(&text).ok())
        else {
            return;
        };
        if process::is_alive(previous.pid) {
            let ran = self
                .env()
                .run(
                    &self.env().vars,
                    "ps",
                    &["-o", "command=", "-p", &previous.pid.to_string()],
                    RunOptions {
                        timeout: Some(Duration::from_secs(5)),
                        ..RunOptions::default()
                    },
                )
                .await;
            if ran.stdout.contains(&previous.entry_path) {
                tracing::warn!(
                    pid = previous.pid,
                    port = previous.port,
                    "stopping a device hub left behind by a previous server"
                );
                process::terminate(previous.pid);
            }
        }
        let _ = std::fs::remove_file(path);
    }

    fn record_hub(&self, pid: u32, port: u16, entry_path: &Path) {
        let state = HubState {
            pid: i64::from(pid),
            port,
            entry_path: entry_path.to_string_lossy().into_owned(),
        };
        let Ok(text) = talia_json::to_string(&state) else {
            return;
        };
        let write = || -> io::Result<()> {
            let mut file = tempfile::NamedTempFile::new_in(self.state_dir())?;
            file.write_all(text.as_bytes())?;
            file.persist(self.hub_state_path())?;
            Ok(())
        };
        if let Err(error) = write() {
            tracing::warn!(%error, "could not record the device hub");
        }
    }

    async fn wait_until_ready(&self, origin: &str, hub: &Helper) -> Result<(), HostError> {
        let url = format!("{origin}/readyz");
        let deadline = Instant::now() + HUB_READY_TIMEOUT;
        loop {
            let probe = self.http.send(Method::GET, &url, &[], None);
            if let Ok(Ok(reply)) = tokio::time::timeout(HUB_PROBE_TIMEOUT, probe).await
                && reply.ok()
            {
                return Ok(());
            }
            // A hub that ended will not answer later.
            if Instant::now() >= deadline || !hub.is_running() {
                return Err(state_error("waiting for the device hub to answer"));
            }
            tokio::time::sleep(HUB_READY_INTERVAL).await;
        }
    }

    async fn spawn_hub(
        &self,
        tool: &toolchain::ToolPaths,
        node_path: &str,
        env: BTreeMap<OsString, OsString>,
    ) -> Result<Hub, HostError> {
        self.reap_stale_hub().await;
        let stamp = self.emulator_stamp();
        self.prepare(&self.state_dir())?;
        // The hub records its token here, with the rest of the server's state.
        let hub_state = self.config.state_dir.join("device").join("hub");
        self.prepare(&hub_state)?;
        let port = (self.config.ports)()
            .map_err(|_| state_error("reserving a port for the device hub"))?;
        let origin = format!("http://127.0.0.1:{port}");
        let mut args = vec![
            tool.entry_path.to_string_lossy().into_owned(),
            "--port".to_owned(),
            port.to_string(),
            "--host".to_owned(),
            "127.0.0.1".to_owned(),
            // Only the server, which reads the printed token, talks to the hub.
            "--require-token".to_owned(),
            "--hide-sidebar".to_owned(),
            "--hide-boot-device".to_owned(),
        ];
        // Only a Mac can list Apple simulators.
        if self.env().os != Os::Darwin {
            args.extend(["--platform".to_owned(), "android".to_owned()]);
        }
        let extra_args = env
            .get(&OsString::from(EMULATOR_EXTRA_ARGS))
            .map(|v| v.to_string_lossy().into_owned());
        let mut spawn_env = env;
        spawn_env.insert(
            "EXPO_DEVICE_HUB_STATE_DIR".into(),
            hub_state.into_os_string(),
        );
        let (helper, lines) =
            Helper::start(Path::new(node_path), &args, &spawn_env, &self.env().cwd)
                .map_err(|_| state_error("starting the device hub"))?;
        let started = Instant::now();
        let (token_sent, mut token) = mpsc::channel(1);
        tokio::spawn(observe(helper.pid, lines, token_sent));
        self.wait_until_ready(&origin, &helper).await?;
        let token = tokio::time::timeout(HUB_READY_TIMEOUT, token.recv())
            .await
            .ok()
            .flatten()
            .ok_or_else(|| state_error("reading the device hub's session token"))?;
        self.record_hub(helper.pid, port, &tool.entry_path);
        tracing::info!(pid = helper.pid, port, "device hub started");
        Ok(Hub {
            process: helper,
            node_path: node_path.to_owned(),
            origin,
            token,
            started,
            extra_args,
            stamp: Mutex::new(stamp),
        })
    }

    async fn summary(&self) -> HostSummary {
        let env = self.env();
        let platforms = [Platform::Ios, Platform::Android]
            .into_iter()
            .map(|platform| Availability::new(platform, platform_reason(env, platform)))
            .collect();
        let base = &self.config.base_dir;
        let running = self.running();
        let daemon = running
            .as_ref()
            .filter(|running| running.agent.is_some())
            .and_then(|_| self.daemon_file());
        let hub_alive = running
            .as_ref()
            .is_some_and(|running| running.hub.process.is_running());
        let agent_version = daemon
            .filter(|file| file.pid.is_some_and(process::is_alive))
            .and_then(|file| file.version);
        HostSummary {
            tools: toolchain::versions(
                base,
                hub_alive.then_some(toolchain::HUB_VERSION),
                agent_version.as_deref(),
            ),
            id: LOCAL_HOST_ID.to_owned(),
            kind: HostKind::Local,
            label: LOCAL_HOST_LABEL.to_owned(),
            platforms,
            tool_inspection_error: None,
            hub_installed: toolchain::is_installed(base, Tool::Hub),
            agent_device_installed: toolchain::is_installed(base, Tool::Agent),
        }
    }

    fn helper_paths(tool: &toolchain::ToolPaths) -> (PathBuf, PathBuf) {
        let dist = tool
            .install_dir
            .join("node_modules")
            .join("expo-device-hub")
            .join("vendor")
            .join("serve-sim")
            .join("dist");
        (
            dist.join("simax").join("serve-sim-ax-settings"),
            dist.join("serve-sim.js"),
        )
    }

    /// `None` when the server began to stop: dropping the install ends `npm`.
    async fn install(
        &self,
        tool: Tool,
    ) -> Option<Result<toolchain::ToolPaths, toolchain::InstallError>> {
        let installing = toolchain::ensure(self.env(), &self.config.base_dir, tool);
        self.interrupted.run_until_cancelled(installing).await
    }

    /// Starts a hub, restarting it when it exits, or keeps the one running.
    async fn ensure_hub(self: &Arc<Self>, on_phase: &OnPhase) -> Result<Running, HostError> {
        let running = self.running();
        let mut env = None;
        // A dead hub's record stays until a replacement is published: the agent
        // daemon outlives the hub, and close needs its endpoint.
        if let Some(running) = &running
            && running.hub.process.is_running()
        {
            let stamp = self.emulator_stamp();
            if stamp == *locked(&running.hub.stamp) {
                return Ok(running.clone());
            }
            let next_env = self.hub_environment().await;
            let extra = next_env
                .get(&OsString::from(EMULATOR_EXTRA_ARGS))
                .map(|v| v.to_string_lossy().into_owned());
            if extra == running.hub.extra_args {
                *locked(&running.hub.stamp) = stamp;
                return Ok(running.clone());
            }
            env = Some(next_env);
            running.hub.process.stop().await;
        }
        let node = self
            .env()
            .node()
            .ok_or(HostError::NodeUnavailable)?
            .to_string_lossy()
            .into_owned();
        if !toolchain::is_installed(&self.config.base_dir, Tool::Hub) {
            let tools = self.summary().await.tools;
            on_phase(
                Phase::Installing,
                Some(toolchain::install_message(
                    Tool::Hub.message_name(),
                    tools.as_ref().map(|tools| &tools.hub),
                )),
            );
        }
        let tool = self
            .install(Tool::Hub)
            .await
            .ok_or_else(|| state_error("installing device support"))?
            .map_err(|error| HostError::Step {
                host_id: LOCAL_HOST_ID.to_owned(),
                step: "installing device support",
                actionable: error.npm_not_found.then(|| error.message()),
            })?;
        on_phase(Phase::Starting, None);
        let env = match env {
            Some(env) => env,
            None => self.hub_environment().await,
        };
        let hub = Arc::new(self.spawn_hub(&tool, &node, env).await?);
        maintenance::prune(self.env(), &node, &self.config.base_dir, Tool::Hub).await;
        let (ax, cli) = Self::helper_paths(&tool);
        let text = |path: PathBuf| path.exists().then(|| path.to_string_lossy().into_owned());
        let next = Running {
            hub: Arc::clone(&hub),
            agent: running.and_then(|running| running.agent),
            helpers: Helpers {
                serve_sim_ax_settings: text(ax),
                serve_sim_cli: text(cli),
            },
        };
        self.set_running(Some(next.clone()));
        *self
            .restart_delay_ms
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = 0;
        tokio::spawn(Arc::clone(self).supervise(hub, tool));
        Ok(next)
    }

    /// Waits for the hub's life and starts it again with a growing delay.
    async fn supervise(self: Arc<Self>, mut hub: Arc<Hub>, tool: toolchain::ToolPaths) {
        loop {
            hub.process.wait().await;
            if self
                .running()
                .is_none_or(|running| !Arc::ptr_eq(&running.hub, &hub))
            {
                return;
            }
            let delay = {
                let mut current = self
                    .restart_delay_ms
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if hub.started.elapsed() >= HUB_RESTART_STABLE_UPTIME {
                    *current = 0;
                    0
                } else {
                    let delay = *current;
                    *current = if delay == 0 {
                        1_000
                    } else {
                        (delay * 2).min(HUB_RESTART_MAX_DELAY_MS)
                    };
                    delay
                }
            };
            tracing::warn!(
                pid = hub.process.pid,
                delay,
                "device hub exited; restarting"
            );
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let _one = self.start_lock.lock().await;
            let Some(current) = self
                .running()
                .filter(|running| Arc::ptr_eq(&running.hub, &hub))
            else {
                return;
            };
            let env = self.hub_environment().await;
            match self.spawn_hub(&tool, &hub.node_path, env).await {
                Ok(replacement) => {
                    let replacement = Arc::new(replacement);
                    self.set_running(Some(Running {
                        hub: Arc::clone(&replacement),
                        ..current
                    }));
                    hub = replacement;
                }
                Err(error) => {
                    tracing::warn!(error = error.message(), "device hub supervisor failed");
                    return;
                }
            }
        }
    }

    async fn daemon_answers(&self, port: u16) -> bool {
        let url = format!("http://127.0.0.1:{port}/health");
        let probe = self.http.send(Method::GET, &url, &[], None);
        matches!(
            tokio::time::timeout(Duration::from_secs(2), probe).await,
            Ok(Ok(reply)) if reply.status == 200
        )
    }

    async fn start_daemon(
        &self,
        entry_path: &str,
        node_path: &str,
    ) -> Result<AgentEndpoint, HostError> {
        let state_dir = self.state_dir();
        self.prepare(&state_dir)?;
        let existing = self.daemon_file();
        let mut env = self.current_host_environment();
        for (name, value) in [
            (
                "AGENT_DEVICE_STATE_DIR",
                state_dir.to_string_lossy().into_owned(),
            ),
            ("AGENT_DEVICE_DAEMON_SERVER_MODE", "http".to_owned()),
            // The server owns shutdown.
            ("AGENT_DEVICE_DAEMON_IDLE_TIMEOUT_MS", "0".to_owned()),
            ("AGENT_DEVICE_NO_UPDATE_NOTIFIER", "1".to_owned()),
            ("FORCE_COLOR", "0".to_owned()),
            ("NO_COLOR", "1".to_owned()),
        ] {
            env.insert(name.into(), value.into());
        }
        let endpoint = |file: &DaemonFile| AgentEndpoint {
            base_url: format!("http://127.0.0.1:{}", file.http_port),
            token: file.token.clone(),
            entry_path: entry_path.to_owned(),
        };
        if let Some(existing) = &existing {
            let alive = self.daemon_answers(existing.http_port).await;
            let same = existing
                .version
                .as_deref()
                .is_none_or(|version| version == toolchain::AGENT_VERSION);
            if alive && same {
                return Ok(endpoint(existing));
            }
            // A live daemon of another pin keeps its registration, so the pinned
            // CLI retires it, which it only does while the daemon has no work.
            if !alive {
                self.remove_daemon_file();
            }
        }
        // There is no `daemon start`; `devices` starts and awaits it.
        let result = self
            .env()
            .try_run(
                &env,
                node_path,
                &[entry_path, "devices", "--json"],
                RunOptions {
                    timeout: Some(DAEMON_READY_TIMEOUT),
                    ..RunOptions::default()
                },
            )
            .await;
        let started = self.daemon_file();
        if let Some(started) = &started {
            let succeeded = result.as_ref().is_ok_and(|out| out.code == Some(0));
            if succeeded || self.daemon_answers(started.http_port).await {
                return Ok(endpoint(started));
            }
        }
        let state = state_dir.to_string_lossy().into_owned();
        let agent_start = |exit_code, reason| HostError::AgentStart {
            host_id: LOCAL_HOST_ID.to_owned(),
            state_dir: state.clone(),
            exit_code,
            reason,
        };
        let timeout = || HostError::Timeout {
            host_id: LOCAL_HOST_ID.to_owned(),
            timeout_ms: u64::try_from(DAEMON_READY_TIMEOUT.as_millis()).unwrap_or(u64::MAX),
        };
        let output = match result {
            Ok(output) => output,
            Err(talia_git::RunError::Timeout(_)) => {
                let unproven = started.as_ref().is_some_and(|file| {
                    file.process_start_time
                        .as_deref()
                        .is_none_or(|time| time.trim().is_empty())
                });
                return Err(if unproven {
                    agent_start(None, AgentStartReason::RegistrationUnproven)
                } else {
                    timeout()
                });
            }
            Err(_) => return Err(state_error("starting agent tools")),
        };
        if output.code != Some(0) {
            let failure: Option<Value> = serde_json::from_str(&output.stdout).ok();
            let details = failure.as_ref().map(|value| &value["error"]["details"]);
            let reason = match details.and_then(|d| d["reason"].as_str()) {
                Some("daemon_registration_unproven") => {
                    if details.and_then(|d| d["inspection"]["reason"].as_str())
                        == Some("non-directory")
                    {
                        AgentStartReason::LockNotDirectory
                    } else {
                        AgentStartReason::RegistrationUnproven
                    }
                }
                Some("daemon_retirement_unconfirmed") => AgentStartReason::RetirementUnconfirmed,
                _ => AgentStartReason::CommandFailed,
            };
            return Err(agent_start(output.code.map(i64::from), reason));
        }
        let deadline = Instant::now() + DAEMON_READY_TIMEOUT;
        loop {
            if let Some(file) = self.daemon_file() {
                return Ok(endpoint(&file));
            }
            if Instant::now() > deadline {
                return Err(timeout());
            }
            tokio::time::sleep(DAEMON_POLL).await;
        }
    }

    /// Stops the daemon, which may be of an earlier server, with the CLI of its
    /// recorded version when that is installed.
    async fn stop_daemon(&self) {
        if !self.daemon_path().exists() {
            return;
        }
        let recorded = self.daemon_file();
        if let Some(pid) = recorded.as_ref().and_then(|file| file.pid)
            && !process::is_alive(pid)
        {
            self.remove_daemon_file();
            return;
        }
        let mut versions: Vec<&str> = recorded
            .as_ref()
            .and_then(|file| file.version.as_deref())
            .into_iter()
            .collect();
        versions.push(toolchain::AGENT_VERSION);
        let Some(entry) = toolchain::installed_agent_entry(&self.config.base_dir, &versions) else {
            return;
        };
        let mut env = self.current_host_environment();
        let Some(node) = self.env().node() else {
            return;
        };
        env.insert("AGENT_DEVICE_NO_UPDATE_NOTIFIER".into(), "1".into());
        let state = self.state_dir().to_string_lossy().into_owned();
        self.env()
            .run(
                &env,
                &node.to_string_lossy(),
                &[
                    &entry.to_string_lossy(),
                    "daemon",
                    "stop",
                    "--state-dir",
                    &state,
                ],
                RunOptions {
                    timeout: Some(Duration::from_secs(10)),
                    ..RunOptions::default()
                },
            )
            .await;
    }

    fn ready(self: &Arc<Self>, running: &Running) -> Ready {
        let hub = HubEndpoint {
            origin: running.hub.origin.clone(),
            token: Some(running.hub.token.clone()),
        };
        let devices = Arc::new(HubOperations {
            host_id: LOCAL_HOST_ID.to_owned(),
            hub: hub.clone(),
            http: self.http.clone(),
            run: Arc::clone(self) as Arc<dyn HostRun>,
            facts: Arc::clone(self) as Arc<dyn HostFacts>,
        });
        Ready {
            node_path: running.hub.node_path.clone(),
            release_agent_session: running.agent.as_ref().map(|agent| {
                Arc::new(DaemonRelease {
                    http: self.http.clone(),
                    base_url: agent.base_url.clone(),
                    token: agent.token.clone(),
                }) as Arc<dyn AgentRelease>
            }),
            hub,
            devices,
            run: Arc::clone(self) as Arc<dyn HostRun>,
            helpers: running.helpers.clone(),
            upstream: None,
        }
    }
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|part| part == word)
}

/// Reads the token the hub prints in its startup link, and keeps it out of logs.
async fn observe(
    pid: u32,
    mut lines: mpsc::UnboundedReceiver<String>,
    token: mpsc::Sender<String>,
) {
    while let Some(line) = lines.recv().await {
        let Some(pattern) = HUB_TOKEN.as_ref() else {
            return;
        };
        if let Some(found) = pattern.captures(&line) {
            let _ = token.try_send(found[1].to_owned());
        }
        let output = pattern.replace(&line, "token=<redacted>");
        tracing::debug!(pid, %output, "device hub output");
    }
}

#[async_trait]
impl HostRun for Inner {
    async fn run(&self, command: &str, args: &[&str], options: RunOptions) -> Ran {
        let sdk = android_sdk(self.env());
        let env = host_environment(self.env(), sdk.root.as_deref());
        let program = match (command, &sdk.root) {
            ("emulator", Some(root)) => emulator_binary(root).to_string_lossy().into_owned(),
            _ => command.to_owned(),
        };
        self.env().run(&env, &program, args, options).await
    }
}

#[async_trait]
impl HostFacts for Inner {
    async fn available(&self, platform: Platform) -> bool {
        platform_reason(self.env(), platform).is_none()
    }

    async fn avds_available(&self) -> bool {
        android_sdk(self.env()).emulator
    }
}

#[async_trait]
impl DeviceHost for LocalHost {
    fn id(&self) -> &str {
        LOCAL_HOST_ID
    }

    fn label(&self) -> &str {
        LOCAL_HOST_LABEL
    }

    async fn summary(&self) -> HostSummary {
        self.0.summary().await
    }

    async fn platform_availability(&self, platform: Platform) -> Availability {
        Availability::new(platform, platform_reason(self.0.env(), platform))
    }

    async fn ensure_ready(&self, on_phase: OnPhase) -> Result<Ready, HostError> {
        let _one = self.0.start_lock.lock().await;
        if self.0.interrupted.is_cancelled() {
            return Err(state_error("starting device support"));
        }
        let running = self.0.ensure_hub(&on_phase).await?;
        Ok(self.0.ready(&running))
    }

    async fn ensure_agent_ready(&self, on_phase: OnPhase) -> Result<AgentReady, HostError> {
        let _one = self.0.start_lock.lock().await;
        if self.0.interrupted.is_cancelled() {
            return Err(state_error("starting agent tools"));
        }
        let inner = &self.0;
        let mut running = inner.ensure_hub(&on_phase).await?;
        let entry = match &running.agent {
            Some(agent) => agent.entry_path.clone(),
            None => {
                if !toolchain::is_installed(&inner.config.base_dir, Tool::Agent) {
                    let tools = inner.summary().await.tools;
                    on_phase(
                        Phase::Installing,
                        Some(toolchain::install_message(
                            Tool::Agent.message_name(),
                            tools.as_ref().map(|tools| &tools.agent),
                        )),
                    );
                }
                let tool = inner
                    .install(Tool::Agent)
                    .await
                    .ok_or_else(|| state_error("installing agent tools"))?
                    .map_err(|error| HostError::Step {
                        host_id: LOCAL_HOST_ID.to_owned(),
                        step: "installing agent tools",
                        actionable: error.npm_not_found.then(|| error.message()),
                    })?;
                on_phase(Phase::Starting, None);
                tool.entry_path.to_string_lossy().into_owned()
            }
        };
        let first = running.agent.is_none();
        let agent = inner.start_daemon(&entry, &running.hub.node_path).await?;
        if first {
            maintenance::prune(
                inner.env(),
                &running.hub.node_path,
                &inner.config.base_dir,
                Tool::Agent,
            )
            .await;
        }
        running.agent = Some(agent.clone());
        inner.set_running(Some(running.clone()));
        Ok(AgentReady {
            ready: inner.ready(&running),
            agent: Some(agent),
        })
    }

    async fn current(&self) -> Option<Ready> {
        let running = self.0.running()?;
        Some(self.0.ready(&running))
    }

    fn hub_running(&self) -> bool {
        self.0
            .running()
            .is_none_or(|running| running.hub.process.is_running())
    }

    async fn stop_agent(&self) {
        let _one = self.0.start_lock.lock().await;
        self.0.stop_daemon().await;
        if let Some(mut running) = self.0.running() {
            running.agent = None;
            self.0.set_running(Some(running));
        }
    }

    async fn stop(&self) {
        let _one = self.0.start_lock.lock().await;
        if self.0.interrupted.is_cancelled() {
            // The install that was given up has its programs to end.
            toolchain::settled().await;
        }
        let running = self.0.set_running(None);
        // The first stop still reaps an inherited daemon.
        if running.is_none() && self.0.stopped.load(Ordering::Relaxed) {
            return;
        }
        tokio::join!(
            async {
                if let Some(running) = running {
                    running.hub.process.stop().await;
                    let _ = std::fs::remove_file(self.0.hub_state_path());
                }
            },
            self.0.stop_daemon(),
        );
        self.0.stopped.store(true, Ordering::Relaxed);
    }

    fn interrupt(&self) {
        self.0.interrupted.cancel();
    }
}
