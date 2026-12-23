//! The lists an OpenCode 2 changes by itself: the cases of upstream's
//! `status.test.ts` for its catalog watch, and of `driver.ts` for a folder's
//! scan, against a configured server in the test's own process.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::{
    DriverFactory, ProviderSnapshot, ProviderSnapshots, ProviderStatus, testing::CountingUuids,
};
use talia_model::ProviderInstanceId;
use talia_opencode::{Host, OpenCodeFactory};
use talia_prims::ManualClock;
use tokio::sync::broadcast;

#[derive(Clone)]
struct Server {
    events: broadcast::Sender<Value>,
    /// The names of the models it lists.
    models: Arc<Mutex<Vec<&'static str>>>,
    model_reads: Arc<AtomicUsize>,
    subscriptions: Arc<AtomicUsize>,
    down: Arc<AtomicBool>,
    /// A read of the models is never answered.
    stuck: Arc<AtomicBool>,
}

impl Server {
    fn list(&self, models: &[&'static str]) {
        *self.models.lock().unwrap_or_else(PoisonError::into_inner) = models.to_vec();
    }

    fn push(&self, kind: &str, directory: Option<&str>) {
        let mut event = json!({ "id": "evt", "created": 1, "type": kind, "data": {} });
        if let Some(directory) = directory {
            event["location"] = json!({ "directory": directory });
        }
        // Nobody may listen.
        let _ = self.events.send(event);
    }

    fn listeners(&self) -> usize {
        self.events.receiver_count()
    }

    fn reads(&self) -> usize {
        self.model_reads.load(Ordering::Relaxed)
    }
}

fn model(id: &str) -> Value {
    json!({
        "id": id, "providerID": "parity", "name": id, "variants": [],
        "time": { "released": 0 }, "cost": [], "status": "active",
        "limit": { "context": 1000, "output": 100 },
    })
}

async fn answer(State(server): State<Server>, uri: Uri) -> Response {
    let json = |value: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (kind, value.to_string()).into_response()
    };
    if server.down.load(Ordering::Relaxed) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    match uri.path() {
        "/api/event" => {
            server.subscriptions.fetch_add(1, Ordering::Relaxed);
            let events = server.events.subscribe();
            let stream = futures_util::stream::unfold(events, |mut events| async move {
                let event = events.recv().await.ok()?;
                if event["type"] == "end-stream" {
                    return None;
                }
                let frame = format!("data: {event}\n\n");
                Some((Ok::<_, std::convert::Infallible>(frame), events))
            });
            let kind = [(header::CONTENT_TYPE, "text/event-stream")];
            (kind, Body::from_stream(stream)).into_response()
        }
        "/api/info" => json(json!({ "version": "2.3.4", "pid": 1 })),
        "/api/model" => {
            server.model_reads.fetch_add(1, Ordering::Relaxed);
            if server.stuck.load(Ordering::Relaxed) {
                std::future::pending::<()>().await;
            }
            let models = server.models.lock().unwrap_or_else(PoisonError::into_inner);
            let models: Vec<Value> = models.iter().map(|id| model(id)).collect();
            json(json!({ "data": models }))
        }
        "/api/model/default" => json(json!({ "data": null })),
        "/api/provider" | "/api/skill" | "/api/command" => json(json!({ "data": [] })),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// What the server's list was told.
#[derive(Default)]
struct Told {
    restated: AtomicUsize,
    rescanned: Mutex<Vec<String>>,
}

impl Told {
    fn restated(&self) -> usize {
        self.restated.load(Ordering::Relaxed)
    }

    fn rescanned(&self) -> Vec<String> {
        let rescanned = self.rescanned.lock();
        rescanned.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[async_trait]
impl ProviderSnapshots for Told {
    fn current(&self) -> Vec<ProviderSnapshot> {
        Vec::new()
    }

    async fn refresh(&self, _instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        Vec::new()
    }

    fn restate(&self, _instance: &ProviderInstanceId) {
        self.restated.fetch_add(1, Ordering::Relaxed);
    }

    fn rescan_instance_workspace(&self, _instance: &ProviderInstanceId, cwd: &str) {
        let mut rescanned = self
            .rescanned
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        rescanned.push(cwd.to_owned());
    }
}

struct Watched {
    server: Server,
    told: Arc<Told>,
    clock: ManualClock,
    factory: OpenCodeFactory,
    config: Value,
    status: Arc<dyn ProviderStatus>,
    _home: tempfile::TempDir,
}

/// Runs `work` while time passes, a little at a time, so that what waits for
/// the server gets its answer before a limit of its own ends.
async fn passing<T>(clock: &ManualClock, work: impl Future<Output = T>) -> T {
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return done,
            () = async {
                for _ in 0..64 {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
        clock.advance(Duration::from_millis(10)).await;
    }
}

impl Watched {
    async fn new(models: &[&'static str]) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = Server {
            events: broadcast::channel(64).0,
            models: Arc::default(),
            model_reads: Arc::default(),
            subscriptions: Arc::default(),
            down: Arc::default(),
            stuck: Arc::default(),
        };
        server.list(models);
        let app = Router::new().fallback(answer).with_state(server.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let home = tempfile::tempdir().unwrap();
        let told = Arc::new(Told::default());
        let clock = ManualClock::at(0);
        let factory = OpenCodeFactory::new(Host {
            env: talia_kernel::Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(CountingUuids::default()),
            },
            process_env: Default::default(),
            home: home.path().to_owned(),
            cwd: home.path().to_owned(),
            state_dir: home.path().to_owned(),
            attachments_dir: home.path().to_owned(),
            mcp: Default::default(),
            continuations: Default::default(),
            scopes: Default::default(),
            background_compaction: Arc::new(|| false),
            snapshots: Want::ready(Arc::clone(&told) as Arc<dyn ProviderSnapshots>),
        });
        // No program of this machine is run for the installed version.
        let config = json!({"driver": "opencode", "enabled": true, "config": {
            "serverUrl": url, "binaryPath": home.path().join("none"),
        }});
        let id = ProviderInstanceId::try_from("opencode".to_owned()).unwrap();
        let status = factory.status(&id, &config).unwrap().unwrap();
        Self {
            server,
            told,
            clock,
            factory,
            config,
            status,
            _home: home,
        }
    }

    async fn check(&self) -> Value {
        passing(&self.clock, self.status.check(0)).await
    }

    /// Lets time pass until `done`.
    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        let waited = async {
            while !done() {
                for _ in 0..64 {
                    tokio::task::yield_now().await;
                }
                self.clock.advance(Duration::from_millis(10)).await;
            }
        };
        let waited = tokio::time::timeout(Duration::from_secs(20), waited).await;
        waited.unwrap_or_else(|_| panic!("{what} never came"));
    }

    /// Lets `seconds` pass with what they bring.
    async fn pass(&self, seconds: u32) {
        for _ in 0..seconds * 100 {
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            self.clock.advance(Duration::from_millis(10)).await;
        }
    }

    /// The slugs `snapshot` lists once brought up to date.
    fn listed(&self, snapshot: &Value) -> Vec<String> {
        let mut shown = snapshot.clone();
        self.status.restate(&mut shown);
        let models = shown["models"].as_array().unwrap().iter();
        models
            .map(|it| it["slug"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// "publishes the catalog OpenCode lists after its startup snapshot had
/// settled".
#[tokio::test]
async fn the_list_is_published_again_once_opencode_says_it_changed() {
    let watched = Watched::new(&["startup-only"]).await;
    let checked = watched.check().await;
    assert_eq!(watched.listed(&checked), ["parity/startup-only"]);
    watched
        .until("the watch's first list", || watched.told.restated() == 1)
        .await;
    // Past the debounce of the reading the check asked for.
    watched.pass(1).await;

    watched.server.list(&["live-only"]);
    watched.server.push("session.updated", None);
    watched.pass(1).await;
    assert_eq!(watched.listed(&checked), ["parity/startup-only"]);

    // One change is announced as a burst of events: it is read once.
    let reads = watched.server.reads();
    for _ in 0..3 {
        watched.server.push("model.updated", None);
    }
    watched
        .until("the newer list", || watched.told.restated() == 2)
        .await;
    watched.pass(1).await;
    assert_eq!(watched.server.reads(), reads + 1);
    let mut shown = checked.clone();
    watched.status.restate(&mut shown);
    assert_eq!(shown["message"], "OpenCode 2.3.4 lists 1 model.");
    assert_eq!(shown["auth"]["status"], "authenticated");
    assert_eq!(watched.listed(&checked), ["parity/live-only"]);

    // A check that failed reports what it found, whatever was listed.
    let mut failed = checked.clone();
    failed["status"] = "error".into();
    let before = failed.clone();
    watched.status.restate(&mut failed);
    assert_eq!(failed, before);
}

/// "keeps the last listed catalog once its server has stopped".
#[tokio::test]
async fn the_list_stays_once_its_server_has_stopped() {
    let watched = Watched::new(&["live-only"]).await;
    let checked = watched.check().await;
    watched
        .until("the watch's first list", || watched.told.restated() == 1)
        .await;
    watched.pass(1).await;

    watched.server.down.store(true, Ordering::Relaxed);
    watched.server.push("model.updated", None);
    watched.server.push("end-stream", None);
    watched.pass(10).await;
    assert_eq!(watched.listed(&checked), ["parity/live-only"]);
    assert_eq!(watched.server.listeners(), 0);

    // The next check's read follows the restarted server.
    watched.server.down.store(false, Ordering::Relaxed);
    watched.server.list(&["after-restart"]);
    let again = watched.check().await;
    watched
        .until("the restarted server's list", || {
            watched.told.restated() == 2
        })
        .await;
    assert_eq!(watched.listed(&again), ["parity/after-restart"]);
}

/// The stream halts the watch, whatever is being read (`haltStrategy: "left"`).
#[tokio::test]
async fn a_stream_that_ends_while_a_list_is_read_is_listened_to_anew() {
    let watched = Watched::new(&["live-only"]).await;
    watched.check().await;
    watched
        .until("the watch's first list", || watched.told.restated() == 1)
        .await;
    watched.pass(1).await;
    // That of the models, and that of the folders' scans.
    let listeners = watched.server.listeners();
    assert_eq!(listeners, 2);

    watched.server.stuck.store(true, Ordering::Relaxed);
    let reads = watched.server.reads();
    watched.server.push("model.updated", None);
    watched
        .until("the read that hangs", || watched.server.reads() > reads)
        .await;
    watched.server.push("end-stream", None);
    watched.pass(1).await;
    assert_eq!(watched.server.listeners(), 0);

    watched.server.stuck.store(false, Ordering::Relaxed);
    watched.check().await;
    watched.pass(1).await;
    assert_eq!(watched.server.listeners(), listeners);
}

#[tokio::test]
async fn a_folders_later_skills_have_it_read_again() {
    let watched = Watched::new(&["startup-only"]).await;
    watched.check().await;
    let machine = json!({ "models": [] });
    let folder = passing(&watched.clock, watched.status.folder("/work", &machine));
    let scan = async {
        // The folder's scan ends while it is read; the watch of the models and
        // the listener for scans are both subscribed, and the read's own.
        while watched.server.listeners() < 3 {
            tokio::task::yield_now().await;
        }
        watched.server.push("command.updated", Some("/work"));
        watched.server.push("skill.updated", Some("/work"));
    };
    let (folder, ()) = tokio::join!(folder, scan);
    assert!(folder.is_some());
    watched.pass(1).await;
    assert_eq!(watched.told.rescanned(), Vec::<String>::new());

    // A skill added after the scan, of a folder listed and of one never asked.
    watched.server.push("skill.updated", Some("/elsewhere"));
    watched.server.push("skill.updated", Some("/work"));
    watched
        .until("the folder's rescan", || {
            !watched.told.rescanned().is_empty()
        })
        .await;
    watched.pass(1).await;
    assert_eq!(watched.told.rescanned(), ["/work"]);
}

#[tokio::test]
async fn an_instance_switched_off_or_taken_away_is_not_followed() {
    let watched = Watched::new(&["startup-only"]).await;
    watched.check().await;
    watched
        .until("the watch's first list", || watched.told.restated() == 1)
        .await;
    watched.pass(1).await;

    let mut off = watched.config.clone();
    off["enabled"] = false.into();
    let id = ProviderInstanceId::try_from("opencode".to_owned()).unwrap();
    let other = watched.factory.status(&id, &off).unwrap().unwrap();
    watched
        .until("the end of what listened", || {
            watched.server.listeners() == 0
        })
        .await;
    let reads = watched.server.reads();
    watched.server.list(&["live-only"]);
    watched.server.push("model.updated", None);
    watched.pass(1).await;
    assert_eq!(watched.server.reads(), reads);
    assert_eq!(watched.told.restated(), 1);
    drop(other);
}

#[tokio::test]
async fn what_listens_ends_once_nobody_shows_the_instance() {
    let mut watched = Watched::new(&["startup-only"]).await;
    watched.check().await;
    watched
        .until("the watch's first list", || watched.told.restated() == 1)
        .await;
    assert!(watched.server.listeners() > 0);
    // The instance is taken out of the settings: its status is dropped.
    let id = ProviderInstanceId::try_from("other".to_owned()).unwrap();
    let other = watched.factory.status(&id, &watched.config).unwrap();
    watched.status = other.unwrap();
    watched
        .until("the end of what listened", || {
            watched.server.listeners() == 0
        })
        .await;
}
