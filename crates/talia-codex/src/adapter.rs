//! The driver as the server sees it: `CodexDriver.ts` and `makeCodexAdapter`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::{Cause, DriverFactory, ProviderStatus};
use talia_model::*;
use talia_provider::{
    AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, SelectionTransition,
};

use crate::helper::Helper;
use crate::host::{Host, StoppedCommands};
use crate::login::Logins;
use crate::session;
use crate::settings::{Instance, NOT_YET, parse_instance};
use crate::status::{Catalog, Models, Status};

pub(crate) const DRIVER: &str = "codex";

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from(DRIVER.to_owned()).expect("the name is not blank")
}

/// A protocol error, the kind upstream wraps its own findings in.
pub(crate) fn protocol(detail: impl Into<String>) -> AdapterError {
    AdapterError::Protocol {
        driver: driver(),
        detail: detail.into(),
        reason: None,
        payload: None,
        cause: None,
    }
}

/// `CodexProviderCapabilities`.
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

pub struct CodexFactory {
    host: Host,
    /// By instance. What a check finds, the adapter reads.
    models: Mutex<HashMap<ProviderInstanceId, Models>>,
    /// By instance. What a watch of its home finds, its sessions read.
    logins: Mutex<HashMap<ProviderInstanceId, Logins>>,
    stopped_commands: Arc<StoppedCommands>,
}

impl CodexFactory {
    fn models(&self, instance: &ProviderInstanceId) -> Models {
        let mut models = self.models.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(models.entry(instance.clone()).or_default())
    }

    fn logins(&self, instance: &ProviderInstanceId) -> Logins {
        let mut logins = self.logins.lock().unwrap_or_else(PoisonError::into_inner);
        logins.entry(instance.clone()).or_default().clone()
    }

    pub(crate) fn catalog(&self, instance: &ProviderInstanceId) -> Catalog {
        let models = self.models(instance);
        let models = models.read().unwrap_or_else(PoisonError::into_inner);
        models.clone()
    }

    pub(crate) fn host(&self) -> &Host {
        &self.host
    }

    pub(crate) fn instance(
        &self,
        id: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Instance, Cause> {
        let (settings, variables) = parse_instance(config).map_err(talia_kernel::cause)?;
        let Host {
            process_env: env,
            home,
            state_dir,
            ..
        } = &self.host;
        Ok(if settings.managed {
            Instance::managed(id, settings, &variables, env, home, state_dir)
        } else {
            Instance::new(settings, &variables, env, home)
        })
    }

    pub fn new(host: Host) -> Self {
        Self {
            host,
            models: Mutex::default(),
            logins: Mutex::default(),
            stopped_commands: Arc::default(),
        }
    }

    /// Told of commands stopped from outside; `stopped` is shared with whoever
    /// stops them.
    #[must_use]
    pub fn with_stopped_commands(mut self, stopped: Arc<StoppedCommands>) -> Self {
        self.stopped_commands = stopped;
        self
    }
}

impl DriverFactory for CodexFactory {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        let settings = self.instance(instance, config)?;
        // It would run with whatever login `codex` has by itself, which can be
        // another account's.
        if settings.settings.managed && self.host.managed.is_none() {
            return Err(talia_kernel::cause(NOT_YET));
        }
        // Its sessions put talia's own tools' questions to the person.
        self.host.mcp.approvals.shown_by(instance);
        Ok(Arc::new(CodexAdapter(Arc::new(Adapter {
            id: instance.clone(),
            driver: driver(),
            instance: settings,
            models: self.models(instance),
            logins: self.logins(instance),
            host: self.host.clone(),
            stopped_commands: Arc::clone(&self.stopped_commands),
        }))))
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::new(Status {
            ran: RwLock::default(),
            helper: Arc::new(Helper::new(Arc::clone(&self.host.env.clock))),
            logins: self.logins(instance),
            watch: OnceLock::new(),
            lingering: Mutex::default(),
            host: self.host.clone(),
            id: instance.clone(),
            instance: self.instance(instance, config)?,
            models: self.models(instance),
        })))
    }
}

/// What all sessions of an instance share.
pub(crate) struct Adapter {
    pub id: ProviderInstanceId,
    pub driver: ProviderDriverKind,
    pub instance: Instance,
    /// The models of the provider list, for the defaults of their options.
    models: Models,
    pub logins: Logins,
    pub host: Host,
    pub stopped_commands: Arc<StoppedCommands>,
}

impl Adapter {
    /// Whether its login is a ChatGPT subscription that is shared with this
    /// app. OpenAI refuses some of what Codex can do with one.
    pub fn shares(&self) -> bool {
        self.instance.settings.managed
    }

    pub fn models(&self) -> Arc<Vec<Value>> {
        let models = self.models.read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&models.models)
    }
}

struct CodexAdapter(Arc<Adapter>);

#[async_trait]
impl ProviderAdapter for CodexAdapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
    }

    fn continuation_key(&self) -> String {
        self.0.instance.continuation_key()
    }

    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(capabilities().clone())
    }

    /// `turnScopedSelectionTransition`: a turn starts with its own selection.
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(SelectionTransition::ApplyOnNextTurn)
    }

    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        session::open(Arc::clone(&self.0), &input).await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use talia_kernel::testing::CountingUuids;
    use talia_prims::ManualClock;

    use super::*;

    fn factory(home: &std::path::Path, spawn: crate::host::Spawn) -> CodexFactory {
        CodexFactory::new(Host {
            env: talia_kernel::Env {
                clock: Arc::new(ManualClock::at(0)),
                uuids: Arc::new(CountingUuids::default()),
            },
            process_env: Default::default(),
            home: home.into(),
            attachments_dir: home.join("attachments"),
            mcp: Default::default(),
            continuations: Default::default(),
            rate_limits: None,
            settings: None,
            reads: None,
            settings_writer: None,
            imported: None,
            managed: None,
            manifest: Arc::new(talia_claude::ClaudeModels::bundled()),
            state_dir: home.join("state"),
            spawn,
            scopes: Default::default(),
        })
    }

    #[tokio::test]
    async fn an_account_signed_in_elsewhere_is_not_run_with_the_login_of_codex() {
        let factory = factory("/nowhere".as_ref(), Arc::new(|_| panic!("nothing starts")));
        let id: ProviderInstanceId = serde_json::from_value(json!("codex_work")).unwrap();
        let config = |mode: &str| json!({"enabled": true, "config": {"setupMode": mode}});
        assert!(factory.adapter(&id, &config("existing")).is_ok());
        let error = factory.adapter(&id, &config("managed")).err().unwrap();
        assert!(error.to_string().contains("signed in"), "{error}");
        let status = factory.status(&id, &config("managed")).unwrap();
        let snapshot = status.unwrap().check(0).await;
        assert_eq!(snapshot["status"], "error");
    }

    /// The app-server a check starts gets the account's home; what is in the
    /// way of a link is told, and nothing starts.
    #[tokio::test]
    async fn an_account_with_a_home_of_its_own_runs_in_it() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let started = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&started);
        let factory = factory(
            home,
            Arc::new(move |command| {
                seen.lock().unwrap().push(command.clone());
                Err(talia_codex_client::Error::Spawn {
                    command: String::new(),
                    cause: Arc::new(std::io::Error::other("not in a test")),
                })
            }),
        );
        let id: ProviderInstanceId = serde_json::from_value(json!("codex_work")).unwrap();
        let config = json!({"enabled": true, "config": {"shadowHomePath": "~/.codex-work"}});
        let status = factory.status(&id, &config).unwrap().unwrap();
        std::fs::create_dir_all(home.join(".codex-work/sessions")).unwrap();
        let snapshot = status.check(0).await;
        let message = snapshot["message"].as_str().unwrap();
        assert!(
            message.contains("already exists and is not a symlink"),
            "{message}"
        );
        assert!(started.lock().unwrap().is_empty());

        std::fs::remove_dir(home.join(".codex-work/sessions")).unwrap();
        status.check(0).await;
        let command = started.lock().unwrap().pop().unwrap();
        let var = |name: &str| command.env[std::ffi::OsStr::new(name)].clone();
        assert_eq!(var("CODEX_HOME"), home.join(".codex-work"));
        assert_eq!(var("CODEX_SQLITE_HOME"), home.join(".codex"));
        assert!(
            command
                .args
                .iter()
                .any(|arg| arg.starts_with("marketplaces."))
        );
        let link = std::fs::read_link(home.join(".codex-work/sessions")).unwrap();
        assert_eq!(link, home.join(".codex/sessions"));
        let adapter = factory.adapter(&id, &config).unwrap();
        let shared = home.join(".codex").display().to_string();
        assert_eq!(adapter.continuation_key(), format!("codex:home:{shared}"));
    }
}
