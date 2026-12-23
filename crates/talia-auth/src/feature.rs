use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value};
use talia_app::{
    ClientSession, ConfigPart, ConfigParts, Feature, HookError, Phase, Registry, ServerOptions,
};
use talia_kernel::Env;
use talia_prims::{Random, SystemRandom};
use talia_store::Store;

use crate::changes::Changes;
use crate::check::SessionCheck;
use crate::core::{Core, Descriptor};
use crate::links::LinkSessions;
use crate::request::{CookieNames, is_remote_reachable};
use crate::service::{Auth, Service, StartupPairing};
use crate::token::Signer;
use crate::{access, files, http};

/// Provides [`SessionCheck`] and [`StartupPairing`], the routes under
/// `/api/auth/` and `/oauth/token`, and `subscribeAuthAccess`. Needs a
/// [`Store`], an [`Env`] and the [`ServerOptions`].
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
        });
        app.provides::<dyn SessionCheck>(service.clone());
        app.provides::<dyn StartupPairing>(service.clone());
        app.provides::<dyn LinkSessions>(service.clone());
        http::register(app, &service);
        access::register(app, &service);
        let part = Arc::clone(&service) as Arc<dyn ConfigPart>;
        app.slot::<ConfigParts>().0.push(part);

        let store = app.needs::<Store>();
        let env = app.needs::<Env>();
        let options = app.needs::<ServerOptions>();
        let started = Arc::clone(&service);
        app.on_start(Phase::Configure, move |_| {
            let service = Arc::clone(&service);
            let store = Store::clone(store.get());
            let env = Env::clone(env.get());
            let options = Arc::clone(options.get());
            async move {
                let random = Arc::clone(&service.random);
                let core =
                    tokio::task::spawn_blocking(move || open(env, random, &options)).await??;
                let core = Arc::new(core);
                let _ = service.auth.set(Auth { store, core });
                Ok(())
            }
        });
        app.on_start(Phase::Background, move |stop| {
            let service = Arc::clone(&started);
            async move {
                let auth = service.auth()?.clone();
                tokio::spawn(async move {
                    stop.run_until_cancelled(auth.prune_proofs()).await;
                });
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
) -> Result<Core, HookError> {
    let uuids = env.uuids.as_ref();
    let environment_id = files::environment_id(&options.state_dir, uuids)?;
    let key = files::signing_key(&options.state_dir, random.as_ref(), uuids)?;
    core(env, random, options, &environment_id, &key)
}

/// From what the two files hold; nothing is read or written. The environment's
/// id only goes into the names of cookies.
pub(crate) fn core(
    env: Env,
    random: Arc<dyn Random>,
    options: &ServerOptions,
    environment_id: &str,
    key: &[u8],
) -> Result<Core, HookError> {
    let cookies = CookieNames::new(options, environment_id);
    let remote = is_remote_reachable(options.host.as_deref());
    let descriptor = Descriptor {
        policy: if remote {
            "remote-reachable"
        } else {
            "loopback-browser"
        },
        bootstrap_methods: ["one-time-token"],
        session_methods: [
            "browser-session-cookie",
            "bearer-access-token",
            "dpop-access-token",
        ],
        session_cookie_name: cookies.name.clone(),
        server_update_scope: "environment:maintain",
    };
    Ok(Core {
        env,
        random,
        signer: Signer::new(key)?,
        cookies,
        descriptor,
        changes: Changes::default(),
        secrets: options.state_dir.join("secrets"),
        revocations: Default::default(),
    })
}
