//! The periodic check against upstream's own
//! (`fixtures/interval.json`, made by `oracle/interval.mjs`): the same answers
//! and times, what is asked of the driver and what shows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts::{ProviderInstanceId, ServerSettings};
use talia_kernel::{
    BackgroundWork, Cause, DriverFactory, DriverList, ProviderStatus, SettingsReader, cause,
};
use talia_prims::{Clock, ManualClock};
use talia_provider::ProviderAdapter;
use talia_providers::{Providers, Timeouts};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::machine::{Machine, read};

fn iso(millis: i64) -> String {
    talia_prims::datetime::DateTimeUtc::from_millis(millis)
        .unwrap()
        .format_iso()
}

/// Limits as the fixture writes them short: nothing, how much of one window is
/// used, or why there are none.
fn limits(short: &Value, now: i64) -> Option<Value> {
    match short {
        Value::Null => None,
        Value::String(reason) => Some(json!({
            "checkedAt": iso(now),
            "windows": [],
            "unavailable": {"reason": reason},
        })),
        used => Some(json!({
            "checkedAt": iso(now),
            "windows": [{"id": "w", "kind": "session", "label": "Session", "usedPercent": used}],
        })),
    }
}

fn short(limits: &Value) -> Value {
    let reason = &limits["unavailable"]["reason"];
    if reason.is_null() {
        limits["windows"][0]["usedPercent"].clone()
    } else {
        reason.clone()
    }
}

fn entry(answer: &Value, now: i64) -> Value {
    let mut entry = json!({
        "instanceId": "kiro",
        "driver": "kiro",
        "enabled": answer["enabled"].as_bool().unwrap_or(true),
        "installed": answer["installed"].as_bool().unwrap_or(true),
        "version": "1.0.0",
        "status": answer["status"],
        "auth": {"status": answer["auth"]},
        "checkedAt": iso(now),
        "models": [],
        "slashCommands": [],
        "skills": [],
    });
    if let Some(limits) = limits(&answer["limits"], now) {
        entry["usageLimits"] = limits;
    }
    entry
}

struct Script {
    flavor: String,
    checks: Vec<Value>,
    reads: Vec<Value>,
    /// Upstream's answers of the drivers' own rules.
    rules: Vec<Value>,
    asked: Mutex<Vec<(i64, &'static str)>>,
    counts: Mutex<(usize, usize)>,
}

/// Each answer is used once; the last one stays.
fn next(list: &[Value], count: &mut usize) -> Value {
    let answer = list.get(*count).or(list.last()).cloned();
    *count += 1;
    answer.unwrap_or(Value::Null)
}

struct Scripted(Arc<Script>);

#[async_trait]
impl ProviderStatus for Scripted {
    fn pending(&self, now: i64) -> Value {
        let pending = json!({"status": "warning", "auth": "unknown", "installed": false});
        entry(&pending, now)
    }

    async fn check(&self, now: i64) -> Value {
        self.0.asked.lock().unwrap().push((now, "check"));
        let answer = next(&self.0.checks, &mut self.0.counts.lock().unwrap().0);
        entry(&answer, now)
    }

    async fn limits(&self, now: i64) -> Option<Value> {
        self.0.asked.lock().unwrap().push((now, "limits"));
        let answer = next(&self.0.reads, &mut self.0.counts.lock().unwrap().1);
        limits(&answer, now)
    }

    /// Looked up in what upstream's rule of this flavor answered.
    fn checks_on_interval(&self, shown: &Value) -> bool {
        if self.0.flavor == "default" {
            return true;
        }
        let read = |entry: &Value| {
            let limits = entry.get("usageLimits").map(short);
            json!([
                entry["enabled"],
                entry["installed"],
                entry["status"],
                entry["auth"]["status"],
                limits.map(|short| if short.is_number() {
                    json!("windows")
                } else {
                    short
                }),
            ])
        };
        let wanted = read(shown);
        let rule = self
            .0
            .rules
            .iter()
            .find(|rule| read(&rule["entry"]) == wanted);
        rule.unwrap_or_else(|| panic!("upstream was not asked about {wanted}"))
            [self.0.flavor.as_str()]
        .as_bool()
        .unwrap()
    }

    fn rereads_limits(&self) -> bool {
        self.0.flavor == "opencode"
    }
}

struct Driver(Arc<Script>);

impl DriverFactory for Driver {
    fn driver(&self) -> &'static str {
        "kiro"
    }
    fn adapter(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        Err(cause(std::io::Error::other("no threads here")))
    }
    fn status(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::new(Scripted(Arc::clone(&self.0)))))
    }
}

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

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// What upstream recorded of the entry and of the calls since the step before.
fn step(providers: &Providers, script: &Script, action: &Value) -> Value {
    let list = providers.current();
    let shown = list.iter().find(|one| one["instanceId"] == "kiro").unwrap();
    let asked: Vec<Value> = std::mem::take(&mut *script.asked.lock().unwrap())
        .into_iter()
        .map(|(at, what)| json!([at, what]))
        .collect();
    json!({
        "action": action,
        "calls": asked,
        "shown": {
            "status": shown["status"],
            "auth": shown["auth"]["status"],
            "limits": shown.get("usageLimits").map(short),
        },
    })
}

async fn replay(scenario: &Value, rules: &[Value]) -> Vec<Value> {
    let list = |key: &str| scenario[key].as_array().unwrap().clone();
    let script = Arc::new(Script {
        flavor: scenario["flavor"].as_str().unwrap().to_owned(),
        checks: list("checks"),
        reads: list("reads"),
        rules: rules.to_vec(),
        asked: Mutex::default(),
        counts: Mutex::default(),
    });
    let machine = Machine::new();
    machine.configure(|instances| {
        instances.clear();
        instances.insert(
            "claudeAgent".to_owned(),
            json!({"driver": "claudeAgent", "enabled": false}),
        );
        instances.insert("kiro".to_owned(), json!({"driver": "kiro"}));
    });
    let clock = Arc::new(ManualClock::at(0));
    let settings = Arc::clone(&machine.settings);
    let drivers = DriverList(vec![Arc::new(Driver(Arc::clone(&script)))]);
    let time = Arc::clone(&clock);
    let providers = Providers::new(
        machine.host(Timeouts::default()),
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        move || Arc::clone(&time) as Arc<dyn Clock>,
        Want::absent(),
    );
    let reader = Arc::new(Reader {
        settings: Arc::clone(&machine.settings),
        changed: watch::Sender::new(()),
    });
    let mut watching = Some(providers.changes());
    let stop = CancellationToken::new();
    let task = tokio::spawn(Arc::clone(&providers).run(Some(reader.clone()), stop.clone()));
    settle().await;

    let mut steps = vec![step(&providers, &script, &Value::Null)];
    for recorded in scenario["steps"].as_array().unwrap().iter().skip(1) {
        let action = &recorded["action"];
        if let Some(millis) = action["advance"].as_u64() {
            clock.advance(Duration::from_millis(millis)).await;
        } else if action["refresh"] == true {
            providers.refresh(None).await;
        } else if let Some(on) = action["watching"].as_bool() {
            watching = on.then(|| providers.changes());
        } else {
            let mut next = serde_json::to_value(&**machine.settings.lock().unwrap()).unwrap();
            next["providerHealthRefreshInterval"] = action["interval"].clone();
            *machine.settings.lock().unwrap() = Arc::new(serde_json::from_value(next).unwrap());
            reader.changed.send(()).unwrap();
        }
        settle().await;
        steps.push(step(&providers, &script, action));
    }
    drop(watching);
    stop.cancel();
    task.await.unwrap();
    steps
}

/// Numbers of one value are equal however they were written.
fn plain(value: &Value) -> Value {
    serde_json::from_str(&talia_json::to_string(value).unwrap()).unwrap()
}

#[tokio::test]
async fn the_periodic_check_asks_and_shows_what_upstreams_does() {
    let recorded = read("interval.json");
    let rules = recorded["rules"].as_array().unwrap();
    let scenarios = recorded["scenarios"].as_array().unwrap();
    assert!(scenarios.len() >= 20);
    for scenario in scenarios {
        let steps = replay(scenario, rules).await;
        let expected = scenario["steps"].as_array().unwrap();
        for (at, (ours, theirs)) in steps.iter().zip(expected).enumerate() {
            assert_eq!(
                plain(ours),
                plain(theirs),
                "{} (step {at})",
                scenario["name"]
            );
        }
        assert_eq!(steps.len(), expected.len());
    }
}

/// Asked for, or not, whoever reads the list.
struct Asks(AtomicBool);

impl BackgroundWork for Asks {
    fn host_work(&self) -> bool {
        true
    }

    fn status_work(&self, _: &str) -> bool {
        true
    }

    fn provider_work(&self, instance: Option<&str>) -> bool {
        assert_eq!(instance, Some("kiro"));
        self.0.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn the_periodic_check_runs_when_the_background_policy_asks_for_it() {
    let machine = Machine::new();
    machine.configure(|instances| {
        instances.clear();
        instances.insert(
            "claudeAgent".to_owned(),
            json!({"driver": "claudeAgent", "enabled": false}),
        );
        instances.insert("kiro".to_owned(), json!({"driver": "kiro"}));
    });
    let script = Arc::new(Script {
        flavor: "default".to_owned(),
        checks: vec![json!({"status": "ready", "auth": "authenticated"})],
        reads: Vec::new(),
        rules: Vec::new(),
        asked: Mutex::default(),
        counts: Mutex::default(),
    });
    let clock = Arc::new(ManualClock::at(0));
    let settings = Arc::clone(&machine.settings);
    let drivers = DriverList(vec![Arc::new(Driver(Arc::clone(&script)))]);
    let time = Arc::clone(&clock);
    let providers = Providers::new(
        machine.host(Timeouts::default()),
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        move || Arc::clone(&time) as Arc<dyn Clock>,
        Want::absent(),
    );
    let policy = Arc::new(Asks(AtomicBool::new(false)));
    providers.follow_policy(Arc::clone(&policy) as _);
    let watching = providers.changes();
    let stop = CancellationToken::new();
    let task = tokio::spawn(Arc::clone(&providers).run(None, stop.clone()));
    settle().await;
    let checks = || script.counts.lock().unwrap().0;
    assert_eq!(checks(), 1);

    clock.advance(Duration::from_secs(3600)).await;
    settle().await;
    assert_eq!(
        checks(),
        1,
        "a client reads the list, but none asks for checks"
    );

    drop(watching);
    policy.0.store(true, Ordering::SeqCst);
    clock.advance(Duration::from_secs(3600)).await;
    settle().await;
    assert!(checks() > 1);
    stop.cancel();
    task.await.unwrap();
}
