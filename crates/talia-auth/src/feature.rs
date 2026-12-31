use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value};
use talia_app::{
    ClientSession, ConfigPart, ConfigParts, Desktop, DevWeb, EnvironmentCapabilities, Feature,
    HookError, Phase, Refusals, Registry, ServerOptions,
};
use talia_kernel::Env;
use talia_prims::{Random, SystemRandom};
use talia_store::Store;

use crate::changes::Changes;
use crate::check::SessionCheck;
use crate::connect::ConnectCodes;
use crate::connect_right::ConnectRights;
use crate::core::{Core, Descriptor};
use crate::links::LinkSessions;
use crate::outage::{self, ConnectOutage};
use crate::owners::SessionOwners;
use crate::request::{CookieNames, is_remote_reachable};
use crate::service::{Auth, Service, StartupPairing};
use crate::token::Signer;
use crate::{access, files, given, http};

/// What only some servers have.
#[derive(Clone, Debug, Default)]
pub(crate) struct Setup {
    /// `--dev-url` and `T3CODE_DEV_ALLOWED_ORIGINS`.
    pub dev: Option<Arc<DevWeb>>,
    /// `--mode desktop`.
    pub desktop: Option<Arc<Desktop>>,
}

impl Setup {
    /// Whether the web app is served by a development server.
    pub(crate) fn development(&self) -> bool {
        self.dev.as_ref().is_some_and(|dev| dev.url.is_some())
    }
}

/// Provides [`SessionCheck`], [`StartupPairing`], [`ConnectCodes`], [`SessionOwners`] and
/// [`ConnectRights`], the routes under `/api/auth/`, `/oauth/token` and
/// `/api/talia/connect-right`, and `subscribeAuthAccess`. Needs a [`Store`], an [`Env`] and the
/// [`ServerOptions`]; takes a [`DevWeb`], a [`Desktop`] and a [`ConnectOutage`] if there are.
///
/// It reads the signing key in the first phase of the start; until then every
/// request is refused.
pub struct AuthFeature {
    random: Arc<dyn Random>,
}

impl AuthFeature {
    /// `random` makes the signing key and the pairing codes. Anything but
    /// [`SystemRandom`] is for tests.
    pub fn new(random: Arc<dyn Random>) -> Self {
        Self { random }
    }
}

impl Default for AuthFeature {
    fn default() -> Self {
        Self::new(Arc::new(SystemRandom))
    }
}

impl Feature for AuthFeature {
    fn name(&self) -> &'static str {
        "auth"
    }

    fn register(&self, app: &mut Registry) {
        let service = Arc::new(Service {
            auth: OnceLock::new(),
            random: Arc::clone(&self.random),
            outage: OnceLock::new(),
        });
        app.provides::<dyn SessionCheck>(service.clone());
        app.provides::<dyn StartupPairing>(service.clone());
        app.provides::<dyn LinkSessions>(service.clone());
        app.provides::<dyn ConnectCodes>(service.clone());
        app.provides::<dyn SessionOwners>(service.clone());
        app.provides::<dyn ConnectRights>(service.clone());
        http::register(app, &service);
        access::register(app, &service);
        let part = Arc::clone(&service) as Arc<dyn ConfigPart>;
        app.slot::<ConfigParts>().0.push(part);
        // A client pairs with a key of its own, and renews, only when told it can.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["accessTokenRenewal", "sessionKeyPairing"]);
        // Not upstream's: a session without a key gets one for the key of its own device.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["ownKeyPairing"]);
        let outage = app.wants::<dyn ConnectOutage>();

        let store = app.needs::<Store>();
        let env = app.needs::<Env>();
        let options = app.needs::<ServerOptions>();
        let dev = app.wants::<DevWeb>();
        let desktop = app.wants::<Desktop>();
        let stopping = Arc::clone(&service);
        app.on_start(Phase::Configure, move |_| {
            let service = Arc::clone(&service);
            let store = Store::clone(store.get());
            let env = Env::clone(env.get());
            let options = Arc::clone(options.get());
            let outage = outage.get().cloned();
            let setup = Setup {
                dev: dev.get().cloned(),
                desktop: desktop.get().cloned(),
            };
            async move {
                let random = Arc::clone(&service.random);
                let core = tokio::task::spawn_blocking(move || open(env, random, &options, setup))
                    .await??;
                let core = Arc::new(core);
                store
                    .write(|tx| {
                        outage::prepare(tx)?;
                        given::prepare(tx)
                    })
                    .await?;
                if let Some(outage) = outage {
                    let _ = service.outage.set(outage);
                }
                let _ = service.auth.set(Auth { store, core });
                Ok(())
            }
        });
        // So that a clock that is set back while this is off is noticed.
        app.on_stop(move || {
            let service = Arc::clone(&stopping);
            async move {
                if let Some(auth) = service.auth.get() {
                    auth.write(|core, tx| core.keep_time(tx)).await?;
                }
                Ok(())
            }
        });
    }
}

/// The ways in, as `/api/auth/session` tells them.
impl ConfigPart for Service {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        let Some(auth) = self.auth.get() else {
            return Map::new();
        };
        match serde_json::to_value(&auth.core.descriptor) {
            Ok(descriptor) => Map::from_iter([("auth".to_owned(), descriptor)]),
            Err(error) => {
                tracing::error!(%error, "could not describe the ways in");
                Map::new()
            }
        }
    }
}

pub(crate) fn open(
    env: Env,
    random: Arc<dyn Random>,
    options: &ServerOptions,
    setup: Setup,
) -> Result<Core, HookError> {
    let uuids = env.uuids.as_ref();
    let environment_id = files::environment_id(&options.state_dir, uuids)?;
    let key = files::signing_key(&options.state_dir, random.as_ref(), uuids)?;
    core(env, random, options, setup, &environment_id, &key)
}

/// From what the two files hold; nothing is read or written. The environment's
/// id only goes into the names of cookies.
pub(crate) fn core(
    env: Env,
    random: Arc<dyn Random>,
    options: &ServerOptions,
    setup: Setup,
    environment_id: &str,
    key: &[u8],
) -> Result<Core, HookError> {
    let cookies = CookieNames::new(options, environment_id, &setup);
    let remote = is_remote_reachable(options.host.as_deref());
    // `EnvironmentAuthPolicy.ts`.
    let (policy, bootstrap_methods): (_, &[_]) = match (remote, setup.desktop.is_some()) {
        (false, false) => ("loopback-browser", &["one-time-token"]),
        (false, true) => ("desktop-managed-local", &["desktop-bootstrap"]),
        (true, false) => ("remote-reachable", &["one-time-token"]),
        (true, true) => ("remote-reachable", &["desktop-bootstrap", "one-time-token"]),
    };
    let descriptor = Descriptor {
        policy,
        bootstrap_methods,
        session_methods: [
            "browser-session-cookie",
            "bearer-access-token",
            "dpop-access-token",
        ],
        session_cookie_name: cookies.name.clone(),
        server_update_scope: "environment:maintain",
    };
    let started = env.clock.now_millis();
    Ok(Core {
        setup,
        started,
        env,
        random,
        signer: Signer::new(key)?,
        cookies,
        descriptor,
        changes: Changes::default(),
        steady: Default::default(),
        going_on: Default::default(),
        secrets: options.state_dir.join("secrets"),
        pruned: Default::default(),
        revocations: Default::default(),
        refused: Refusals::new("Rejected authenticated session credential."),
        unpaired: Refusals::new("Refused a pairing code."),
    })
}
