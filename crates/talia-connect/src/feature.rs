use std::sync::{Arc, OnceLock};

use talia_app::{Environment, Feature, Phase, Registry, ServerOptions};
use talia_auth::ConnectCodes;
use talia_kernel::{Env, SettingsReader};
use talia_prims::{Random, SystemRandom};
use tokio::sync::OnceCell;

use crate::asked::Asked;
use crate::files::Files;
use crate::http;

/// Answers the account service this server is linked with.
pub struct ConnectFeature {
    random: Arc<dyn Random>,
}

impl Default for ConnectFeature {
    fn default() -> Self {
        Self::new(Arc::new(SystemRandom))
    }
}

impl ConnectFeature {
    /// `random` makes this server's key: it has to be one nobody can guess.
    #[must_use]
    pub fn new(random: Arc<dyn Random>) -> Self {
        Self { random }
    }
}

/// What the routes work with, once the server has started.
#[derive(Clone, Default)]
pub(crate) struct Shared(Arc<OnceLock<Arc<Asked>>>);

impl Shared {
    /// # Panics
    ///
    /// Before the start hook ran; no request is answered then.
    #[allow(clippy::expect_used)]
    pub(crate) fn get(&self) -> Arc<Asked> {
        Arc::clone(self.0.get().expect("requests come after the start"))
    }
}

impl Feature for ConnectFeature {
    fn name(&self) -> &'static str {
        "connect"
    }

    fn register(&self, app: &mut Registry) {
        let options = app.needs::<ServerOptions>();
        let env = app.needs::<Env>();
        let codes = app.needs::<dyn ConnectCodes>();
        let environment = app.needs::<dyn Environment>();
        let settings = app.needs::<dyn SettingsReader>();
        let random = Arc::clone(&self.random);
        let shared = Shared::default();
        http::register(app, &shared);
        app.on_start(Phase::Configure, move |_| {
            let state_dir = options.get().state_dir.clone();
            let env = Env::clone(env.get());
            let (random, shared) = (Arc::clone(&random), shared.clone());
            let needs = (codes.clone(), environment.clone(), settings.clone());
            async move {
                let (folder, uuids) = (state_dir.clone(), Arc::clone(&env.uuids));
                let environment_id = tokio::task::spawn_blocking(move || {
                    talia_auth::environment_id(&folder, uuids.as_ref())
                });
                let (codes, environment, settings) = needs;
                let _ = shared.0.set(Arc::new(Asked {
                    files: Files::of(&state_dir),
                    environment_id: environment_id.await??,
                    env,
                    random,
                    codes,
                    environment,
                    settings,
                    key: OnceCell::new(),
                    pruned: Default::default(),
                }));
                Ok(())
            }
        });
    }
}
