//! What `talia-maintenance` needs of the instances: the newest release for a
//! checked snapshot, and `server.updateProvider`.

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, Unary, Want};
use talia_claude::settings::{Variable, agent_env, strip_app_image};
use talia_contracts::ProviderInstanceId;
use talia_kernel::Sessions;
use talia_maintenance::{Instances, Maintenance, Program, Runner};

use crate::config::{CLAUDE, Instance};
use crate::registry::Providers;
use crate::rpc::Source;

pub const UPDATE: &str = "server.updateProvider";
/// The drivers whose programs talia knows how to update.
const UPDATABLE: [&str; 3] = [CLAUDE, "codex", "opencode"];

/// The instance's program, when its driver's can be updated.
pub(crate) fn program(
    host: &crate::Host,
    instance: &Instance,
    version: Option<String>,
) -> Option<Program> {
    if !UPDATABLE.contains(&instance.driver()) {
        return None;
    }
    // An account whose login the server keeps runs the server's own Codex, or
    // borrows the person's: the button is not to update the person's.
    let setup_mode = instance.config("setupMode").and_then(Value::as_str);
    if instance.driver() == "codex" && setup_mode == Some("managed") {
        return None;
    }
    let variables: Vec<Variable> = serde_json::to_value(&instance.entry.environment)
        .and_then(serde_json::from_value::<Option<Vec<Variable>>>)
        .ok()
        .flatten()
        .unwrap_or_default();
    let home = host.home();
    let binary = instance.config("binaryPath").and_then(Value::as_str);
    let binary = binary.unwrap_or_default().trim();
    let binary = match binary.strip_prefix("~/") {
        Some(rest) => home.join(rest).display().to_string(),
        None if binary.is_empty() && instance.driver() == CLAUDE => "claude".to_owned(),
        None if binary.is_empty() => instance.driver().to_owned(),
        None => binary.to_owned(),
    };
    // An agent's own updater is run in the server's environment.
    let mut server = host.env.clone();
    strip_app_image(&mut server);
    Some(Program {
        driver: instance.driver().to_owned(),
        binary,
        env: agent_env(&host.env, &[], &variables, &home),
        server,
        home,
        version,
    })
}

fn ids(instances: &[String]) -> Vec<ProviderInstanceId> {
    let ids = instances.iter();
    ids.filter_map(|id| ProviderInstanceId::new(id.as_str()).ok())
        .collect()
}

struct Shown {
    providers: Arc<Providers>,
    sessions: Want<dyn Sessions>,
}

#[async_trait]
impl Instances for Shown {
    fn program(&self, instance: &str) -> Option<Program> {
        self.providers.program(instance)
    }

    fn enabled(&self) -> Vec<String> {
        self.providers.enabled()
    }

    fn configured(&self) -> Vec<String> {
        self.providers.configured()
    }

    fn hold(&self, instances: &[String]) -> Box<dyn Any + Send + Sync> {
        match self.sessions.get() {
            Some(sessions) => sessions.hold_instances(&ids(instances)),
            None => Box::new(()),
        }
    }

    async fn close_idle(&self, instances: &[String]) {
        if let Some(sessions) = self.sessions.get() {
            sessions.release_idle(&ids(instances)).await;
        }
    }

    fn list(&self) -> Vec<Value> {
        self.providers.current()
    }

    fn show(&self, instances: &[String], state: Option<Value>) {
        self.providers.show_update(instances, state.as_ref());
    }

    async fn check(&self, instance: &str) -> Option<Value> {
        // Never a check that ran already: it saw the program before the update.
        self.providers.account_changed(instance).await;
        let list = self.providers.current();
        list.into_iter()
            .find(|snapshot| snapshot["instanceId"] == instance)
    }

    async fn working(&self, instances: &[String]) -> bool {
        let Some(sessions) = self.sessions.get() else {
            return false;
        };
        sessions.at_work(&ids(instances)).await
    }
}

/// `server.updateProvider`. Built when first called, as the providers are.
pub(crate) struct Update {
    pub providers: Source,
    pub sessions: Want<dyn Sessions>,
    pub runner: std::sync::OnceLock<Arc<Runner>>,
}

impl Update {
    fn runner(&self, maintenance: Arc<Maintenance>, providers: Arc<Providers>) -> &Arc<Runner> {
        self.runner.get_or_init(|| {
            let clock = providers.clock();
            let shown = Shown {
                providers,
                sessions: self.sessions.clone(),
            };
            Runner::new(maintenance, Arc::new(shown), clock)
        })
    }
}

#[async_trait]
impl Unary for Update {
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let payload = &request.payload;
        let provider = payload["provider"].as_str().unwrap_or_default();
        // The instance of the driver's own name is its default one.
        let instance = payload["instanceId"].as_str().unwrap_or(provider);
        let failed = |reason: &str| {
            RpcError::Fail(json!({
                "_tag": "ServerProviderUpdateError",
                "provider": provider,
                "reason": reason,
            }))
        };
        let providers = (self.providers)();
        let unsupported = "This provider does not support one-click updates.";
        let maintenance = providers.maintenance().ok_or_else(|| failed(unsupported))?;
        let of_provider = providers
            .program(instance)
            .is_some_and(|program| program.driver == provider);
        if !of_provider {
            return Err(failed(unsupported));
        }
        let runner = self.runner(maintenance, providers);
        let target = payload["targetVersion"].as_str();
        // The update goes on when the client stops waiting.
        let providers = runner.update(instance, target).await.map_err(failed)?;
        Ok(json!({"providers": providers}))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_persons_codex_is_not_updated_for_an_account_the_server_keeps() {
        let host = crate::Host::current("/nowhere".into());
        let settings = serde_json::from_value(json!({
            "providerInstances": {
                "kept": { "driver": "codex", "config": { "setupMode": "managed" } },
                "mine": { "driver": "codex", "config": {} },
            },
        }))
        .expect("settings read");
        let updated = |id: &str| {
            let instances = crate::config::instances(&settings);
            let found = instances.iter().find(|one| one.id.as_str() == id);
            program(&host, found.expect("the instance is configured"), None).is_some()
        };
        assert!(!updated("kept"));
        assert!(updated("mine"));
    }

    /// `providerMaintenanceRunner.test.ts`: "runs without AppImage runtime".
    #[test]
    fn an_updater_does_not_see_the_appimage_the_server_runs_from() {
        let mut host = crate::Host::current("/nowhere".into());
        host.env = [
            ("HOME", "/nowhere"),
            ("APPIMAGE", "/nowhere/server.AppImage"),
            ("APPDIR", "/tmp/.mount_server"),
            ("PATH", "/tmp/.mount_server/usr/bin:/usr/bin"),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .into();
        let settings = serde_json::from_value(json!({})).expect("settings");
        let instances = crate::config::instances(&settings);
        let claude = instances.iter().find(|it| it.driver() == CLAUDE);
        let program = program(&host, claude.expect("an instance"), None).expect("a program");
        for env in [&program.server, &program.env] {
            assert_eq!(env.get(std::ffi::OsStr::new("APPIMAGE")), None);
            assert_eq!(env.get(std::ffi::OsStr::new("APPDIR")), None);
            let path = env[std::ffi::OsStr::new("PATH")].to_string_lossy();
            assert!(!path.contains(".mount_server"), "{path}");
        }
        assert_eq!(program.server[std::ffi::OsStr::new("PATH")], "/usr/bin");
    }
}
