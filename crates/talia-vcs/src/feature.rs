//! What this crate adds to the server.

use std::ffi::OsString;
use std::sync::{Arc, LazyLock};

use talia_app::{Feature, Need, Registry, ServerOptions};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{Env, SettingsReader};
use talia_store::Store;

use crate::broadcaster::Broadcaster;
use crate::leases::Leases;
use crate::rpc;
use crate::settings::ServerPolicy;
use crate::workflow::Workflow;

/// What the methods work with, once per server.
pub(crate) struct Services {
    pub workflow: Workflow,
    pub broadcaster: Broadcaster,
    pub leases: Arc<Leases>,
    pub store: Store,
}

/// Made at its first use: features get their services only after all have
/// registered.
#[derive(Clone)]
pub(crate) struct Shared(Arc<LazyLock<Services, Box<dyn FnOnce() -> Services + Send>>>);

impl Shared {
    pub fn get(&self) -> &Services {
        &self.0
    }
}

struct Needs {
    environment: Vec<(OsString, OsString)>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    store: Need<Store>,
    settings: Need<dyn SettingsReader>,
}

impl Needs {
    fn build(self) -> Services {
        let env = self.env.get();
        let store = self.store.get().as_ref().clone();
        let mut settings = GitSettings::new(self.environment.into_iter().collect());
        // A folder under the state directory never belongs to a repository
        // around it, say after `git init ~`.
        settings.ceiling = Some(self.options.get().base_dir.clone());
        let git = GitDriver::new(settings, Arc::clone(&env.uuids));
        let workflow = Workflow::new(git.with_clock(Arc::clone(&env.clock)));
        let leases = Arc::new(Leases::default());
        let policy = ServerPolicy {
            settings: Arc::clone(self.settings.get()),
            store: store.clone(),
        };
        let broadcaster = Broadcaster::new(
            workflow.clone(),
            Arc::clone(&env.clock),
            Arc::new(policy),
            Arc::clone(&leases),
        );
        Services {
            workflow,
            broadcaster,
            leases,
            store,
        }
    }
}

/// The `vcs.*` methods and the two streams of a folder's status.
pub struct VcsFeature {
    environment: Vec<(OsString, OsString)>,
}

impl VcsFeature {
    /// `environment` is what git and setup scripts run with.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
        }
    }
}

impl Default for VcsFeature {
    fn default() -> Self {
        Self::new(std::env::vars_os())
    }
}

impl Feature for VcsFeature {
    fn name(&self) -> &'static str {
        "vcs"
    }

    fn register(&self, app: &mut Registry) {
        let needs = Needs {
            environment: self.environment.clone(),
            options: app.needs::<ServerOptions>(),
            env: app.needs::<Env>(),
            store: app.needs::<Store>(),
            settings: app.needs::<dyn SettingsReader>(),
        };
        let services = Shared(Arc::new(LazyLock::new(Box::new(move || needs.build()))));
        rpc::register(app, &services);
    }
}
