//! Short texts written by Antigravity: the session that asks, and for which
//! profiles upstream refuses (`tests/oracle/text.mjs`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Reply, soon};
use talia_antigravity::text::{Writing, available};
use talia_kernel::TextQuestion;
use talia_prims::ManualClock;

use crate::session::{agy, flavor};

const SESSION: &str = "0b8e7c1a-3f4d-4a52-9c10-6d2e8f9a1b2c";

#[test]
fn a_profile_that_would_run_something_writes_no_text_as_upstream_decides() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/text.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let profile = tempfile::tempdir().unwrap();
        for (name, contents) in case["files"].as_object().unwrap() {
            let file = profile.path().join("config").join(name);
            if contents.is_null() {
                std::fs::create_dir_all(file).unwrap();
                continue;
            }
            let text = contents.as_str().map_or_else(
                || {
                    let spaces = contents["spaces"].as_u64().unwrap() as usize;
                    contents["before"].as_str().unwrap().to_owned() + &" ".repeat(spaces)
                },
                str::to_owned,
            );
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        assert_eq!(
            available(profile.path()),
            case["available"] == true,
            "{}",
            case["name"]
        );
    }
}

/// An agent whose sessions have the kind of name `agy` gives them.
fn agent() -> Agent {
    let usual = agy();
    Agent::new(move |method, params| match usual(method, params) {
        Reply::Result(mut result) if method == "session/new" => {
            result["sessionId"] = json!(SESSION);
            Reply::Result(result)
        }
        other => other,
    })
}

fn question() -> TextQuestion {
    let selection = json!({"instanceId": "antigravity", "model": "m-2"});
    TextQuestion {
        instance: Value::Null,
        selection: serde_json::from_value(selection).unwrap(),
        project: None,
        cwd: "/nowhere".to_owned(),
        prompt: "Name it.".to_owned(),
        attachments: Vec::new(),
        schema: "{}",
        for_title: true,
    }
}

/// Asks, lets the test play the agent's part, and gives the answer.
async fn asked<F>(agent: &Agent, folder: &std::path::Path, play: F) -> Result<Value, String>
where
    F: AsyncFnOnce(&Agent),
{
    let flavor = flavor(folder);
    let writing = Writing {
        instance: flavor.instance,
        catalog: flavor.catalog,
        spawner: Arc::new(agent.clone()),
        clock: Arc::new(ManualClock::at(0)),
    };
    let answer = tokio::spawn(async move { writing.write(&question()).await });
    play(agent).await;
    answer.await.unwrap()
}

fn says(agent: &Agent, text: &str) {
    let content = json!({"type": "text", "text": text});
    let update = json!({"sessionUpdate": "agent_message_chunk", "content": content});
    agent.update(0, SESSION, update);
}

/// The prompt is taken back, and the agent answers it so.
async fn cancelled(agent: &Agent, prompt: &Heard) {
    agent.heard("session/cancel").await;
    agent.reply(prompt, json!({"stopReason": "cancelled"}));
}

#[tokio::test]
async fn a_text_is_asked_for_in_a_session_of_its_own() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let answer = asked(&agent, folder.path(), async |agent| {
        let prompt = agent.heard("session/prompt").await;
        let text = prompt.params()["prompt"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("Use only the input below."), "{text}");
        assert!(text.ends_with("\n\nName it."), "{text}");
        // The mode is set first, then the model.
        let mut chosen = agent.heard("session/set_config_option").await;
        if chosen.params()["configId"] != "model" {
            chosen = agent.heard("session/set_config_option").await;
        }
        assert_eq!(chosen.params()["value"], "m-2");
        says(agent, "Here: {\"title\":");
        says(agent, "\"A name\"}");
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    })
    .await;
    assert_eq!(answer, Ok(json!({"title": "A name"})));
    agent.killed(0).await;
}

#[tokio::test]
async fn a_tool_ends_the_question_without_an_answer() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let answer = asked(&agent, folder.path(), async |agent| {
        let prompt = agent.heard("session/prompt").await;
        says(agent, "{\"title\":\"A name\"}");
        let call = json!({"sessionUpdate": "tool_call", "toolCallId": "1", "title": "ls"});
        agent.update(0, SESSION, call);
        cancelled(agent, &prompt).await;
    })
    .await;
    let refused = "Antigravity attempted tool work during text generation.";
    assert_eq!(answer, Err(refused.to_owned()));
}

#[tokio::test]
async fn a_request_for_permission_is_turned_down() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let answer = asked(&agent, folder.path(), async |agent| {
        let prompt = agent.heard("session/prompt").await;
        let params = json!({"sessionId": SESSION, "toolCall": {"toolCallId": "1"}, "options": []});
        let told = agent.ask(0, "session/request_permission", params).await;
        assert_eq!(told["result"], json!({"outcome": {"outcome": "cancelled"}}));
        cancelled(agent, &prompt).await;
    })
    .await;
    let refused = "Antigravity text generation requested a tool permission or user input.";
    assert_eq!(answer, Err(refused.to_owned()));
}

/// One `agy` that takes long over a text does not keep the next one waiting,
/// and a sign-in still ends both.
#[tokio::test]
async fn texts_are_written_side_by_side_and_a_sign_in_ends_them() {
    let folder = tempfile::tempdir().unwrap();
    let flavor = flavor(folder.path());
    let catalog = Arc::clone(&flavor.catalog);
    let agent = agent();
    let writing = Arc::new(Writing {
        instance: flavor.instance,
        catalog: flavor.catalog,
        spawner: Arc::new(agent.clone()),
        clock: Arc::new(ManualClock::at(0)),
    });
    let ask = || {
        let writing = Arc::clone(&writing);
        tokio::spawn(async move { writing.write(&question()).await })
    };
    let first = ask();
    let slow = agent.heard("session/prompt").await;
    let second = ask();
    let quick = agent.heard("session/prompt").await;
    assert_ne!(slow.process, quick.process);
    let content = json!({"type": "text", "text": r#"{"title": "Two"}"#});
    let update = json!({"sessionUpdate": "agent_message_chunk", "content": content});
    agent.update(quick.process, SESSION, update);
    agent.reply(&quick, json!({"stopReason": "end_turn"}));
    assert_eq!(second.await.unwrap(), Ok(json!({"title": "Two"})));

    let _setup = soon("the sign-in to start", catalog.setting_up()).await;
    assert!(first.await.unwrap().is_err());
    agent.killed(slow.process).await;
}
