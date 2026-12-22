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

    /// The `LC_ALL` for a git that reads file contents, when the server's own
    /// locale is not a UTF-8 one. Without that git takes a file as bytes:
    /// `\p{Greek}` finds nothing, and `\w`, `\b` and `-i` miss letters outside
    /// ASCII. Upstream leaves git the server's locale.
    pub(crate) fn utf8_locale(&self) -> Option<&'static str> {
        // The environment the driver was given.
        let named = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty());
        let utf8 = named.is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("utf-8") || value.contains("utf8")
        });
        (!utf8).then_some("C.UTF-8")
    }

    /// The outcome of a command, or `None` when it could not be run or failed
    /// without being allowed to (`Effect.orElseSucceed`).
    pub(crate) async fn attempt(&self, invoke: Invoke<'_>) -> Option<Done> {
        self.driver().run(invoke).await.ok()
    }
}
