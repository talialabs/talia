//! A short text written by an added agent.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use talia_acp::testing::{Agent, Reply, soon};
use talia_acp_registry::text::Writer;
use talia_kernel::{TextGenerator, TextQuestion};
use talia_prims::ManualClock;

fn question(program: &Path) -> TextQuestion {
    TextQuestion {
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
    }
}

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
    let question = question(&program);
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

/// Devin runs its commands through a client that offers to, and here nothing
/// is run.
#[tokio::test]
async fn devin_runs_no_command_while_it_writes() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("devin");
    std::fs::write(&program, "").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = |name: &'static str| {
        move |method: &str, _: &serde_json::Value| match method {
            "initialize" => Reply::Result(json!({
                "protocolVersion": 1, "agentInfo": {"name": name},
            })),
            "session/new" => Reply::Result(json!({"sessionId": "s"})),
            "session/prompt" => Reply::Later,
            _ => Reply::Result(json!({})),
        }
    };
    let ask = |agent: &Agent, program: std::path::PathBuf| {
        let writer = Writer {
            agents: talia_acp_registry::agents::Shared::absent(),
            spawner: Arc::new(agent.clone()),
            clock: Arc::new(ManualClock::default()),
        };
        let question = question(&program);
        tokio::spawn(async move { writer.ask(&question).await })
    };
    let agent = Agent::new(script("devin"));
    let asked = ask(&agent, program);
    let greeting = agent.heard("initialize").await;
    assert_eq!(greeting.params()["clientCapabilities"]["terminal"], true);
    let prompt = agent.heard("session/prompt").await;
    let command = json!({"sessionId": "s", "command": "touch here"});
    let answer = agent.ask(0, "terminal/create", command).await;
    assert_eq!(answer["error"]["code"], -32601, "{answer}");
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    soon("the answer", asked).await.unwrap().unwrap_err();

    // By its greeting alone it is known too late to be offered that.
    let agent = Agent::new(script("devin"));
    let asked = ask(&agent, "/bin/sh".into());
    let why = soon("the answer", asked).await.unwrap().unwrap_err();
    assert!(why.contains("without asking"), "{why}");
    assert_eq!(agent.count("session/prompt"), 0);
    assert!(agent.is_killed(0));
}
