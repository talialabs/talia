mod agent_mcp;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcRequest};
use talia_contracts::ServerSettings;
use talia_host::{HostFeature, Machine};
use talia_kernel::SettingsReader;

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
/// `settings`, with `variables` besides.
fn app(home: &Path, settings: Value, variables: &[(&str, &str)]) -> App {
    let settings = Settings(Arc::new(
        serde_json::from_value(settings).expect("settings"),
    ));
    let mut env: BTreeMap<OsString, OsString> = BTreeMap::new();
    env.insert("HOME".into(), home.into());
    for (name, value) in variables {
        env.insert(name.into(), value.into());
    }
    let host = HostFeature(Machine::from_env(env));
    talia_app::assemble(&[&settings, &host]).expect("the features fit")
}

async fn call(app: &App, method: &str) -> Value {
    let request = RpcRequest::local(method, json!({}));
    app.rpc.call(request).await.expect("an answer")
}
