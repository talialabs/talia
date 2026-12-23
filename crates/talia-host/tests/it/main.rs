mod agent_mcp;
mod diagnostics;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcRequest, ServerOptions};
use talia_contracts::ServerSettings;
use talia_host::{HostFeature, Machine};
use talia_kernel::{Env, SettingsReader};
use talia_prims::{ManualClock, SeededRandom, Uuids};
use talia_store::{StateDir, Store};

/// 2026-01-02T03:04:05.000Z.
const NOW: i64 = 1_767_323_045_000;

/// What the server provides to the feature.
struct Services {
    env: Env,
    store: Store,
    options: ServerOptions,
}

impl Feature for Services {
    fn name(&self) -> &'static str {
        "services"
    }

    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.env.clone()));
        app.provides(Arc::new(self.store.clone()));
        app.provides(Arc::new(self.options.clone()));
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

impl Feature for Settings {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn SettingsReader>(Arc::new(Settings(Arc::clone(&self.0))));
    }
}

/// The feature on a machine whose home is `home` and whose settings are
/// `settings`, with `variables` besides. The server's state is in `home`.
async fn app(home: &Path, settings: Value, variables: &[(&str, &str)]) -> App {
    let clock = Arc::new(ManualClock::at(NOW));
    assembled(home, settings, variables, clock).await
}

/// [`app`] on an empty machine whose time the test moves.
async fn app_at(home: &Path, clock: Arc<ManualClock>) -> App {
    assembled(home, json!({}), &[], clock).await
}

async fn assembled(
    home: &Path,
    settings: Value,
    variables: &[(&str, &str)],
    clock: Arc<ManualClock>,
) -> App {
    let settings = Settings(Arc::new(
        serde_json::from_value(settings).expect("settings"),
    ));
    let mut env: BTreeMap<OsString, OsString> = BTreeMap::new();
    env.insert("HOME".into(), home.into());
    for (name, value) in variables {
        env.insert(name.into(), value.into());
    }
    let state = home.join("userdata");
    let store = Store::open(talia_store::Options::new(StateDir::new(&state)));
    let random = Arc::new(SeededRandom::from_number(1));
    let services = Services {
        env: Env {
            uuids: Arc::new(Uuids::new(random, clock.clone())),
            clock,
        },
        store: store.await.expect("a database"),
        options: ServerOptions {
            host: None,
            port: 0,
            base_dir: home.to_owned(),
            state_dir: state,
            cwd: home.to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
    };
    let host = HostFeature(Machine::from_env(env));
    talia_app::assemble(&[&services, &settings, &host]).expect("the features fit")
}

async fn call(app: &App, method: &str) -> Value {
    let request = RpcRequest::local(method, json!({}));
    app.rpc.call(request).await.expect("an answer")
}
