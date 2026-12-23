//! The resolver and the 1Password driver against upstream's, on the same
//! scenarios with the same stand-in for `op`
//! (`tests/upstream/record.sh`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts::SecretReference;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, SecretReader};
use talia_prims::{Clock, ManualClock};
use talia_secrets::Resolver;

fn upstream() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream")
}

fn json_of(file: &str) -> Value {
    let text = std::fs::read_to_string(upstream().join(file)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// One scenario: its own folder for the stand-in, and a resolver whose `PATH`
/// holds that stand-in and nothing else.
struct World {
    dir: tempfile::TempDir,
    providers: Arc<Mutex<Value>>,
    resolver: Resolver,
    /// Whether `PATH` holds an `op`.
    installed: Arc<Mutex<bool>>,
    path: PathBuf,
}

impl World {
    fn new(providers: &Value, clock: Arc<dyn Clock>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // `PATH` is a folder of the test's own, with or without a link to the
        // stand-in: no real `op` can be found.
        let path = dir.path().join("bin");
        std::fs::create_dir(&path).unwrap();
        std::os::unix::fs::symlink(upstream().join("op"), path.join("op")).unwrap();
        let providers = Arc::new(Mutex::new(providers.clone()));
        let environment: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), path.clone().into_os_string()),
            ("FAKE_OP".into(), dir.path().into()),
        ];
        let env = Env {
            clock,
            uuids: Arc::new(CountingUuids::default()),
        };
        let held = Arc::clone(&providers);
        let resolver = Resolver::over(
            environment,
            env,
            Box::new(move || held.lock().unwrap().clone()),
        );
        Self {
            dir,
            providers,
            resolver,
            installed: Arc::new(Mutex::new(true)),
            path,
        }
    }

    fn secrets(&self, secrets: &Value) {
        let folder = self.dir.path().join("secrets");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        for (reference, value) in secrets.as_object().unwrap() {
            let name = reference.replace(['/', ' ', '?', '='], "_");
            std::fs::write(folder.join(name), value.as_str().unwrap()).unwrap();
        }
    }

    fn install(&self, installed: bool) {
        let link = self.path.join("op");
        let mut held = self.installed.lock().unwrap();
        if installed && !*held {
            std::os::unix::fs::symlink(upstream().join("op"), link).unwrap();
        } else if !installed && *held {
            std::fs::remove_file(link).unwrap();
        }
        *held = installed;
    }

    fn take_calls(&self) -> Vec<Vec<String>> {
        let file = self.dir.path().join("calls");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(file);
        text.lines()
            .map(|line| line.split('\t').map(str::to_owned).collect())
            .collect()
    }
}

/// The template's separator is random on both sides, and the file it is in.
fn comparable(calls: &[Vec<String>]) -> Value {
    let calls = calls.iter().map(|call| {
        call.iter()
            .map(|argument| argument.as_str())
            .collect::<Vec<_>>()
    });
    json!(calls.collect::<Vec<_>>())
}

fn references(pairs: &Value) -> Vec<SecretReference> {
    pairs
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            serde_json::from_value(json!({ "provider": pair[0], "reference": pair[1] })).unwrap()
        })
        .collect()
}

async fn run(case: &Value) -> Value {
    let world = World::new(&case["providers"], Arc::new(ManualClock::default()));
    world.secrets(&case["secrets"]);
    let mut answers = Vec::new();
    for step in case["steps"].as_array().unwrap() {
        let step = step.as_object().unwrap();
        let (kind, value) = step.iter().next().unwrap();
        match kind.as_str() {
            "read" | "fresh" => {
                let references = references(value);
                let values = world.resolver.read(&references, kind == "fresh").await;
                let values: Vec<Option<&str>> = values
                    .iter()
                    .map(|value| value.as_ref().map(|secret| secret.reveal()))
                    .collect();
                answers.push(json!({
                    "values": values,
                    "calls": comparable(&world.take_calls()),
                }));
            }
            "invalidate" => {
                let named = (!value.is_null()).then(|| references(value));
                world.resolver.invalidate(named.as_deref()).await;
            }
            "label" => {
                let label = world.resolver.label(value.as_str().unwrap());
                answers.push(json!({ "label": label }));
            }
            "locked" => {
                let file = world.dir.path().join("locked");
                if value.as_bool().unwrap() {
                    std::fs::write(file, "").unwrap();
                } else {
                    std::fs::remove_file(file).unwrap();
                }
            }
            "secrets" => world.secrets(value),
            "providers" => *world.providers.lock().unwrap() = value.clone(),
            "path" => world.install(value == "fake"),
            other => panic!("unknown step {other}"),
        }
    }
    json!({ "name": case["name"], "answers": answers })
}

#[tokio::test]
async fn reads_as_upstream_reads() {
    let scenarios = json_of("scenarios.json");
    let expected = json_of("expected.json");
    let cases = scenarios["cases"].as_array().unwrap();
    assert_eq!(cases.len(), expected.as_array().unwrap().len());
    for (case, expected) in cases.iter().zip(expected.as_array().unwrap()) {
        let got = run(case).await;
        let got = serde_json::to_string_pretty(&got).unwrap();
        let expected = serde_json::to_string_pretty(expected).unwrap();
        // Upstream names its separator otherwise; both are normalised.
        assert_eq!(got, expected, "{}", case["name"]);
    }
}

/// `does not read one at a time after the batch times out` of upstream's
/// driver test.
#[tokio::test]
async fn an_op_that_does_not_answer_is_given_up_on_and_ended() {
    let providers = json!({
        "personal": { "kind": "one_password", "label": "Home", "config": { "account": "a" } },
    });
    let clock = ManualClock::default();
    let world = Arc::new(World::new(&providers, Arc::new(clock.clone())));
    world.secrets(&json!({}));
    std::fs::write(world.dir.path().join("hang"), "").unwrap();
    let asked = Arc::clone(&world);
    let reading = tokio::spawn(async move {
        let named = references(&json!([
            ["personal", "op://v/i/f"],
            ["personal", "op://v/i/g"]
        ]));
        asked.resolver.read(&named, false).await.len()
    });
    let calls = world.dir.path().join("calls");
    while !std::fs::read_to_string(&calls).is_ok_and(|text| text.ends_with('\n')) {
        tokio::task::yield_now().await;
        std::thread::yield_now();
    }
    clock.advance(Duration::from_secs(44)).await;
    assert!(!reading.is_finished());
    clock.advance(Duration::from_secs(1)).await;
    assert_eq!(reading.await.unwrap(), 2);
    assert_eq!(world.take_calls().len(), 1);
}

#[tokio::test]
async fn a_secret_does_not_show_itself() {
    let providers = json!({
        "personal": { "kind": "one_password", "label": "Home", "config": { "account": "a" } },
    });
    let world = World::new(&providers, Arc::new(ManualClock::default()));
    world.secrets(&json!({ "op://v/i/f": "sk-not-to-be-shown" }));
    let named = references(&json!([["personal", "op://v/i/f"]]));
    let read = world.resolver.read(&named, false).await;
    assert_eq!(format!("{read:?}"), "[Some(Secret(…))]");
}
