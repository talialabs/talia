//! The feature as the server assembles it, and its background task.

use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{
    ClientSession, ConfigPart, ConfigParts, Feature, Need, Registry, RpcRequest, ServerOptions,
    Want, assemble,
};
use talia_contracts::ServerSettings;
use talia_kernel::{Env, ProviderSnapshots, SettingsReader};
use talia_prims::{ManualClock, SystemRandom, Uuids};
use talia_provider::AdapterCatalog;
use talia_providers::{Config, ProvidersFeature, REFRESH, Timeouts};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::machine::Machine;

struct Reader {
    settings: Arc<Mutex<Arc<ServerSettings>>>,
    changed: watch::Sender<()>,
}

impl SettingsReader for Reader {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.settings.lock().unwrap())
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        let changes = self.changed.subscribe();
        futures_util::stream::unfold(changes, |mut changes| async move {
            changes.changed().await.ok()?;
            Some(((), changes))
        })
        .boxed()
    }
}

type Taken = (
    Need<ConfigParts>,
    Need<dyn AdapterCatalog>,
    Need<dyn ProviderSnapshots>,
);

/// Stands in for the server: gives the services the providers need and keeps
/// the ones they give.
struct Server {
    options: ServerOptions,
    taken: Mutex<Option<Taken>>,
}

impl Feature for Server {
    fn name(&self) -> &'static str {
        "server"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::new(ManualClock::at(0));
        app.provides(Arc::new(Env {
            clock: clock.clone(),
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
        }));
        app.provides(Arc::new(self.options.clone()));
        let taken = (
            app.needs::<ConfigParts>(),
            app.needs::<dyn AdapterCatalog>(),
            app.needs::<dyn ProviderSnapshots>(),
        );
        *self.taken.lock().unwrap() = Some(taken);
    }
}

#[tokio::test]
async fn the_feature_gives_the_catalog_the_config_part_and_the_method() {
    let folder = tempfile::tempdir().unwrap();
    let server = Server {
        options: ServerOptions {
            host: None,
            port: 0,
            base_dir: folder.path().to_owned(),
            state_dir: folder.path().join("userdata"),
            cwd: folder.path().to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
        taken: Mutex::new(None),
    };
    let app = assemble(&[&server, &ProvidersFeature]).expect("every need is met");
    let (parts, catalog, snapshots) = server.taken.lock().unwrap().take().unwrap();
    assert!(app.rpc.is_built(REFRESH));
    assert!(catalog.get().list().await.is_empty());
    // Nothing is run here: reading the list checks nothing.
    let part = &parts.get().0[0];
    let list = part.current(&ClientSession::default(), &Value::Null);
    let ids: Vec<&str> = list["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|provider| provider["instanceId"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "codex",
            "claudeAgent",
            "cursor",
            "opencode",
            "antigravity",
            "fx",
            "kiro",
            "muse",
            "pi"
        ]
    );
    let usage = snapshots.get().usage();
    assert_eq!(usage.len(), ids.len());
    let claude = &usage[1];
    assert!(claude.awaiting_first_check && claude.readings.is_empty());
    let answer = app
        .rpc
        .call(RpcRequest::local(REFRESH, json!({"limitsOnly": true})))
        .await;
    assert_eq!(answer.unwrap(), json!({"providers": []}));
}

#[tokio::test]
async fn the_task_checks_at_the_start_and_when_the_settings_change() {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let providers = machine.providers(&Arc::new(ManualClock::at(0)), Timeouts::default());
    let reader = Arc::new(Reader {
        settings: Arc::clone(&machine.settings),
        changed: watch::Sender::new(()),
    });
    let shared = Arc::clone(&providers);
    let mut events = Config(Arc::new(move || Arc::clone(&shared)), Want::absent())
        .events(&ClientSession::default(), &Value::Null);
    let stop = CancellationToken::new();
    let task = tokio::spawn(Arc::clone(&providers).run(Some(reader.clone()), stop.clone()));

    let status = |event: Value| {
        event["payload"]["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|provider| provider["instanceId"] == "claudeAgent")
            .unwrap()["status"]
            .clone()
    };
    assert_eq!(status(events.next().await.unwrap()), "ready");
    machine.configure(|instances| {
        instances.retain(|_, entry| entry["driver"] != "claudeAgent");
        instances.insert(
            "claudeAgent".into(),
            json!({"driver": "claudeAgent", "enabled": false}),
        );
    });
    reader.changed.send_replace(());
    assert_eq!(status(events.next().await.unwrap()), "disabled");
    stop.cancel();
    task.await.unwrap();
}
