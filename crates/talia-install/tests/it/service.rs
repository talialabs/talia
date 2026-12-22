//! Which instance has an installer, and what the calls answer.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::ServerSettings;
use talia_install::Installs;
use talia_kernel::SettingsReader;
use tokio_util::sync::CancellationToken;

use crate::install::{Base, installer};
use crate::releases::{Release, Releases};

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

async fn installs(base: &Base, releases: &Releases) -> Arc<Installs> {
    let settings = serde_json::from_value(json!({
        "providerInstances": {
            "own": {"driver": "antigravity", "config": {"binaryPath": "/opt/agy"}},
            "claude_work": {"driver": "claudeAgent", "displayName": "Work"},
            "gemini": {"driver": "gemini"},
        },
    }));
    let settings = Settings(Arc::new(settings.unwrap()));
    let (antigravity, _) = installer(base, releases);
    Arc::new(Installs::new(antigravity, Some(Arc::new(settings)), None))
}

fn refused(answer: Result<Value, RpcError>) -> (String, String) {
    let Err(RpcError::Fail(error)) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(error["_tag"], "ProviderSetupError");
    let text = |key: &str| error[key].as_str().unwrap().to_owned();
    (text("operation"), text("detail"))
}

#[tokio::test]
async fn only_instances_with_an_installer_are_installed() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let installs = installs(&base, &releases).await;
    let unavailable = "Installation is not available for this provider instance.";
    for id in ["gemini", "nobody", "codex"] {
        let (operation, detail) = refused(installs.start(id).await);
        assert_eq!(
            (operation.as_str(), detail.as_str()),
            ("install", unavailable)
        );
    }
    let custom = "This instance uses a custom executable. Clear its binary path to manage installation in T3 Code.";
    assert_eq!(refused(installs.start("own").await).1, custom);
    assert_eq!(refused(installs.remove("own").await).1, custom);
}

/// Upstream's own answers before anything was installed
/// (`tests/upstream/record.sh`).
const IDLE: &str = include_str!("../upstream/expected/idle.json");

#[tokio::test]
async fn a_subscriber_hears_what_upstream_says_before_anything_is_installed() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let installs = installs(&base, &releases).await;
    let gone = CancellationToken::new();
    gone.cancel();
    let recorded: Vec<Value> = serde_json::from_str(IDLE).unwrap();
    assert_eq!(recorded.len(), 4);
    for asked in recorded {
        let id = asked["payload"]["instanceId"].as_str().unwrap();
        let mut heard: Vec<Value> = Vec::new();
        installs.subscribe(id, &mut heard, &gone).await.unwrap();
        assert_eq!(
            talia_json::stringify(&Value::Array(heard)),
            talia_json::stringify(&asked["items"]),
            "{id}"
        );
    }
}
