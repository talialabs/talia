//! What `talia-maintenance` needs of the instances: the newest release for a
//! checked snapshot, and `server.updateProvider`.

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::future::join_all;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, Unary, Want};
use talia_claude::settings::{Variable, agent_env};
use talia_contracts::ProviderInstanceId;
use talia_kernel::{AgentDownloads, RunningProgram, Sessions};
use talia_maintenance::{Downloads, Instances, Maintenance, Program, Runner};

use crate::config::{CLAUDE, Instance};
use crate::registry::Providers;
use crate::rpc::Source;

pub const UPDATE: &str = "server.updateProvider";
const ANTIGRAVITY: &str = "antigravity";
const CODEX: &str = "codex";
const MUSE: &str = "muse";
/// The drivers whose programs talia knows how to update.
const UPDATABLE: [&str; 7] = [CLAUDE, CODEX, "opencode", "fx", "pi", ANTIGRAVITY, MUSE];

/// The server's downloads as `talia-maintenance` asks for them.
pub(crate) struct Downloaded(pub Want<dyn AgentDownloads>);

#[async_trait]
impl Downloads for Downloaded {
    async fn releases(&self, driver: &str) -> (Option<String>, Option<String>) {
        match self.0.get() {
            Some(downloads) => downloads.releases(driver).await,
            None => (None, None),
        }
    }

    async fn channel_release(&self, driver: &str) -> Option<String> {
        match self.0.get() {
            Some(downloads) => downloads.channel_release(driver).await,
            None => None,
        }
    }

    async fn install(
        &self,
        driver: &str,
        told: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), String> {
        match self.0.get() {
            Some(downloads) => downloads.install(driver, told).await,
            None => Err("This provider does not support one-click updates.".to_owned()),
        }
    }
}

/// The instance's program, when its driver's can be updated. `running` is the
/// program its driver took, where the settings name none.
pub(crate) fn program(
    host: &crate::Host,
    instance: &Instance,
    version: Option<String>,
    running: Option<RunningProgram>,
) -> Option<Program> {
    if !UPDATABLE.contains(&instance.driver()) {
        return None;
    }
    // Antigravity with a program named in the settings is updated by hand, as
    // upstream; which `agy` runs otherwise only its driver knows. So it is with
    // the Codex of an account whose login the server keeps: only the server's
    // own download is updated, never one of the person's.
    let setup_mode = instance.config("setupMode").and_then(Value::as_str);
    let running = match instance.driver() {
        ANTIGRAVITY => Some(running?),
        CODEX if setup_mode == Some("managed") => Some(running.filter(|it| it.downloaded)?),
        _ => None,
    };
    let variables: Vec<Variable> = serde_json::to_value(&instance.entry.environment)
        .and_then(serde_json::from_value::<Option<Vec<Variable>>>)
        .ok()
        .flatten()
        .unwrap_or_default();
    let home = host.home();
    let binary = instance.config("binaryPath").and_then(Value::as_str);
    let binary = binary.unwrap_or_default().trim();
    let binary = match binary.strip_prefix("~/") {
        _ if running.is_some() => String::new(),
        Some(rest) => home.join(rest).display().to_string(),
        None if binary.is_empty() && instance.driver() == CLAUDE => "claude".to_owned(),
        None if binary.is_empty() => instance.driver().to_owned(),
        None => binary.to_owned(),
    };
    let downloaded = running.as_ref().is_some_and(|running| running.downloaded);
    let binary = running.map_or(binary, |running| running.path.display().to_string());
    // An agent's own updater is run in the server's environment.
    let mut server = host.env.clone();
    talia_prims::app_image::strip(&mut server);
    // `makeMuseEnvironment`: an inherited key is dropped, and Muse does not
    // update itself but when it is told to.
    let mut own = host.env.clone();
    if instance.driver() == MUSE {
        own.retain(|name, _| !name.eq_ignore_ascii_case("META_API_KEY"));
        own.insert("MUSE_NO_AUTO_UPDATE".into(), "1".into());
    }
    // Claude's version is read in the state folder, the others' where the
    // server runs: a project's mise pin there is what they answered by.
    let folder = match instance.driver() {
        CLAUDE => host.state_dir.clone(),
        _ => std::env::current_dir().unwrap_or_else(|_| "/".into()),
    };
    Some(Program {
        folder,
        driver: instance.driver().to_owned(),
        binary,
        env: agent_env(&own, &[], &variables, &home),
        server,
        home,
        version,
        downloaded,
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

    async fn refresh(&self) -> Vec<Value> {
        self.providers.refresh(None).await
    }

    fn show(&self, instances: &[String], state: Option<Value>) {
        self.providers.show_update(instances, state.as_ref());
    }

    async fn after_update(&self, instance: &str) {
        self.providers.after_update(instance).await;
    }

    async fn check(&self, instance: &str) -> Option<Value> {
        // Never a check that ran already: it saw the program before the update.
        let list = self.providers.current();
        let of = |id: &str| list.iter().find(|it| it["instanceId"] == id);
        let driver = of(instance).map(|it| &it["driver"]);
        // Other instances can run the same program, or use the same server.
        let checked = { list.iter() }
            .filter(|it| Some(&it["driver"]) == driver && it["enabled"] == true)
            .filter_map(|it| it["instanceId"].as_str())
            .filter(|id| *id != instance)
            .chain([instance]);
        join_all(checked.map(|id| self.providers.account_changed(id))).await;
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

    fn incompatible(&self, driver: &str, version: &str) -> bool {
        let rated = self.providers.compatibility(driver, Some(version));
        rated.is_some_and(|it| it["status"] == "broken" || it["status"] == "unsupported")
    }

    fn recommends(&self, driver: &str, version: &str) -> bool {
        let rated = self.providers.compatibility(driver, Some(version));
        rated.is_some_and(|it| it["recommendedVersion"] == version && it["status"] == "supported")
    }

    fn keep(&self, instances: &[String]) {
        self.providers.keep_update(instances);
    }
}

/// The one runner of updates, built when first needed, as the providers are.
pub(crate) struct Updates {
    pub sessions: Want<dyn Sessions>,
    pub runner: std::sync::OnceLock<Arc<Runner>>,
}

impl Updates {
    pub(crate) fn runner(
        &self,
        maintenance: Arc<Maintenance>,
        providers: Arc<Providers>,
    ) -> &Arc<Runner> {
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

/// `server.updateProvider`.
pub(crate) struct Update {
    pub providers: Source,
    pub updates: Arc<Updates>,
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
        let runner = self.updates.runner(maintenance, providers);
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

    /// The Codex of an account whose login the server keeps is updated only
    /// when the server installed it: never one of the person's own, neither
    /// the one it was started from nor one that the settings or `PATH` name.
    #[test]
    fn of_a_kept_account_only_the_server_s_own_codex_can_be_updated() {
        let host = crate::Host::current("/nowhere".into());
        let settings = serde_json::from_value(json!({
            "providerInstances": {
                "kept": { "driver": "codex", "config": { "setupMode": "managed" } },
                "mine": { "driver": "codex", "config": {} },
            },
        }))
        .expect("settings read");
        let instances = crate::config::instances(&settings);
        let named = |id: &str| {
            let found = instances.iter().find(|one| one.id.as_str() == id);
            found.expect("the instance is configured")
        };
        let ran = |downloaded| {
            Some(RunningProgram {
                path: "/somewhere/bin/codex".into(),
                downloaded,
            })
        };
        let taken = |id: &str, running| {
            program(&host, named(id), None, running)
                .map(|program| (program.binary, program.downloaded))
        };
        let downloaded = ("/somewhere/bin/codex".to_owned(), true);
        assert_eq!(taken("kept", ran(true)), Some(downloaded));
        assert_eq!(taken("kept", ran(false)), None);
        assert_eq!(taken("kept", None), None);
        assert_eq!(taken("mine", None), Some(("codex".to_owned(), false)));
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
        let program = program(&host, claude.expect("an instance"), None, None).expect("a program");
        for env in [&program.server, &program.env] {
            assert_eq!(env.get(std::ffi::OsStr::new("APPIMAGE")), None);
            assert_eq!(env.get(std::ffi::OsStr::new("APPDIR")), None);
            let path = env[std::ffi::OsStr::new("PATH")].to_string_lossy();
            assert!(!path.contains(".mount_server"), "{path}");
        }
        assert_eq!(program.server[std::ffi::OsStr::new("PATH")], "/usr/bin");
    }
}
