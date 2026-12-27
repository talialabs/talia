//! Puts the driver into the server's list. What an instance's adapter and its
//! entry in the provider list share is made once.

use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use async_trait::async_trait;
use indexmap::IndexMap;
use serde_json::Value;
use talia_acp::session::{AcpAdapter, Host, Instance as Adapter};
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Phase, Registry, ServerOptions, Want};
use talia_claude::ClaudeModels;
use talia_claude_cli::process_env;
use talia_kernel::{
    Cause, DriverFactory, DriverList, Env, ProviderSnapshots, ProviderStatus, Reads, TextGenerator,
    TextQuestion,
};
use talia_model::ProviderInstanceId;
use talia_prims::SystemRandom;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::catalog::{Catalog, Catalogs};
use crate::flavor::{Antigravity, DRIVER};
use crate::launch::Instance;
use crate::links::SignedIn;
use crate::managed::{self, Runtimes};
use crate::native_work;
use crate::spawner::{Leasing, Marked};
use crate::status::Status;
use crate::storage::Diagnosed;
use crate::text::Writing;
use crate::usage::{Account, Readings};
use crate::usage_probe::Probe;

/// Adds Antigravity to the [`DriverList`].
pub struct AntigravityFeature;

impl Feature for AntigravityFeature {
    fn name(&self) -> &'static str {
        DRIVER
    }

    fn register(&self, app: &mut Registry) {
        let catalogs = Arc::new(Catalogs::default());
        app.provides(Arc::clone(&catalogs));
        talia_acp::remember_program();
        let mut driver = Driver {
            me: Weak::new(),
            built: Mutex::default(),
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            scopes: app.wants::<AgentScopes>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
            host: OnceLock::new(),
            catalogs: Arc::clone(&catalogs),
            runtimes: Arc::default(),
            manifest: app.wants::<ClaudeModels>(),
            readings: Arc::default(),
        };
        let options = app.needs::<ServerOptions>();
        app.on_start(Phase::Recover, move |_| {
            Readings::sweep(&options.get().state_dir);
            async { Ok(()) }
        });
        let readings = Arc::clone(&driver.readings);
        app.on_stop(move || {
            let readings = Arc::clone(&readings);
            async move {
                readings.stop().await;
                Ok(())
            }
        });
        // `talia-install` asks what of the managed runtime is in use.
        app.provides::<Runtimes>(Arc::clone(&driver.runtimes));
        // What the helpers of a subagent did is in `agy`'s records only.
        let (reads, options) = (app.wants::<dyn Reads>(), app.needs::<ServerOptions>());
        app.unary("orchestration.getNativeChildWork", move |request| {
            let (reads, options) = (reads.get().map(Arc::clone), Arc::clone(options.get()));
            async move { native_work::answer(reads, &options.state_dir, request).await }
        });
        let driver = Arc::new_cyclic(|me| {
            driver.me = me.clone();
            driver
        });
        app.slot::<DriverList>().0.push(driver);
    }
}

struct Driver {
    /// For the writer of texts, which outlives the call that asks for it.
    me: Weak<Driver>,
    /// The instances as they were last read.
    built: Mutex<IndexMap<ProviderInstanceId, Arc<Instance>>>,
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    scopes: Want<AgentScopes>,
    snapshots: Want<dyn ProviderSnapshots>,
    host: OnceLock<Host>,
    catalogs: Arc<Catalogs>,
    runtimes: Arc<Runtimes>,
    manifest: Want<ClaudeModels>,
    readings: Arc<Readings>,
}

impl Driver {
    fn host(&self) -> &Host {
        self.host.get_or_init(|| Host {
            env: (**self.env.get()).clone(),
            random: Arc::new(SystemRandom),
            spawner: Arc::new(Diagnosed(Arc::new(SignedIn(Arc::new(Leasing {
                inner: Arc::new(Marked(Arc::clone(&self.env.get().uuids))),
                runtimes: Arc::clone(&self.runtimes),
            }))))),
            attachments_dir: self.options.get().state_dir.join("attachments"),
            mcp: self.mcp.get().cloned().unwrap_or_default(),
            continuations: self.continuations.get().cloned().unwrap_or_default(),
            scopes: AgentScopes::of(&self.scopes),
        })
    }

    fn read(
        &self,
        id: &ProviderInstanceId,
        config: &Value,
    ) -> Result<(Arc<Instance>, Arc<Catalog>), Cause> {
        let home = std::env::home_dir().unwrap_or_default();
        let state = &self.options.get().state_dir;
        let instance = Instance::read(id.as_str(), config, &process_env(), &home, state)
            .map_err(talia_kernel::cause)?
            .with_runtime(
                managed::directory(&self.options.get().base_dir),
                Arc::clone(&self.runtimes),
                Arc::clone(&self.host().env.clock),
            );
        let catalog = self.catalogs.of(id.as_str(), &instance);
        let instance = Arc::new(instance);
        self.built
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone(), Arc::clone(&instance));
        Ok((instance, catalog))
    }

    /// The writer of texts knows a built-in instance only as `null`: that one
    /// is used as it was last built.
    fn writing(&self, id: &ProviderInstanceId, config: &Value) -> Result<Writing, Cause> {
        let built = config.is_null().then(|| {
            let built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
            built.get(id).map(Arc::clone)
        });
        let (instance, catalog) = match built.flatten() {
            Some(instance) => {
                let catalog = self.catalogs.of(id.as_str(), &instance);
                (instance, catalog)
            }
            None => self.read(id, config)?,
        };
        let host = self.host();
        Ok(Writing {
            instance,
            catalog,
            spawner: Arc::clone(&host.spawner),
            clock: Arc::clone(&host.env.clock),
        })
    }
}

struct Writer(Weak<Driver>);

#[async_trait]
impl TextGenerator for Writer {
    fn writes(&self, driver: &str) -> bool {
        driver == DRIVER
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        let Some(driver) = self.0.upgrade() else {
            return Err("Antigravity text generation failed.".to_owned());
        };
        let writing = driver.writing(&question.selection.instance_id, &question.instance);
        let writing = writing.map_err(|error| error.to_string())?;
        writing.write(question).await
    }
}

impl DriverFactory for Driver {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        let (own, catalog) = self.read(instance, config)?;
        let host = self.host().clone();
        let flavor = Antigravity {
            instance: own,
            catalog,
            attachments_dir: host.attachments_dir.clone(),
            random: Arc::clone(&host.random),
            theirs: Default::default(),
        };
        Ok(Arc::new(Adapter(AcpAdapter::new(
            instance.clone(),
            Arc::new(flavor),
            host,
        ))))
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        let (own, catalog) = self.read(instance, config)?;
        let host = self.host();
        let probe = Probe {
            instance: Arc::clone(&own),
            spawner: Arc::clone(&host.spawner),
            clock: Arc::clone(&host.env.clock),
        };
        let account = Account::new(
            instance.to_string(),
            probe,
            Arc::clone(&catalog),
            self.snapshots.clone(),
            Arc::clone(&self.readings),
        );
        // A session that finds the login no good has the instance checked.
        let (snapshots, id) = (self.snapshots.clone(), instance.clone());
        catalog.on_lost_login(Arc::new(move || {
            let (Some(snapshots), Ok(runtime)) =
                (snapshots.get(), tokio::runtime::Handle::try_current())
            else {
                return;
            };
            let (snapshots, id) = (Arc::clone(snapshots), id.clone());
            runtime.spawn(async move { snapshots.refresh(&id).await });
        }));
        Ok(Some(Arc::new(Status {
            id: instance.to_string(),
            instance: own,
            catalog,
            account,
            spawner: Arc::clone(&host.spawner),
            clock: Arc::clone(&host.env.clock),
            runtimes: Arc::clone(&self.runtimes),
            found: Mutex::default(),
            manifest: self
                .manifest
                .get()
                .map_or_else(|| Arc::new(ClaudeModels::bundled()), Arc::clone),
        })))
    }

    fn text_generator(&self) -> Option<Arc<dyn TextGenerator>> {
        Some(Arc::new(Writer(self.me.clone())))
    }
}
