//! Against what upstream makes of the same made-up machines
//! (`tests/upstream/make-pressure.mjs`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_agent_scope::{AgentGroup, AgentGroups};
use talia_prims::Clock;

use super::levels::{Levels, Sample, next_levels};
use super::sampler::{Agent, Agents, Disks, Files, Sampler};

const CASES: &str = include_str!("../../tests/upstream/pressure.json");
const EXPECTED: &str = include_str!("../../tests/upstream/expected/pressure.json");

#[derive(Clone, Deserialize)]
struct Case {
    name: String,
    files: HashMap<String, Vec<String>>,
    /// Free and all bytes at each sample.
    disk: Vec<(u64, u64)>,
    #[serde(default)]
    agents: Vec<MadeAgent>,
    samples: usize,
}

#[derive(Clone, Deserialize)]
struct MadeAgent {
    scope: String,
    agent: String,
    thread: Option<String>,
    memory: u64,
    cpu: Vec<u64>,
}

/// Each path serves its values in order and repeats the last one.
struct Served {
    files: HashMap<String, Vec<String>>,
    read: Mutex<HashMap<String, usize>>,
}

impl Files for Served {
    fn read(&self, path: &str) -> String {
        let Some(values) = self.files.get(path) else {
            return String::new();
        };
        let mut read = self.read.lock().expect("not poisoned");
        let index = read.entry(path.to_owned()).or_default();
        let value = values[(*index).min(values.len() - 1)].clone();
        *index += 1;
        value
    }
}

struct MadeDisks {
    values: Vec<(u64, u64)>,
    /// Both folders are asked in each sample.
    asked: AtomicUsize,
}

impl Disks for MadeDisks {
    fn space(&self, _: &Path) -> Option<(u64, u64)> {
        let asked = self.asked.fetch_add(1, Ordering::SeqCst);
        Some(self.values[(asked / 2).min(self.values.len() - 1)])
    }
}

struct MadeAgents {
    agents: Vec<MadeAgent>,
    in_scopes: bool,
    read: AtomicUsize,
}

#[async_trait]
impl Agents for MadeAgents {
    async fn groups(&self) -> Option<AgentGroups> {
        let scopes = self.agents.iter().map(|made| AgentGroup {
            path: format!("/agents/{}", made.scope),
            thread: made.thread.clone(),
            agent: made.agent.clone(),
        });
        let slice = "/agents".to_owned();
        (self.in_scopes && !self.agents.is_empty()).then(|| AgentGroups {
            slice,
            scopes: scopes.collect(),
        })
    }

    fn read(&self) -> Vec<Agent> {
        let read = self.read.fetch_add(1, Ordering::SeqCst);
        self.agents
            .iter()
            .map(|made| Agent {
                key: made.scope.clone(),
                agent: made.agent.clone(),
                thread_id: made.thread.clone(),
                memory_bytes: made.memory,
                cpu_micros: Some(made.cpu[read.min(made.cpu.len() - 1)]),
            })
            .collect()
    }
}

/// A clock on which the short wait for a second reading passes at once and
/// nothing else ever does.
#[derive(Default)]
struct Steps(AtomicI64);

impl Clock for Steps {
    fn now_millis(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }

    fn monotonic(&self) -> Duration {
        Duration::from_millis(self.now_millis().unsigned_abs())
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        if duration > Duration::from_millis(200) {
            return Box::pin(std::future::pending());
        }
        let millis = i64::try_from(duration.as_millis()).expect("short");
        self.0.fetch_add(millis, Ordering::SeqCst);
        Box::pin(std::future::ready(()))
    }
}

/// What somebody who listens gets from `case`, as the recording has it.
async fn streamed(case: Case, in_scopes: bool) -> Vec<Value> {
    let sampler = Sampler::new(
        Arc::new(Served {
            files: case.files,
            read: Mutex::default(),
        }),
        Arc::new(MadeDisks {
            values: case.disk,
            asked: AtomicUsize::new(0),
        }),
        Arc::new(MadeAgents {
            agents: case.agents,
            in_scopes,
            read: AtomicUsize::new(0),
        }),
    );
    let clock = Steps::default();
    let folders = [PathBuf::from("/data"), PathBuf::from("/data/worktrees")];
    let mut seen: Vec<Value> = Vec::new();
    for sample in 0..case.samples {
        if sample > 0 {
            clock.0.fetch_add(5_000, Ordering::SeqCst);
        }
        let pressure = sampler.sample(&clock, &folders).await;
        if seen.last() != Some(&pressure) {
            seen.push(pressure);
        }
    }
    for pressure in &mut seen {
        let fields = pressure.as_object_mut().expect("an object");
        let since = fields.shift_remove("severeSince").expect("the times");
        let severe: Vec<&String> = since.as_object().expect("an object").keys().collect();
        fields.insert("severe".to_owned(), json!(severe));
    }
    seen
}

#[tokio::test]
async fn made_up_machines_read_as_upstream_reads_them() {
    let cases: Vec<Case> = serde_json::from_str(CASES).expect("the cases");
    let expected: Value = serde_json::from_str(EXPECTED).expect("the recording");
    let recorded: BTreeMap<String, Value> =
        serde_json::from_value(expected["pressure"].clone()).expect("by name");
    assert_eq!(recorded.len(), cases.len());
    for case in cases {
        let name = case.name.clone();
        let expected = talia_json::stringify(&recorded[&name]);
        // Without scopes the agents are read from their processes, to the same
        // end as long as their slice has nothing to say.
        let slice = "/sys/fs/cgroup/agents/memory.pressure";
        if !case.files.contains_key(slice) {
            let ours = Value::Array(streamed(case.clone(), false).await);
            assert_eq!(talia_json::stringify(&ours), expected, "{name}: processes");
        }
        let ours = Value::Array(streamed(case, true).await);
        assert_eq!(talia_json::stringify(&ours), expected, "{name}");
    }
}

#[test]
fn levels_follow_upstream_sample_after_sample() {
    let expected: Value = serde_json::from_str(EXPECTED).expect("the recording");
    let samples = expected["samples"].as_array().expect("samples");
    let graded = expected["graded"].as_array().expect("levels");
    assert_eq!(samples.len(), graded.len());
    let mut levels = Levels::default();
    for (index, (one, graded)) in samples.iter().zip(graded).enumerate() {
        let number = |key: &str| one[key].as_f64();
        let sample = Sample {
            memory_some: number("memorySome"),
            memory_full: number("memoryFull"),
            agents_memory_full: number("agentsMemoryFull"),
            memory_available_share: number("memoryAvailableShare"),
            cpu_some: number("cpuSome"),
            io_full: number("ioFull"),
            load_per_cpu: number("loadPerCpu"),
            cpu_idle: number("cpuIdle"),
            disk: one["diskFreeBytes"]
                .as_u64()
                .zip(one["diskTotalBytes"].as_u64()),
        };
        levels = next_levels(levels, &sample);
        let ours: serde_json::Map<String, Value> = levels
            .to_json()
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        assert_eq!(&Value::Object(ours), graded, "sample {index}: {one}");
    }
}
