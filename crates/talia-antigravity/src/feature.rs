//! Puts the driver into the server's list. What an instance's adapter and its
//! entry in the provider list share is made once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::Value;
use talia_acp::session::{AcpAdapter, Host, Instance as Adapter};
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_claude_cli::process_env;
use talia_kernel::{Cause, DriverFactory, DriverList, Env, ProviderStatus};
use talia_model::ProviderInstanceId;
use talia_prims::SystemRandom;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::catalog::Catalog;
use crate::flavor::{Antigravity, DRIVER, catalog_file};
use crate::launch::Instance;
use crate::managed::{self, Runtimes};
use crate::spawner::{Leasing, Marked};
use crate::status::Status;

/// Adds Antigravity to the [`DriverList`].
pub struct AntigravityFeature;

impl Feature for AntigravityFeature {
    fn name(&self) -> &'static str {
        DRIVER
    }

    fn register(&self, app: &mut Registry) {
        let driver = Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            host: OnceLock::new(),
            catalogs: Mutex::default(),
            runtimes: Arc::default(),
        };
        // `talia-install` asks what of the managed runtime is in use.
        app.provides::<Runtimes>(Arc::clone(&driver.runtimes));
        app.slot::<DriverList>().0.push(Arc::new(driver));
    }
}

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    host: OnceLock<Host>,
    /// By instance and way to sign in.
    catalogs: Mutex<HashMap<(String, String), Arc<Catalog>>>,
    runtimes: Arc<Runtimes>,
}

impl Driver {
    fn host(&self) -> &Host {
        self.host.get_or_init(|| Host {
            env: (**self.env.get()).clone(),
            random: Arc::new(SystemRandom),
            spawner: Arc::new(Leasing {
                inner: Arc::new(Marked(Arc::clone(&self.env.get().uuids))),
                runtimes: Arc::clone(&self.runtimes),
            }),
            attachments_dir: self.options.get().state_dir.join("attachments"),
            mcp: self.mcp.get().cloned().unwrap_or_default(),
            continuations: self.continuations.get().cloned().unwrap_or_default(),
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
        let key = (id.to_string(), instance.auth_method.clone());
        let mut catalogs = self.catalogs.lock().unwrap_or_else(PoisonError::into_inner);
        let catalog = catalogs.entry(key).or_insert_with(|| {
            let file = catalog_file(&instance.profile);
            Arc::new(Catalog::open(file, &instance.auth_method))
        });
        Ok((Arc::new(instance), Arc::clone(catalog)))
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
        Ok(Some(Arc::new(Status {
            id: instance.to_string(),
            instance: own,
            catalog,
            spawner: Arc::clone(&host.spawner),
            clock: Arc::clone(&host.env.clock),
            runtimes: Arc::clone(&self.runtimes),
            found: Mutex::default(),
        })))
    }
}
