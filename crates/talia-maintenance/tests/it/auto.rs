//! Updates that nobody asked for, against what upstream's own code did with the
//! same releases and the same lock folders (`upstream/make-auto.mjs`), and the
//! lease this server holds while its agents work.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_maintenance::{Fleet, Seen, machine_has_work, publish_work, sweep};
use talia_prims::{ManualClock, SystemClock, UuidSource};
use tokio::sync::watch;

const SCENARIOS: &str = include_str!("../upstream/auto-scenarios.json");
const EXPECTED: &str = include_str!("../upstream/expected-auto.json");

/// A scenario's instances and server, as its steps change them.
#[derive(Default)]
struct World {
    instances: Vec<Map<String, Value>>,
    auto: bool,
    checks: bool,
    work: bool,
    machine: bool,
    /// From which question of a sweep on another server works.
    busy_from: Option<u64>,
    asked: u64,
    drop: Vec<String>,
    states: Vec<(String, Value)>,
    ended: u32,
    log: Vec<String>,
}

struct Made(Mutex<World>);

fn snapshot(instance: &Map<String, Value>, states: &[(String, Value)]) -> Value {
    let or = |key: &str, default: Value| instance.get(key).cloned().unwrap_or(default);
    let id = instance["id"].as_str().unwrap();
    let mut snapshot = json!({
        "instanceId": id,
        "driver": "codex",
        "enabled": or("enabled", true.into()),
        "versionAdvisory": {
            "status": or("status", "behind_latest".into()),
            "canUpdate": or("canUpdate", true.into()),
            "latestVersion": or("latest", "1.0.0".into()),
        },
    });
    if let Some(compatibility) = instance.get("compatibility").filter(|it| !it.is_null()) {
        snapshot["compatibilityAdvisory"] = json!({"latestVersionStatus": compatibility});
    }
    if let Some((_, state)) = states.iter().rfind(|(of, _)| of == id) {
        snapshot["updateState"] = state.clone();
    }
    snapshot
}

impl World {
    fn list(&self) -> Vec<Value> {
        let instances = self.instances.iter();
        instances.map(|it| snapshot(it, &self.states)).collect()
    }

    fn installation(&self, instance: &str) -> Option<String> {
        let mut instances = self.instances.iter();
        let found = instances.find(|it| it["id"] == instance)?;
        found.get("installation")?.as_str().map(str::to_owned)
    }
}

#[async_trait]
impl Fleet for Made {
    async fn eligible(&self) -> bool {
        let mut world = self.0.lock().unwrap();
        if !world.auto || !world.checks || world.work {
            return false;
        }
        world.asked += 1;
        !world.machine && world.busy_from.is_none_or(|from| world.asked < from)
    }

    async fn refresh(&self) -> Vec<Value> {
        let mut world = self.0.lock().unwrap();
        world.log.push("refresh".to_owned());
        world.list()
    }

    fn list(&self) -> Vec<Value> {
        self.0.lock().unwrap().list()
    }

    async fn installation(&self, instance: &str) -> Option<String> {
        self.0.lock().unwrap().installation(instance)
    }

    async fn update(&self, instance: &str, release: &str) {
        let mut world = self.0.lock().unwrap();
        world.log.push(format!("update {instance} {release}"));
        if world.drop.iter().any(|it| it == instance) {
            return;
        }
        world.ended += 1;
        let state = json!({"finishedAt": format!("end-{}", world.ended)});
        let installation = world.installation(instance);
        let ids: Vec<String> = (world.instances.iter())
            .map(|it| it["id"].as_str().unwrap().to_owned())
            .filter(|id| {
                id == instance || installation.is_some() && world.installation(id) == installation
            })
            .collect();
        for id in ids {
            world.states.push((id, state.clone()));
        }
    }
}

/// What a sweep asked for after each step that has one.
async fn run(scenario: &Value) -> Vec<Vec<String>> {
    let objects = |value: &Value| {
        let list = value.as_array().unwrap().iter();
        list.map(|it| it.as_object().unwrap().clone()).collect()
    };
    let made = Made(Mutex::new(World {
        instances: objects(&scenario["instances"]),
        auto: true,
        checks: true,
        ..World::default()
    }));
    let (mut seen, mut now, mut results) = (Seen::default(), 0, Vec::new());
    for step in scenario["steps"].as_array().unwrap() {
        {
            let mut world = made.0.lock().unwrap();
            let settings = &step["settings"];
            let flag = |value: &Value, old: bool| value.as_bool().unwrap_or(old);
            world.auto = flag(&settings["autoUpdateProviders"], world.auto);
            world.checks = flag(&settings["enableProviderUpdateChecks"], world.checks);
            world.work = flag(&step["work"], world.work);
            world.machine = flag(&step["machine"], world.machine);
            for (id, change) in step["instances"].as_object().into_iter().flatten() {
                let instance = world.instances.iter_mut().find(|it| it["id"] == **id);
                instance
                    .unwrap()
                    .extend(change.as_object().unwrap().clone());
            }
            world.busy_from = step["busyFrom"].as_u64();
            world.asked = 0;
            world.drop = serde_json::from_value(step["drop"].clone()).unwrap_or_default();
        }
        now += step["advance"].as_i64().unwrap_or_default();
        if step["sweep"] == true {
            sweep(&made, now, &mut seen).await;
            results.push(std::mem::take(&mut made.0.lock().unwrap().log));
        }
    }
    results
}

#[tokio::test]
async fn a_sweep_asks_for_the_updates_upstreams_does() {
    let scenarios: Value = serde_json::from_str(SCENARIOS).unwrap();
    let expected: Value = serde_json::from_str(EXPECTED).unwrap();
    let scenarios = scenarios.as_array().unwrap();
    assert_eq!(
        scenarios.len(),
        expected["sweeps"].as_array().unwrap().len()
    );
    for (scenario, expected) in scenarios.iter().zip(expected["sweeps"].as_array().unwrap()) {
        let results = run(scenario).await;
        assert_eq!(json!(results), expected["results"], "{}", scenario["name"]);
    }
}

fn made(path: &Path, age: u64, file: bool, now: SystemTime) {
    if file {
        std::fs::write(path, "").unwrap();
    } else {
        std::fs::create_dir(path).unwrap();
    }
    let at = now - Duration::from_secs(age);
    std::fs::File::open(path).unwrap().set_modified(at).unwrap();
}

fn locks(temporary: &Path) -> PathBuf {
    temporary.join("t3code-provider-updates")
}

#[test]
fn other_servers_work_is_seen_as_upstream_sees_it() {
    let expected: Value = serde_json::from_str(EXPECTED).unwrap();
    let clock = ManualClock::at(10_000_000);
    let now = UNIX_EPOCH + Duration::from_secs(10_000);
    for layout in expected["folders"].as_array().unwrap() {
        let temporary = tempfile::tempdir().unwrap();
        let folder = locks(temporary.path());
        match &layout["entries"] {
            Value::Array(entries) => {
                std::fs::create_dir(&folder).unwrap();
                for entry in entries {
                    let path = folder.join(entry["name"].as_str().unwrap());
                    let age = entry["age"].as_u64().unwrap();
                    made(&path, age, entry["file"] == true, now);
                }
            }
            Value::String(_) => std::fs::write(&folder, "").unwrap(),
            _ => {}
        }
        let work = machine_has_work(temporary.path(), &clock);
        assert_eq!(layout["work"], work, "{}", layout["name"]);
    }
}

#[derive(Default)]
struct Counted(AtomicU32);

impl UuidSource for Counted {
    fn v4(&self) -> String {
        format!("{}", self.0.fetch_add(1, Ordering::Relaxed))
    }

    fn v7(&self) -> String {
        self.v4()
    }
}

fn leases(temporary: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(locks(temporary)).into_iter().flatten();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test]
async fn a_lease_is_held_while_agents_work_and_a_minute_after() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().to_owned();
    let clock = ManualClock::at(10_000_000);
    let (says, work) = watch::channel(false);
    let uuids = Arc::new(Counted::default());
    let published = tokio::spawn(publish_work(
        root.clone(),
        Arc::new(clock.clone()),
        uuids,
        work,
    ));
    let pass = async |seconds| clock.advance(Duration::from_secs(seconds)).await;
    pass(1).await;
    assert!(!machine_has_work(&root, &clock));

    says.send_replace(true);
    pass(600).await;
    assert_eq!(leases(&root), ["work-0.lock"]);
    // Renewed all along, or it would count no longer.
    assert!(machine_has_work(&root, &clock));

    // Another run follows within the minute.
    says.send_replace(false);
    pass(59).await;
    says.send_replace(true);
    pass(600).await;
    assert_eq!(leases(&root), ["work-0.lock"]);

    // One that something removed is made again.
    std::fs::remove_dir(locks(&root).join("work-0.lock")).unwrap();
    pass(10).await;
    assert!(machine_has_work(&root, &clock));

    says.send_replace(false);
    pass(59).await;
    assert!(machine_has_work(&root, &clock));
    pass(1).await;
    assert_eq!(leases(&root), [""; 0]);

    says.send_replace(true);
    pass(1).await;
    assert_eq!(leases(&root), ["work-1.lock"]);
    drop(says);
    published.await.unwrap();
    assert_eq!(leases(&root), [""; 0]);
}

/// Another server took the lease for nobody's, as after a long sleep of the
/// machine, and made the folder its own.
#[tokio::test]
async fn a_lease_that_another_took_is_left_to_it() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().to_owned();
    let clock = ManualClock::at(10_000_000);
    let (says, work) = watch::channel(true);
    let published = tokio::spawn(publish_work(
        root.clone(),
        Arc::new(clock.clone()),
        Arc::new(Counted::default()),
        work,
    ));
    let pass = async |seconds| clock.advance(Duration::from_secs(seconds)).await;
    pass(1).await;
    let lease = locks(&root).join("work-0.lock");
    let theirs = UNIX_EPOCH + Duration::from_secs(99);
    let folder = std::fs::File::open(&lease).unwrap();
    folder.set_modified(theirs).unwrap();

    pass(30).await;
    assert_eq!(folder.metadata().unwrap().modified().unwrap(), theirs);
    drop(says);
    published.await.unwrap();
    assert_eq!(leases(&root), ["work-0.lock"]);
}

/// Upstream's own reader finds the lease that talia holds, in the folder where
/// upstream looks. By hand, with upstream's checkout and Node:
/// `. scripts/upstream-env.sh && cargo nextest run -p talia-maintenance --run-ignored only upstream_reads`
#[tokio::test]
#[ignore = "needs Node and upstream's checkout"]
async fn upstream_reads_the_lease_that_talia_holds() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().to_owned();
    let (says, work) = watch::channel(false);
    let published = tokio::spawn(publish_work(
        root.clone(),
        Arc::new(SystemClock::new()),
        Arc::new(Counted::default()),
        work,
    ));
    let asked = || {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/upstream/read-lease.mjs");
        let said = std::process::Command::new("node")
            .arg(script)
            .env("TMPDIR", &root)
            .output()
            .expect("node is on the PATH");
        assert!(said.status.success(), "{said:?}");
        String::from_utf8(said.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(asked(), "false");
    says.send_replace(true);
    while !locks(&root).join("work-0.lock").exists() {
        tokio::task::yield_now().await;
    }
    assert_eq!(asked(), "true");
    drop(says);
    published.await.unwrap();
    assert_eq!(asked(), "false");
}
