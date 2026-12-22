//! The test session that fills the provider list.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Reply, settle, soon};
use talia_acp_registry::accounts::Record;
use talia_acp_registry::settings::Instance;
use talia_acp_registry::status::{Cache, Status};
use talia_claude_cli::Env;
use talia_kernel::ProviderStatus;
use talia_prims::ManualClock;

fn status(folder: &std::path::Path, agent: &Agent, clock: &ManualClock) -> Arc<Status> {
    // Any program that is there: the scripted agent answers in its place.
    let program = std::env::current_exe().unwrap();
    let entry = json!({"config": {"source": "local", "commandPath": program}});
    let instance = Instance::read(&entry, &Env::default(), folder).unwrap();
    Arc::new(Status {
        record: Record::new(folder, "mine", &instance),
        agents: talia_acp_registry::agents::Shared::absent(),
        id: "mine".to_owned(),
        instance: Arc::new(instance),
        cwd: folder.to_owned(),
        spawner: Arc::new(agent.clone()),
        clock: Arc::new(clock.clone()),
        cache: Arc::<std::sync::Mutex<Cache>>::default(),
    })
}

fn greeting() -> Value {
    json!({
        "protocolVersion": 1,
        "agentInfo": {"name": "scripted", "version": " 3.1 "},
        "agentCapabilities": {
            "loadSession": true,
            "sessionCapabilities": {"delete": {}},
            "promptCapabilities": {"audio": true},
        },
        "authMethods": [{"id": "key", "name": "Sign in"}],
    })
}

fn script(method: &str, _: &Value) -> Reply {
    match method {
        "initialize" => Reply::Result(greeting()),
        "session/new" => Reply::Result(json!({
            "sessionId": "test",
            "models": {
                "currentModelId": "a",
                "availableModels": [{"modelId": "a", "name": "A"}, {"modelId": "b", "name": "B"}],
            },
        })),
        _ => Reply::Result(json!({})),
    }
}

#[tokio::test]
async fn asks_once_and_ends_what_it_opened() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(script);
    let clock = ManualClock::at(1_000);
    let status = status(folder.path(), &agent, &clock);
    let checked = tokio::spawn({
        let status = Arc::clone(&status);
        async move { status.check(1_000).await }
    });
    agent.heard("session/new").await;
    let command = json!({"name": "init", "description": "Set up"});
    let commands =
        json!({"sessionUpdate": "available_commands_update", "availableCommands": [command]});
    agent.update(0, "test", commands);
    let shown = soon("the check", checked).await.unwrap();
    assert_eq!(shown["status"], "ready");
    assert_eq!(shown["version"], "3.1");
    assert_eq!(shown["models"][1]["slug"], "b");
    assert_eq!(shown["models"][0]["supportsAudioInput"], true);
    assert_eq!(shown["slashCommands"][0]["name"], "init");
    assert_eq!(
        agent.heard("session/delete").await.params()["sessionId"],
        "test"
    );
    agent.killed(0).await;
    assert_eq!(agent.count("authenticate"), 0);

    // It stands for a quarter of an hour.
    let again = status.check(1_000 + 14 * 60_000).await;
    assert_eq!(again["models"], shown["models"]);
    assert_eq!(agent.processes(), 1);
}

#[tokio::test]
async fn a_page_the_agent_asks_for_stands_in_its_entry_until_a_person_continues() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(|method, params| match method {
        "session/new" => Reply::Later,
        _ => script(method, params),
    });
    let clock = ManualClock::at(1_000);
    let status = status(folder.path(), &agent, &clock);
    let checked = tokio::spawn({
        let status = Arc::clone(&status);
        async move { status.check(1_000).await }
    });
    let opening = agent.heard("session/new").await;
    let asked = tokio::spawn({
        let agent = agent.clone();
        let page = json!({
            "mode": "url", "url": "https://example.test/in",
            "elicitationId": "page", "message": " Sign in ",
        });
        async move { agent.ask(0, "elicitation/create", page).await }
    });
    let shown = soon("the request", async {
        loop {
            let shown = status.pending(1_000);
            if !shown["auth"]["action"].is_null() {
                return shown;
            }
            settle().await;
        }
    })
    .await;
    assert_eq!(
        shown["auth"]["action"],
        json!({
            "elicitationId": "page",
            "url": "https://example.test/in",
            "message": "Sign in",
            "createdAt": "1970-01-01T00:00:01.000Z",
            "expiresAt": "1970-01-01T00:10:01.000Z",
        })
    );
    assert!(!status.agents.accept_page("mine", "another", 1_000));
    assert!(status.agents.accept_page("mine", "page", 1_000));
    let answer = soon("the answer", asked).await.unwrap();
    assert_eq!(answer["result"]["action"], "accept");
    assert!(status.pending(1_000)["auth"]["action"].is_null());
    let Reply::Result(opened) = script("session/new", &Value::Null) else {
        panic!("the script opens a session");
    };
    let command = json!({"name": "init", "description": "Set up"});
    let commands =
        json!({"sessionUpdate": "available_commands_update", "availableCommands": [command]});
    agent.update(0, "test", commands);
    agent.reply(&opening, opened);
    let shown = soon("the check", checked).await.unwrap();
    assert_eq!(shown["status"], "ready");
    assert!(shown["auth"]["action"].is_null());
}

#[tokio::test]
async fn does_not_sign_in_for_a_test_and_says_how_to() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(|method, _| match method {
        "initialize" => Reply::Result(greeting()),
        "session/new" => Reply::Error(-32000, "Authentication required".to_owned()),
        _ => Reply::Result(json!({})),
    });
    let clock = ManualClock::at(1_000);
    let shown = soon(
        "the check",
        status(folder.path(), &agent, &clock).check(1_000),
    )
    .await;
    assert_eq!(shown["status"], "warning");
    assert_eq!(shown["auth"]["status"], "unauthenticated");
    assert_eq!(
        shown["message"],
        "Sign in in provider settings using \"Sign in\"."
    );
    assert_eq!(agent.count("authenticate"), 0);
}

#[tokio::test]
async fn gives_up_on_an_agent_that_opens_no_session() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(|method, _| match method {
        "initialize" => Reply::Result(greeting()),
        _ => Reply::Later,
    });
    let clock = ManualClock::at(1_000);
    let status = status(folder.path(), &agent, &clock);
    let checked = tokio::spawn({
        let status = Arc::clone(&status);
        async move { status.check(1_000).await }
    });
    agent.heard("session/new").await;
    clock.advance(Duration::from_secs(61)).await;
    let shown = soon("the check", checked).await.unwrap();
    assert!(
        shown["message"]
            .as_str()
            .unwrap()
            .contains("within 60 seconds")
    );
    agent.killed(0).await;
}
