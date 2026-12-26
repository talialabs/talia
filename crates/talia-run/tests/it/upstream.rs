//! The same scripts as upstream's `RunExecutionService` was given, compared
//! write by write (`tests/upstream/run.mjs`).

use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};
use talia_app::App;
use talia_provider::AdapterError;
use tokio::task::JoinHandle;

use crate::adapter_json::adapter_event;
use crate::world::{Events, Hazards, Prompt, World, executor, root_run};

static RECORDED: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../upstream/run.json")).unwrap());

fn scenario(name: &str) -> &'static Value {
    let scenarios = RECORDED["scenarios"].as_array().unwrap();
    let found = scenarios.iter().find(|scenario| scenario["name"] == name);
    found.unwrap_or_else(|| panic!("no scenario {name}"))
}

fn seed(scenario: &Value) -> Vec<Value> {
    let mut seed = RECORDED["seed"]["events"].as_array().unwrap().clone();
    seed.extend(scenario["before"].as_array().into_iter().flatten().cloned());
    seed
}

fn died(json: &Value) -> AdapterError {
    AdapterError::EventStream {
        driver: "claudeAgent".parse().unwrap(),
        session: "provider-session:talia".parse().unwrap(),
        detached_thread: json["detachedThreadId"]
            .as_str()
            .map(|id| id.parse().unwrap()),
        raised_by_server: json["raisedByT3"] == true,
        cause: json["cause"]
            .as_str()
            .map(|text| talia_kernel::cause(text.to_owned())),
    }
}

/// A run of a scenario, up to where its steps begin.
pub struct Play {
    pub world: Arc<World>,
    pub app: App,
    pub caller: JoinHandle<()>,
    events: Option<Events>,
    scenario: &'static Value,
}

impl Play {
    pub async fn begin(name: &str, hazards: Hazards) -> Self {
        let scenario = scenario(name);
        let prompt = match scenario["start"].as_str() {
            Some("fails") => Prompt::Refused,
            Some("held") => Prompt::Held,
            _ => Prompt::Accepted,
        };
        Self::begin_with(name, hazards, prompt).await
    }

    /// The scenario with another answer of the agent to the prompt.
    pub async fn begin_with(name: &str, hazards: Hazards, prompt: Prompt) -> Self {
        let scenario = scenario(name);
        let world = World::new(
            &seed(scenario),
            scenario["mode"].as_str(),
            prompt,
            scenario["background"] == true,
            hazards,
        );
        if let Some(reset) = scenario.get("hub") {
            world.put_behind_hub(reset);
        }
        let (app, executor) = executor(&world);
        let events = Some(world.events());
        let text = scenario["text"].as_str().unwrap_or("Say something.");
        let run = root_run(&world, text, scenario["resume"] == true);
        let started = Arc::clone(&world);
        let caller = tokio::spawn(async move {
            let result = executor.start_root_run(run).await;
            started.log(json!({ "started": result.is_ok() }));
        });
        world.pass(0).await;
        Self {
            world,
            app,
            caller,
            events,
            scenario,
        }
    }

    pub async fn steps(&mut self) {
        self.steps_from(0).await;
    }

    pub async fn steps_from(&mut self, first: usize) {
        let steps = self.scenario["steps"].as_array().unwrap();
        for (index, step) in steps.iter().enumerate().skip(first) {
            self.world.log(json!({ "step": index }));
            self.step(step).await;
            self.world.pass(0).await;
        }
    }

    /// Of the scenario, by its place in it.
    pub fn at(&self, index: usize) -> Value {
        self.scenario["steps"][index].clone()
    }

    pub async fn step(&mut self, step: &Value) {
        let world = &self.world;
        // The run can have stopped listening.
        let sent = match (step.get("emit"), step.get("die")) {
            (Some(event), _) => Some(Ok(adapter_event(event))),
            (_, Some(error)) => Some(Err(died(error))),
            _ => None,
        };
        if let Some(sent) = sent {
            if let Some(events) = &self.events {
                let _ = events.send(sent).await;
            }
        } else if let Some(event) = step.get("outside") {
            world.outside(adapter_event(event)).await;
        } else if let Some(millis) = step["advance"].as_u64() {
            world.pass(millis).await;
        } else if let Some(stored) = step["store"].as_array() {
            world.store(stored);
        } else if let Some(count) = step["failWrites"].as_u64() {
            world.fail_writes(usize::try_from(count).unwrap());
        } else if step["refuse"] == true {
            world.refuse.notify_one();
        } else if step["close"] == true {
            self.events = None;
        } else {
            panic!("unknown step {step}");
        }
    }
}

/// The events of a Stop that this scenario stores.
pub fn stop_of(name: &str) -> Vec<Value> {
    let scenarios = RECORDED["scenarios"].as_array().unwrap();
    let scenario = scenarios.iter().find(|it| it["name"] == name).unwrap();
    let steps = scenario["steps"].as_array().unwrap();
    let stop = steps.iter().find_map(|step| step["store"].as_array());
    stop.unwrap().clone()
}

/// What upstream did in this scenario from one of its steps on.
pub fn log_from(name: &str, step: usize) -> Vec<Value> {
    let log = scenario(name)["log"].as_array().unwrap();
    let first = log.iter().position(|entry| entry["step"] == step);
    log[first.unwrap()..].to_vec()
}

async fn compare(name: &str) {
    let mut play = Play::begin(name, Arc::new(|_, _| None)).await;
    play.steps().await;
    let (world, scenario) = (play.world, play.scenario);
    // Asked for in a task of its own.
    tokio::task::yield_now().await;
    let read = scenario.get("usageReads").cloned().unwrap_or(json!([]));
    assert_eq!(json!(world.usage_reads()), read, "{name}");
    let got = world.take_log();
    let want = scenario["log"].as_array().unwrap();
    for (index, want) in want.iter().enumerate() {
        let got = got.get(index).unwrap_or(&Value::Null);
        assert!(
            got == want,
            "{name}, entry {index}:\n{}",
            difference(got, want, "")
        );
    }
    assert_eq!(got.len(), want.len(), "{name}: {:#?}", &got[want.len()..]);
    assert_eq!(json!(world.status()), scenario["status"], "{name}");
}

/// The first place where two values differ.
fn difference(got: &Value, want: &Value, path: &str) -> String {
    match (got, want) {
        (Value::Object(left), Value::Object(right)) => {
            let keys = left.keys().chain(right.keys());
            let found = keys
                .into_iter()
                .find(|key| left.get(*key) != right.get(*key));
            let key = found.expect("they differ");
            let value = |side: &serde_json::Map<String, Value>| side.get(key).cloned();
            let path = format!("{path}.{key}");
            match (value(left), value(right)) {
                (Some(left), Some(right)) => difference(&left, &right, &path),
                (left, right) => format!("{path}: got {left:?}, want {right:?}"),
            }
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            let mut pairs = left.iter().zip(right).enumerate();
            let (index, (left, right)) = pairs.find(|(_, (l, r))| l != r).expect("they differ");
            difference(left, right, &format!("{path}[{index}]"))
        }
        _ => format!("{path}: got {got}, want {want}"),
    }
}

macro_rules! scenarios {
    ($($test:ident: $($name:literal),+;)+) => {$(
        #[tokio::test]
        async fn $test() {
            $(compare($name).await;)+
        }
    )+};
}

scenarios! {
    plain_answer: "text", "text-streamed", "text-whole-turns", "stopped-by-a-hook",
        "terminal-only", "after-the-end", "records-as-built",
        "text-with-a-picture";
    tool_calls: "tool", "tool-in-background", "subagent";
    interrupted: "interrupt", "interrupted-by-the-agent", "interrupt-with-children",
        "interrupt-settled-elsewhere", "stopped-before-the-turn", "stopped-before-the-prompt";
    ran_out: "failure-usage-limit", "subagent-usage-limit";
    child_threads: "resumed-subagent", "resumed-subagent-settled-since", "subagent-branch-renamed";
    failed: "failure", "failure-broken-thread", "failure-children-continue", "refused-prompt",
        "refused-resume", "refused-compact", "refused-late", "write-fails", "last-write-fails";
    limits: "limit-retried", "limit-without-a-time", "limit-of-the-account", "limit-of-a-model",
        "limit-of-both", "limit-behind-a-hub", "limit-a-hub-does-not-know",
        "limit-behind-a-hub-with-a-time", "limit-behind-a-hub-outside-a-turn";
    permission_requests: "approval", "approval-never-answered";
    outside_a_turn: "outside-a-turn";
    process_death: "died", "died-before-the-turn", "died-after-the-end", "session-closed",
        "stream-ended";
}

#[test]
fn every_recorded_scenario_is_compared() {
    let source = include_str!("upstream.rs");
    for scenario in RECORDED["scenarios"].as_array().unwrap() {
        let name = scenario["name"].to_string();
        assert!(source.contains(&name), "{name} is not compared");
    }
}
