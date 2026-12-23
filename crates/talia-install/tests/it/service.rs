//! Which instance has an installer, and what the calls answer.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::ServerSettings;
use talia_install::codex::Codex;
use talia_install::vendor::Vendors;
use talia_install::{Installs, Parts};
use talia_kernel::{AgentDownloads as _, SettingsReader};
use talia_prims::{SystemRandom, clock::SystemClock, uuid::Uuids};
use tokio_util::sync::CancellationToken;

use crate::install::{Base, installer, private_codex};
use crate::releases::{Release, Releases};

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

async fn installs(base: &Base, releases: &Releases) -> Arc<Installs> {
    let instances = json!({
        "own": {"driver": "antigravity", "config": {"binaryPath": "/opt/agy"}},
        "claude_work": {"driver": "claudeAgent", "displayName": "Work"},
        "gemini": {"driver": "gemini"},
    });
    installs_of(base, releases, instances).await
}

async fn installs_of(base: &Base, releases: &Releases, instances: Value) -> Arc<Installs> {
    let codex = private_codex(base.0.path(), releases);
    installs_with(base, releases, instances, codex)
}

/// The service with that private Codex.
pub fn installs_with(
    base: &Base,
    releases: &Releases,
    instances: Value,
    codex: Arc<Codex>,
) -> Arc<Installs> {
    let settings = serde_json::from_value(json!({"providerInstances": instances}));
    let settings = Settings(Arc::new(settings.unwrap()));
    let (antigravity, _) = installer(base, releases);
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let home = base.0.path().to_owned();
    Arc::new(Installs::new(Parts {
        antigravity,
        codex,
        vendors: Vendors::new(home.clone(), clock, uuids),
        host: talia_claude_cli::Env::new(),
        home,
        settings: Some(Arc::new(settings)),
        snapshots: None,
    }))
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
    for id in ["gemini", "nobody"] {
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

/// A custom path may lead into the server's runtime through the instance's own
/// home or `PATH`; removing the runtime would break that instance.
#[tokio::test]
async fn a_runtime_that_an_instance_names_is_kept() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let release = base.managed().join("versions").join("b".repeat(64));
    fs::create_dir_all(&release).unwrap();
    let program = release.join("antigravity");
    fs::write(&program, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let home = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&program, home.path().join("agy")).unwrap();
    let home = home.path().display().to_string();
    for (binary, variable) in [("~/agy", "HOME"), ("agy", "PATH")] {
        let instances = json!({"named": {
            "driver": "antigravity",
            "config": {"binaryPath": binary},
            "environment": [{"name": variable, "value": home}],
        }});
        let installs = installs_of(&base, &releases, instances).await;
        let (operation, detail) = refused(installs.remove("antigravity").await);
        assert_eq!(operation, "remove", "{binary}");
        assert!(detail.contains("custom path inside"), "{binary}: {detail}");
        assert!(program.is_file(), "{binary}");
    }
}

/// A release that comes out after the last look is the one that the update of
/// the provider's card installs, and the update ends when it has.
#[tokio::test]
async fn an_update_installs_a_release_that_came_out_since_the_last_look() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let instances = json!({"antigravity": {"driver": "antigravity"}});
    let installs = installs_of(&base, &releases, instances).await;
    let installed = |version: &str| (Some(version.to_owned()), Some(version.to_owned()));
    installs.install("antigravity", &|_| {}).await.unwrap();
    assert_eq!(installs.releases("antigravity").await, installed("1.6.1"));
    releases.publish(Release::new("1.7.0"));
    installs.install("antigravity", &|_| {}).await.unwrap();
    assert_eq!(installs.releases("antigravity").await, installed("1.7.0"));
}
