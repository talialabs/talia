//! A Simlock gateway as a host of devices (`SimlockDeviceHost.ts`): it leases
//! devices of a shared pool. agent-device, here, opens and closes each lease;
//! the gateway relays its screen and input to the panel.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use serde_json::{Value, json};
use talia_contracts::{ServerSettings, SimlockDeviceHostConfig};
use talia_kernel::SecretReader;
use talia_prims::{Clock, UuidSource};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::accounts::{GatewayFailure, gateway_request, token_for};
use crate::agent_target::{config_path, write_config};
use crate::env::{HostEnv, Ran, RunOptions};
use crate::error::{BootReason, DeviceError, OperationReason, defect};
use crate::host::{
    AgentBinding, AgentReady, DeviceHost, DeviceOperations, Helpers, HostDevice, HostError,
    HostRun, HubEndpoint, HubRouter, HubUpstream, Listing, OnPhase, OpenContext, Phase, Ready,
};
use crate::http::Http;
use crate::model::{Availability, HostKind, HostSummary, Platform};
use crate::toolchain::{self, Tool};

use super::catalog;

const CATALOG_TTL: Duration = Duration::from_secs(60);
/// The gateway queues a lease request for up to five minutes when every device
/// is busy.
const OPEN_TIMEOUT: Duration = Duration::from_secs(7 * 60);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// Renewal keeps a watched but idle device.
pub(crate) const RENEW_INTERVAL: Duration = Duration::from_secs(2 * 60);
const INPUT_PATH: &str = "/vendor/serve-sim/helper/ws";
const PLATFORMS: [(Platform, &str); 2] = [(Platform::Ios, "iOS"), (Platform::Android, "Android")];

/// Told that a lease ended without a close, so that what lists it looks again.
pub(crate) type OnLeaseEnded = Arc<dyn Fn() + Send + Sync>;

/// What a host takes from the server.
#[derive(Clone)]
pub(crate) struct SimlockContext {
    pub(crate) env: HostEnv,
    pub(crate) state_dir: PathBuf,
    /// Where agent-device is installed.
    pub(crate) base_dir: PathBuf,
    pub(crate) http: Http,
    pub(crate) uuids: Arc<dyn UuidSource>,
    pub(crate) clock: Arc<dyn Clock>,
    /// The settings as they are now.
    pub(crate) settings: Arc<dyn Fn() -> Arc<ServerSettings> + Send + Sync>,
    /// For a token the settings keep in a secret provider.
    pub(crate) secrets: Option<Arc<dyn SecretReader>>,
    pub(crate) renew_every: Duration,
}

struct Lease {
    lease_id: String,
    platform: Platform,
    physical: bool,
    name: String,
    version: String,
    session: String,
    dir: PathBuf,
    config: PathBuf,
    install_directory: String,
    /// What the lease was opened with: ending it must not depend on reading
    /// the secret again.
    token: String,
    renewing: CancellationToken,
}

impl Lease {
    fn url(&self, gateway: &str, what: &str) -> String {
        let id = catalog::encode(&self.lease_id);
        format!("{gateway}/v1/leases/{id}{what}")
    }
}

#[derive(Clone)]
struct Cli {
    node: String,
    entry: PathBuf,
}

#[derive(Default)]
struct State {
    leases: Vec<Arc<Lease>>,
    /// Opens in progress, which count against the limit.
    starting: u64,
    /// Bumped by every stop, so that an open that finishes after one returns
    /// its lease instead of keeping it.
    stops: u64,
    /// With when it was read, on the server's clock.
    catalog: Option<(Duration, Vec<HostDevice>)>,
    /// The last answer from the gateway; empty until it gives one.
    platforms: Vec<Availability>,
    cli: Option<Cli>,
    ready: Option<Ready>,
}

struct Inner {
    context: SimlockContext,
    config: SimlockDeviceHostConfig,
    id: String,
    label: String,
    gateway: String,
    on_lease_ended: OnLeaseEnded,
    /// Cancelled when the host is going away for good.
    gone: CancellationToken,
    readying: tokio::sync::Mutex<()>,
    /// Told when an open ends.
    settled: Notify,
    state: Mutex<State>,
}

pub(crate) struct SimlockHost(Arc<Inner>);

/// The ready host's operations.
struct Ops(Arc<Inner>);

/// A place among the leases, held while a device is being opened.
struct Slot {
    inner: Arc<Inner>,
    /// How many stops there had been when it was taken.
    stops: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.inner.state();
        state.starting = state.starting.saturating_sub(1);
        drop(state);
        self.inner.settled.notify_waiters();
    }
}

impl SimlockHost {
    pub(crate) fn new(
        context: SimlockContext,
        config: SimlockDeviceHostConfig,
        on_lease_ended: OnLeaseEnded,
    ) -> Self {
        let url = config.gateway_url.to_string();
        Self(Arc::new(Inner {
            id: config.id.to_string(),
            label: config.label.to_string(),
            gateway: url.strip_suffix('/').unwrap_or(&url).to_owned(),
            context,
            config,
            on_lease_ended,
            gone: CancellationToken::new(),
            readying: tokio::sync::Mutex::new(()),
            settled: Notify::new(),
            state: Mutex::new(State::default()),
        }))
    }
}

/// `truncate` of upstream's shared strings.
fn truncate(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{}...", kept.trim_end())
}

/// agent-device's own account of why it failed.
fn cli_failure(stdout: &str) -> Option<String> {
    let value: Value = serde_json::from_str(stdout).ok()?;
    let error = &value["error"];
    let mut parts = vec![error["message"].as_str()?.to_owned()];
    parts.extend(error["hint"].as_str().map(str::to_owned));
    if let Some(line) = error["details"]["line"].as_str()
        && !line.is_empty()
    {
        parts.push(format!("The daemon answered: {}", truncate(line, 300)));
    }
    if let Some(log) = error["logPath"].as_str()
        && !log.is_empty()
    {
        parts.push(format!("Log: {log}"));
    }
    Some(parts.join(" "))
}

fn operation_error(operation: &str, cause: Value) -> DeviceError {
    DeviceError::Operation {
        operation: operation.to_owned(),
        reason: OperationReason::RequestFailed,
        exit_code: None,
        cause,
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unavailable(&self, reason: impl Into<String>) -> DeviceError {
        DeviceError::labelled(&self.id, &self.label, reason)
    }

    fn lease(&self, id: &str) -> Option<Arc<Lease>> {
        let state = self.state();
        state.leases.iter().find(|one| one.lease_id == id).cloned()
    }

    fn hex6(&self) -> String {
        self.context.uuids.v4().chars().take(6).collect()
    }

    fn agent_device_url(&self) -> String {
        format!("{}/v1/agent-device", self.gateway)
    }

    /// The token for this host's gateway as settings have it now. A saved one
    /// that belongs to a gateway which replaced this host's is not sent here.
    /// Read on each use, so that a rotated secret applies to the same host.
    async fn token(&self) -> Result<String, DeviceError> {
        let settings = (self.context.settings)();
        let saved = serde_json::to_value(&settings.simlock_device_hosts)
            .ok()
            .and_then(|hosts| {
                let mut hosts = hosts.as_array()?.iter();
                hosts.find(|host| host["id"] == self.id.as_str()).cloned()
            });
        let url = self.config.gateway_url.to_string();
        let (env, secrets) = (&self.context.env, self.context.secrets.as_deref());
        match token_for(env, secrets, &url, saved.as_ref()).await {
            Err(reason) => Err(self.unavailable(reason)),
            Ok(Some((token, _))) => Ok(token),
            Ok(None) => Err(self.unavailable(format!(
                "Add an agent token for {} in Settings.",
                self.label
            ))),
        }
    }

    /// Runs agent-device against a lease's session; what it says is the reason
    /// it failed.
    async fn agent_device(
        &self,
        session: &str,
        config: &Path,
        args: &[&str],
        cwd: Option<&str>,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let cli = self.state().cli.clone();
        let cli = cli.ok_or_else(|| format!("{} is not ready.", self.label))?;
        let mut env = self.context.env.clone();
        if let Some(cwd) = cwd {
            env.cwd = PathBuf::from(cwd);
        }
        // The user's own agent-device settings would point it elsewhere.
        for name in [
            "DAEMON_BASE_URL",
            "DAEMON_AUTH_TOKEN",
            "CONFIG",
            "STATE_DIR",
            "SESSION",
        ] {
            env.vars
                .remove(&OsString::from(format!("AGENT_DEVICE_{name}")));
        }
        let mut vars: BTreeMap<OsString, OsString> = env.vars.clone();
        for (name, value) in [
            ("ELECTRON_RUN_AS_NODE", "1"),
            ("AGENT_DEVICE_NO_UPDATE_NOTIFIER", "1"),
            ("NO_COLOR", "1"),
            ("FORCE_COLOR", "0"),
        ] {
            vars.insert(name.into(), value.into());
        }
        let entry = cli.entry.to_string_lossy().into_owned();
        let config = config.to_string_lossy().into_owned();
        let mut argv = vec![entry.as_str()];
        argv.extend_from_slice(args);
        argv.extend(["--session", session, "--config", &config, "--json"]);
        let options = RunOptions {
            timeout: Some(timeout),
            cancel,
            ..RunOptions::default()
        };
        let output = env
            .try_run(&vars, &cli.node, &argv, options)
            .await
            .map_err(|_| "agent-device could not run.".to_owned())?;
        match output.code {
            Some(0) => Ok(output.stdout),
            code => Err(cli_failure(&output.stdout).unwrap_or_else(|| {
                let code = code.map_or_else(|| "none".to_owned(), |code| code.to_string());
                let command = args.first().copied().unwrap_or_default();
                format!("agent-device {command} failed (exit code {code}).")
            })),
        }
    }

    async fn request(
        &self,
        token: &str,
        method: Method,
        url: &str,
    ) -> Result<Value, GatewayFailure> {
        let body = (method == Method::POST).then(|| json!({}));
        gateway_request(&self.context.http, method, url, token, body).await
    }

    async fn phones(&self, token: &str) -> Option<Vec<HostDevice>> {
        let url = format!("{}/v1/status", self.gateway);
        let status = self.request(token, Method::GET, &url).await.ok();
        let phones = status.as_ref().and_then(catalog::phones);
        if phones.is_none() {
            tracing::warn!(host = %self.id, "could not list Simlock phones");
        }
        phones
    }

    async fn fetch_catalog(&self) -> Result<Vec<HostDevice>, DeviceError> {
        if let Some((at, devices)) = &self.state().catalog
            && self.context.clock.monotonic().saturating_sub(*at) < CATALOG_TTL
        {
            return Ok(devices.clone());
        }
        let token = self.token().await?;
        let url = format!("{}/v1/catalog", self.gateway);
        let refused = |failure: GatewayFailure| {
            self.unavailable(failure.describe(&self.gateway, &self.label))
        };
        let answer = self
            .request(&token, Method::GET, &url)
            .await
            .map_err(refused)?;
        let models = catalog::models(&answer).ok_or_else(|| refused(GatewayFailure::Unreadable))?;
        let phones = self.phones(&token).await;
        // A platform with nothing to offer is usually its workers reconnecting,
        // and keeping that would hide it. A listing without its phones is
        // returned but not kept either.
        let whole = phones.is_some() && models.complete;
        let mut devices = models.devices;
        devices.extend(phones.unwrap_or_default());
        self.state().catalog = (whole && !devices.is_empty())
            .then(|| (self.context.clock.monotonic(), devices.clone()));
        Ok(devices)
    }

    /// The catalog, noting which platforms the gateway offers.
    async fn load_catalog(&self) -> Result<Vec<HostDevice>, DeviceError> {
        let loaded = self.fetch_catalog().await;
        let mut state = self.state();
        state.platforms = PLATFORMS
            .iter()
            .map(|&(platform, name)| {
                let reason = match &loaded {
                    // A held lease stays openable when discovery no longer
                    // lists its device.
                    Ok(devices) => (!devices.iter().any(|one| one.platform == platform)
                        && !state.leases.iter().any(|one| one.platform == platform))
                    .then(|| format!("The pool has no {name} devices.")),
                    Err(DeviceError::HostUnavailable { reason, .. }) => Some(reason.clone()),
                    Err(error) => Some(error.message()),
                };
                Availability::new(platform, reason)
            })
            .collect();
        drop(state);
        loaded
    }

    /// With the lease go both files that hold its token.
    fn forget(&self, lease: &Arc<Lease>) {
        self.state().leases.retain(|one| !Arc::ptr_eq(one, lease));
        let _ = std::fs::remove_dir_all(&lease.dir);
        let agents = config_path(&self.context.state_dir, &self.id, Some(&lease.lease_id));
        let _ = std::fs::remove_file(agents);
    }

    /// Ends the lease through its session, or over HTTP when the session is
    /// gone.
    async fn release(&self, lease: &Arc<Lease>) {
        let closed = self
            .agent_device(
                &lease.session,
                &lease.config,
                &["close"],
                None,
                COMMAND_TIMEOUT,
                CancellationToken::new(),
            )
            .await;
        if closed.is_err() {
            let url = lease.url(&self.gateway, "");
            if let Err(failure) = self.request(&lease.token, Method::DELETE, &url).await {
                tracing::warn!(lease = %lease.lease_id, ?failure, "could not release Simlock lease");
            }
        }
        self.forget(lease);
    }

    /// Renews until the lease ends on its own or reaches its maximum age, then
    /// releases it.
    async fn renew(self: Arc<Self>, lease: Arc<Lease>) {
        let clock = self.context.clock.clone();
        let deadline = clock.monotonic()
            + Duration::from_secs(self.config.max_lease_minutes.saturating_mul(60));
        loop {
            let left = deadline.saturating_sub(clock.monotonic());
            clock.sleep(left.min(self.context.renew_every)).await;
            if clock.monotonic() >= deadline {
                break;
            }
            let url = lease.url(&self.gateway, "/renew");
            match self.request(&lease.token, Method::POST, &url).await {
                Ok(_) => {}
                // Simlock ended it (lost, closed by an agent, or expired).
                Err(GatewayFailure::Status(404)) => {
                    self.forget(&lease);
                    (self.on_lease_ended)();
                    return;
                }
                Err(failure) => {
                    tracing::warn!(lease = %lease.lease_id, ?failure, "could not renew Simlock lease");
                }
            }
        }
        tracing::info!(lease = %lease.lease_id, "releasing Simlock lease at its maximum age");
        self.release(&lease).await;
        (self.on_lease_ended)();
    }

    fn reserve(self: &Arc<Self>) -> Result<Slot, DeviceError> {
        let mut state = self.state();
        let limit = self.config.max_leases;
        if state.leases.len() as u64 + state.starting >= limit {
            drop(state);
            let devices = if limit == 1 { "device" } else { "devices" };
            return Err(self.unavailable(format!(
                "{} is limited to {limit} {devices} at once. Close one in the Device panel first.",
                self.label
            )));
        }
        state.starting += 1;
        Ok(Slot {
            inner: self.clone(),
            stops: state.stops,
        })
    }

    fn boot_failed(&self, device_id: &str, reason: &str) -> DeviceError {
        DeviceError::Boot {
            host_id: self.id.clone(),
            device_id: device_id.to_owned(),
            reason: BootReason::LaunchFailed,
            diagnostics: Some(truncate(reason, 1_997)),
            cause: defect("Error", reason),
        }
    }

    /// Connects a session and opens the device in it, which leases it.
    async fn open_session(
        &self,
        wanted: &catalog::Wanted,
        session: &str,
        dir: &Path,
        cwd: &str,
        abandoned: &CancellationToken,
    ) -> Result<String, String> {
        let config = dir.join("agent-device.json");
        let url = self.agent_device_url();
        let connect = ["connect", "proxy", "--daemon-base-url", &url];
        let run = |args, cwd, timeout| {
            self.agent_device(session, &config, args, cwd, timeout, abandoned.clone())
        };
        run(&connect, None, COMMAND_TIMEOUT).await?;
        let platform = match wanted.platform {
            Platform::Ios => "ios",
            Platform::Android => "android",
        };
        let mut open = vec!["open", "--platform", platform, "--device", &wanted.model];
        if let Some(os) = &wanted.os_version {
            open.extend(["--physical", "--os", os]);
        }
        if abandoned.is_cancelled() {
            return Err("The device was not waited for.".to_owned());
        }
        run(&open, Some(cwd), OPEN_TIMEOUT).await?;
        let record = dir
            .join("remote-connections")
            .join(format!("{session}.json"));
        std::fs::read_to_string(record)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|record| record["leaseId"].as_str().map(str::to_owned))
            .ok_or_else(|| "agent-device recorded no Simlock lease.".to_owned())
    }

    /// Run in a task of its own, so that a caller that goes away still has the
    /// session closed: a failed or interrupted open may hold a lease.
    async fn open(
        self: Arc<Self>,
        device: HostDevice,
        context: OpenContext,
        abandoned: CancellationToken,
        slot: Slot,
    ) -> Result<String, DeviceError> {
        let Some(wanted) = catalog::wanted(&device.id) else {
            return Err(self.boot_failed(
                &device.id,
                "This Simlock device is no longer leased. Open it again from the list.",
            ));
        };
        let suffix = self.hex6();
        let session = format!("t3-{suffix}");
        let dir = self
            .context
            .state_dir
            .join("device")
            .join("simlock")
            .join(&self.id)
            .join(&suffix);
        let config = dir.join("agent-device.json");
        let token = self.token().await?;
        write_config(
            &self.context.state_dir,
            &config,
            &self.agent_device_url(),
            &token,
            Some(&dir.to_string_lossy()),
        )
        .map_err(|_| self.unavailable("Could not write the agent-device config."))?;
        // agent-device ties installs to the folder that opened the session.
        let install_directory = context
            .workspace_root
            .as_deref()
            .and_then(|root| std::fs::canonicalize(root).ok())
            .unwrap_or_else(|| dir.clone())
            .to_string_lossy()
            .into_owned();
        // A command that is given up is waited for, so that `close` below does
        // not overlap an `open` that may still take a lease.
        let opened = self
            .open_session(&wanted, &session, &dir, &install_directory, &abandoned)
            .await;
        let opened = if abandoned.is_cancelled() {
            Err("The device was not waited for.".to_owned())
        } else {
            opened
        };
        let kept = opened.and_then(|lease_id| {
            let lease = Arc::new(Lease {
                lease_id,
                platform: wanted.platform,
                physical: device.physical,
                name: wanted.model.clone(),
                version: device.version.clone(),
                session: session.clone(),
                dir: dir.clone(),
                config: config.clone(),
                install_directory,
                token,
                renewing: CancellationToken::new(),
            });
            let mut state = self.state();
            if state.stops != slot.stops {
                return Err("Device support stopped while the device was opening.".to_owned());
            }
            state.leases.push(lease.clone());
            Ok(lease)
        });
        match kept {
            Ok(lease) => {
                let renewing = self.clone().renew(lease.clone());
                tokio::spawn(lease.renewing.clone().run_until_cancelled_owned(renewing));
                Ok(lease.lease_id.clone())
            }
            Err(reason) => {
                let close = ["close"];
                let never = CancellationToken::new();
                let _ = self
                    .agent_device(&session, &config, &close, None, COMMAND_TIMEOUT, never)
                    .await;
                let _ = std::fs::remove_dir_all(&dir);
                Err(self.boot_failed(&device.id, &reason))
            }
        }
    }

    async fn screenshot_of(&self, lease: &Lease) -> Result<Vec<u8>, DeviceError> {
        let file = lease.dir.join(format!("screenshot-{}.png", self.hex6()));
        let path = file.to_string_lossy().into_owned();
        let taken = self
            .agent_device(
                &lease.session,
                &lease.config,
                &["screenshot", &path],
                None,
                COMMAND_TIMEOUT,
                CancellationToken::new(),
            )
            .await;
        let bytes = std::fs::read(&file);
        let _ = std::fs::remove_file(&file);
        taken.map_err(|reason| operation_error("screenshot", self.unavailable(reason).wire()))?;
        bytes.map_err(|error| {
            operation_error("screenshot", defect("SystemError", &error.to_string()))
        })
    }
}

#[async_trait]
impl DeviceOperations for Ops {
    async fn list(&self) -> Result<Listing, DeviceError> {
        let loaded = self.0.load_catalog().await;
        let mut devices = loaded.map_err(|error| operation_error("list", error.wire()))?;
        devices.extend(self.0.state().leases.iter().map(|lease| HostDevice {
            id: lease.lease_id.clone(),
            platform: lease.platform,
            name: lease.name.clone(),
            version: lease.version.clone(),
            booted: true,
            physical: lease.physical,
        }));
        Ok(Listing {
            devices,
            ..Listing::default()
        })
    }

    async fn boot(
        &self,
        device: &HostDevice,
        context: &OpenContext,
    ) -> Result<String, DeviceError> {
        let inner = &self.0;
        if inner.lease(&device.id).is_some() {
            return Ok(device.id.clone());
        }
        let slot = inner.reserve()?;
        let abandoned = inner.gone.child_token();
        let _abandon = abandoned.clone().drop_guard();
        let opening = tokio::spawn(inner.clone().open(
            device.clone(),
            context.clone(),
            abandoned,
            slot,
        ));
        opening
            .await
            .unwrap_or_else(|_| Err(inner.boot_failed(&device.id, "The open failed.")))
    }

    async fn attach(&self, _device: &HostDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn shutdown(&self, id: &str, _platform: Platform) -> Result<(), DeviceError> {
        if let Some(lease) = self.0.lease(id) {
            lease.renewing.cancel();
            // A task of its own: a client that goes away must not leave a lease
            // that is listed, counted and no longer renewed.
            let inner = self.0.clone();
            if tokio::spawn(async move { inner.release(&lease).await })
                .await
                .is_err()
            {
                tracing::warn!(lease = %id, "releasing a Simlock lease failed");
            }
        }
        Ok(())
    }

    async fn screenshot(&self, device: &HostDevice) -> Result<Vec<u8>, DeviceError> {
        match self.0.lease(&device.id) {
            Some(lease) => self.0.screenshot_of(&lease).await,
            None => Err(operation_error(
                "screenshot",
                defect("Error", "The Simlock lease has ended"),
            )),
        }
    }

    async fn agent_endpoint(&self, device_id: &str) -> Option<Result<AgentBinding, DeviceError>> {
        Some(match self.0.lease(device_id) {
            Some(lease) => Ok(AgentBinding {
                base_url: self.0.agent_device_url(),
                token: lease.token.clone(),
                agent_device_id: None,
                session: Some(lease.session.clone()),
                state_dir: Some(lease.dir.to_string_lossy().into_owned()),
                install_directory: Some(lease.install_directory.clone()),
            }),
            None => Err(self.0.unavailable("This Simlock lease has ended.")),
        })
    }

    fn ends_devices(&self) -> bool {
        true
    }
}

/// The panel speaks serve-sim to every lease: its video and its input map to
/// the lease's own routes, which take the agent token.
#[async_trait]
impl HubRouter for Ops {
    async fn upstream(&self, hub_path: &str, query: &[(String, String)]) -> Option<HubUpstream> {
        let stream = hub_path
            .strip_prefix("/vendor/serve-sim/helper/")
            .and_then(|rest| rest.strip_suffix("/stream.avcc"))
            .filter(|id| !id.is_empty() && !id.contains('/'));
        let (device, what) = match stream {
            Some(id) => (catalog::decode(id)?, "/stream"),
            None if hub_path == INPUT_PATH => {
                let device = query.iter().find(|(name, _)| name == "device")?;
                (device.1.clone(), "/input")
            }
            None => return None,
        };
        let lease = self.0.lease(&device)?;
        Some(HubUpstream {
            url: lease.url(&self.0.gateway, what),
            headers: vec![(
                "authorization".to_owned(),
                format!("Bearer {}", lease.token),
            )],
            protocols: Vec::new(),
        })
    }
}

/// Simlock relays only a few commands, and only to a lease's owner.
#[async_trait]
impl HostRun for Ops {
    async fn run(&self, _command: &str, _args: &[&str], _options: RunOptions) -> Ran {
        Ran {
            stdout: String::new(),
            stderr: "Simlock devices cannot run host commands.".to_owned(),
            code: 127,
        }
    }
}

#[async_trait]
impl DeviceHost for SimlockHost {
    fn id(&self) -> &str {
        &self.0.id
    }

    fn label(&self) -> &str {
        &self.0.label
    }

    async fn summary(&self) -> HostSummary {
        HostSummary {
            id: self.0.id.clone(),
            label: self.0.label.clone(),
            kind: HostKind::Simlock,
            platforms: self.0.state().platforms.clone(),
            tools: None,
            tool_inspection_error: None,
            hub_installed: true,
            agent_device_installed: true,
        }
    }

    async fn platform_availability(&self, platform: Platform) -> Availability {
        let _ = self.0.load_catalog().await;
        let state = self.0.state();
        let found = state.platforms.iter().find(|one| one.platform == platform);
        found.cloned().unwrap_or(Availability {
            platform,
            available: false,
            reason: None,
        })
    }

    /// A missing token or an unreachable gateway does not stop this: listing
    /// and opening say what is wrong instead.
    async fn ensure_ready(&self, on_phase: OnPhase) -> Result<Ready, HostError> {
        let inner = &self.0;
        let _one = inner.readying.lock().await;
        if let Some(ready) = inner.state().ready.clone() {
            return Ok(ready);
        }
        on_phase(Phase::Installing, None);
        let env = &inner.context.env;
        let node = env.node().ok_or(HostError::NodeUnavailable)?;
        let node = node.to_string_lossy().into_owned();
        let installing = toolchain::ensure(env, &inner.context.base_dir, Tool::Agent);
        let failed = || HostError::step(&inner.id, "installing agent tools");
        let tool = inner
            .gone
            .run_until_cancelled(installing)
            .await
            .ok_or_else(failed)?
            .map_err(|_| failed())?;
        let ops = Arc::new(Ops(inner.clone()));
        let ready = Ready {
            node_path: node.clone(),
            release_agent_session: None,
            hub: HubEndpoint {
                origin: inner.gateway.clone(),
                token: None,
            },
            devices: ops.clone(),
            run: ops.clone(),
            helpers: Helpers::default(),
            upstream: Some(ops),
        };
        let mut state = inner.state();
        state.cli = Some(Cli {
            node,
            entry: tool.entry_path,
        });
        state.ready = Some(ready.clone());
        Ok(ready)
    }

    async fn ensure_agent_ready(&self, on_phase: OnPhase) -> Result<AgentReady, HostError> {
        // Each lease has its own daemon.
        Ok(AgentReady {
            ready: self.ensure_ready(on_phase).await?,
            agent: None,
        })
    }

    async fn current(&self) -> Option<Ready> {
        self.0.state().ready.clone()
    }

    async fn stop_agent(&self) {}

    /// Returns every lease to the pool.
    async fn stop(&self) {
        // An open that was given up still has its session to close, and the
        // server may leave next.
        while self.0.gone.is_cancelled() {
            let settled = self.0.settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            if self.0.state().starting == 0 {
                break;
            }
            settled.await;
        }
        let leases = {
            let mut state = self.0.state();
            state.stops += 1;
            state.leases.clone()
        };
        for lease in &leases {
            lease.renewing.cancel();
        }
        futures_util::future::join_all(leases.iter().map(|lease| self.0.release(lease))).await;
    }

    fn interrupt(&self) {
        self.0.gone.cancel();
    }
}
