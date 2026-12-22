//! A short text written by an added agent.

use std::sync::Arc;

use serde_json::json;
use talia_acp::testing::{Agent, Reply, soon};
use talia_acp_registry::text::Writer;
use talia_kernel::{TextGenerator, TextQuestion};
use talia_prims::ManualClock;

#[tokio::test]
async fn a_title_is_what_stands_in_the_agent_messages_at_the_end() {
    let agent = Agent::new(|method, _| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 2,
            "info": {"name": "titles", "version": "1"},
            "capabilities": {"session": {"delete": {}}},
        })),
        "session/new" => Reply::Result(json!({"sessionId": "s"})),
        "session/prompt" => Reply::Later,
        _ => Reply::Result(json!({})),
    });
    let writer = Writer {
        agents: talia_acp_registry::agents::Shared::absent(),
        spawner: Arc::new(agent.clone()),
        clock: Arc::new(ManualClock::default()),
    };
    // Any program that is there: the scripted agent answers in its place.
    let program = std::env::current_exe().unwrap();
    let question = TextQuestion {
        instance: json!({
            "driver": "acpRegistry",
            "config": {"source": "local", "commandPath": program},
        }),
        selection: serde_json::from_value(json!({"instanceId": "mine", "model": "default"}))
            .unwrap(),
        project: None,
        cwd: "/".to_owned(),
        prompt: "A title?".to_owned(),
        attachments: Vec::new(),
        schema: "{}",
        for_title: true,
    };
    let asked = tokio::spawn(async move { writer.ask(&question).await });
    let prompt = agent.heard("session/prompt").await;
    let chunk = |text: &str| {
        json!({
            "sessionUpdate": "agent_message_chunk", "messageId": "m",
            "content": {"type": "text", "text": text},
        })
    };
    agent.update(0, "s", chunk("{\"title\": \"Fix login\"}"));
    let cleared = json!({"sessionUpdate": "agent_message", "messageId": "m", "content": null});
    agent.update(0, "s", cleared);
    agent.update(0, "s", chunk("Here: {\"title\": \"Fix logout\"}"));
    let idle = json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"});
    agent.update(0, "s", idle);
    agent.reply(&prompt, json!({}));
    let answer = soon("the title", asked).await.unwrap();
    assert_eq!(answer, Ok(json!({"title": "Fix logout"})));
    assert_eq!(agent.count("session/delete"), 1);
}
