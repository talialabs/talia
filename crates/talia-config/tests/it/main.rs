//! talia-config against what upstream's server answered with the same (that is,
//! default) settings (`tests/upstream/record.sh`).

use std::sync::{Arc, Mutex};

use futures_util::stream::{self, BoxStream, StreamExt as _};
use serde_json::{Map, Value, json};
use talia_app::{
    App, ClientSession, ConfigCompactor, ConfigPart, ConfigParts, Feature, Registry, RpcError,
    RpcRequest, ServerOptions, ServerUpdates, UpdateOffer, WelcomeTargets,
};
use talia_config::{ConfigFeature, Host};
use talia_kernel::{Env, SettingsReader};
use talia_prims::{ManualClock, SeededRandom, Uuids};
use talia_web::{HostFacts, WebFeature};
use tokio::sync::mpsc;

mod allowed;
mod discovery;

const NOW: i64 = 1_800_000_000_000;

/// What `talia-server` provides, and a part that plays another feature.
struct Targets;

#[async_trait::async_trait]
impl WelcomeTargets for Targets {
    async fn targets(&self) -> Map<String, Value> {
        let mut targets = Map::new();
        targets.insert("bootstrapProjectId".to_owned(), json!("project-1"));
        targets
    }
}

struct Base {
    targets: bool,
    options: ServerOptions,
    part: Option<Arc<Part>>,
    settings: Arc<Settings>,
}

impl Feature for Base {
    fn name(&self) -> &'static str {
        "test base"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.options.clone()));
        let clock = Arc::new(ManualClock::at(NOW));
        let uuids = Uuids::new(Arc::new(SeededRandom::from_text("config")), clock.clone());
        app.provides(Arc::new(Env {
            clock,
            uuids: Arc::new(uuids),
        }));
        app.provides::<dyn SettingsReader>(self.settings.clone());
        if self.targets {
            app.provides::<dyn WelcomeTargets>(Arc::new(Targets));
        }
        if let Some(part) = &self.part {
            app.slot::<ConfigParts>().0.push(part.clone());
        }
    }
}

struct Settings(Mutex<talia_contracts::ServerSettings>);

impl Settings {
    fn name(&self, name: &str) {
        let mut settings = self.0.lock().expect("not poisoned");
        let mut value = serde_json::to_value(&*settings).expect("encodes");
        value["environmentName"] = json!(name);
        *settings = serde_json::from_value(value).expect("decodes");
    }
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<talia_contracts::ServerSettings> {
        Arc::new(self.0.lock().expect("not poisoned").clone())
    }
}

/// Answers `current` with a fixed map and sends what the test pushes.
struct Part {
    current: Map<String, Value>,
    events: Mutex<Option<mpsc::UnboundedReceiver<Value>>>,
}

impl ConfigPart for Part {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        self.current.clone()
    }
    fn refusal(&self, _: &ClientSession, _: &Value) -> Option<RpcError> {
        self.current.get("refusal").cloned().map(RpcError::Fail)
    }
    fn events(&self, _: &ClientSession, _: &Value) -> BoxStream<'static, Value> {
        match self.events.lock().expect("not poisoned").take() {
            Some(events) => stream::unfold(events, |mut events| async {
                events.recv().await.map(|event| (event, events))
            })
            .boxed(),
            None => stream::empty().boxed(),
        }
    }
    fn compactor(&self, _: &ClientSession, input: &Value) -> Option<Box<dyn ConfigCompactor>> {
        (input["sparseSettings"] == true).then(|| Box::new(Mark) as Box<dyn ConfigCompactor>)
    }
}

/// Stands for a part whose client asked for a compact form.
struct Mark;

impl ConfigCompactor for Mark {
    fn snapshot(&mut self, config: &mut Map<String, Value>) -> bool {
        config.insert("marked".to_owned(), json!(true));
        true
    }
    fn event(&mut self, mut event: Value) -> Value {
        event["marked"] = json!(true);
        event
    }
}

struct Server {
    app: App,
    settings: Arc<Settings>,
    events: mpsc::UnboundedSender<Value>,
    home: tempfile::TempDir,
}

fn server(current: Map<String, Value>) -> Server {
    server_with(current, false)
}

fn server_with(current: Map<String, Value>, targets: bool) -> Server {
    server_on(current, targets, None, None)
}

/// Listening everywhere, with a publication beside the config.
fn server_publishing(config: ConfigFeature, published: &dyn Feature) -> Server {
    let host = Some("0.0.0.0");
    started(Map::new(), false, host, Some(config), Some(published))
}

/// With the server listening on `host`, and `config` in place of the usual.
fn server_on(
    current: Map<String, Value>,
    targets: bool,
    host: Option<&str>,
    config: Option<ConfigFeature>,
) -> Server {
    started(current, targets, host, config, None)
}

fn started(
    current: Map<String, Value>,
    targets: bool,
    host: Option<&str>,
    config: Option<ConfigFeature>,
    extra: Option<&dyn Feature>,
) -> Server {
    let home = tempfile::tempdir().expect("a temporary folder");
    let (events, receiver) = mpsc::unbounded_channel();
    let settings = Arc::new(Settings(Mutex::new(
        serde_json::from_value(json!({})).expect("defaults"),
    )));
    let base = Base {
        targets,
        options: ServerOptions {
            host: host.map(ToOwned::to_owned),
            port: 3773,
            base_dir: home.path().join("base"),
            state_dir: home.path().join("base/userdata"),
            cwd: home.path().join("project"),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
        part: Some(Arc::new(Part {
            current,
            events: Mutex::new(Some(receiver)),
        })),
        settings: settings.clone(),
    };
    let web = WebFeature::with(
        Arc::new(SeededRandom::from_text("key")),
        HostFacts {
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            hostname: "test-host".to_owned(),
            chassis_type: "23".to_owned(),
            ..HostFacts::default()
        },
    );
    let config = config.unwrap_or_else(|| {
        ConfigFeature::with(Host {
            hostname: Some("test-host".to_owned()),
            home_directory: Some(home.path().join("home").to_string_lossy().into_owned()),
        })
    });
    let mut features: Vec<&dyn Feature> = vec![&base, &web, &config];
    features.extend(extra);
    let app = talia_app::assemble(&features).expect("the features fit");
    Server {
        app,
        settings,
        events,
        home,
    }
}

fn recorded(name: &str) -> Value {
    let path = format!(
        "{}/tests/upstream/expected/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_slice(&std::fs::read(path).expect("a recording")).expect("JSON")
}

impl Server {
    /// The recording's placeholders for talia's own folders and time.
    fn scrub(&self, value: &Value) -> Value {
        let text = talia_json::stringify(value)
            .replace(&*self.home.path().to_string_lossy(), "<root>")
            .replace("2027-01-15T08:00:00.000Z", "<time>");
        let mut value: Value = serde_json::from_str(&text).expect("JSON");
        allowed::number_environment_id(&mut value);
        value
    }

    async fn call(&self, method: &str) -> Value {
        self.app
            .rpc
            .call(RpcRequest::local(method, json!({})))
            .await
            .expect("an answer")
    }
}

/// A subscription running in the background.
struct Subscription {
    items: mpsc::UnboundedReceiver<Value>,
    stop: tokio_util::sync::CancellationToken,
}

struct Sink(mpsc::UnboundedSender<Value>);

#[async_trait::async_trait]
impl talia_app::RpcSink for Sink {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), talia_app::SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| talia_app::SinkClosed)?;
        }
        Ok(())
    }
}

impl Server {
    fn subscribe(&self, method: &str) -> Subscription {
        self.subscribe_with(method, json!({}))
    }

    fn subscribe_with(&self, method: &str, input: Value) -> Subscription {
        self.subscribe_request(RpcRequest::local(method, input))
    }

    fn subscribe_request(&self, request: RpcRequest) -> Subscription {
        let (sender, items) = mpsc::unbounded_channel();
        let stop = request.cancelled.clone();
        let rpc = self.app.rpc.clone();
        tokio::spawn(async move { rpc.stream(request, &mut Sink(sender)).await });
        Subscription { items, stop }
    }
}

impl Subscription {
    async fn next(&mut self) -> Value {
        self.items.recv().await.expect("an item")
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[tokio::test]
async fn the_snapshot_differs_from_upstreams_only_where_allowed() {
    let server = server(Map::new());
    let mut subscription = server.subscribe("subscribeServerConfig");
    let ours = server.scrub(&subscription.next().await);
    let theirs = recorded("snapshot");
    assert_eq!(ours["version"], theirs["version"]);
    assert_eq!(ours["type"], theirs["type"]);
    allowed::compare(&ours["config"], &theirs["config"]);

    let config = server.scrub(&server.call("server.getConfig").await);
    assert_eq!(config, ours["config"]);
}

#[tokio::test]
async fn upstreams_own_config_passes_through_unchanged() {
    // What the parts will supply, fed in as they would: nothing is lost or
    // reordered on the way out.
    let theirs = recorded("snapshot")["config"].clone();
    let server = server(theirs.as_object().expect("an object").clone());
    let ours = server.call("server.getConfig").await;
    for (key, value) in theirs.as_object().expect("an object") {
        if key == "environment" {
            continue;
        }
        assert_eq!(
            talia_json::stringify(&ours[key]),
            talia_json::stringify(value),
            "{key}"
        );
    }
    let ours: Vec<&String> = ours.as_object().expect("an object").keys().collect();
    let theirs: Vec<&String> = theirs.as_object().expect("an object").keys().collect();
    assert_eq!(ours, theirs);
}

#[tokio::test]
async fn a_part_compacts_the_snapshot_and_the_events() {
    let server = server(Map::new());
    let input = json!({ "sparseSettings": true });
    let mut subscription = server.subscribe_with("subscribeServerConfig", input);
    let snapshot = subscription.next().await;
    assert_eq!(snapshot["type"], "compactSnapshot");
    assert_eq!(snapshot["config"]["marked"], true);

    let statuses =
        json!({ "version": 1, "type": "providerStatuses", "payload": { "providers": [] } });
    server.events.send(statuses).expect("listening");
    assert_eq!(subscription.next().await["marked"], true);
}

#[tokio::test]
async fn events_follow_the_snapshot_and_a_rename_resends_it() {
    let server = server(Map::new());
    let mut subscription = server.subscribe("subscribeServerConfig");
    subscription.next().await;

    let statuses =
        json!({ "version": 1, "type": "providerStatuses", "payload": { "providers": [] } });
    server.events.send(statuses.clone()).expect("listening");
    assert_eq!(subscription.next().await, statuses);

    let settings = recorded("snapshot")["config"]["settings"].clone();
    let updated =
        json!({ "version": 1, "type": "settingsUpdated", "payload": { "settings": settings } });
    server.events.send(updated.clone()).expect("listening");
    assert_eq!(subscription.next().await, updated);

    server.settings.name("Renamed");
    server.events.send(updated).expect("listening");
    let snapshot = subscription.next().await;
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["config"]["environment"]["label"], "Renamed");
    assert_eq!(snapshot["config"]["settings"], settings);
}

async fn start(server: &Server) {
    for hook in &server.app.start {
        (hook.2)(tokio_util::sync::CancellationToken::new())
            .await
            .expect("started");
    }
}

#[tokio::test]
async fn welcome_then_ready() {
    let server = server(Map::new());
    let mut early = server.subscribe("subscribeServerLifecycle");
    start(&server).await;
    let theirs = recorded("lifecycle");
    for expected in theirs.as_array().expect("events") {
        let ours = server.scrub(&early.next().await);
        allowed::compare_event(&ours, expected);
    }
    let mut late = server.subscribe("subscribeServerLifecycle");
    assert_eq!(late.next().await["type"], "welcome");
    assert_eq!(late.next().await["type"], "ready");
}

/// Plays `talia-service`: the last update failed, and its release still waits.
struct Updates;

impl ServerUpdates for Updates {
    fn offer(&self) -> Option<UpdateOffer> {
        let mut capabilities = Map::new();
        capabilities.insert("serverSelfUpdate".to_owned(), json!("boot-service"));
        Some(UpdateOffer {
            server_version: "talia 0.4.0 (0.5.0 is ready)".to_owned(),
            capabilities,
        })
    }

    fn installation(&self) -> Map<String, Value> {
        Map::from_iter([("release".to_owned(), json!("0.4.0"))])
    }

    fn outcome(&self) -> Option<Value> {
        Some(json!({
            "id": "one", "fromVersion": "0.1.17", "targetVersion": "0.1.17",
            "status": "rolled-back", "reason": "It did not start.",
        }))
    }
}

impl Feature for Updates {
    fn name(&self) -> &'static str {
        "test updates"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ServerUpdates>(Arc::new(Self));
    }
}

#[tokio::test]
async fn a_newer_version_that_waits_and_how_an_update_ended_are_said() {
    let server = started(Map::new(), false, None, None, Some(&Updates));
    start(&server).await;
    let mut events = server.subscribe("subscribeServerLifecycle");
    events.next().await;
    let ready = events.next().await;
    serde_json::from_value::<talia_contracts::ServerLifecycleStreamReadyEvent>(ready.clone())
        .expect("upstream's form");
    assert_eq!(
        Some(&ready["payload"]["updateOutcome"]),
        Updates.outcome().as_ref()
    );
    let config = server.call("server.getConfig").await;
    let snapshot = server.subscribe("subscribeServerConfig").next().await;
    for environment in [
        &ready["payload"]["environment"],
        &config["environment"],
        &snapshot["config"]["environment"],
    ] {
        assert_eq!(environment["serverVersion"], "talia 0.4.0 (0.5.0 is ready)");
        let capabilities = &environment["capabilities"];
        assert_eq!(capabilities["serverSelfUpdate"], "boot-service");
        assert_eq!(capabilities["repositoryIdentity"], true);
        // Also what only talia's own apps read.
        assert_eq!(
            capabilities["serverInstallation"],
            json!({ "kind": "talia", "release": "0.4.0" })
        );
    }
}

#[tokio::test]
async fn probe_tells_the_time() {
    let server = server(Map::new());
    let ours = server.scrub(&server.call("server.probe").await);
    assert_eq!(ours, recorded("probe")["value"]);
}

#[tokio::test]
async fn welcome_names_the_bootstrapped_project() {
    let server = server_with(Map::new(), true);
    start(&server).await;
    let welcome = server.subscribe("subscribeServerLifecycle").next().await;
    assert_eq!(welcome["payload"]["bootstrapProjectId"], "project-1");
}

#[tokio::test]
async fn a_part_that_cannot_be_read_refuses_both_configs() {
    let error = json!({ "_tag": "KeybindingsConfigParseError", "detail": "unreadable" });
    let mut current = Map::new();
    current.insert("refusal".to_owned(), error.clone());
    let server = server(current);
    let request = RpcRequest::local("server.getConfig", json!({}));
    assert_eq!(
        server.app.rpc.call(request).await,
        Err(RpcError::Fail(error.clone()))
    );
    let (sender, mut items) = mpsc::unbounded_channel();
    let request = RpcRequest::local("subscribeServerConfig", json!({}));
    let streamed = server.app.rpc.stream(request, &mut Sink(sender)).await;
    assert_eq!(streamed, Err(RpcError::Fail(error)));
    assert!(items.try_recv().is_err());
}
