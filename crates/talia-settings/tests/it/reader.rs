//! The feature as the server assembles it.

use std::fs;
use std::sync::{Arc, Mutex};

use talia_app::{
    ClientSession, ConfigParts, Feature, Need, Phase, Registry, ServerOptions, assemble,
};
use talia_kernel::SettingsReader;
use talia_settings::{SecretFiles, Settings, SettingsService};
use tokio_util::sync::CancellationToken;

struct Server {
    options: Arc<ServerOptions>,
    reader: Arc<Mutex<Option<Need<dyn SettingsReader>>>>,
    /// What the features before this one put into the config item.
    config: Arc<Mutex<ConfigParts>>,
}

impl Feature for Server {
    fn name(&self) -> &'static str {
        "test-server"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<ServerOptions>(self.options.clone());
        *self.reader.lock().unwrap() = Some(app.needs::<dyn SettingsReader>());
        *self.config.lock().unwrap() = app.slot::<ConfigParts>().clone();
    }
}

fn options(state_dir: &std::path::Path) -> Arc<ServerOptions> {
    Arc::new(ServerOptions {
        host: None,
        port: 0,
        base_dir: state_dir.to_owned(),
        state_dir: state_dir.to_owned(),
        cwd: state_dir.to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    })
}

#[tokio::test]
async fn reads_the_state_folder_at_start() {
    let state = tempfile::tempdir().unwrap();
    fs::write(
        state.path().join("settings.json"),
        "{ \"enableAgentBrowserAccess\": false, // a comment\n }",
    )
    .unwrap();
    let server = Server {
        options: options(state.path()),
        reader: Arc::default(),
        config: Arc::default(),
    };
    let app = assemble(&[&Settings, &server]).unwrap();
    for (phase, _, hook) in &app.start {
        if *phase == Phase::Configure {
            hook(CancellationToken::new()).await.unwrap();
        }
    }
    let reader = server.reader.lock().unwrap().clone().unwrap();
    assert!(!reader.get().current().enable_agent_browser_access);

    let config = server.config.lock().unwrap();
    let [part] = config.0.as_slice() else {
        panic!("the settings fill one part of the config item");
    };
    let current = part.current(&ClientSession::default(), &serde_json::Value::Null);
    assert_eq!(current["settings"]["enableAgentBrowserAccess"], false);
}

#[test]
fn a_redacted_secret_is_read_from_its_file() {
    let state = tempfile::tempdir().unwrap();
    fs::write(
        state.path().join("settings.json"),
        r#"{"providerInstances":{"claudeAgent":{"driver":"claudeAgent",
            "environment":[{"name":"API_KEY","value":"","sensitive":true,"valueRedacted":true}]}}}"#,
    )
    .unwrap();
    SecretFiles::new(state.path())
        .set("provider-env-Y2xhdWRlQWdlbnQ-QVBJX0tFWQ", b"not-a-real-key")
        .unwrap();
    let settings = SettingsService::new(state.path()).settings();
    let value = serde_json::to_value(&*settings).unwrap();
    assert_eq!(
        value["providerInstances"]["claudeAgent"]["environment"][0]["value"],
        "not-a-real-key"
    );
}
