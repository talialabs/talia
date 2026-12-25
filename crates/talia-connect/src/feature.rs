use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use talia_app::{Environment, Feature, HookError, Phase, Registry, ServerOptions};
use talia_auth::ConnectCodes;
use talia_kernel::{Env, SettingsReader};
use talia_prims::{Random, SystemRandom};
use talia_tunnel::Lent;
use tokio::sync::OnceCell;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::asked::Asked;
use crate::files::Files;
use crate::http;
use crate::keeper::Keeper;
use crate::link::Linker;
use crate::sign_in::SignIn;
use crate::web::Web;

/// Links this server as `talia connect` says, and answers the account service
/// it is linked with.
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

async fn keeper(
    asked: &Asked,
    options: &ServerOptions,
    lent: Arc<Lent>,
) -> Result<Keeper, HookError> {
    let (env, random) = (asked.env.clone(), Arc::clone(&asked.random));
    let web = Web::new(Arc::clone(&env.clock))?;
    Ok(Keeper {
        files: asked.files.clone(),
        own: talia_tunnel::Files::of(&options.state_dir),
        sign_in: SignIn {
            web: web.clone(),
            files: asked.files.clone(),
            env: env.clone(),
            random: Arc::clone(&random),
        },
        linker: Linker {
            web,
            env: env.clone(),
            key: Arc::clone(asked.key().await?),
            environment: asked.environment.clone(),
            environment_id: asked.environment_id.clone(),
            port: options.port,
        },
        lent,
        env,
        random,
    })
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
        let lent = app.needs::<Lent>();
        let random = Arc::clone(&self.random);
        let shared = Shared::default();
        http::register(app, &shared);
        let asked = shared.clone();
        let started = options.clone();
        app.on_start(Phase::Configure, move |_| {
            let state_dir = started.get().state_dir.clone();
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

        let running: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
        let stop = CancellationToken::new();
        let (task, token) = (Arc::clone(&running), stop.clone());
        app.on_start(Phase::Background, move |_| {
            let (asked, options) = (asked.get(), Arc::clone(options.get()));
            let (lent, task, token) = (Arc::clone(lent.get()), Arc::clone(&task), token.clone());
            async move {
                // Without it the server is as good as ever, but not linked.
                match keeper(&asked, &options, lent).await {
                    Ok(keeper) => {
                        let run = tokio::spawn(keeper.keep(token));
                        *task.lock().unwrap_or_else(PoisonError::into_inner) = Some(run);
                    }
                    Err(error) => tracing::error!(%error, "Talia Connect does not work"),
                }
                Ok(())
            }
        });
        app.on_stop(move || {
            stop.cancel();
            let run = running.lock();
            let run = run.unwrap_or_else(PoisonError::into_inner).take();
            async move {
                if let Some(run) = run {
                    run.await?;
                }
                Ok(())
            }
        });
    }
}
