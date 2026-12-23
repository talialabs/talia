//! What a session writes to Kiro when it opens, against a stand-in agent that
//! offers its `model` option only once a model is written, as Kiro does.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Reply, Session, open_input, usual};
use talia_kiro::flavor::Kiro;
use talia_kiro::settings::Instance;
use talia_kiro::status::Defaults;
use talia_prims::ManualClock;
use talia_provider::AdapterEvent;
use talia_provider::failure::known_message;

fn select(id: &str, current: &str, values: &[&str]) -> Value {
    let options: Vec<Value> = values
        .iter()
        .map(|value| json!({"value": value, "name": value}))
        .collect();
    json!({"id": id, "name": id, "type": "select", "currentValue": current, "options": options})
}

#[derive(Default)]
struct Chosen {
    mode: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    autopilot: Option<String>,
}

fn options(chosen: &Chosen) -> Value {
    let of =
        |value: &Option<String>, default: &str| value.clone().unwrap_or_else(|| default.to_owned());
    let mut all = vec![
        select(
            "mode",
            &of(&chosen.mode, "kiro_default"),
            &["kiro_default", "planner"],
        ),
        select("autopilot", &of(&chosen.autopilot, "on"), &["on", "off"]),
    ];
    if let Some(model) = &chosen.model {
        let mut option = select("model", model, &["claude-sonnet-5.5"]);
        option["category"] = json!("model");
        all.push(option);
        let effort = of(&chosen.effort, "high");
        all.push(select("effortLevel", &effort, &["low", "high", "max"]));
    }
    json!(all)
}

fn kiro() -> Agent {
    let chosen = Mutex::new(Chosen::default());
    Agent::new(move |method, params| match method {
        "initialize" => Reply::Result(json!({"protocolVersion": 1, "agentCapabilities": {}})),
        "session/new" => {
            let chosen = chosen.lock().unwrap_or_else(PoisonError::into_inner);
            Reply::Result(json!({"sessionId": "native-1", "configOptions": options(&chosen)}))
        }
        "session/set_config_option" => {
            let mut chosen = chosen.lock().unwrap_or_else(PoisonError::into_inner);
            let value = params["value"].as_str().map(str::to_owned);
            match params["configId"].as_str() {
                Some("mode") => chosen.mode = value,
                Some("model") => chosen.model = value,
                Some("effortLevel") => chosen.effort = value,
                Some("autopilot") => chosen.autopilot = value,
                _ => {}
            }
            Reply::Result(json!({"configOptions": options(&chosen)}))
        }
        _ => Reply::Result(json!({})),
    })
}

pub(crate) fn flavor() -> Kiro {
    let instance = Instance::read(&Value::Null, &Default::default(), "/home/nobody".as_ref())
        .expect("the settings read");
    Kiro {
        id: "kiro".to_owned(),
        instance: Arc::new(instance),
        defaults: Arc::new(Defaults::default()),
        clock: Arc::new(ManualClock::default()),
    }
}

/// The options written when a thread with this permission level and model
/// selection opens its session.
async fn written(mode: &str, model: &str, picked: Value) -> Vec<(String, String)> {
    let agent = kiro();
    let mut input = open_input(mode, None);
    input.model_selection = serde_json::from_value(json!({
        "instanceId": "plain",
        "model": model,
        "options": picked,
    }))
    .expect("a selection");
    let _session = Session::open(&agent, flavor(), input)
        .await
        .expect("the session opens");
    let mut written = Vec::new();
    for _ in 0..agent.count("session/set_config_option") {
        let heard = agent.heard("session/set_config_option").await;
        let text = |key: &str| heard.params()[key].as_str().unwrap_or("").to_owned();
        written.push((text("configId"), text("value")));
    }
    written
}

fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
    let all = all.iter();
    all.map(|&(id, value)| (id.to_owned(), value.to_owned()))
        .collect()
}

#[tokio::test]
async fn the_agent_is_set_before_the_model_and_its_effort() {
    let picked = json!([
        {"id": "reasoningEffort", "value": "max"},
        {"id": "mode", "value": "planner"},
    ]);
    let written = written("approval-required", "claude-sonnet-5.5", picked).await;
    let wanted = pairs(&[
        ("mode", "planner"),
        ("model", "claude-sonnet-5.5"),
        ("effortLevel", "max"),
        ("autopilot", "off"),
    ]);
    assert_eq!(written, wanted);
}

#[tokio::test]
async fn a_new_full_access_session_on_the_default_is_left_as_it_is() {
    assert_eq!(written("full-access", "default", json!([])).await, []);
}

#[tokio::test]
async fn an_unlisted_model_is_written_and_an_unknown_agent_is_not() {
    let picked = json!([
        {"id": "reasoningEffort", "value": "xhigh"},
        {"id": "mode", "value": "elsewhere"},
    ]);
    let written = written("full-access", "a-model-of-mine", picked).await;
    assert_eq!(written, pairs(&[("model", "a-model-of-mine")]));
}

#[tokio::test]
async fn a_switch_of_agent_is_followed_by_the_default_model() {
    let picked = json!([{"id": "mode", "value": "planner"}]);
    let written = written("full-access", "default", picked).await;
    assert_eq!(written, pairs(&[("mode", "planner"), ("model", "auto")]));
}

/// Only a prompt's error is written for the user (`promptFailure`): what Kiro
/// says when it cannot open a session is not shown.
#[tokio::test]
async fn a_refused_session_does_not_show_what_kiro_wrote() {
    let shown = async |code: i64| {
        let agent = Agent::new(move |method, _| match method {
            "initialize" => Reply::Result(json!({"protocolVersion": 1, "agentCapabilities": {}})),
            "session/new" => Reply::Error(code, "a private path".to_owned()),
            _ => Reply::Result(json!({})),
        });
        let input = open_input("full-access", None);
        let opened = Session::open(&agent, flavor(), input).await;
        known_message(&opened.err().expect("Kiro refuses"))
    };
    assert_eq!(shown(-32603).await, None);
    let signed_out = shown(-32000).await.expect("a text for the user");
    assert!(signed_out.starts_with("The provider needs you to sign in."));
}

/// The subagents and their words as they stand after `events`.
#[derive(Default)]
struct Shown {
    subagents: Vec<(String, Value)>,
    words: Vec<(String, Value)>,
}

impl Shown {
    fn take(&mut self, events: &[AdapterEvent]) {
        let set = |all: &mut Vec<(String, Value)>, id: &Value, value: Value| {
            let id = id.to_string();
            match all.iter_mut().find(|(known, _)| *known == id) {
                Some((_, known)) => *known = value,
                None => all.push((id, value)),
            }
        };
        for event in events {
            match event {
                AdapterEvent::SubagentUpdated { subagent, .. } => {
                    let task = serde_json::to_value(subagent).expect("a subagent");
                    let value = json!([task["status"], task["result"]]);
                    set(&mut self.subagents, &task["id"], value);
                }
                AdapterEvent::TurnItemUpdated { item, .. } => {
                    let item = serde_json::to_value(item).expect("an item");
                    if item["type"] == "assistant_message" {
                        set(&mut self.words, &item["id"], item["text"].clone());
                    }
                }
                _ => {}
            }
        }
    }

    fn after(&self, ended: &str) -> Value {
        let values =
            |all: &[(String, Value)]| json!(all.iter().map(|(_, value)| value).collect::<Vec<_>>());
        json!({"ended": ended, "subagents": values(&self.subagents), "words": values(&self.words)})
    }
}

/// Upstream writes the words so far as the result of a subagent that works on
/// when a message takes its turn's place; talia writes none until it ends.
fn without_results_of_the_running(mut seen: Value) -> Value {
    for turn in seen.as_array_mut().into_iter().flatten() {
        for subagent in turn["subagents"].as_array_mut().into_iter().flatten() {
            if subagent[0] == "running" {
                subagent[1] = Value::Null;
            }
        }
    }
    seen
}

/// What upstream's adapter shows of a subagent that still works when its turn
/// completes, when a message takes the turn's place, and after Stop
/// (`tests/oracle/subagents.mjs`).
#[tokio::test]
async fn a_subagent_that_works_on_is_shown_as_upstream_shows_it() {
    let cases: Value =
        serde_json::from_str(include_str!("../fixtures/subagents.json")).expect("the cases");
    for case in cases.as_array().expect("cases") {
        let agent = Agent::new(usual());
        let mut session = Session::open(&agent, flavor(), open_input("full-access", None))
            .await
            .expect("the session opens");
        let mut shown = Shown::default();
        let mut seen = Vec::new();
        for turn in case["turns"].as_array().expect("turns") {
            let next = session.next_turn("go");
            let prompt = session.start(next).await;
            for update in turn["updates"].as_array().expect("updates") {
                agent.update(prompt.process, "native-1", update.clone());
            }
            shown.take(&session.rest().await);
            let cut = turn["replaced"] == true || turn["stopped"] == true;
            let interrupted = cut.then(|| match turn["stopped"] == true {
                true => session.stop(),
                false => session.replace(),
            });
            if cut {
                agent.heard("session/cancel").await;
            }
            let reason = if cut { "cancelled" } else { "end_turn" };
            agent.reply(&prompt, json!({"stopReason": reason}));
            let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
            shown.take(&session.until(over).await);
            if let Some(interrupted) = interrupted {
                interrupted
                    .await
                    .expect("the task")
                    .expect("the turn is interrupted");
            }
            shown.take(&session.rest().await);
            seen.push(shown.after(if cut { "interrupted" } else { "completed" }));
        }
        let upstream = without_results_of_the_running(case["seen"].clone());
        assert_eq!(json!(seen), upstream, "{}", case["name"]);
    }
}
