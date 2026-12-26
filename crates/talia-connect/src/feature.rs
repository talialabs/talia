use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use talia_app::{Environment, Feature, Need, Phase, Registry, ServerOptions, Want};
use talia_auth::{ConnectCodes, ConnectRights, SessionCheck};
use talia_kernel::{Env, RelayHooks, SettingsReader};
use talia_prims::{Random, SystemRandom};
use talia_tunnel::Lent;
use tokio::sync::OnceCell;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::asked::Asked;
use crate::called;
use crate::client::{self, Clients};
use crate::files::Files;
use crate::hooks::Hooks;
use crate::http;
use crate::internet::Internet;
use crate::keeper::Keeper;
use crate::link::Linker;
use crate::reach::{Outside, Reach};
use crate::sign_in::SignIn;
use crate::waker::Waker;
use crate::web::{NoAnswer, Web};

/// Links this server as `talia connect` or an app says, and answers the account
/// service it is linked with.
pub struct ConnectFeature {
    random: Arc<dyn Random>,
    /// In place of the internet.
    outside: Option<Arc<dyn Outside>>,
    /// The file of this program and the person's home folder, to say how it is called.
    program: Option<(PathBuf, PathBuf)>,
}

impl Default for ConnectFeature {
    /// Call it at the start: an update puts another file in this one's place.
    fn default() -> Self {
        let program = std::env::current_exe().and_then(|program| program.canonicalize());
        Self {
            program: program.ok().zip(std::env::home_dir()),
            ..Self::new(Arc::new(SystemRandom))
        }
    }
}

impl ConnectFeature {
    /// `random` makes this server's key: it has to be one nobody can guess.
    #[must_use]
    pub fn new(random: Arc<dyn Random>) -> Self {
        Self {
            random,
            outside: None,
            program: None,
        }
    }

    /// For tests: this program is `program`, and the person's home folder is `home`.
    #[must_use]
    pub fn called(mut self, program: PathBuf, home: PathBuf) -> Self {
        self.program = Some((program, home));
        self
    }

    /// For tests: checks of the tunnel ask `outside` and never the internet, and
    /// an app may bring a link with an account service on this machine.
    #[must_use]
    pub fn on_this_machine(mut self, outside: Arc<dyn Outside>) -> Self {
        self.outside = Some(outside);
        self
    }
}

struct Parts {
    asked: Arc<Asked>,
    /// None when this machine cannot ask anybody anything.
    clients: Option<Arc<Clients>>,
}

/// What the routes work with, once the server has started.
#[derive(Clone, Default)]
pub(crate) struct Shared(Arc<OnceLock<Parts>>);

impl Shared {
    /// # Panics
    ///
    /// Before the start hook ran; no request is answered then.
    #[allow(clippy::expect_used)]
    fn parts(&self) -> &Parts {
        self.0.get().expect("requests come after the start")
    }

    /// None before the start hook ran.
    pub(crate) fn if_started(&self) -> Option<Arc<Asked>> {
        self.0.get().map(|parts| Arc::clone(&parts.asked))
    }

    pub(crate) fn asked(&self) -> Arc<Asked> {
        Arc::clone(&self.parts().asked)
    }

    pub(crate) fn clients(&self) -> Option<Arc<Clients>> {
        self.parts().clients.clone()
    }
}

fn clients(
    asked: &Arc<Asked>,
    (auth, rights): (Need<dyn SessionCheck>, Want<dyn ConnectRights>),
    command: Option<String>,
    port: u16,
    lent: Arc<Lent>,
    outside: Option<Arc<dyn Outside>>,
) -> Result<Clients, NoAnswer> {
    let web = Web::new(Arc::clone(&asked.env.clock))?;
    let here = outside.is_some();
    let outside = match outside {
        Some(outside) => outside,
        None => Arc::new(Internet::new(Arc::clone(&asked.env.clock))?),
    };
    Ok(Clients {
        asked: Arc::clone(asked),
        auth,
        rights,
        command,
        linker: Arc::new(Linker {
            web,
            server: Arc::clone(asked),
            port,
        }),
        desk: Arc::default(),
        reach: Arc::new(Reach::new(
            asked.files.clone(),
            lent,
            asked.env.clone(),
            outside,
        )),
        preferring: tokio::sync::Mutex::default(),
        here,
    })
}

fn keeper(clients: &Clients, options: &ServerOptions, lent: Arc<Lent>) -> Keeper {
    let asked = &clients.asked;
    let (env, random) = (asked.env.clone(), Arc::clone(&asked.random));
    Keeper {
        files: asked.files.clone(),
        own: talia_tunnel::Files::of(&options.state_dir),
        sign_in: SignIn {
            web: clients.linker.web.clone(),
            files: asked.files.clone(),
            env: env.clone(),
            random: Arc::clone(&random),
        },
        linker: Arc::clone(&clients.linker),
        desk: Arc::clone(&clients.desk),
        lent,
        env,
        random,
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
        let lent = app.needs::<Lent>();
        let auth = app.needs::<dyn SessionCheck>();
        let (rights, program) = (app.wants::<dyn ConnectRights>(), self.program.clone());
        let (random, outside) = (Arc::clone(&self.random), self.outside.clone());
        let shared = Shared::default();
        http::register(app, &shared);
        client::register(app, &shared);
        app.provides::<dyn RelayHooks>(Arc::new(Hooks(shared.clone())));
        let made = shared.clone();
        let (started, to_lend) = (options.clone(), lent.clone());
        app.on_start(Phase::Configure, move |_| {
            let (state_dir, port) = (started.get().state_dir.clone(), started.get().port);
            let (auth, lent) = ((auth.clone(), rights.clone()), Arc::clone(to_lend.get()));
            let command = { program.as_ref() }.and_then(|(program, home)| {
                called::command(program, home, &started.get().base_dir)
            });
            let outside = outside.clone();
            let env = Env::clone(env.get());
            let (random, shared) = (Arc::clone(&random), shared.clone());
            let needs = (codes.clone(), environment.clone(), settings.clone());
            async move {
                let (folder, uuids) = (state_dir.clone(), Arc::clone(&env.uuids));
                let environment_id = tokio::task::spawn_blocking(move || {
                    talia_auth::environment_id(&folder, uuids.as_ref())
                });
                let (codes, environment, settings) = needs;
                let asked = Arc::new(Asked {
                    files: Files::of(&state_dir),
                    environment_id: environment_id.await??,
                    env,
                    random,
                    codes,
                    environment,
                    settings,
                    key: OnceCell::new(),
                    pruned: Default::default(),
                });
                // Without it the server is as good as ever, but not linked.
                let clients = clients(&asked, auth, command, port, lent, outside);
                let clients = clients.map(Arc::new);
                let clients = clients.inspect_err(|error| {
                    tracing::error!(%error, "Talia Connect does not work");
                });
                let _ = shared.0.set(Parts {
                    asked,
                    clients: clients.ok(),
                });
                Ok(())
            }
        });

        let running: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
        let stop = CancellationToken::new();
        let (task, token) = (Arc::clone(&running), stop.clone());
        app.on_start(Phase::Background, move |_| {
            let (clients, options) = (made.clients(), Arc::clone(options.get()));
            let (lent, task, token) = (Arc::clone(lent.get()), Arc::clone(&task), token.clone());
            async move {
                let Some(clients) = clients else {
                    return Ok(());
                };
                let waker = Waker {
                    linker: Arc::clone(&clients.linker),
                    lent: Arc::clone(&lent),
                };
                let keeper = keeper(&clients, &options, lent);
                let run = tokio::spawn(async move {
                    let watched = async { tokio::join!(clients.reach.watch(), waker.watch()) };
                    let stop = token.clone();
                    tokio::join!(keeper.keep(token), stop.run_until_cancelled(watched));
                });
                *task.lock().unwrap_or_else(PoisonError::into_inner) = Some(run);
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
