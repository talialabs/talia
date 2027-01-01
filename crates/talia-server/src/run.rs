//! One server from start to stop.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use talia_app::{
    App, Desktop, DevWeb, Feature, HomeDoor as _, HomeWish, Phase, Problems, PublicHost, Registry,
    ServerOptions, StartHook,
};
use talia_auth::{SessionCheck, StartupPairing};
use talia_host::Exports;
use talia_kernel::Env;
use talia_prims::{Clock, SystemClock, SystemRandom, Uuids, descriptors, timeout};
use talia_service::Serves;
use talia_store::{StateDir, Store};
use talia_tailscale::policy::{Places, denial};
use talia_tailscale::serve::Publication;
use talia_tailscale::{Serving, Tailscale};
use talia_web::BrowserSpans;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::access;
use crate::before;
use crate::core::Core;
use crate::deadline::Bodies;
use crate::front::{self, Stage, StageSender};
use crate::home::{self, Home};
use crate::methods::{self, MethodLog};
use crate::options::{DEFAULT_PORT, Options, Port, create_folders};
use crate::private_network::{self, Rule};
use crate::runtime_state::Published;
use crate::serving::{self, Capacity};
use crate::stopping::Stopping;
use crate::test_session::TestSession;
use crate::tracefile::{Recorder, Traces};
use crate::ws::{self, Socket};
use crate::{features::features, watch as intervals};

/// What `--tailscale-serve` published, beside the data (`talia_tailscale::clear`).
const SERVE_NOTE: &str = "tailscale-serve.json";
/// How long a stopping server waits for its sockets to have said goodbye.
const SOCKETS_CLOSE: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Upstream's exit code 78 tells a supervisor not to try again.
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error("The features do not fit together: {0}")]
    Features(#[from] Problems),
    #[error("These methods do not match the contract: {}", .0.join(", "))]
    Methods(Vec<String>),
    #[error("Could not listen on {address}: {source}")]
    Listen {
        address: String,
        source: std::io::Error,
    },
    #[error("Starting {feature} failed: {source}")]
    Start {
        feature: &'static str,
        source: talia_app::HookError,
    },
    #[error(
        "The ownership lock server-owner.sqlite was deleted or replaced, so another server may \
         use this data directory. Stop any other server that uses it, then start this one again."
    )]
    OwnershipLost,
    #[error("Could not write server-runtime.json, which says that the server is ready: {0}")]
    Publish(std::io::Error),
    #[error(transparent)]
    Folders(#[from] anyhow::Error),
}

impl Error {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Store(talia_store::Error::ServerAlreadyRunning(_)) => 78,
            _ => 1,
        }
    }
}

/// What assembling the features needs besides [`Core`].
pub(crate) struct Assembled {
    pub app: App,
    pub sessions: Arc<dyn SessionCheck>,
    /// None with a test session.
    pairing: Option<Arc<dyn StartupPairing>>,
    pub public: Arc<dyn PublicHost>,
    /// Whether the account's devices are let in at home. None without Talia Connect.
    home: Option<Arc<dyn HomeWish>>,
    /// Takes what the trace file gets.
    exports: Exports,
    /// The web app's own spans, for the trace file and the collector.
    spans: BrowserSpans,
}

/// Connects `features`. Fails with everything that is wrong at once.
pub(crate) fn assemble(
    features: &[Box<dyn Feature>],
    test_session: bool,
) -> Result<Assembled, Error> {
    struct Transport;
    impl Feature for Transport {
        fn name(&self) -> &'static str {
            "/ws"
        }
        fn register(&self, _: &mut Registry) {}
    }
    let mut registry = Registry::new();
    for feature in features {
        registry.add(&**feature);
    }
    registry.add(&Transport);
    let sessions = registry.needs::<dyn SessionCheck>();
    let pairing = (!test_session).then(|| registry.needs::<dyn StartupPairing>());
    let public = registry.needs::<dyn PublicHost>();
    let home = registry.wants::<dyn HomeWish>();
    let exports = registry.slot::<Exports>().clone();
    let spans = registry.slot::<BrowserSpans>().clone();
    let app = registry.finish()?;
    let misfits = app.rpc.misfits();
    if !misfits.is_empty() {
        return Err(Error::Methods(misfits));
    }
    Ok(Assembled {
        app,
        sessions: Arc::clone(sessions.get()),
        pairing: pairing.map(|pairing| Arc::clone(pairing.get())),
        public: Arc::clone(public.get()),
        home: home.get().cloned(),
        exports,
        spans,
    })
}

/// The machine's clock and random numbers.
pub fn system_env() -> Env {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new());
    Env {
        uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), Arc::clone(&clock))),
        clock,
    }
}

/// Runs a server until `shutdown` resolves.
pub async fn run(options: Options, shutdown: impl Future<Output = ()>) -> Result<(), Error> {
    let env = system_env();
    let mut shutdown = std::pin::pin!(shutdown);
    create_folders(&options.server)?;
    let state = StateDir::new(&options.server.state_dir);
    tokio::select! {
        () = before::let_go(&*env.clock, &state) => {}
        () = shutdown.as_mut() => return Ok(()),
    }

    let (stage, stages) = watch::channel(Stage::Opening(None));
    let stage: StageSender = Arc::new(stage);
    let opening = tokio::spawn(open_store(
        options.server.clone(),
        Arc::clone(&stage),
        Owner::Server,
    ));
    let mut opening = std::pin::pin!(opening);

    // The first migration, or the open database, shows that this server owns
    // the folder. Only then may it take the port.
    let mut migrating = stages.clone();
    let mut opened = None;
    tokio::select! {
        store = &mut opening => opened = Some(joined(store)?),
        _ = migrating.changed() => {}
    }
    let host = options.server.host.as_deref();
    let listening = async {
        if options.service {
            listen_when_there(&*env.clock, host, options.port).await
        } else {
            listen(host, options.port).await
        }
    };
    let listener = tokio::select! {
        listener = listening => listener,
        () = shutdown.as_mut() => {
            let store = match opened {
                Some(store) => store,
                None => joined(opening.await)?,
            };
            store.close().await;
            return Ok(());
        }
    };
    let listener = match listener {
        Ok(listener) => listener,
        Err(error) => {
            if let Some(store) = opened {
                store.close().await;
            }
            return Err(error);
        }
    };
    let mut server = options.server;
    let publication = options.tailscale_serve.map(|serve_port| Publication {
        url_host: loopback_url_host(listener.address),
        local_port: listener.port,
        serve_port,
        note: server.state_dir.join(SERVE_NOTE),
    });
    // Upstream's server does not start then. A service would try for ever.
    let publication = match publication {
        Some(_) if let Some(why) = denial(&Places::default(), &*env.clock).await => {
            tracing::warn!("Tailscale Serve left off; {why}");
            None
        }
        publication => publication,
    };
    server.port = listener.port;
    let origin = front::origin(server.host.as_deref(), server.port);
    let private = options.private_network_only;
    let capacity = Capacity::of(descriptors::limit());
    // Whoever says where the server listens has decided who reaches it.
    let is_default = server.host.is_none() && !private && options.dev.is_none();
    let is_default = is_default && options.desktop.is_none() && options.test_session.is_none();
    let app = front::service(stages, Bodies::new(Arc::clone(&env.clock), capacity.bodies));
    let http = serving::start(
        listener.socket,
        private.then_some(private_network::accepts as Rule),
        app.clone(),
        capacity,
        Arc::clone(&env.clock),
    );
    tracing::info!("listening on {origin}");
    if server.static_dir.is_none() {
        tracing::info!(
            "there is no web app beside talia and no --static-dir: serving only the API"
        );
    }

    // Migrations are not interrupted: each is a transaction, but the next
    // start would only have to begin again.
    let store = match opened {
        Some(store) => store,
        None => joined(opening.await)?,
    };
    let running = Running {
        recorder: options.recorder,
        server: Arc::new(server),
        store,
        env,
        stage,
        stop: CancellationToken::new(),
        sockets_stop: CancellationToken::new(),
        sockets: TaskTracker::new(),
        log: Arc::new(MethodLog::default()),
        headless: options.headless,
        service: options.service,
        has_port: matches!(options.port, Port::Fixed(port) if port != 0),
        private_network_only: private,
        app,
        home: Arc::new(Home::new(is_default)),
        publication,
        log_requests: options.log_requests,
        dev: options.dev,
        desktop: options.desktop,
    };
    let result = running
        .serve(options.test_session, &origin, shutdown.as_mut())
        .await;
    running.store.close().await;
    http.abort();
    if let Some(missing) = running.log.summary() {
        tracing::warn!(target: "methods", "clients called methods that are missing: {missing}");
    }
    tracing::info!("stopped");
    result
}

/// Who opens the data.
#[derive(Clone, Copy)]
pub(crate) enum Owner {
    Server,
    Command,
}

fn joined(
    opened: Result<talia_store::Result<Store>, tokio::task::JoinError>,
) -> Result<Store, Error> {
    match opened {
        Ok(store) => Ok(store?),
        Err(panic) => std::panic::resume_unwind(panic.into_panic()),
    }
}

pub(crate) async fn open_store(
    server: ServerOptions,
    stage: StageSender,
    owner: Owner,
) -> talia_store::Result<Store> {
    let mut store = talia_store::Options::new(StateDir::new(&server.state_dir));
    // Only a server records this machine as the data's: a command holds it
    // briefly, and others of a shared home would take it for a server.
    store.hostname = matches!(owner, Owner::Server).then(|| {
        rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned()
    });
    let copying = Arc::clone(&stage);
    store.backup = Some(Box::new(move |what| {
        tracing::info!("{what}");
        // A copy takes a while: the listener can be there for it.
        copying.send_replace(Stage::Opening(None));
    }));
    store.progress = Box::new(move |progress| {
        stage.send_replace(Stage::Opening(Some(progress.into())));
    });
    if let Some(old) = talia_import::left_aside(&server.state_dir) {
        tracing::warn!(
            "{} has no database, and {} has one: an import with --replace that was stopped half \
             way leaves it so. To have that data back, stop talia, move the first away and rename \
             the second to it.",
            server.state_dir.display(),
            old.display()
        );
    }
    Store::open(store).await
}

struct Listener {
    socket: TcpListener,
    address: IpAddr,
    port: u16,
}

/// `loopbackUrlHostForAddress`: how this machine reaches what it listens on,
/// as a URL names it.
fn loopback_url_host(address: IpAddr) -> String {
    match address {
        address if address.is_unspecified() => Ipv4Addr::LOCALHOST.to_string(),
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => format!("[{address}]"),
    }
}

async fn listen(host: Option<&str>, port: Port) -> Result<Listener, Error> {
    // Node listens on every address for an empty host.
    let address = match host {
        None => IpAddr::from(Ipv4Addr::LOCALHOST),
        Some("") => IpAddr::from(Ipv6Addr::UNSPECIFIED),
        Some(host) => match host.parse() {
            Ok(address) => address,
            Err(_) => resolve(host).await?,
        },
    };
    let bind = async |port| -> std::io::Result<Listener> {
        let socket = TcpListener::bind((address, port)).await?;
        let port = socket.local_addr()?.port();
        Ok(Listener {
            socket,
            address,
            port,
        })
    };
    let (first, second) = match port {
        Port::Fixed(port) => (port, None),
        Port::Automatic => (DEFAULT_PORT, Some(0)),
    };
    let mut bound = bind(first).await;
    if let (Err(error), Some(second)) = (&bound, second)
        && error.kind() == std::io::ErrorKind::AddrInUse
    {
        bound = bind(second).await;
    }
    bound.map_err(|source| Error::Listen {
        address: SocketAddr::from((address, first)).to_string(),
        source,
    })
}

/// [`listen`] for a server that starts with the machine, maybe before the
/// network that `host` belongs to, as with a VPN, or before its name is known.
async fn listen_when_there(
    clock: &dyn Clock,
    host: Option<&str>,
    port: Port,
) -> Result<Listener, Error> {
    const AGAIN: Duration = Duration::from_secs(2);
    let mut told = false;
    loop {
        match listen(host, port).await {
            Err(Error::Listen { address, source })
                if source.kind() == std::io::ErrorKind::AddrNotAvailable
                    // What the system says of a name it cannot look up has no
                    // number, unlike what it says of an address.
                    || source.raw_os_error().is_none() =>
            {
                if !told {
                    tracing::warn!(
                        "waiting for the address {address}: this machine has it not yet"
                    );
                    told = true;
                }
                clock.sleep(AGAIN).await;
            }
            listened => return listened,
        }
    }
}

async fn resolve(host: &str) -> Result<IpAddr, Error> {
    let failed = |source| Error::Listen {
        address: host.to_owned(),
        source,
    };
    let found = tokio::net::lookup_host((host, 0)).await.map_err(failed)?;
    found
        .map(|address| address.ip())
        .next()
        .ok_or_else(|| failed(std::io::ErrorKind::AddrNotAvailable.into()))
}

/// A server that owns its folder and its port.
struct Running {
    server: Arc<ServerOptions>,
    store: Store,
    env: Env,
    stage: StageSender,
    /// The start hooks' token.
    stop: CancellationToken,
    sockets_stop: CancellationToken,
    sockets: TaskTracker,
    log: Arc<MethodLog>,
    headless: bool,
    service: bool,
    /// Somebody chose the port.
    has_port: bool,
    private_network_only: bool,
    /// What the listener serves.
    app: Router,
    /// The port for the account's devices at home.
    home: Arc<Home>,
    /// `--tailscale-serve`.
    publication: Option<Publication>,
    /// The log's way into the trace file.
    recorder: Recorder,
    /// `--log-websocket-events`.
    log_requests: bool,
    /// `--dev-url`.
    dev: Option<Arc<DevWeb>>,
    /// `--mode desktop`.
    desktop: Option<Arc<Desktop>>,
}

type Start = (Phase, &'static str, StartHook);

impl Running {
    async fn serve(
        &self,
        test_session: Option<String>,
        origin: &str,
        mut shutdown: std::pin::Pin<&mut impl Future<Output = ()>>,
    ) -> Result<(), Error> {
        let core = Core {
            options: Arc::clone(&self.server),
            dev: self.dev.clone(),
            desktop: self.desktop.clone(),
            store: self.store.clone(),
            env: self.env.clone(),
            home: self.home.clone(),
        };
        let serves = match self.service {
            _ if self.desktop.is_some() || self.dev.is_some() => Serves::Nobody,
            true => Serves::Service,
            false => crate::service::started_by_hand(self.server.no_browser, self.has_port),
        };
        let mut features = features(self.private_network_only, serves);
        let is_test = test_session.is_some();
        if let Some(secret) = test_session {
            tracing::warn!("this server has a test session instead of sign-in");
            TestSession(secret).replace_sign_in(&mut features);
        }
        features.insert(0, Box::new(core));
        let serving = self.serving().await?;
        if let Some(serving) = &serving {
            features.push(Box::new(serving.clone()));
        }
        let Assembled {
            mut app,
            sessions,
            pairing,
            public,
            home: home_wish,
            exports,
            spans,
        } = assemble(&features, is_test)?;
        let start = std::mem::take(&mut app.start);
        let rpc = std::mem::take(&mut app.rpc);
        let traces = Traces::open(&self.server.state_dir, self.env.clone())
            .inspect_err(|error| tracing::warn!(%error, "could not open the trace file"))
            .ok()
            .map(|traces| Arc::new(traces.exporting(exports.clone())));
        if let Some(traces) = &traces {
            self.recorder.attach(traces);
        }
        let file = traces.clone();
        spans.attach(move |batch| {
            let records = exports.browser(batch);
            if let Some(file) = &file {
                file.browser(records);
            }
        });
        let socket = Socket {
            methods: Arc::new(
                methods::router(rpc, Arc::clone(&sessions), Arc::clone(&self.log), traces)
                    .map_err(Error::Methods)?,
            ),
            sessions: Arc::clone(&sessions),
            env: self.env.clone(),
            stopping: self.sockets_stop.clone(),
            open: self.sockets.clone(),
            closed: std::mem::take(&mut app.socket_closed),
        };
        let mut routes = front::routes(&mut app, ws::route(socket), &sessions, Arc::clone(&public));
        if let Some(dev) = &self.dev {
            routes = talia_web::dev_cors(routes, dev);
        }
        if self.log_requests {
            routes = front::logged(routes);
        }
        self.stage.send_replace(Stage::Starting);

        let clock = Arc::clone(&self.env.clock);
        tokio::spawn(intervals::reclaim(
            self.store.clone(),
            Arc::clone(&clock),
            self.stop.clone(),
        ));
        let mut lost = std::pin::pin!(intervals::ownership_lost(
            self.store.clone(),
            clock,
            self.stop.clone(),
        ));

        let mut published = None;
        // Its own token: the route comes down while the port is still ours.
        let serve_stop = CancellationToken::new();
        let mut served = None;
        let work = async {
            let (late, early): (Vec<Start>, Vec<Start>) = start
                .into_iter()
                .partition(|(phase, ..)| *phase >= Phase::Background);
            self.start(early).await?;
            // Before anybody can use it: whoever reads the file has to know then
            // that this version was in use (`talia service update`).
            let started_at = self.env.now().to_string();
            let owner = self.env.uuids.v4();
            let serve_port = self
                .publication
                .as_ref()
                .map(|publication| publication.serve_port);
            let private = self.private_network_only;
            let file = Published::write(
                &self.server,
                private,
                serve_port,
                is_test,
                self.dev_url(),
                started_at,
                owner,
            );
            match file {
                Ok(file) => published = Some(file),
                Err(error) if self.service => return Err(Error::Publish(error)),
                Err(error) => tracing::warn!(%error, "could not publish the runtime state"),
            }
            self.stage.send_replace(Stage::Ready(Box::new(routes)));
            tracing::info!("ready on {origin}");
            if let Some(wish) = home_wish.filter(|_| self.home.possible()) {
                let clock = Arc::clone(&self.env.clock);
                let addresses = home::OfThisMachine::new(self.server.port, Arc::clone(&clock));
                let keeper = home::Keeper {
                    home: Arc::clone(&self.home),
                    addresses: Arc::new(addresses),
                    app: self.app.clone(),
                    clock,
                };
                tokio::spawn(keeper.keep(wish.wanted(), self.sockets_stop.clone()));
            }
            tokio::spawn(intervals::make_missing_indexes(
                self.store.clone(),
                Arc::clone(&self.env.clock),
                self.stop.clone(),
            ));
            served = Some(match &serving {
                Some(serving) => serving.start(serve_stop.clone()),
                None => tokio::spawn(talia_tailscale::clear_until(
                    Tailscale::new(Arc::clone(&self.env.clock)),
                    self.server.state_dir.join(SERVE_NOTE),
                    self.server.port,
                    serve_stop.clone(),
                )),
            });
            // The way in waits for Tailscale Serve; the late hooks do not.
            let way_in = async {
                // Nobody reads a service's output but the system's journal.
                match pairing.as_ref().filter(|_| !self.service) {
                    Some(pairing) => {
                        self.show_the_way_in(&**pairing, origin, serving.as_ref())
                            .await
                    }
                    None => Ok(()),
                }
            };
            tokio::try_join!(way_in, self.start(late))?;
            std::future::pending::<Result<(), Error>>().await
        };
        let result = tokio::select! {
            result = work => result,
            () = shutdown.as_mut() => Ok(()),
            true = &mut lost => Err(Error::OwnershipLost),
        };
        serve_stop.cancel();
        let stopping = self.stop(&app).await;
        if let Some(served) = served {
            match stopping.wait(served).await {
                Some(Ok(_)) => {}
                Some(Err(error)) => tracing::warn!(%error, "Tailscale Serve did not end"),
                None => tracing::warn!("Tailscale Serve did not end in time"),
            }
        }
        if let Some(published) = published {
            published.clear();
        }
        result
    }

    fn dev_url(&self) -> Option<&str> {
        self.dev.as_ref()?.url.as_deref()
    }

    async fn serving(&self) -> Result<Option<Serving>, Error> {
        let Some(publication) = self.publication.clone() else {
            return Ok(None);
        };
        let failed = |source: talia_app::HookError| Error::Start {
            feature: "tailscale",
            source,
        };
        let state_dir = self.server.state_dir.clone();
        let uuids = Arc::clone(&self.env.uuids);
        let id =
            tokio::task::spawn_blocking(move || talia_auth::environment_id(&state_dir, &*uuids))
                .await
                .map_err(|error| failed(error.into()))?
                .map_err(|error| failed(error.into()))?;
        let tailscale = Tailscale::new(Arc::clone(&self.env.clock));
        Ok(Some(Serving::new(tailscale, publication, id)))
    }

    async fn show_the_way_in(
        &self,
        pairing: &dyn StartupPairing,
        origin: &str,
        serving: Option<&Serving>,
    ) -> Result<(), Error> {
        let reach = access::Reach::of(self.server.host.as_deref(), self.private_network_only);
        let shown = if self.headless {
            let served = match serving {
                Some(serving) => serving.origin().await,
                None => None,
            };
            access::print_details(pairing, reach, self.server.port, served).await
        } else {
            // With a development server the app is opened there.
            let target = self.dev_url().unwrap_or(origin);
            let browser = !self.server.no_browser;
            match self.desktop {
                // Its window signs itself in.
                Some(_) => {
                    if browser {
                        access::browse(target);
                    }
                    Ok(())
                }
                None => access::open(pairing, reach, target, browser).await,
            }
        };
        // Not for a tunnel of Talia Connect: there an account is the way in.
        let own = talia_tunnel::Files::of(&self.server.state_dir).chosen();
        let shown = match (shown, own.ok().flatten()) {
            (Ok(()), Some(own)) => access::print_public(pairing, &own.host).await,
            (shown, _) => shown,
        };
        shown.map_err(|source| Error::Start {
            feature: "auth",
            source,
        })
    }

    async fn start(&self, hooks: Vec<Start>) -> Result<(), Error> {
        for (phase, feature, hook) in hooks {
            tracing::debug!(?phase, feature, "start");
            hook(self.stop.clone())
                .await
                .map_err(|source| Error::Start { feature, source })?;
        }
        Ok(())
    }

    /// Upstream closes the sockets and ends the running work side by side,
    /// while the port and the database are still there.
    async fn stop(&self, app: &App) -> Stopping {
        tracing::info!("stopping");
        let stopping = Stopping::begin(Arc::clone(&self.env.clock));
        self.stage.send_replace(Stage::Stopping);
        self.sockets_stop.cancel();
        self.sockets.close();
        tokio::join!(
            stopping.run(&app.stop),
            timeout(&*self.env.clock, SOCKETS_CLOSE, self.sockets.wait()),
        );
        self.stop.cancel();
        stopping
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::extract::Request;
    use axum::handler::Handler as _;
    use axum::http::StatusCode;

    use talia_app::ViaHome;

    use super::*;
    use crate::tunnel;

    #[test]
    fn a_start_without_a_needed_feature_names_it() {
        let Err(error) = assemble(&[], false) else {
            panic!("nobody checks sessions");
        };
        let text = error.to_string();
        assert!(
            text.contains("/ws needs") && text.contains("SessionCheck"),
            "{text}"
        );
    }

    /// The server's own features before they start, with a session for tests
    /// in place of the sign-in if `one_session`.
    async fn every_feature(home: &tempfile::TempDir, one_session: bool) -> (Assembled, Store) {
        let state = StateDir::new(home.path().join("userdata"));
        let store = Store::open(talia_store::Options::new(state)).await.unwrap();
        let core = Core {
            options: Arc::new(ServerOptions {
                host: None,
                port: 1,
                base_dir: home.path().into(),
                state_dir: home.path().join("userdata"),
                cwd: home.path().into(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            }),
            dev: None,
            desktop: None,
            store: store.clone(),
            env: system_env(),
            home: Arc::new(Home::new(true)),
        };
        let mut features = features(false, Serves::Nobody);
        if one_session {
            TestSession("secret".to_owned()).replace_sign_in(&mut features);
        }
        features.push(Box::new(core));
        match assemble(&features, true) {
            Ok(assembled) => (assembled, store),
            Err(error) => panic!("{error}"),
        }
    }

    #[tokio::test]
    async fn the_features_fit_together() {
        let home = tempfile::tempdir().unwrap();
        let (assembled, store) = every_feature(&home, true).await;
        let every = features(false, Serves::Nobody);
        let names: Vec<_> = every.iter().map(|feature| feature.name()).collect();
        crate::stopping::tests::every_hook_has_a_turn(&assembled.app.stop, &names);
        store.close().await;
    }

    /// Whoever tells the capabilities goes through the contract's type, which drops a name that it does
    /// not know without a word: then the feature works in its own tests and no client uses it.
    ///
    /// Two are announced only where the app is that talia imports from. So this runs once more by
    /// itself, with a home that has one: no test may change its own variables.
    #[test]
    fn every_capability_that_a_feature_announces_is_told() {
        const ALONE: &str = "TALIA_TEST_WITH_ANOTHER_APP";
        if std::env::var_os(ALONE).is_none() {
            let home = tempfile::tempdir().unwrap();
            let state = home.path().join(".t3/userdata");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(state.join("statev2.sqlite"), "").unwrap();
            let name = "run::tests::every_capability_that_a_feature_announces_is_told";
            let ran = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--nocapture"])
                .env(ALONE, "1")
                .env("HOME", home.path())
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout);
            let complained = String::from_utf8_lossy(&ran.stderr);
            assert!(
                ran.status.success() && said.contains("1 passed"),
                "{said}\n{complained}"
            );
            return;
        }
        let mut registry = Registry::new();
        for feature in features(false, Serves::Nobody) {
            registry.add(&*feature);
        }
        let announced = registry.slot::<talia_app::EnvironmentCapabilities>();
        let announced = announced.0.clone();
        let typed: talia_contracts::ExecutionEnvironmentCapabilities =
            serde_json::from_value(announced.clone().into()).unwrap();
        let typed = serde_json::to_value(typed).unwrap();
        let added = talia_contracts::ADDED_CAPABILITIES;
        let is_told = |name: &str| typed.get(name).is_some() || added.contains(&name);
        let dropped: Vec<_> = announced.keys().filter(|name| !is_told(name)).collect();
        assert_eq!(dropped, [""; 0], "add them to `ADDED_CAPABILITIES`");
        let nobodys = added.iter().filter(|name| !announced.contains_key(**name));
        assert_eq!(
            nobodys.collect::<Vec<_>>(),
            [&""; 0],
            "nobody announces them"
        );
    }

    struct Example;

    impl PublicHost for Example {
        fn configured(&self) -> Option<String> {
            Some("talia.example.org".to_owned())
        }
        fn serving(&self) -> Option<String> {
            None
        }
    }

    #[tokio::test]
    async fn every_route_is_closed_to_the_internet_unless_it_is_listed() {
        // The sign-in's routes count too, but it answers nothing before it has
        // started: what the gate asks is the session of another assembly.
        let (home, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (Assembled { mut app, .. }, store) = every_feature(&home, false).await;
        let (Assembled { sessions, .. }, others) = every_feature(&other, true).await;
        let known: Vec<_> = app
            .http
            .iter()
            .map(|route| (route.method.clone(), route.path.clone()))
            .collect();
        for open in tunnel::OPEN {
            assert!(known.iter().any(|(_, path)| path == open), "{open}");
        }
        let socket = axum::routing::get(|| async {});
        let routes = front::routes(&mut app, socket, &sessions, Arc::new(Example));
        let mut closed = 0;
        for (method, path) in known {
            if tunnel::OPEN.contains(&path.as_str()) {
                continue;
            }
            let request = Request::builder()
                .method(method)
                .uri(path.replace(['{', '}', '*'], ""))
                .header("host", "talia.example.org")
                .body(Body::empty())
                .unwrap();
            // Before the handler: none of them has been started.
            let answer = routes.clone().call(request, ()).await;
            assert_eq!(answer.status(), StatusCode::UNAUTHORIZED, "{path}");
            closed += 1;
        }
        assert!(closed > 20, "{closed}");
        store.close().await;
        others.close().await;
    }

    /// The port for the devices of the account at home (`home.rs`).
    #[tokio::test]
    async fn every_route_is_closed_at_home_without_a_session_unless_it_is_listed() {
        let (home, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (Assembled { mut app, .. }, store) = every_feature(&home, false).await;
        let (Assembled { sessions, .. }, others) = every_feature(&other, true).await;
        let known: Vec<_> = { app.http.iter() }
            .map(|route| (route.method.clone(), route.path.clone()))
            .collect();
        let socket = axum::routing::get(|| async {});
        let routes = front::routes(&mut app, socket, &sessions, Arc::new(Example));
        let (mut open, mut links, mut closed) = (Vec::new(), Vec::new(), 0);
        for (method, path) in known {
            let asked = path.replace(['{', '}', '*'], "");
            if home::is_open(&method, &asked) {
                open.push(path);
                continue;
            }
            let request = Request::builder()
                .method(method)
                .uri(asked)
                .header("host", "192.168.1.20:3773")
                .extension(ViaHome)
                .body(Body::empty())
                .unwrap();
            // Before the handler: none of them has been started.
            let answer = routes.clone().call(request, ()).await;
            match answer.status() {
                StatusCode::FORBIDDEN => links.push(path),
                status => assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}"),
            }
            closed += 1;
        }
        open.sort();
        open.dedup();
        assert_eq!(
            open,
            ["/api/voice/synthesis/audio", "/oauth/token"],
            "the other open ones are answered by the fallback"
        );
        // They link the machine with an account, which plain HTTP must not.
        links.sort();
        assert_eq!(
            links,
            ["/api/connect/link-proof", "/api/connect/relay-config"]
        );
        assert!(closed > 20, "{closed}");
        store.close().await;
        others.close().await;
    }
}
