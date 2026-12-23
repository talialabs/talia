//! Replays what `tests/upstream/launches.mjs` recorded of upstream.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2TurnItemError;
use talia_kernel::{
    Admission, Cause, Cooldown, Credentials, DelegateLaunches, DelegatedLaunch, InstanceUsage,
    LaunchSlot, LimitReport, ResendWait, StoredLimit, TimedRetries, UsageReading,
};
use talia_launch_slots::service::{Around, Instances, Launches};
use talia_launch_slots::usage::Instance;
use talia_model::{ProviderInstanceId, RunAttemptId, ThreadId, Timestamp};
use talia_prims::{Clock, ManualClock};
use talia_provider::ModelCooldown;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
struct Recorded {
    start: i64,
    scenarios: Vec<Scenario>,
}

#[derive(Deserialize)]
struct Scenario {
    name: String,
    steps: Vec<Value>,
}

/// The configured instances, as a script last set them.
struct World {
    clock: ManualClock,
    instances: Mutex<Vec<Instance>>,
    changes: watch::Sender<u64>,
}

impl Instances for World {
    fn current(&self) -> Vec<Instance> {
        let instances = self.instances.lock();
        instances.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        let changes = self.changes.subscribe();
        futures_util::stream::unfold(changes, |mut changes| async move {
            changes.changed().await.ok()?;
            Some(((), changes))
        })
        .boxed()
    }
}

struct Server(Arc<World>);

impl Around for Server {
    fn clock(&self) -> Arc<dyn Clock> {
        Arc::new(self.0.clock.clone())
    }
    fn instances(&self) -> Arc<dyn Instances> {
        self.0.clone()
    }
}

/// What the tasks saw, in upstream's words.
#[derive(Default)]
struct Seen {
    ready: Vec<String>,
    released: u64,
    resend: Vec<(String, bool)>,
}

type Shared = Arc<Mutex<Seen>>;

struct Resend(Shared, String);

#[async_trait]
impl ResendWait for Resend {
    async fn set_waiting(&self, waiting: bool) -> Result<bool, Cause> {
        self.0
            .lock()
            .unwrap()
            .resend
            .push((self.1.clone(), waiting));
        Ok(true)
    }
}

type Slot = Arc<tokio::sync::Mutex<Option<Box<dyn Admission>>>>;

struct Task {
    admission: Slot,
    waits: JoinHandle<()>,
}

fn id<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn instance(recorded: &Value) -> Instance {
    let readings = recorded["readings"].as_array().unwrap().iter();
    let usage = InstanceUsage {
        snapshot: id(&recorded["snapshot"]),
        readings: readings
            .map(|reading| UsageReading {
                limits: id(&reading["limits"]),
                partial: reading["partial"] == true,
            })
            .collect(),
        workspace: recorded.get("workspace").map(id),
        awaiting_first_check: recorded["awaitingFirstCheck"] == true,
    };
    let credentials = &recorded["credentials"];
    let credentials = credentials.is_object().then(|| Credentials {
        kept_here: credentials["keptHere"] == true,
        key: text(&credentials["key"]).unwrap(),
    });
    Instance::of(&usage, credentials)
}

/// The recorded fields with those every stored item has.
fn error_item(recorded: &Value) -> OrchestrationV2TurnItemError {
    let mut item = json!({
        "type": "error", "threadId": "thread:one", "runId": "run:one", "nodeId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 1,
        "title": null, "completedAt": null,
    });
    let fields = item.as_object_mut().unwrap();
    for (key, value) in recorded.as_object().unwrap() {
        fields.insert(key.clone(), value.clone());
    }
    serde_json::from_value(item).unwrap()
}

struct Play {
    world: Arc<World>,
    launches: Arc<Launches>,
    seen: Shared,
    tasks: HashMap<String, Task>,
    retries: HashMap<String, TimedRetries>,
}

impl Play {
    fn acquire(&mut self, step: &Value) {
        let attempt = text(&step["attempt"]).unwrap();
        let released = Arc::clone(&self.seen);
        let resend = Resend(Arc::clone(&self.seen), attempt.clone());
        let resend: Arc<dyn ResendWait> = Arc::new(resend);
        let launch = DelegatedLaunch {
            instance: id(&step["instance"]),
            model: text(&step["model"]),
            parent: id::<ThreadId>(&step["parent"]),
            attempt: id::<RunAttemptId>(&step["attempt"]),
            checkout: text(&step["checkout"]),
            slot: LaunchSlot {
                capacity: step["capacity"].as_u64().unwrap() as usize,
                release: Arc::new(move || released.lock().unwrap().released += 1),
                resend: (step["resend"] == true).then_some(resend),
            },
        };
        let admission = Slot::default();
        let (launches, slot) = (Arc::clone(&self.launches), Arc::clone(&admission));
        let (seen, name) = (Arc::clone(&self.seen), attempt.clone());
        let waits = tokio::spawn(async move {
            let mut slot = slot.lock().await;
            *slot = Some(launches.acquire(launch).await.unwrap());
            seen.lock().unwrap().ready.push(name);
        });
        self.tasks.insert(attempt, Task { admission, waits });
    }

    fn is_ready(&self, attempt: &str) -> bool {
        let seen = self.seen.lock().unwrap();
        seen.ready.iter().any(|ready| ready == attempt)
    }

    fn unready(&self, attempt: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.ready.retain(|ready| ready != attempt);
    }

    /// What `valid` answered.
    async fn perform(&mut self, step: &Value) -> Option<Value> {
        let attempt = text(&step["attempt"]).unwrap_or_default();
        match step["op"].as_str().unwrap() {
            "instances" => {
                let instances = step["instances"].as_array().unwrap();
                *self.world.instances.lock().unwrap() = instances.iter().map(instance).collect();
                self.world.changes.send_modify(|count| *count += 1);
            }
            "acquire" => self.acquire(step),
            "valid" if !self.is_ready(&attempt) => return Some(Value::Null),
            "valid" => {
                let slot = self.tasks[&attempt].admission.lock().await;
                return Some(slot.as_ref().unwrap().valid().await.into());
            }
            "retry" if !self.is_ready(&attempt) => {}
            "retry" => {
                self.unready(&attempt);
                let seen = Arc::clone(&self.seen);
                let task = self.tasks.get_mut(&attempt).unwrap();
                let slot = Arc::clone(&task.admission);
                task.waits = tokio::spawn(async move {
                    slot.lock().await.as_ref().unwrap().retry().await.unwrap();
                    seen.lock().unwrap().ready.push(attempt);
                });
            }
            "leave" => {
                self.unready(&attempt);
                let task = self.tasks.remove(&attempt).unwrap();
                task.waits.abort();
                let _ = task.waits.await;
                task.admission.lock().await.take();
            }
            "accepted" => self.launches.accepted(&id(&step["attempt"])).await,
            "finish" => {
                let succeeded = step["succeeded"] == true;
                self.launches.finish(&id(&step["attempt"]), succeeded).await;
            }
            "observe" => self.observe(step).await,
            "restore" => {
                let limit = StoredLimit {
                    instance: id(&step["instance"]),
                    model: text(&step["model"]).unwrap(),
                    reset_at: text(&step["resetAt"]),
                    at: Timestamp::parse(step["at"].as_str().unwrap()).unwrap(),
                };
                self.launches.restore(limit).await;
            }
            "advance" => {
                let millis = step["millis"].as_u64().unwrap();
                self.world
                    .clock
                    .advance(Duration::from_millis(millis))
                    .await;
            }
            other => panic!("no such step: {other}"),
        }
        None
    }

    async fn observe(&mut self, step: &Value) {
        let retries = self.retries.entry(text(&step["run"]).unwrap());
        let instance: ProviderInstanceId = id(&step["instance"]);
        let current = step["loginCurrent"].as_bool();
        let ask = move |_: Option<(&str, &str)>| current;
        let cooldown = &step["cooldown"];
        let report = LimitReport {
            instance: &instance,
            item: &error_item(&step["item"]),
            model: step["model"].as_str(),
            rate_limited: step["rateLimited"] == true,
            cooldown: cooldown.is_object().then(|| Cooldown {
                model: text(&cooldown["model"]).unwrap(),
                reported: ModelCooldown {
                    reset_at: text(&cooldown["resetAt"]),
                    window_id: text(&cooldown["windowId"]),
                    account_reset_at: cooldown.get("accountResetAt").map(text),
                },
            }),
            retries: retries.or_default(),
            login_current: Some(&ask),
        };
        self.launches.observe(report).await;
    }

    async fn after(&self, valid: Option<Value>) -> Value {
        let blocks = self.launches.quota_blocks().await;
        let seen = self.seen.lock().unwrap();
        let mut after = json!({ "ready": seen.ready, "released": seen.released });
        if !seen.resend.is_empty() {
            after["resend"] = json!(seen.resend);
        }
        if let Some(valid) = valid {
            after["valid"] = valid;
        }
        after["blocks"] = json!(blocks);
        after
    }
}

async fn play(start: i64, scenario: &Scenario) -> Result<(), String> {
    let world = Arc::new(World {
        clock: ManualClock::at(start),
        instances: Mutex::default(),
        changes: watch::Sender::new(0),
    });
    let launches = Arc::new(Launches::new(Server(Arc::clone(&world))));
    let stop = CancellationToken::new();
    let dispatcher = tokio::spawn(launches.run(stop.clone()));
    world.clock.advance(Duration::ZERO).await;
    let mut play = Play {
        world: Arc::clone(&world),
        launches,
        seen: Shared::default(),
        tasks: HashMap::new(),
        retries: HashMap::new(),
    };
    for (at, step) in scenario.steps.iter().enumerate() {
        let valid = play.perform(step).await;
        world.clock.advance(Duration::ZERO).await;
        let after = play.after(valid).await;
        if after != step["after"] {
            let mut told = step.clone();
            told.as_object_mut().unwrap().remove("after");
            return Err(format!(
                "{}, step {at}: {told}\n  upstream {}\n  talia    {after}",
                scenario.name, step["after"]
            ));
        }
    }
    stop.cancel();
    dispatcher.await.unwrap();
    Ok(())
}

/// `TALIA_RECORDED` names another recording, for a longer run by hand.
#[tokio::test]
async fn launches_as_upstream_does() {
    let recorded = match std::env::var("TALIA_RECORDED") {
        Ok(path) => std::fs::read_to_string(path).unwrap(),
        Err(_) => include_str!("../upstream/launches.json").to_owned(),
    };
    let recorded: Recorded = serde_json::from_str(&recorded).unwrap();
    let mut wrong = Vec::new();
    for scenario in &recorded.scenarios {
        wrong.extend(play(recorded.start, scenario).await.err());
    }
    let (count, all) = (wrong.len(), recorded.scenarios.len());
    assert!(
        wrong.is_empty(),
        "{count} of {all} differ:\n{}",
        wrong[..count.min(std::env::var("TALIA_SHOW").map_or(6, |n| n.parse().unwrap()))]
            .join("\n")
    );
}
