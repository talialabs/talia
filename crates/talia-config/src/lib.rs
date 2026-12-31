//! What the web app asks for first: `subscribeServerConfig`,
//! `server.getConfig`, `server.probe` and `subscribeServerLifecycle`
//! (`ws.ts:2247-2909`, `serverLifecycleEvents.ts`).
//!
//! Features fill in their own fields through [`ConfigPart`]; until they do,
//! the config holds valid empty values.

mod config;
pub mod discovery;
mod lifecycle;

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{
    ConfigParts, Environment, EnvironmentCapabilities, Feature, HomeDoor, Need, Phase, Registry,
    RpcError, RpcRequest, ServedAddress, ServerOptions, ServerUpdates, WelcomeTargets,
};
use talia_kernel::{Env, LifecycleNotices};
use talia_prims::DateTimeUtc;

pub use crate::config::default_settings;
use crate::config::{Config, ConfigStream};
use crate::discovery::Discovery;
use crate::discovery::machine::{Machine, NoMachine, ThisMachine};
use crate::lifecycle::{Lifecycle, LifecycleStream};

/// What the config says about the computer and its user.
#[derive(Clone, Debug, Default)]
pub struct Host {
    pub hostname: Option<String>,
    pub home_directory: Option<String>,
}

impl Host {
    fn read() -> Self {
        let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .or_else(|_| std::fs::read_to_string("/etc/hostname"));
        #[cfg(target_os = "macos")]
        let hostname = hostname.or_else(|_| talia_mac::host_name());
        let hostname = hostname
            .ok()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        Self {
            hostname,
            home_directory: std::env::var("HOME").ok(),
        }
    }
}

pub struct ConfigFeature {
    host: Option<Host>,
    machine: Arc<dyn Machine>,
    private_network_only: bool,
}

impl Default for ConfigFeature {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfigFeature {
    #[must_use]
    pub fn new() -> Self {
        Self {
            host: None,
            machine: Arc::new(ThisMachine::default()),
            private_network_only: false,
        }
    }

    /// With a made-up computer and no network, for tests.
    #[must_use]
    pub fn with(host: Host) -> Self {
        Self::with_machine(host, Arc::new(NoMachine))
    }

    /// With a made-up computer and its network.
    #[must_use]
    pub fn with_machine(host: Host, machine: Arc<dyn Machine>) -> Self {
        Self {
            host: Some(host),
            machine,
            private_network_only: false,
        }
    }

    /// The server listens on every address without one being named
    /// (`--lan`): the private network of a cloud machine is not offered.
    #[must_use]
    pub fn private_network_only(mut self, yes: bool) -> Self {
        self.private_network_only = yes;
        self
    }
}

fn now(env: &Need<Env>) -> String {
    DateTimeUtc::now(env.get().clock.as_ref()).format_iso()
}

fn die(error: impl std::fmt::Display) -> RpcError {
    tracing::error!(%error, "could not build the server config");
    RpcError::Die(error.to_string())
}

impl Feature for ConfigFeature {
    fn name(&self) -> &'static str {
        "config"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .0
            .insert("connectionProbe".to_owned(), Value::Bool(true));
        app.slot::<ConfigParts>();
        let env = app.needs::<Env>();
        let config = Arc::new(Config {
            options: app.needs::<ServerOptions>(),
            env: env.clone(),
            environment: app.needs::<dyn Environment>(),
            parts: app.needs::<ConfigParts>(),
            host: self.host.clone().unwrap_or_default(),
            read_host: self.host.is_none(),
            found: tokio::sync::OnceCell::new(),
            discovery: Discovery::new(self.machine.clone(), self.private_network_only),
            served: app.wants::<dyn ServedAddress>(),
            home: app.wants::<dyn HomeDoor>(),
        });
        // The first client then does not wait for the check's timeout.
        if self.private_network_only {
            let config = config.clone();
            app.on_start(Phase::Background, move |_stop| {
                let config = config.clone();
                async move {
                    tokio::spawn(async move { config.discovery.on_cloud_vm().await });
                    Ok(())
                }
            });
        }

        let shared = config.clone();
        app.unary("server.getConfig", move |request: RpcRequest| {
            let config = shared.clone();
            async move {
                config.readable(&request.session, &request.payload)?;
                config
                    .current(&request.session, &request.payload, false)
                    .await
                    .and_then(config::encode)
                    .map_err(die)
            }
        });
        app.stream("subscribeServerConfig", ConfigStream(config));

        app.unary("server.probe", move |_request: RpcRequest| {
            let time = now(&env);
            async move { Ok(json!({ "serverTime": time })) }
        });

        let lifecycle = Arc::new(Lifecycle::default());
        app.provides::<dyn LifecycleNotices>(lifecycle.clone());
        app.stream(
            "subscribeServerLifecycle",
            LifecycleStream(lifecycle.clone()),
        );
        let options = app.needs::<ServerOptions>();
        let environment = app.needs::<dyn Environment>();
        let targets = app.wants::<dyn WelcomeTargets>();
        let env = app.needs::<Env>();
        let updates = app.wants::<dyn ServerUpdates>();
        app.on_start(Phase::Welcome, move |_stop| {
            let (lifecycle, options, environment, targets, env, updates) = (
                lifecycle.clone(),
                options.clone(),
                environment.clone(),
                targets.clone(),
                env.clone(),
                updates.clone(),
            );
            async move {
                let descriptor = environment.get().descriptor().await?;
                let cwd = options.get().cwd.to_string_lossy().into_owned();
                let project_name = cwd
                    .rsplit(['/', '\\'])
                    .map(talia_prims::js::trim)
                    .find(|segment| !segment.is_empty())
                    .unwrap_or("project")
                    .to_owned();
                let mut welcome = json!({
                    "environment": descriptor,
                    "cwd": cwd,
                    "projectName": project_name,
                });
                if let (Some(targets), Some(payload)) = (targets.get(), welcome.as_object_mut()) {
                    payload.extend(targets.targets().await);
                }
                lifecycle.publish("welcome", welcome)?;
                let mut ready = json!({ "at": now(&env), "environment": descriptor });
                // A client that asked for an update waits for this.
                if let Some(outcome) = updates.get().and_then(|updates| updates.outcome()) {
                    ready["updateOutcome"] = outcome;
                }
                lifecycle.publish("ready", ready)?;
                Ok(())
            }
        });
    }
}
