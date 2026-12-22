//! The server's `git`, made at its first use: a feature gets its services
//! only after all features have registered.

use std::sync::{Arc, OnceLock};

use talia_app::{Need, ServerOptions};
use talia_git::{Done, GitDriver, GitSettings, Invoke};
use talia_kernel::Env;

#[derive(Clone)]
pub(crate) struct Git {
    env: Need<Env>,
    options: Need<ServerOptions>,
    driver: Arc<OnceLock<GitDriver>>,
}

impl Git {
    pub(crate) fn new(env: Need<Env>, options: Need<ServerOptions>) -> Self {
        Self {
            env,
            options,
            driver: Arc::default(),
        }
    }

    pub(crate) fn driver(&self) -> &GitDriver {
        self.driver.get_or_init(|| {
            let env = self.env.get();
            let mut settings = GitSettings::new(std::env::vars_os().collect());
            // A folder under the state directory never belongs to a repository
            // around it, say after `git init ~`.
            settings.ceiling = Some(self.options.get().base_dir.clone());
            GitDriver::new(settings, Arc::clone(&env.uuids)).with_clock(Arc::clone(&env.clock))
        })
    }

    /// The outcome of a command, or `None` when it could not be run or failed
    /// without being allowed to (`Effect.orElseSucceed`).
    pub(crate) async fn attempt(&self, invoke: Invoke<'_>) -> Option<Done> {
        self.driver().run(invoke).await.ok()
    }
}
