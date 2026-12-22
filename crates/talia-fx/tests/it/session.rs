//! What a thread on fx does, against a scripted agent in memory.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Reply, Session, open_input, soon, usual};
use talia_fx::flavor::Fx;
use talia_fx::settings::Instance;
use talia_prims::ManualClock;
use talia_provider::{AdapterEvent, ForkThread, SteerTurn, TerminalStatus};

fn fx() -> Fx {
    // Never a real `fx`: "Default" is asked for where there is none.
    let entry = json!({"config": {"binaryPath": "/nonexistent/fx"}});
    let instance = Instance::read(&entry, &Default::default(), "/home/nobody".as_ref())
        .expect("the settings read");
    Fx::new(Arc::new(instance), Arc::new(ManualClock::default()))
}

/// A session as fx opens it: it reports `ask` whatever it enforces.
fn opened(modes: &[&str]) -> Value {
    let choices: Vec<Value> = modes
        .iter()
        .map(|id| json!({"value": id, "name": id}))
        .collect();
    let listed: Vec<Value> = modes
        .iter()
        .map(|id| json!({"id": id, "name": id}))
        .collect();
    json!({
        "configOptions": [{
            "id": "mode", "name": "mode", "category": "mode", "type": "select",
            "currentValue": "ask", "options": choices,
        }],
        "modes": {"currentModeId": "ask", "availableModes": listed},
    })
}

/// An fx that offers these modes; `refuses` names a method it fails.
fn agent(modes: &'static [&'static str], refuses: Option<&'static str>) -> Agent {
    let usual = usual();
    Agent::new(move |method, params| {
        if refuses == Some(method) {
            return Reply::Error(-32603, "no".to_owned());
        }
        match usual(method, params) {
            Reply::Result(mut result) if method == "initialize" => {
                result["agentCapabilities"]["_meta"] = json!({"fx": {"steering": true}});
                Reply::Result(result)
            }
            Reply::Result(mut result)
                if matches!(
                    method,
                    "session/new" | "session/load" | "session/resume" | "session/fork"
                ) =>
            {
                for (key, value) in opened(modes).as_object().into_iter().flatten() {
                    result[key] = value.clone();
                }
                Reply::Result(result)
            }
            reply => reply,
        }
    })
}

const MODES: &[&str] = &["auto", "ask", "full-access"];

/// The modes written to the agent so far.
async fn modes_written(agent: &Agent) -> Vec<String> {
    let mut written = Vec::new();
    for _ in 0..agent.count("session/set_config_option") {
        let heard = agent.heard("session/set_config_option").await;
        if heard.params()["configId"] == "mode" {
            written.push(heard.params()["value"].as_str().unwrap_or("").to_owned());
        }
    }
    written
}

#[tokio::test]
async fn a_new_session_has_its_mode_written_also_when_it_reports_it() {
    let agent = agent(MODES, None);
    let _session = Session::open(&agent, fx(), open_input("approval-required", None))
        .await
        .expect("the session opens");
    let new = agent.heard("session/new").await;
    assert_eq!(
        new.params()["_meta"],
        json!({"fx": {"profileMcpServers": true}})
    );
    assert_eq!(modes_written(&agent).await, ["ask"]);
    // Version 2 of the protocol hears nothing of files and terminals.
    let greeted = agent.heard("initialize").await;
    assert_eq!(
        greeted.params()["capabilities"],
        json!({"elicitation": {"form": {}}})
    );
    assert_eq!(greeted.params()["clientCapabilities"]["terminal"], false);
}

/// A fork reports `ask` too while fx enforces the user's saved default.
#[tokio::test]
async fn a_fork_has_its_mode_written_also_when_it_reports_it() {
    let agent = agent(MODES, None);
    let mut session = Session::open(&agent, fx(), open_input("approval-required", None))
        .await
        .expect("the session opens");
    let fork = session.runtime.fork_thread(ForkThread {
        source: session.thread.clone(),
        source_turns: Vec::new(),
        turn: None,
        message: None,
        target_thread: session
            .thread
            .app_thread_id
            .clone()
            .expect("a thread of its own"),
        owner_node: None,
        model_selection: None,
        runtime_policy: None,
    });
    session.thread = soon("the fork", fork).await.expect("the fork is made");
    let turn = session.next_turn("go on");
    session.start(turn).await;
    assert_eq!(modes_written(&agent).await, ["ask", "ask"]);
}

#[tokio::test]
async fn what_a_subagent_answered_is_read_in_its_thread() {
    let agent = agent(MODES, None);
    let (mut session, prompt) = running(&agent).await;
    let done = json!({
        "sessionUpdate": "tool_call", "toolCallId": "sub-1", "name": "subagent",
        "title": "Subagent", "kind": "other", "status": "completed",
        "rawInput": {"action": "run", "task": "Read"},
        "content": [{"type": "content", "content": {"type": "text", "text": "{\"ok\":true,\"result\":\"Read.\"}"}}],
    });
    agent.update(0, "native-1", done);
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let ended = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let events = session.until(ended).await;
    let replies: Vec<Value> = events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::MessageUpdated(message) => serde_json::to_value(message).ok(),
            _ => None,
        })
        .filter(|message| message["role"] == "assistant")
        .collect();
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_eq!(replies[0]["text"], "Read.");
    assert_eq!(replies[0]["createdBy"], "agent");
}

#[tokio::test]
async fn auto_is_code_to_an_old_fx() {
    let agent = agent(&["code", "ask"], None);
    let _session = Session::open(&agent, fx(), open_input("auto", None))
        .await
        .expect("the session opens");
    assert_eq!(modes_written(&agent).await, ["code"]);
}

#[tokio::test]
async fn a_mode_fx_does_not_offer_keeps_the_session_shut() {
    let agent = agent(&["code", "ask"], None);
    let failed = Session::open(&agent, fx(), open_input("full-access", None)).await;
    let failed = failed.err().expect("it does not open");
    let said = format!("{failed:?}");
    assert!(said.contains("fx cannot run in mode"), "{said}");
    assert_eq!(agent.count("session/set_config_option"), 0);
}

/// A turn that was started, and its prompt as the agent heard it.
async fn running(agent: &Agent) -> (Session, talia_acp::testing::Heard) {
    let mut session = Session::open(agent, fx(), open_input("full-access", None))
        .await
        .expect("the session opens");
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    (session, prompt)
}

#[tokio::test]
async fn a_message_into_a_running_prompt_is_marked_as_a_steer() {
    let agent = agent(MODES, None);
    let (mut session, first) = running(&agent).await;
    assert_eq!(first.params().get("_meta"), None);
    let like = session.next_turn("also this");
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().expect("a turn"),
        message: session.message("also this", "steer-1"),
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    soon("the steer", session.runtime.steer_turn(steer))
        .await
        .expect("it is sent");
    let second = agent.heard("session/prompt").await;
    assert_eq!(second.params()["_meta"], json!({"fx": {"steer": true}}));
}

#[tokio::test]
async fn stop_closes_the_session_and_the_next_turn_starts_fx_anew() {
    let agent = agent(MODES, None);
    let (mut session, prompt) = running(&agent).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop)
        .await
        .expect("it ran")
        .expect("it stopped");
    assert_eq!(agent.count("session/close"), 1);
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Interrupted { .. }),
        "{status:?}"
    );
    let next = session.next_turn("again");
    session.start(next).await;
    assert_eq!(agent.processes(), 2);
}

#[tokio::test]
async fn stop_ends_an_fx_that_does_not_close_its_session() {
    let agent = agent(MODES, Some("session/close"));
    let (session, prompt) = running(&agent).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop)
        .await
        .expect("it ran")
        .expect("it stopped");
    agent.killed(0).await;
}

/// The last state of the tool call of this id among the events.
fn status_of(events: &[AdapterEvent], call: &str) -> Option<String> {
    let items = events.iter().filter_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => serde_json::to_value(item).ok(),
        _ => None,
    });
    let mut of_call = items.filter(|item| item["nativeItemRef"]["nativeId"] == call);
    of_call
        .next_back()
        .and_then(|item| item["status"].as_str().map(str::to_owned))
}

#[tokio::test]
async fn a_call_that_fails_during_stop_is_interrupted_only_if_fx_says_cancelled() {
    let agent = agent(MODES, None);
    let (mut session, prompt) = running(&agent).await;
    let call = |id: &str| {
        json!({
            "sessionUpdate": "tool_call", "toolCallId": id, "title": id,
            "kind": "execute", "status": "in_progress",
        })
    };
    let failed = |id: &str, text: &str| {
        json!({
            "sessionUpdate": "tool_call_update", "toolCallId": id, "status": "failed",
            "content": [{"type": "content", "content": {"type": "text", "text": text}}],
        })
    };
    agent.update(0, "native-1", call("stopped"));
    agent.update(0, "native-1", call("broken"));
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.update(0, "native-1", failed("stopped", "Cancelled"));
    agent.update(0, "native-1", failed("broken", "disk full"));
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop)
        .await
        .expect("it ran")
        .expect("it stopped");
    let ended = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let events = session.until(ended).await;
    assert_eq!(
        status_of(&events, "stopped").as_deref(),
        Some("interrupted")
    );
    assert_eq!(status_of(&events, "broken").as_deref(), Some("failed"));
}
