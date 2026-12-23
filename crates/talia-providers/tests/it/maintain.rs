//! Updates through the server's own wiring: `server.updateProvider` and the
//! sweep, with a scripted `npm` and the clock of the test.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{Value, json};
use talia_acp_registry::fetch::{Body, Fetch, FetchError};
use talia_app::{ClientSession, ConfigPart, Feature, Registry, RpcRequest, Want, assemble};
use talia_claude::ClaudeModels;
use talia_claude::models::Place;
use talia_claude::online::ManifestSource;
use talia_contracts::ServerSettings;
use talia_kernel::testing::FakeSink;
use talia_kernel::{Env, EventSink, ReadError, Reads, RecordFilter, SettingsReader};
use talia_maintenance::Maintenance;
use talia_model::{RecordField, Thread, ThreadId, ThreadRecords, TurnItem, TurnItemId};
use talia_prims::{Clock, ManualClock, SystemRandom, Uuids};
use talia_providers::{Around, Config, Providers, REFRESH, Timeouts, UPDATE};

use crate::machine::{Machine, fixture};

const PACKAGE: &str = "node/lib/node_modules/@anthropic-ai/claude-code/bin/claude";
const INSTALLED: &str = "2.1.300";
const NEWEST: &str = "2.1.400";

const NPM: &str = r#"#!/bin/sh
here=${0%/*}
case "$1" in
view) echo '"2.1.400"' ;;
outdated) echo '{"@anthropic-ai/claude-code":{"latest":"2.1.400"}}'; exit 1 ;;
install)
    echo "2.1.400 (Claude Code)" >"$here/version"
    : >"$here/installed" ;;
esac
"#;

/// Answers nothing: what is asked over the network is not looked for.
struct NoNetwork;

#[async_trait]
impl Fetch for NoNetwork {
    async fn get(&self, _: &str) -> Result<Box<dyn Body>, FetchError> {
        Err(FetchError::Status(503))
    }
}

/// This build's manifest, in which the newest release of `claude` works or not.
struct Rated(&'static str);

#[async_trait]
impl ManifestSource for Rated {
    async fn fetch(&self) -> Option<Vec<u8>> {
        let bundled = include_str!("../../../talia-claude/data/model-manifest.json");
        let mut manifest: Value = serde_json::from_str(bundled).unwrap();
        manifest["updatedAt"] = "2027-01-02T00:00:00Z".into();
        manifest["compatibility"] = json!([{
            "driver": "claudeAgent",
            "t3CodeRange": ">=0.0.42",
            "recommendedRange": ">=2.1.111",
            "ranges": [
                { "range": ">=2.1.400", "status": self.0 },
                { "range": "<2.1.400", "status": "supported" },
            ],
        }]);
        Some(manifest.to_string().into_bytes())
    }
}

/// No agent works.
struct Quiet;

#[async_trait]
impl Reads for Quiet {
    async fn has_provider_work(&self) -> Result<bool, ReadError> {
        Ok(false)
    }

    async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(None)
    }

    async fn thread_records(
        &self,
        _: &ThreadId,
        _: &[RecordField],
        _: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        Err(ReadError::NotBuilt("thread_records"))
    }

    async fn turn_item(&self, _: &ThreadId, _: &TurnItemId) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }
}

struct Reader(ServerSettings);

impl SettingsReader for Reader {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::new(self.0.clone())
    }
}

/// Stands in for the server.
struct Server {
    clock: ManualClock,
    settings: ServerSettings,
}

impl Feature for Server {
    fn name(&self) -> &'static str {
        "server"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::new(self.clock.clone());
        app.provides(Arc::new(Env {
            clock: clock.clone(),
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
        }));
        app.provides::<dyn SettingsReader>(Arc::new(Reader(self.settings.clone())));
        app.provides::<dyn Reads>(Arc::new(Quiet));
        app.provides::<dyn EventSink>(Arc::new(FakeSink::default()));
    }
}

fn npm(folder: &Path) {
    std::fs::write(folder.join("npm"), NPM).unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(folder.join("npm"), executable).unwrap();
}

/// A machine whose one `claude` was installed by `npm`, and the providers on
/// it. The manifest rates the newest release `rating`.
fn installed(clock: &ManualClock, rating: &'static str) -> (Machine, Arc<Providers>) {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|name, _| name == "claudeAgent"));
    let case = machine.root.join("cases/claudeAgent");
    // A copy, so that the program's real place is in the package.
    let package = machine.root.join(PACKAGE);
    std::fs::create_dir_all(package.parent().unwrap()).unwrap();
    std::fs::copy(fixture("fake-claude"), &package).unwrap();
    std::fs::remove_file(case.join("claude")).unwrap();
    symlink(&package, case.join("claude")).unwrap();
    std::fs::write(case.join("version"), format!("{INSTALLED} (Claude Code)")).unwrap();
    npm(&case);

    let at = Arc::new(clock.clone());
    let place = {
        let at = Arc::clone(&at);
        move || Place {
            cache: None,
            clock: Arc::clone(&at) as _,
            checks: Box::new(|| true),
        }
    };
    let mut host = machine.host(Timeouts::default());
    host.models = Arc::new(ClaudeModels::new(Arc::new(Rated(rating)), place));
    // The leases of the machine's real temporary folder are not this test's.
    let temporary = machine.root.join("tmp");
    std::fs::create_dir_all(&temporary).unwrap();
    host.env.insert("TMPDIR".into(), temporary.into());
    let settings = Arc::clone(&machine.settings);
    let providers = Providers::new(
        host,
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(talia_kernel::DriverList::default),
        {
            let at = Arc::clone(&at);
            move || Arc::clone(&at) as Arc<dyn Clock>
        },
        Want::absent(),
    );
    providers.look_for_releases(Arc::new(Maintenance::new(Arc::new(NoNetwork), at)));
    (machine, providers)
}

fn settings(auto: bool) -> ServerSettings {
    let mut settings: ServerSettings = serde_json::from_value(json!({})).unwrap();
    settings.auto_update_providers = auto;
    settings.enable_provider_update_checks = true;
    settings
}

fn claude(list: &Value) -> &Value {
    let mut list = list["providers"].as_array().unwrap().iter();
    list.find(|it| it["instanceId"] == "claudeAgent").unwrap()
}

#[tokio::test]
async fn a_release_that_the_downloaded_manifest_calls_broken_is_not_installed() {
    let clock = ManualClock::at(0);
    let (machine, providers) = installed(&clock, "broken");
    let server = Server {
        clock,
        settings: settings(false),
    };
    let app = assemble(&[&server, &Around(providers)]).expect("every need is met");
    let call = |method, payload| app.rpc.call(RpcRequest::local(method, payload));
    call(REFRESH, json!({})).await.unwrap();
    call(REFRESH, json!({"modelCatalogOnly": true}))
        .await
        .unwrap();
    let told = call(REFRESH, json!({})).await.unwrap();
    let advisory = &claude(&told)["compatibilityAdvisory"];
    assert_eq!(advisory["latestVersionStatus"], "broken", "{told}");

    let answer = call(UPDATE, json!({"provider": "claudeAgent"}))
        .await
        .unwrap();
    let state = &claude(&answer)["updateState"];
    assert_eq!(state["status"], "failed", "{state}");
    let why = state["message"].as_str().unwrap();
    assert!(why.contains("incompatible"), "{why}");
    assert!(!machine.root.join("cases/claudeAgent/installed").exists());
}

/// The wiring of `ProvidersFeature`: a release is installed by itself once it
/// has been the newest for a day.
#[tokio::test]
async fn the_server_installs_a_release_by_itself_after_a_day() {
    let clock = ManualClock::at(0);
    let (machine, providers) = installed(&clock, "supported");
    let shared = Arc::clone(&providers);
    let mut events = Config(Arc::new(move || Arc::clone(&shared)), Want::absent())
        .events(&ClientSession::default(), &Value::Null);
    let server = Server {
        clock: clock.clone(),
        settings: settings(true),
    };
    let app = assemble(&[&server, &Around(providers)]).expect("every need is met");
    let stop = tokio_util::sync::CancellationToken::new();
    for (_, _, start) in &app.start {
        start(stop.clone()).await.unwrap();
    }

    let installed = machine.root.join("cases/claudeAgent/installed");
    let waited = tokio::time::timeout(Duration::from_secs(120), async {
        while !installed.exists() {
            clock.advance(Duration::from_secs(30 * 60)).await;
            // What the sweep runs takes real time.
            let _ = tokio::time::timeout(Duration::from_millis(200), events.next()).await;
        }
    });
    waited.await.expect("the release is installed");
    let version = std::fs::read_to_string(machine.root.join("cases/claudeAgent/version")).unwrap();
    assert!(version.starts_with(NEWEST), "{version}");
    let day = 24 * 60 * 60 * 1000;
    assert!(clock.now_millis() >= day, "{}", clock.now_millis());
    stop.cancel();
}

/// A managed Codex runs the server's own download, not the program on `PATH`.
#[tokio::test]
async fn a_managed_codex_is_not_offered_the_codex_on_the_path() {
    for managed in [false, true] {
        let machine = Machine::new();
        let case = machine.root.join("cases/claudeAgent");
        let package = machine
            .root
            .join("node/lib/node_modules/@openai/codex/bin/codex.js");
        std::fs::create_dir_all(package.parent().unwrap()).unwrap();
        std::fs::copy(fixture("fake-claude"), &package).unwrap();
        symlink(&package, case.join("codex")).unwrap();
        npm(&case);
        let mode = if managed { "managed" } else { "existing" };
        machine.configure(|instances| {
            instances.clear();
            let config = json!({"setupMode": mode});
            instances.insert("codex".into(), json!({"driver": "codex", "config": config}));
        });
        let providers = machine.providers(&Arc::new(ManualClock::at(0)), Timeouts::default());
        let clock = Arc::new(ManualClock::at(0));
        providers.look_for_releases(Arc::new(Maintenance::new(Arc::new(NoNetwork), clock)));
        let server = Server {
            clock: ManualClock::at(0),
            settings: settings(false),
        };
        let app = assemble(&[&server, &Around(providers)]).expect("every need is met");
        let update = RpcRequest::local(UPDATE, json!({"provider": "codex"}));
        let answer = app.rpc.call(update).await;
        assert_eq!(answer.is_err(), managed, "{answer:?}");
    }
}
