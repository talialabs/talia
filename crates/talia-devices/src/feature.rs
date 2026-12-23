//! What this crate adds to the server.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::Method;
use axum::routing::any;
use futures_util::StreamExt as _;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{
    Feature, Need, Phase, Registry, RpcError, RpcRequest, RpcSink, ServerOptions, Streaming, Want,
};
use talia_auth::SessionCheck;
use talia_contracts::SshDeviceHostConfig;
use talia_kernel::OrchestrationRegistry as _;
use talia_kernel::{
    Cause, DeviceHostFilter, Env, ProjectFolders, Reactor, SecretReader, SettingsReader,
    SettingsWriter, ThreadShells,
};
use talia_mcp::{Tool, ToolCall, ToolError, ToolOutput, add_tool};
use talia_model::{EventBody, StoredEvent, ThreadId};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::configured::ConfiguredHosts;
use crate::eas::EasContext;
use crate::env::{HostEnv, Os};
use crate::error::DeviceError;
use crate::host::{DeviceHost, OpenContext};
use crate::http::Http;
use crate::local::{LocalConfig, LocalHost, PortSource, reserve_loopback_port};
use crate::proxy::{HubProxy, ROUTE_PREFIX};
use crate::service::operations::OpenInput;
use crate::service::{Deps, DeviceService, Launchers, LocalInstaller};
use crate::settings::{Flags, Settings};
use crate::shim::{self, ShimLaunchers};
use crate::simlock::{RENEW_INTERVAL, SimlockContext};
use crate::ssh::{LocalAddresses, SshContext, assigned_here, other_machines};
use crate::toolchain;
use crate::tools::{self, DeviceTools, thread_workspace_root};
use crate::{accounts, expo};

/// How long stopping what devices had started may hold up the server.
const STOP_LIMIT: Duration = Duration::from_secs(30);

/// The server's settings as the panel's switches.
struct Switches {
    reader: Arc<dyn SettingsReader>,
    writer: Arc<dyn SettingsWriter>,
}

#[async_trait]
impl Settings for Switches {
    fn flags(&self) -> Flags {
        let settings = self.reader.current();
        Flags {
            enabled: settings.enable_device_support,
            agent_access_enabled: settings.enable_agent_device_access,
            onboarding_completed: settings.device_onboarding_completed,
        }
    }

    async fn update(&self, patch: Value) -> Result<(), String> {
        let changed = self.writer.update(patch).await;
        changed.map(drop).map_err(|error| error.to_string())
    }
}

struct Needs {
    vars: BTreeMap<OsString, OsString>,
    os: Os,
    ports: PortSource,
    working_directory: PathBuf,
    expo_url: String,
    /// For Expo and for Simlock gateways.
    accounts: Http,
    options: Need<ServerOptions>,
    env: Need<Env>,
    settings: Need<dyn SettingsReader>,
    secrets: Want<dyn SecretReader>,
    writer: Need<dyn SettingsWriter>,
    auth: Need<dyn SessionCheck>,
}

impl Needs {
    /// This machine as the server sees it.
    fn host_env(&self) -> HostEnv {
        HostEnv {
            os: self.os,
            vars: self.vars.clone(),
            cwd: self.working_directory.clone(),
        }
    }

    fn launchers(&self, env: HostEnv) -> Arc<dyn Launchers> {
        let options = self.options.get();
        Arc::new(ShimLaunchers {
            env,
            base_dir: options.base_dir.clone(),
            state_dir: options.state_dir.clone(),
        })
    }
}

/// The service, made at its first use: features get their services only after
/// all have registered.
#[derive(Clone)]
pub(crate) struct Devices {
    needs: Arc<Needs>,
    service: Arc<OnceCell<Arc<DeviceService>>>,
    ssh: Arc<OnceCell<Arc<ConfiguredHosts>>>,
}

impl Devices {
    /// Whether the settings name a host whose devices cost money while they
    /// run: such a host is made with the server, so that removing it or
    /// stopping the server reaches what a server that is gone left running,
    /// whether or not anyone has asked for devices.
    fn bills(&self) -> bool {
        !self
            .needs
            .settings
            .get()
            .current()
            .eas_device_hosts
            .is_empty()
    }

    /// The service with the hosts the settings name.
    pub(crate) async fn get(&self) -> &Arc<DeviceService> {
        self.parts().await.0
    }

    async fn parts(&self) -> (&Arc<DeviceService>, &Arc<ConfiguredHosts>) {
        let service = self.local().await;
        let ssh = self
            .ssh
            .get_or_init(|| async {
                let needs = &self.needs;
                let env = needs.host_env();
                let state_dir = needs.options.get().state_dir.clone();
                let ssh = Arc::new(ConfiguredHosts::new(
                    SshContext {
                        env: env.clone(),
                        state_dir: state_dir.clone(),
                        ports: needs.ports.clone(),
                        http: Http::default(),
                        launchers: Some(needs.launchers(env.clone())),
                    },
                    EasContext {
                        env: env.clone(),
                        state_dir,
                        http: needs.accounts.clone(),
                        api_url: needs.expo_url.clone(),
                        uuids: needs.env.get().uuids.clone(),
                        clock: needs.env.get().clock.clone(),
                        secrets: needs.secrets.get().cloned(),
                    },
                    SimlockContext {
                        env,
                        state_dir: needs.options.get().state_dir.clone(),
                        base_dir: needs.options.get().base_dir.clone(),
                        http: needs.accounts.clone(),
                        uuids: needs.env.get().uuids.clone(),
                        settings: {
                            let reader = needs.settings.get().clone();
                            Arc::new(move || reader.current())
                        },
                        secrets: needs.secrets.get().cloned(),
                        renew_every: RENEW_INTERVAL,
                        clock: needs.env.get().clock.clone(),
                    },
                    Arc::new(assigned_here),
                ));
                ssh.reconcile(service, &needs.settings.get().current())
                    .await;
                ssh
            })
            .await;
        (service, ssh)
    }

    /// The service with this machine as its only host so far.
    async fn local(&self) -> &Arc<DeviceService> {
        self.service
            .get_or_init(|| async {
                let needs = &self.needs;
                let options = needs.options.get();
                let env = needs.host_env();
                let launcher_env = env.clone();
                let local: Arc<dyn DeviceHost> = Arc::new(LocalHost::new(
                    LocalConfig {
                        env: env.clone(),
                        base_dir: options.base_dir.clone(),
                        state_dir: options.state_dir.clone(),
                        ports: needs.ports.clone(),
                    },
                    Http::default(),
                ));
                DeviceService::new(Deps {
                    settings: Arc::new(Switches {
                        reader: needs.settings.get().clone(),
                        writer: needs.writer.get().clone(),
                    }),
                    clock: needs.env.get().clock.clone(),
                    hosts: vec![local],
                    installer: Some(Arc::new(LocalInstaller {
                        env,
                        base_dir: options.base_dir.clone(),
                    })),
                    launchers: Some(needs.launchers(launcher_env)),
                })
                .await
            })
            .await
    }
}

/// Looks at the SSH hosts a client saves (`ws.ts`, `server.updateSettings`).
struct Saved(Devices);

#[async_trait]
impl DeviceHostFilter for Saved {
    async fn remote_hosts(&self, hosts: Vec<Value>) -> Vec<Value> {
        let here: LocalAddresses = Arc::new(assigned_here);
        other_machines(&self.0.needs.host_env(), &here, hosts).await
    }
}

/// Phones and simulators: the Device panel.
pub struct DeviceFeature {
    /// The server's environment, where the device tools are looked for.
    pub environment: Vec<(OsString, OsString)>,
    /// What this machine runs, which decides what it can simulate.
    pub os: Os,
    /// The port the device hub is told to listen on.
    pub ports: PortSource,
    /// Where the device tools are run: the folder the server was started in, as
    /// upstream's, not the project's, whose `.npmrc` could name another
    /// registry for what is installed.
    pub working_directory: PathBuf,
    /// Expo's API, which tests replace with a server of their own.
    pub expo_url: String,
}

impl Default for DeviceFeature {
    fn default() -> Self {
        Self {
            environment: std::env::vars_os().collect(),
            os: Os::current(),
            ports: Arc::new(reserve_loopback_port),
            working_directory: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
            expo_url: expo::API_URL.to_owned(),
        }
    }
}

/// A deleted or archived thread stops watching its devices (`cleanupDevices`
/// of `terminal.cleanup`); they stay booted.
struct Closed(Devices);

#[async_trait]
impl Reactor for Closed {
    fn name(&self) -> &'static str {
        "device-thread-closed"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        matches!(
            event.event.body,
            EventBody::ThreadDeleted(_) | EventBody::ThreadArchived(_)
        )
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        // A server that never used devices has nothing to close.
        let Some(service) = self.0.service.get() else {
            return Ok(());
        };
        let closed = service.close_thread(event.event.thread_id.as_str()).await;
        closed.map_err(talia_kernel::cause)
    }
}

/// One of the agents' device tools.
struct AgentTool {
    name: &'static str,
    devices: Devices,
    shells: Want<dyn ThreadShells>,
    folders: Want<dyn ProjectFolders>,
}

#[async_trait]
impl Tool for AgentTool {
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let tools = DeviceTools {
            service: self.devices.get().await.clone(),
            shells: self.shells.get().cloned(),
            folders: self.folders.get().cloned(),
        };
        let grant = call.caller.agent()?;
        tools.call(self.name, grant, &call.arguments).await
    }
}

fn payload<T: DeserializeOwned>(request: &RpcRequest) -> Result<T, RpcError> {
    serde_json::from_value(request.payload.clone())
        .map_err(|error| RpcError::Die(error.to_string()))
}

/// The error of a credential check, which holds only what may reach the client.
fn refused(tag: &'static str) -> impl FnOnce(String) -> RpcError {
    move |reason| RpcError::Fail(json!({ "_tag": tag, "reason": reason }))
}

fn fail(error: DeviceError) -> RpcError {
    RpcError::Fail(error.wire())
}

fn unary<F, Fut>(app: &mut Registry, devices: &Devices, method: &str, handler: F)
where
    F: Fn(Arc<DeviceService>, RpcRequest) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Result<Value, RpcError>> + Send + 'static,
{
    let devices = devices.clone();
    app.unary(method, move |request: RpcRequest| {
        let devices = devices.clone();
        let handler = handler.clone();
        async move {
            let service = devices.get().await.clone();
            handler(service, request).await
        }
    });
}

/// `subscribeDeviceState`: the state, then every change.
struct Watch(Devices);

#[async_trait]
impl Streaming for Watch {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let service = self.0.get().await;
        let (initial, mut updates) = service.subscribe();
        sink.send(vec![initial]).await?;
        loop {
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                update = updates.recv() => match update {
                    Some(state) => sink.send(vec![state]).await?,
                    None => return Ok(()),
                },
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListInput {
    update_tool: Option<toolchain::Tool>,
    inspect_only: Option<bool>,
    retry_host_id: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigureInput {
    enabled: Option<bool>,
    agent_access_enabled: Option<bool>,
    onboarding_completed: Option<bool>,
}

async fn list(service: Arc<DeviceService>, request: RpcRequest) -> Result<Value, RpcError> {
    let input: ListInput = payload(&request)?;
    let state = if input.inspect_only == Some(true) && input.update_tool.is_none() {
        service.inspect().await
    } else if let Some(tool) = input.update_tool {
        service.update_tool(tool).await.map_err(fail)?
    } else if let Some(host) = input.retry_host_id.filter(|id| !id.is_empty()) {
        service.retry_host(&host).await.map_err(fail)?
    } else {
        service.list().await
    };
    Ok(state.wire())
}

async fn configure(service: Arc<DeviceService>, request: RpcRequest) -> Result<Value, RpcError> {
    let input: ConfigureInput = payload(&request)?;
    let state = service
        .configure(
            input.enabled,
            input.agent_access_enabled,
            input.onboarding_completed,
        )
        .await
        .map_err(fail)?;
    Ok(state.wire())
}

/// The device hub behind the server.
fn hub_routes(app: &mut Registry, devices: &Devices) {
    let proxy = Arc::new(OnceCell::new());
    // Upstream's route takes the prefix alone too, and refuses it.
    for path in ["", "/", "/{*rest}"] {
        let devices = devices.clone();
        let proxy = Arc::clone(&proxy);
        app.http(
            Method::GET,
            &format!("{ROUTE_PREFIX}{path}"),
            any(move |request: Request| {
                let devices = devices.clone();
                let proxy = Arc::clone(&proxy);
                async move {
                    let proxy: &HubProxy = proxy
                        .get_or_init(|| async {
                            HubProxy {
                                devices: Arc::clone(devices.get().await),
                                auth: devices.needs.auth.get().clone(),
                                uuids: devices.needs.env.get().uuids.clone(),
                                http: Http::default(),
                            }
                        })
                        .await;
                    proxy.handle(request).await
                }
            }),
        );
    }
}

impl Feature for DeviceFeature {
    fn name(&self) -> &'static str {
        "devices"
    }

    fn register(&self, app: &mut Registry) {
        let devices = Devices {
            needs: Arc::new(Needs {
                vars: self.environment.iter().cloned().collect(),
                os: self.os,
                ports: self.ports.clone(),
                working_directory: self.working_directory.clone(),
                expo_url: self.expo_url.clone(),
                accounts: Http::default(),
                options: app.needs(),
                env: app.needs(),
                settings: app.needs(),
                secrets: app.wants(),
                writer: app.needs(),
                auth: app.needs(),
            }),
            service: Arc::new(OnceCell::new()),
            ssh: Arc::new(OnceCell::new()),
        };

        app.stream("subscribeDeviceState", Watch(devices.clone()));
        unary(app, &devices, "device.list", list);
        let testing = devices.clone();
        app.unary("device.testHost", move |request: RpcRequest| {
            let devices = testing.clone();
            async move {
                let config: SshDeviceHostConfig = payload(&request)?;
                let (service, ssh) = devices.parts().await;
                let summary = ssh.test(service, &config).await.map_err(fail)?;
                serde_json::to_value(summary).map_err(|error| RpcError::Die(error.to_string()))
            }
        });
        unary(app, &devices, "device.configure", configure);
        // Neither needs a host: they check a credential before one is saved.
        let checking = devices.needs.clone();
        app.unary("device.easAccount", move |request: RpcRequest| {
            let needs = checking.clone();
            async move {
                let input = payload(&request)?;
                let settings = needs.settings.get().current();
                let env = needs.host_env();
                let secrets = needs.secrets.get().map(|reader| &**reader);
                let (http, url) = (&needs.accounts, &needs.expo_url);
                accounts::eas_account(&env, http, url, &settings, secrets, input)
                    .await
                    .map_err(refused("DeviceEasAccountError"))
            }
        });
        let checking = devices.needs.clone();
        app.unary("device.simlockIdentity", move |request: RpcRequest| {
            let needs = checking.clone();
            async move {
                let input = payload(&request)?;
                let settings = needs.settings.get().current();
                let env = needs.host_env();
                let secrets = needs.secrets.get().map(|reader| &**reader);
                accounts::simlock_identity(&env, &needs.accounts, &settings, secrets, input)
                    .await
                    .map_err(refused("DeviceSimlockIdentityError"))
            }
        });
        let shells = app.wants::<dyn ThreadShells>();
        let folders = app.wants::<dyn ProjectFolders>();
        let opening = devices.clone();
        let (rows, projects) = (shells.clone(), folders.clone());
        app.unary("device.open", move |request: RpcRequest| {
            let devices = opening.clone();
            let (rows, projects) = (rows.clone(), projects.clone());
            async move {
                let input: OpenInput = payload(&request)?;
                let workspace_root = match ThreadId::try_from(input.thread_id.clone()) {
                    Ok(thread) => thread_workspace_root(rows.get(), projects.get(), &thread).await,
                    Err(_) => None,
                };
                let service = devices.get().await.clone();
                let session = service
                    .open(input, OpenContext { workspace_root })
                    .await
                    .map_err(fail)?;
                serde_json::to_value(session).map_err(|error| RpcError::Die(error.to_string()))
            }
        });
        unary(
            app,
            &devices,
            "device.close",
            |service, request| async move {
                service.close(payload(&request)?).await.map_err(fail)?;
                Ok(json!(null))
            },
        );
        unary(
            app,
            &devices,
            "device.shutdown",
            |service, request| async move {
                service.shutdown(payload(&request)?).await.map_err(fail)?;
                Ok(json!(null))
            },
        );
        unary(
            app,
            &devices,
            "device.detail",
            |service, request| async move { service.detail(payload(&request)?).await.map_err(fail) },
        );
        unary(
            app,
            &devices,
            "device.action",
            |service, request| async move { service.action(payload(&request)?).await.map_err(fail) },
        );

        app.provides::<dyn DeviceHostFilter>(Arc::new(Saved(devices.clone())));
        hub_routes(app, &devices);
        app.reactor(Arc::new(Closed(devices.clone())));
        for name in tools::NAMES {
            let tool = AgentTool {
                name,
                devices: devices.clone(),
                shells: shells.clone(),
                folders: folders.clone(),
            };
            add_tool(app, name, tool);
        }

        let started = devices.clone();
        app.on_start(Phase::Recover, move |_stop: CancellationToken| {
            let devices = started.clone();
            async move {
                shim::clear_launchers(&devices.needs.options.get().state_dir);
                Ok(())
            }
        });

        // Changes of the hosts in progress, which a server that stops waits for.
        let applying = TaskTracker::new();
        let watched = (devices.clone(), applying.clone());
        app.on_start(Phase::Background, move |stop: CancellationToken| {
            let (devices, applying) = watched.clone();
            async move {
                // Subscribed here so that no change between start and the first
                // poll of the task is missed.
                let mut changes = devices.needs.settings.get().changes();
                if devices.bills() {
                    let devices = devices.clone();
                    drop(applying.spawn(async move {
                        devices.get().await;
                    }));
                }
                tokio::spawn(stop.run_until_cancelled_owned(async move {
                    while changes.next().await.is_some() {
                        // Nothing to apply while nobody has asked for devices:
                        // the service reads the switches when it is made.
                        if devices.service.get().is_some() || devices.bills() {
                            let devices = devices.clone();
                            // A task of its own: the server's stop ends this
                            // loop, but must not leave a removed host half
                            // stopped, with what it leased still taken.
                            let applied = applying.spawn(async move {
                                let (service, ssh) = devices.parts().await;
                                service.sync_settings().await;
                                ssh.reconcile(service, &devices.needs.settings.get().current())
                                    .await;
                            });
                            if applied.await.is_err() {
                                tracing::warn!("could not apply the device host settings");
                            }
                        }
                    }
                }));
                Ok(())
            }
        });
        app.on_stop(move || {
            let (devices, applying) = (devices.clone(), applying.clone());
            async move {
                // Made here if nothing was asked: an agent daemon that a server
                // which crashed left behind is stopped by the next one to stop.
                // Making it only looks at files.
                let service = if devices.bills() {
                    devices.get().await
                } else {
                    devices.local().await
                };
                // Every stop hook after this one waits for it, and a host that
                // does not answer is not worth the server's leaving.
                applying.close();
                let stopping = futures_util::future::join(service.stop_helpers(), applying.wait());
                if tokio::time::timeout(STOP_LIMIT, stopping).await.is_err() {
                    tracing::warn!("gave up stopping what devices had started");
                }
                Ok(())
            }
        });
    }
}
