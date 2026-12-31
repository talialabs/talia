use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use talia_app::{
    AlwaysOn, Environment, EnvironmentCapabilities, Feature, HomeDoor, HomeWish, Need, Phase,
    Registry, ServerOptions, Want,
};
use talia_auth::{ConnectCodes, ConnectOutage, ConnectRights, SessionCheck};
use talia_kernel::{Env, RelayHooks, SettingsReader};
use talia_prims::{Random, SystemRandom};
use talia_tunnel::Lent;
use tokio::sync::OnceCell;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::asked::Asked;
use crate::client::{self, Clients};
use crate::files::Files;
use crate::home::AtHome;
use crate::hooks::Hooks;
use crate::http;
use crate::internet::{self, Internet};
use crate::keeper::Keeper;
use crate::link::Linker;
use crate::outage;
use crate::place::{NoPlace, Place};
use crate::reach::{Outside, Reach};
use crate::sign_in::SignIn;
use crate::signatures::{PushSignatures, Signatures};
use crate::waker::Waker;
use crate::web::{NoAnswer, Web};

/// Links this server as `talia connect` or an app says, and answers the account
/// service it is linked with.
pub struct ConnectFeature {
    random: Arc<dyn Random>,
    /// In place of the internet.
    outside: Option<Arc<dyn Outside>>,
    names: Option<Arc<Names>>,
    /// The account service that an app may link this server with.
    place: Result<Place, NoPlace>,
}

/// Gives a text with the commands of talia in it as they are called on this
/// machine, for data in this folder.
pub type Names = dyn Fn(&str, &Path) -> String + Send + Sync;

impl Default for ConnectFeature {
    /// With the account service that the environment names, or talia's own.
    fn default() -> Self {
        Self::new(Arc::new(SystemRandom)).of(Place::read(|name| std::env::var(name).ok()))
    }
}

impl ConnectFeature {
    /// `random` makes this server's key: it has to be one nobody can guess.
    #[must_use]
    pub fn new(random: Arc<dyn Random>) -> Self {
        Self {
            random,
            outside: None,
            names: None,
            place: Place::read(|_| None),
        }
    }

    /// An app may link this server with this account service, in place of talia's own.
    #[must_use]
    pub fn of(mut self, place: Result<Place, NoPlace>) -> Self {
        self.place = place;
        self
    }

    /// What a check says to do, and what an app shows for copying, names the commands by `names`.
    #[must_use]
    pub fn naming(mut self, names: Arc<Names>) -> Self {
        self.names = Some(names);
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

    /// None before the start hook ran, or when this machine cannot ask anybody.
    pub(crate) fn if_clients(&self) -> Option<Arc<Clients>> {
        self.0.get()?.clients.clone()
    }

    pub(crate) fn asked(&self) -> Arc<Asked> {
        Arc::clone(&self.parts().asked)
    }

    pub(crate) fn clients(&self) -> Option<Arc<Clients>> {
        self.parts().clients.clone()
    }
}

impl AlwaysOn for Shared {
    fn always_on(&self) -> Option<bool> {
        self.if_clients()?.reach.uptime.always_on()
    }
}

fn clients(
    asked: &Arc<Asked>,
    (auth, rights, home): (Need<dyn SessionCheck>, Want<dyn ConnectRights>, Arc<AtHome>),
    port: u16,
    lent: Arc<Lent>,
    outside: Option<Arc<dyn Outside>>,
    name: Box<dyn Fn(&str) -> String + Send + Sync>,
    service: Option<String>,
) -> Result<Clients, NoAnswer> {
    let web = Web::new(Arc::clone(&asked.env.clock))?;
    let trusted = talia_tls::client_config().map_err(|_| NoAnswer::NoCertificates)?;
    let afresh = internet::afresh(talia_net::connector(trusted));
    let afresh = Web::with(afresh, Arc::clone(&asked.env.clock));
    let here = outside.is_some();
    let outside = match outside {
        Some(outside) => outside,
        None => Arc::new(Internet::new(Arc::clone(&asked.env.clock))?),
    };
    let mut reach = Reach::new(asked.files.clone(), lent, asked.env.clone(), outside);
    reach.name = name;
    Ok(Clients {
        asked: Arc::clone(asked),
        auth,
        rights,
        linker: Arc::new(Linker {
            web,
            server: Arc::clone(asked),
            port,
        }),
        desk: Arc::default(),
        reach: Arc::new(reach),
        afresh,
        outage: crate::outage::Question::default(),
        preferring: tokio::sync::Mutex::default(),
        shuts: Arc::default(),
        home,
        here,
        service,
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
        reach: Arc::clone(&clients.reach),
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
        let rights = app.wants::<dyn ConnectRights>();
        let (random, outside) = (Arc::clone(&self.random), self.outside.clone());
        let names = self.names.clone();
        let service = match &self.place {
            Ok(place) => Some(place.service.clone()),
            Err(why) => {
                tracing::warn!("Talia Connect: no app can link this machine: {why}");
                None
            }
        };
        let home = Arc::new(AtHome::new(app.wants::<dyn HomeDoor>()));
        app.provides::<dyn HomeWish>(home.clone());
        let shared = Shared::default();
        http::register(app, &shared);
        client::register(app, &shared);
        app.provides::<dyn RelayHooks>(Arc::new(Hooks(shared.clone())));
        app.provides::<dyn AlwaysOn>(Arc::new(shared.clone()));
        app.provides::<dyn PushSignatures>(Arc::new(Signatures(shared.clone())));
        app.provides::<dyn ConnectOutage>(Arc::new(shared.clone()));
        app.slot::<EnvironmentCapabilities>()
            .announce(&outage::CAPABILITIES);
        let made = shared.clone();
        let (started, to_lend) = (options.clone(), lent.clone());
        app.on_start(Phase::Configure, move |_| {
            let (state_dir, port) = (started.get().state_dir.clone(), started.get().port);
            let auth = (auth.clone(), rights.clone(), Arc::clone(&home));
            let lent = Arc::clone(to_lend.get());
            let outside = outside.clone();
            let base_dir = started.get().base_dir.clone();
            let service = service.clone();
            let name: Box<dyn Fn(&str) -> String + Send + Sync> = match names.clone() {
                Some(names) => Box::new(move |text| names(text, &base_dir)),
                None => Box::new(str::to_owned),
            };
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
                let clients = clients(&asked, auth, port, lent, outside, name, service);
                let clients = clients.map(Arc::new);
                let clients = clients.inspect_err(|error| {
                    tracing::error!(%error, "Talia Connect does not work");
                });
                let clients = clients.ok();
                if let Some(clients) = &clients {
                    clients.reach.uptime.load().await;
                }
                let _ = shared.0.set(Parts { asked, clients });
                Ok(())
            }
        });

        let running: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
        let stop = CancellationToken::new();
        let (task, token) = (Arc::clone(&running), stop.clone());
        app.on_start(Phase::Background, move |_| {
            let watching = outage::watch(made.clone(), token.clone());
            let (clients, options) = (made.clients(), Arc::clone(options.get()));
            let (lent, task, token) = (Arc::clone(lent.get()), Arc::clone(&task), token.clone());
            async move {
                // Ends with the token alone: it holds nothing that has to be put away.
                tokio::spawn(watching);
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
                    let (files, clock) = (&clients.asked.files, clients.asked.env.clock.as_ref());
                    let home = clients.home.watch(files, clock, token.clone());
                    tokio::join!(keeper.keep(token), stop.run_until_cancelled(watched), home);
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
