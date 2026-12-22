//! Another machine as the host of devices (`SshDeviceHost.ts`): the hub and the
//! agent daemon are started there over `ssh`, and reached through ports `ssh`
//! forwards to this machine's loopback.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use hyper::Method;
use serde::Deserialize;
use talia_contracts::SshDeviceHostConfig;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::agent_target::DaemonRelease;
use crate::env::{HostEnv, Ran, RunOptions};
use crate::host::{
    AgentBinding, AgentEndpoint, AgentReady, AgentRelease, DeviceHost, Helpers, HostError, HostRun,
    HubEndpoint, OnPhase, Phase, Ready,
};
use crate::http::Http;
use crate::hub::{HostFacts, HubOperations};
use crate::local::PortSource;
use crate::model::{Availability, HostKind, HostSummary, Platform, Status};
use crate::service::Launchers;
use crate::toolchain;

use super::command::{Run, Target, run};
use super::forward::{Forward, Port, forward_args};
use super::probe::{Mode, Probed, bootstrap, command_args, probe, quote};

const UNHEALTHY_PROBE_LIMIT: u32 = 3;
const PROBE_EVERY: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const READY_TIMEOUT: Duration = Duration::from_secs(15);
const READY_POLL: Duration = Duration::from_millis(100);
/// `DEFAULT_SSH_COMMAND_TIMEOUT_MS`.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// Told what a host that reconnects on its own is doing.
pub(crate) type OnStatus = Arc<dyn Fn(Status, Option<String>) + Send + Sync>;

/// What a host takes from the server.
#[derive(Clone)]
pub(crate) struct SshContext {
    pub(crate) env: HostEnv,
    pub(crate) state_dir: PathBuf,
    /// Free loopback ports to forward from.
    pub(crate) ports: PortSource,
    pub(crate) http: Http,
    /// Writes the config that points agent-device at a host's daemon.
    pub(crate) launchers: Option<Arc<dyn Launchers>>,
}

impl SshContext {
    /// Which folder on a host is this server's (`ownerFor`).
    pub(crate) fn owner(&self, host_id: &str) -> String {
        let state = self.state_dir.to_string_lossy();
        let environment = std::fs::read_to_string(self.state_dir.join("environment-id"))
            .unwrap_or_else(|_| state.clone().into_owned());
        super::probe::owner(&environment, &state, host_id)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Started {
    #[serde(flatten)]
    probed: Probed,
    hub_port: u16,
    hub_token: String,
    daemon_port: Option<u16>,
    token: Option<String>,
    entry_path: Option<String>,
    helpers: StartedHelpers,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartedHelpers {
    serve_sim_ax_settings: Option<String>,
    serve_sim_cli: Option<String>,
}

#[derive(Clone)]
struct Connected {
    ready: Ready,
    agent: Option<AgentEndpoint>,
}

struct State {
    stopped: bool,
    /// Whether anything was ever started on the host.
    activated: bool,
    wants_agent: bool,
    connected: Option<Connected>,
    summary: HostSummary,
    forward: Option<Arc<Forward>>,
    /// Counts the connections that are meant to stay, so that the watcher of an
    /// older one does nothing.
    generation: u64,
    /// Ends the watchers, so that a stop need not wait for a reconnect.
    watchers: CancellationToken,
}

struct Inner {
    context: SshContext,
    config: SshDeviceHostConfig,
    id: String,
    label: String,
    owner: String,
    on_status: OnStatus,
    /// One connect, disconnect or stop at a time.
    lock: tokio::sync::Mutex<()>,
    /// Cancelled when the host is going away for good.
    gone: CancellationToken,
    state: Mutex<State>,
}

pub(crate) struct SshHost(Arc<Inner>);

impl SshHost {
    pub(crate) fn new(
        context: SshContext,
        config: SshDeviceHostConfig,
        on_status: OnStatus,
    ) -> Self {
        let id = config.id.to_string();
        let label = config.label.to_string();
        let summary = HostSummary {
            id: id.clone(),
            label: label.clone(),
            kind: HostKind::Ssh,
            platforms: Vec::new(),
            tools: None,
            tool_inspection_error: None,
            hub_installed: false,
            agent_device_installed: false,
        };
        let owner = context.owner(&id);
        let gone = CancellationToken::new();
        let watchers = gone.child_token();
        Self(Arc::new(Inner {
            context,
            config,
            id,
            label,
            owner,
            on_status,
            lock: tokio::sync::Mutex::new(()),
            gone,
            state: Mutex::new(State {
                stopped: false,
                activated: false,
                wants_agent: false,
                connected: None,
                summary,
                forward: None,
                generation: 0,
                watchers,
            }),
        }))
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn failed(&self, step: &'static str) -> HostError {
        HostError::step(&self.id, step)
    }

    fn target(&self) -> Result<Target, HostError> {
        Target::of(&self.config).ok_or_else(|| self.failed("probe"))
    }

    /// `work`, or an error at once when the host is going away. Dropping it
    /// ends the programs it was waiting for.
    async fn unless_gone<T>(
        &self,
        work: impl Future<Output = Result<T, HostError>>,
    ) -> Result<T, HostError> {
        let done = self.gone.run_until_cancelled(work).await;
        done.unwrap_or_else(|| Err(self.failed("connecting")))
    }

    async fn probe(&self) -> Result<HostSummary, HostError> {
        let asked = probe(&self.context.env, &self.config, &self.owner);
        let answer = self.gone.run_until_cancelled(asked).await;
        answer
            .ok_or_else(|| self.failed("probe"))?
            .map_err(|failure| HostError::Step {
                host_id: self.id.clone(),
                step: failure.step,
                actionable: (failure.step == "probe")
                    .then(|| match failure.device_error(&self.config) {
                        crate::error::DeviceError::HostUnavailable { reason, .. } => Some(reason),
                        _ => None,
                    })
                    .flatten(),
            })
    }

    async fn bootstrap(&self, mode: Mode) -> Result<String, HostError> {
        bootstrap(&self.context.env, &self.target()?, &self.owner, mode)
            .await
            .map_err(|_| self.failed(mode.as_str()))
    }

    /// Drops the forward and what was reached through it.
    async fn disconnect(&self) {
        let forward = {
            let mut state = self.state();
            state.connected = None;
            state.forward.take()
        };
        if let Some(forward) = forward {
            forward.close().await;
        }
    }

    async fn answers(&self, url: &str, limit: Duration) -> bool {
        let sent = self.context.http.send(Method::GET, url, &[], None);
        matches!(tokio::time::timeout(limit, sent).await, Ok(Ok(reply)) if reply.ok())
    }

    /// Waits for a forwarded endpoint, giving up when `ssh` leaves.
    async fn wait_ready(&self, url: &str, forward: &Forward) -> bool {
        let mut exited = forward.exited();
        let ready = async {
            while !self.answers(url, PROBE_TIMEOUT).await {
                tokio::time::sleep(READY_POLL).await;
            }
        };
        tokio::select! {
            biased;
            _ = exited.wait_for(|done| *done) => false,
            answered = tokio::time::timeout(READY_TIMEOUT, ready) => answered.is_ok(),
        }
    }

    async fn connect_once(self: &Arc<Self>) -> Result<Connected, HostError> {
        let wants_agent = {
            let mut state = self.state();
            state.activated = true;
            state.wants_agent
        };
        let mode = if wants_agent {
            Mode::AgentStart
        } else {
            Mode::Start
        };
        let said = self.bootstrap(mode).await?;
        (self.on_status)(Status::Starting, None);
        let remote: Started =
            serde_json::from_str(said.trim()).map_err(|_| self.failed("reading host endpoints"))?;
        {
            let mut state = self.state();
            state.summary.platforms = remote.probed.platforms.clone();
            state.summary.tools = remote.probed.tools.clone();
            state.summary.hub_installed = true;
            state.summary.agent_device_installed |= wants_agent;
        }
        let reserve = |step| (self.context.ports)().map_err(|_: io::Error| self.failed(step));
        let hub_port = reserve("reserving hub port")?;
        let daemon_port = reserve("reserving daemon port")?;
        let mut ports = vec![Port {
            here: hub_port,
            there: remote.hub_port,
        }];
        if let Some(there) = remote.daemon_port {
            ports.push(Port {
                here: daemon_port,
                there,
            });
        }
        let args = forward_args(&self.target()?, &ports);
        let (forward, holding) = Forward::start(&self.context.env, &args)
            .map_err(|_| self.failed("forwarding ports"))?;
        // Held here until the connection is made: a caller that goes away
        // meanwhile drops this, and that ends `ssh`.
        let forward = Arc::new(forward);
        let reached = self.reach(&forward, holding, remote, hub_port, daemon_port);
        let connected = match reached.await {
            Ok(connected) => connected,
            Err(error) => {
                forward.close().await;
                return Err(error);
            }
        };
        let (generation, watchers) = {
            let mut state = self.state();
            state.forward = Some(forward.clone());
            state.connected = Some(connected.clone());
            state.generation += 1;
            (state.generation, state.watchers.clone())
        };
        (self.on_status)(Status::Ready, None);
        let watching = watch(self.clone(), forward, connected.clone(), generation);
        tokio::spawn(watchers.run_until_cancelled_owned(watching));
        Ok(connected)
    }

    /// The hub and the agent daemon through `forward`, once `ssh` holds the
    /// ports and they answer.
    async fn reach(
        self: &Arc<Self>,
        forward: &Forward,
        holding: oneshot::Receiver<()>,
        remote: Started,
        hub_port: u16,
        daemon_port: u16,
    ) -> Result<Connected, HostError> {
        // The reserved ports were free only for a moment, and another account
        // may listen on one now. OpenSSH binds every -L listener before it
        // starts the remote command, and with ExitOnForwardFailure leaves when
        // one cannot bind. So nothing, not even a readiness probe, goes to the
        // ports until the remote command reports in.
        if !Forward::confirmed(holding).await {
            tracing::warn!(host = %self.id, stderr = %forward.stderr(), "ssh did not forward");
            return Err(self.failed("forwarding ports"));
        }
        let origin = format!("http://127.0.0.1:{hub_port}");
        let agent = match (remote.daemon_port, remote.token, remote.entry_path) {
            (Some(_), Some(token), Some(entry_path)) => Some(AgentEndpoint {
                base_url: format!("http://127.0.0.1:{daemon_port}"),
                token,
                entry_path,
            }),
            _ => None,
        };
        let mut endpoints = vec![format!("{origin}/readyz")];
        endpoints.extend(
            agent
                .iter()
                .map(|agent| format!("{}/health", agent.base_url)),
        );
        for url in endpoints {
            if !self.wait_ready(&url, forward).await {
                return Err(self.failed("waiting for SSH forward"));
            }
        }
        // The marker vouches for the ports only while ssh holds them. Once it
        // has left, whoever binds them next would be sent the tokens.
        if !forward.is_running() {
            return Err(self.failed("waiting for SSH forward"));
        }
        if let (Some(agent), Some(launchers)) = (&agent, &self.context.launchers) {
            let binding = AgentBinding {
                base_url: agent.base_url.clone(),
                token: agent.token.clone(),
                agent_device_id: None,
                session: None,
                state_dir: None,
                install_directory: None,
            };
            launchers
                .configure(&self.id, None, &binding)
                .await
                .map_err(|_| self.failed("configuring agent access"))?;
        }
        let hub = HubEndpoint {
            origin,
            // The forward and the remote hub both require the hub's token.
            token: Some(remote.hub_token),
        };
        let devices = Arc::new(HubOperations {
            host_id: self.id.clone(),
            hub: hub.clone(),
            http: self.context.http.clone(),
            run: Arc::clone(self) as Arc<dyn HostRun>,
            facts: Arc::clone(self) as Arc<dyn HostFacts>,
        });
        Ok(Connected {
            ready: Ready {
                node_path: remote.probed.node_path,
                release_agent_session: agent.as_ref().map(|agent| {
                    Arc::new(DaemonRelease {
                        http: self.context.http.clone(),
                        base_url: agent.base_url.clone(),
                        token: agent.token.clone(),
                    }) as Arc<dyn AgentRelease>
                }),
                hub,
                devices,
                run: Arc::clone(self) as Arc<dyn HostRun>,
                helpers: Helpers {
                    serve_sim_ax_settings: remote.helpers.serve_sim_ax_settings,
                    serve_sim_cli: remote.helpers.serve_sim_cli,
                },
                upstream: None,
            },
            agent,
        })
    }

    /// Connects, taking fresh ports when the forward failed. Boxed, as the
    /// watcher it spawns connects again.
    fn connect(self: &Arc<Self>) -> BoxFuture<'_, Result<Connected, HostError>> {
        async move {
            let mut attempt = 0;
            loop {
                let error = match self.connect_once().await {
                    Ok(connected) => return Ok(connected),
                    Err(error) => error,
                };
                self.disconnect().await;
                // ssh binds after the reservation is let go, so another bind
                // in between needs fresh ports.
                let lost = matches!(
                    &error,
                    HostError::Step {
                        step: "forwarding ports" | "waiting for SSH forward",
                        ..
                    }
                );
                attempt += 1;
                if attempt >= 3 || !lost {
                    return Err(error);
                }
            }
        }
        .boxed()
    }

    async fn ensure(self: &Arc<Self>, on_phase: OnPhase) -> Result<Ready, HostError> {
        let _lock = self.lock.lock().await;
        {
            let mut state = self.state();
            state.stopped = false;
            if let Some(connected) = &state.connected {
                return Ok(connected.ready.clone());
            }
        }
        let summary = self.probe().await?;
        self.state().summary = summary.clone();
        if summary.hub_installed {
            on_phase(Phase::Starting, None);
        } else {
            on_phase(
                Phase::Installing,
                Some(toolchain::install_message(
                    "device hub",
                    summary.tools.as_ref().map(|tools| &tools.hub),
                )),
            );
        }
        Ok(self.connect().await?.ready)
    }

    /// `changeAgent`: reconnects with or without the agent daemon.
    async fn change_agent(self: &Arc<Self>, enabled: bool) -> Result<Option<Connected>, HostError> {
        let _lock = self.lock.lock().await;
        {
            let mut state = self.state();
            state.wants_agent = enabled;
            let has_agent = state
                .connected
                .as_ref()
                .is_some_and(|connected| connected.agent.is_some());
            if enabled && has_agent {
                return Ok(state.connected.clone());
            }
            if !enabled && !has_agent {
                return Ok(None);
            }
            // The watcher of the old connection is to do nothing.
            state.generation += 1;
        }
        self.disconnect().await;
        if !enabled {
            self.bootstrap(Mode::StopAgent).await?;
        }
        let connected = self.connect().await;
        if connected.is_err() && enabled {
            let _ = self.bootstrap(Mode::StopAgent).await;
        }
        connected.map(Some)
    }
}

/// Reconnects when `ssh` leaves or the host stops answering, which also repairs
/// helpers that died while `ssh` itself stayed connected.
fn watch(
    inner: Arc<Inner>,
    forward: Arc<Forward>,
    connected: Connected,
    generation: u64,
) -> BoxFuture<'static, ()> {
    async move {
        let mut exited = forward.exited();
        // A loaded host can miss a probe or two while still working, and
        // reconnecting then drops the forward in use: only consecutive misses
        // count.
        let unhealthy = async {
            let mut misses = 0;
            while misses < UNHEALTHY_PROBE_LIMIT {
                tokio::time::sleep(PROBE_EVERY).await;
                let hub = format!("{}/readyz", connected.ready.hub.origin);
                let mut alive = inner.answers(&hub, PROBE_TIMEOUT).await;
                if let Some(agent) = &connected.agent {
                    let url = format!("{}/health", agent.base_url);
                    alive &= inner.answers(&url, PROBE_TIMEOUT).await;
                }
                misses = if alive { 0 } else { misses + 1 };
            }
        };
        tokio::select! {
            _ = exited.wait_for(|done| *done) => {}
            () = unhealthy => {}
        }
        let current = |state: &State| !state.stopped && state.generation == generation;
        {
            let mut state = inner.state();
            if !current(&state) {
                return;
            }
            state.connected = None;
        }
        (inner.on_status)(
            Status::Starting,
            Some("Reconnecting to device host…".to_owned()),
        );
        forward.close().await;
        let mut delay = Duration::from_secs(1);
        loop {
            {
                if !current(&inner.state()) {
                    return;
                }
            }
            tokio::time::sleep(delay).await;
            let _lock = inner.lock.lock().await;
            {
                let state = inner.state();
                if !current(&state) || state.connected.is_some() {
                    return;
                }
            }
            match inner.connect().await {
                Ok(_) => return,
                Err(error) => (inner.on_status)(Status::Failed, Some(error.message())),
            }
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }
    .boxed()
}

#[async_trait]
impl HostRun for Inner {
    async fn run(&self, command: &str, args: &[&str], options: RunOptions) -> Ran {
        let Ok(target) = self.target() else {
            return Ran {
                stdout: String::new(),
                stderr: "SSH target is invalid.".to_owned(),
                code: 127,
            };
        };
        let words = std::iter::once(command)
            .chain(args.iter().copied())
            .map(quote)
            .collect::<Vec<_>>()
            .join(" ");
        let mut request = Run::new(options.timeout.unwrap_or(COMMAND_TIMEOUT));
        request.max_output_bytes = options.max_output_bytes;
        request.cancel = options.cancel;
        request.options = target.identity_args();
        // The hub's folder, so that relative executables and PATH entries
        // resolve as they do for it.
        request.remote = command_args(&format!(
            "cd \"$HOME/.t3/device/hosts/{}\" && exec {words}",
            self.owner
        ));
        request.stdin = options
            .stdin
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        request.keep_tail = true;
        let ran = run(&self.context.env, &target, request);
        match ran.await {
            Ok(stdout) => Ran {
                stdout,
                stderr: String::new(),
                code: 0,
            },
            Err(error) => Ran {
                stdout: error.stdout,
                stderr: error.message,
                code: error.exit_code.unwrap_or(127),
            },
        }
    }
}

#[async_trait]
impl HostFacts for Inner {
    async fn available(&self, platform: Platform) -> bool {
        let reported = self
            .state()
            .summary
            .platforms
            .iter()
            .any(|one| one.platform == platform && one.available);
        // Negative reports are probed again, so that tools installed after
        // connecting are still found.
        reported || self.availability(platform).await.available
    }

    async fn avds_available(&self) -> bool {
        true
    }
}

impl Inner {
    async fn availability(&self, platform: Platform) -> Availability {
        let unreachable = || {
            Availability::new(
                platform,
                Some("Cannot reach device host. Test its SSH connection in Settings.".to_owned()),
            )
        };
        let Ok(probed) = self.probe().await else {
            return unreachable();
        };
        self.state().summary.platforms.clone_from(&probed.platforms);
        probed
            .platforms
            .into_iter()
            .find(|one| one.platform == platform)
            .unwrap_or_else(unreachable)
    }
}

#[async_trait]
impl DeviceHost for SshHost {
    fn id(&self) -> &str {
        &self.0.id
    }

    fn label(&self) -> &str {
        &self.0.label
    }

    async fn summary(&self) -> HostSummary {
        self.0.state().summary.clone()
    }

    async fn inspect(&self) -> Result<HostSummary, HostError> {
        let summary = self.0.probe().await?;
        self.0.state().summary = summary.clone();
        Ok(summary)
    }

    async fn platform_availability(&self, platform: Platform) -> Availability {
        self.0.availability(platform).await
    }

    async fn ensure_ready(&self, on_phase: OnPhase) -> Result<Ready, HostError> {
        self.0.unless_gone(self.0.ensure(on_phase)).await
    }

    async fn ensure_agent_ready(&self, on_phase: OnPhase) -> Result<AgentReady, HostError> {
        self.ensure_ready(on_phase.clone()).await?;
        let summary = self.summary().await;
        if summary.agent_device_installed {
            on_phase(Phase::Starting, None);
        } else {
            on_phase(
                Phase::Installing,
                Some(toolchain::install_message(
                    "agent tools",
                    summary.tools.as_ref().map(|tools| &tools.agent),
                )),
            );
        }
        match self.0.unless_gone(self.0.change_agent(true)).await? {
            Some(Connected {
                ready,
                agent: Some(agent),
            }) => Ok(AgentReady {
                ready,
                agent: Some(agent),
            }),
            _ => Err(self.0.failed("starting agent tools")),
        }
    }

    async fn current(&self) -> Option<Ready> {
        self.0
            .state()
            .connected
            .as_ref()
            .map(|connected| connected.ready.clone())
    }

    fn hub_running(&self) -> bool {
        self.0
            .state()
            .forward
            .as_ref()
            .is_some_and(|forward| forward.is_running())
    }

    async fn stop_agent(&self) {
        if let Err(error) = self.0.unless_gone(self.0.change_agent(false)).await {
            tracing::warn!(host = %self.0.id, error = %error.message(), "could not stop the agent tools");
        }
    }

    async fn stop(&self) {
        let inner = &self.0;
        // Before the lock, which a reconnect may hold for as long as an install
        // on the host takes.
        inner.state().watchers.cancel();
        let _lock = inner.lock.lock().await;
        let activated = {
            let mut state = inner.state();
            state.stopped = true;
            state.generation += 1;
            state.wants_agent = false;
            // For what a later `ensure_ready` connects.
            state.watchers = inner.gone.child_token();
            std::mem::take(&mut state.activated)
        };
        inner.disconnect().await;
        if activated {
            let _ = inner.bootstrap(Mode::Stop).await;
        }
    }

    fn interrupt(&self) {
        self.0.gone.cancel();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::Arc;

    use serde_json::Value;

    use super::{SshContext, SshHost};
    use crate::env::{HostEnv, Os, RunOptions};
    use crate::host::HostRun as _;
    use crate::http::Http;

    /// A command on the host reaches it quoted as upstream quotes it.
    #[tokio::test]
    async fn a_command_on_the_host_is_quoted_as_upstream_quotes_it() -> anyhow::Result<()> {
        let expected: Value = serde_json::from_str(include_str!("../../tests/expected/ssh.json"))?;
        let dir = tempfile::tempdir()?;
        let program = dir.path().join("ssh.tmp");
        std::fs::write(&program, "#!/bin/sh\nprintf '%s\\0' \"$@\"\n")?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(program, dir.path().join("ssh"))?;
        let context = SshContext {
            env: HostEnv {
                os: Os::Linux,
                vars: BTreeMap::from([("PATH".into(), dir.path().into())]),
                cwd: dir.path().to_owned(),
            },
            state_dir: dir.path().to_owned(),
            ports: Arc::new(|| Ok(1)),
            http: Http::default(),
            launchers: None,
        };
        let owner = context.owner("build-mac");
        let host = SshHost::new(
            context,
            serde_json::from_value(expected["config"].clone())?,
            Arc::new(|_, _| {}),
        );
        let ran = host
            .0
            .run("adb", &["devices", "it's -l"], RunOptions::default())
            .await;
        let told: Vec<String> = ran
            .stdout
            .split_terminator('\0')
            .map(|arg| arg.replace(&owner, "{owner}"))
            .collect();
        let upstream: Vec<String> =
            serde_json::from_value(expected["connect"]["calls"][3]["args"].clone())?;
        assert_eq!(told, upstream);

        // A caller's output limit and cancel hold over `ssh` too.
        let short = RunOptions {
            max_output_bytes: 8,
            ..RunOptions::default()
        };
        assert_ne!(host.0.run("adb", &[], short).await.code, 0);
        let cancelled = RunOptions::default();
        cancelled.cancel.cancel();
        assert_ne!(host.0.run("adb", &[], cancelled).await.code, 0);
        Ok(())
    }
}
