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
use super::sampler::{Agent, Agents, Disks, Sampler};
use crate::limits::Files;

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
    /// Those that run without a scope while the others have one.
    beside: Vec<Agent>,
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

    fn read(&self, slice: Option<&str>) -> Vec<Agent> {
        if slice.is_some() {
            return self.beside.clone();
        }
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
            beside: Vec::new(),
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

/// An agent that got no scope runs in the server's group: it is named, and the
/// limit of that group counts. So it does for a terminal, which is not named.
#[tokio::test]
async fn an_agent_without_a_scope_counts_beside_those_in_scopes() {
    let server = "/sys/fs/cgroup/server";
    let files: BTreeMap<String, String> = [
        ("/proc/self/cgroup".to_owned(), "0::/server\n"),
        (
            "/proc/pressure/memory".to_owned(),
            "full avg10=50.00 avg60=0.00\n",
        ),
        (
            "/proc/meminfo".to_owned(),
            "MemTotal: 1000000 kB\nMemAvailable: 900000 kB\n",
        ),
        (format!("{server}/memory.max"), "1000\n"),
        (format!("{server}/memory.current"), "990\n"),
        (format!("{server}/memory.stat"), "inactive_file 0\n"),
        (
            "/sys/fs/cgroup/agents/one/memory.current".to_owned(),
            "3145728\n",
        ),
    ]
    .map(|(path, text)| (path, text.to_owned()))
    .into();
    let beside = |agent: &str| Agent {
        key: agent.to_owned(),
        agent: agent.to_owned(),
        thread_id: Some("thread:b".to_owned()),
        memory_bytes: 2 << 20,
        cpu_micros: Some(0),
    };
    for (outside, level, named) in [
        (vec![], "none", vec![]),
        (vec![beside("claude")], "severe", vec!["codex", "claude"]),
        (vec![beside("terminal")], "severe", vec!["codex"]),
    ] {
        let sampler = Sampler::new(
            Arc::new(Served {
                files: files
                    .iter()
                    .map(|(path, text)| (path.clone(), vec![text.clone()]))
                    .collect(),
                read: Mutex::default(),
            }),
            Arc::new(MadeDisks {
                values: vec![(900, 1000)],
                asked: AtomicUsize::new(0),
            }),
            Arc::new(MadeAgents {
                agents: vec![MadeAgent {
                    scope: "one".to_owned(),
                    agent: "codex".to_owned(),
                    thread: None,
                    memory: 0,
                    cpu: vec![0],
                }],
                in_scopes: true,
                read: AtomicUsize::new(0),
                beside: outside,
            }),
        );
        let clock = Steps::default();
        let pressure = sampler.sample(&clock, &[PathBuf::from("/data")]).await;
        assert_eq!(pressure["memory"], level, "{pressure}");
        let agents = pressure["heaviestAgents"].as_array().expect("a list");
        let agents: Vec<_> = agents.iter().map(|it| it["agent"].clone()).collect();
        assert_eq!(agents, named, "{pressure}");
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
