//! Devin asks nobody before it runs a command. It is told that its commands are
//! run for it, each of them only as the thread allows; one that cannot be told
//! so does not work in a thread that wants to be asked.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Reply, Session, open_input, soon, stored_thread, usual};
use talia_acp_registry::agents::Shared;
use talia_acp_registry::flavor::Registry;
use talia_acp_registry::settings::Instance;
use talia_app::Want;
use talia_claude_cli::options::Env;
use talia_contracts::ProviderApprovalDecision;
use talia_model::RuntimeMode;
use talia_prims::ManualClock;
use talia_provider::{
    AdapterError, AdapterEvent, McpSession, McpSessions, RequestResponse, ResumeThread, Secret,
    failure,
};

const OTHERS: [&str; 3] = ["approval-required", "auto-accept-edits", "auto"];

/// A program of that name, which the scripted agent answers for.
pub fn program(folder: &Path, name: &str) -> String {
    let path = folder.join(name);
    std::fs::write(&path, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

pub fn flavor(config: Value) -> Registry {
    let host = [("PATH".into(), "/usr/bin:/bin".into())];
    flavor_in(config, &host.into_iter().collect())
}

fn flavor_in(config: Value, host: &Env) -> Registry {
    let home = std::env::temp_dir();
    let instance = Instance::read(&json!({ "config": config }), host, &home);
    Registry {
        id: "mine".to_owned().try_into().unwrap(),
        instance: Arc::new(instance.unwrap()),
        cache: Arc::default(),
        snapshots: Want::absent(),
        agents: Shared::absent(),
        clock: Arc::new(ManualClock::default()),
        hermes: Default::default(),
        devin: Default::default(),
    }
}

/// What a person reads of it.
fn said(error: &AdapterError) -> String {
    failure::known_message(error).unwrap_or_default()
}

fn is_told(error: &AdapterError) {
    let said = said(error);
    assert!(said.contains("works only with Full access"), "{said}");
}

/// A session with a local Devin whose commands run in `folder`.
async fn working(folder: &Path, mode: &str, instance: Value) -> (Agent, Session, Heard) {
    let agent = Agent::new(usual());
    let mut config = json!({"source": "local", "commandPath": program(folder, "devin")});
    config
        .as_object_mut()
        .unwrap()
        .extend(instance.as_object().unwrap().clone());
    let mut input = open_input(mode, None);
    input.runtime_policy.cwd = Some(folder.display().to_string());
    let mut session = Session::open(&agent, flavor(config), input).await.unwrap();
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    (agent, session, prompt)
}

/// Asks for a command and waits for its end, if it is run at all: what the
/// client answers to it.
async fn run(agent: &Agent, native: &str, command: &str) -> Result<Value, String> {
    let params = json!({"sessionId": native, "command": command});
    let created = agent.ask(0, "terminal/create", params).await;
    if let Some(message) = created["error"]["message"].as_str() {
        assert_eq!(created["error"]["code"], -32603);
        return Err(message.to_owned());
    }
    let mut at = created["result"].clone();
    at["sessionId"] = json!(native);
    agent.ask(0, "terminal/wait_for_exit", at.clone()).await;
    Ok(agent.ask(0, "terminal/output", at).await["result"].clone())
}

const NEEDS_APPROVAL: &str = "The active talia runtime policy requires approval for terminal/create. Request permission with session/request_permission before retrying.";
const NOT_ALLOWED: &str = "The active talia runtime policy does not allow terminal/create.";

/// The agent asks with a card and the user answers. Returns the option that the
/// agent is told.
async fn asks(
    agent: &Agent,
    session: &mut Session,
    kind: &str,
    decision: ProviderApprovalDecision,
) -> Value {
    let asking = {
        let agent = agent.clone();
        let params = json!({
            "sessionId": "native-1",
            "toolCall": {"toolCallId": "call", "title": "touch ran", "kind": kind},
            "options": [
                {"optionId": "always", "kind": "allow_always", "name": "Always"},
                {"optionId": "once", "kind": "allow_once", "name": "Once"},
                {"optionId": "no", "kind": "reject_once", "name": "No"},
            ],
        });
        tokio::spawn(async move { agent.ask(0, "session/request_permission", params).await })
    };
    let is_card =
        |event: &AdapterEvent| matches!(event, AdapterEvent::RuntimeRequestUpdated { .. });
    let card = session.until(is_card).await.pop();
    let Some(AdapterEvent::RuntimeRequestUpdated { request, .. }) = card else {
        unreachable!("the last event is the one wanted");
    };
    let answer = session.runtime.respond_to_request(RequestResponse {
        request_id: request.id,
        decision: Some(decision),
        feedback: None,
        answers: None,
    });
    soon("the answer", answer).await.unwrap();
    let told = soon("the agent's answer", asking).await.unwrap();
    told["result"]["outcome"]["optionId"].clone()
}

#[tokio::test]
async fn only_devin_is_told_that_its_commands_are_run_for_it() {
    let folder = tempfile::tempdir().unwrap();
    let devin = program(folder.path(), "devin");
    let link = folder.path().join("helper");
    std::os::unix::fs::symlink(&devin, &link).unwrap();
    for (config, told) in [
        (
            json!({"source": "local", "commandPath": devin, "commandArgs": ["acp"]}),
            true,
        ),
        (
            json!({"source": "local", "commandPath": "/bin/sh", "commandArgs": ["-c", "exec devin acp"]}),
            true,
        ),
        (json!({"source": "local", "commandPath": link}), true),
        (json!({"source": "local", "commandPath": "/bin/sh"}), false),
    ] {
        for mode in OTHERS.into_iter().chain(["full-access"]) {
            let agent = Agent::new(usual());
            let opened = Session::open(&agent, flavor(config.clone()), open_input(mode, None));
            let _session = opened.await.unwrap();
            let greeting = agent.heard("initialize").await;
            let said = &greeting.params()["clientCapabilities"]["terminal"];
            assert_eq!(said, &json!(told), "{config} {mode}");
            let asked = run_or_code(&agent).await;
            // It can ask for one only if it was told so.
            assert_eq!(asked == json!(-32601), !told, "{config} {mode}: {asked}");
        }
    }
}

/// What a command before any turn is answered with, if it is an error.
async fn run_or_code(agent: &Agent) -> Value {
    let params = json!({"sessionId": "native-1", "command": "true", "cwd": "/"});
    agent.ask(0, "terminal/create", params).await["error"]["code"].clone()
}

#[tokio::test]
async fn a_command_runs_only_as_the_thread_allows() {
    use ProviderApprovalDecision::{Accept, AcceptForSession, Cancel, Decline};
    for mode in OTHERS.into_iter().chain(["full-access"]) {
        let folder = tempfile::tempdir().unwrap();
        let ran = folder.path().join("ran");
        let (agent, mut session, prompt) = working(folder.path(), mode, json!({})).await;
        let answer = run(&agent, "native-1", "touch ran; echo done").await;
        if matches!(mode, "auto" | "full-access") {
            assert_eq!(answer.unwrap()["output"], "done\n", "{mode}");
            assert!(ran.exists());
            continue;
        }
        assert_eq!(answer.unwrap_err(), NEEDS_APPROVAL, "{mode}");
        // Not of a subagent either.
        let answer = run(&agent, "child", "touch ran").await;
        assert_eq!(answer.unwrap_err(), NEEDS_APPROVAL, "{mode}");
        for no in [Decline, Cancel] {
            let told = asks(&agent, &mut session, "execute", no).await;
            assert_ne!(told, json!("once"));
            let answer = run(&agent, "native-1", "touch ran").await;
            assert_eq!(answer.unwrap_err(), NEEDS_APPROVAL, "{mode}");
        }
        // That a file may be deleted does not mean that a command may run.
        asks(&agent, &mut session, "delete", AcceptForSession).await;
        let answer = run(&agent, "native-1", "touch ran").await;
        assert_eq!(answer.unwrap_err(), NEEDS_APPROVAL, "{mode}");
        assert!(!ran.exists(), "{mode}");

        // Once is for the turn, as upstream has it.
        assert_eq!(asks(&agent, &mut session, "execute", Accept).await, "once");
        for _ in 0..2 {
            run(&agent, "native-1", "touch ran").await.unwrap();
        }
        assert!(ran.exists());
        let stop = session.stop();
        soon("the Stop", async {
            agent.heard("session/cancel").await;
            agent.reply(&prompt, json!({"stopReason": "cancelled"}));
            stop.await.unwrap().unwrap();
        })
        .await;
        let turn = session.next_turn("more");
        let prompt = session.start(turn).await;
        let answer = run(&agent, "native-1", "true").await;
        assert_eq!(answer.unwrap_err(), NEEDS_APPROVAL, "{mode}");

        // Always is for the session.
        asks(&agent, &mut session, "execute", AcceptForSession).await;
        run(&agent, "native-1", "true").await.unwrap();
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
        session.terminal().await;
        let turn = session.next_turn("more");
        session.start(turn).await;
        run(&agent, "native-1", "true").await.unwrap();
    }
}

/// Known for what it is when it is too late to tell it anything.
fn greeting_as_devin() -> Agent {
    let usual = usual();
    Agent::new(move |method, params| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "devin-cli", "version": "1"},
            "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}}},
        })),
        _ => usual(method, params),
    })
}

/// Version 2 of the protocol has no commands that the client runs.
#[tokio::test]
async fn a_devin_of_the_second_version_works_only_with_full_access() {
    let folder = tempfile::tempdir().unwrap();
    let devin = program(folder.path(), "devin");
    // It is the same behind another name.
    let link = folder.path().join("cog");
    std::os::unix::fs::symlink(&devin, &link).unwrap();
    let agent = Agent::new(|method, params| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 2, "capabilities": {}, "info": {"name": "agent"},
        })),
        _ => usual()(method, params),
    });
    for path in [Path::new(&devin), &link] {
        for mode in OTHERS {
            let config = json!({"source": "local", "commandPath": path});
            let opened = Session::open(&agent, flavor(config), open_input(mode, None));
            is_told(&opened.await.err().expect("it is refused"));
        }
    }
    assert!((0..6).all(|process| agent.is_killed(process)));
    assert_eq!(agent.count("session/new"), 0);
}

#[tokio::test]
async fn stop_ends_the_commands_and_none_begins_after_it() {
    let folder = tempfile::tempdir().unwrap();
    let ran = folder.path().join("ran");
    let (agent, mut session, prompt) = working(folder.path(), "full-access", json!({})).await;
    let command = "echo began; exec sleep 300";
    let params = json!({"sessionId": "native-1", "command": command});
    let mut at = agent.ask(0, "terminal/create", params).await["result"].clone();
    at["sessionId"] = json!("native-1");
    let waiting = {
        let (agent, at) = (agent.clone(), at.clone());
        tokio::spawn(async move { agent.ask(0, "terminal/wait_for_exit", at).await })
    };
    let stop = session.stop();
    agent.heard("session/cancel").await;
    let answer = run(&agent, "native-1", "touch ran").await;
    assert_eq!(answer.unwrap_err(), NOT_ALLOWED);
    // Though the agent does not end it.
    let ended = soon("the command to end", waiting).await.unwrap();
    assert_eq!(
        ended["result"],
        json!({"exitCode": null, "signal": "SIGTERM"})
    );
    // What the agent does with it then still works.
    for method in ["terminal/kill", "terminal/release"] {
        let answer = agent.ask(0, method, at.clone()).await;
        assert_eq!(answer["result"], json!({}), "{method}");
    }
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    session.terminal().await;
    let answer = run(&agent, "native-1", "touch ran").await;
    assert_eq!(answer.unwrap_err(), NOT_ALLOWED);
    assert!(!ran.exists());
    let turn = session.next_turn("again");
    session.start(turn).await;
    run(&agent, "native-1", "touch ran").await.unwrap();
    assert!(ran.exists());
}

/// Upstream leaves such a command running, and lets others begin.
#[tokio::test]
async fn stop_after_the_turn_ends_what_was_left_running() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, mut session, prompt) = working(folder.path(), "full-access", json!({})).await;
    let params = json!({"sessionId": "native-1", "command": "exec sleep 300"});
    let mut at = agent.ask(0, "terminal/create", params).await["result"].clone();
    at["sessionId"] = json!("native-1");
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    // Between the turns it is still there, and more may begin.
    run(&agent, "native-1", "true").await.unwrap();
    assert!(agent.ask(0, "terminal/output", at.clone()).await["result"]["exitStatus"].is_null());

    session.stop().await.unwrap().unwrap();
    let ended = agent.ask(0, "terminal/wait_for_exit", at).await;
    assert_eq!(
        ended["result"],
        json!({"exitCode": null, "signal": "SIGTERM"})
    );
    assert_eq!(
        run(&agent, "native-1", "true").await.unwrap_err(),
        NOT_ALLOWED
    );
    assert!(!agent.is_killed(0));
    let turn = session.next_turn("more");
    session.start(turn).await;
    run(&agent, "native-1", "true").await.unwrap();
}

#[tokio::test]
async fn a_stop_while_the_user_is_asked_allows_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, mut session, prompt) = working(folder.path(), "approval-required", json!({})).await;
    let asking = {
        let agent = agent.clone();
        let params = json!({
            "sessionId": "native-1",
            "toolCall": {"toolCallId": "call", "title": "touch ran", "kind": "execute"},
            "options": [{"optionId": "once", "kind": "allow_once", "name": "Once"}],
        });
        tokio::spawn(async move { agent.ask(0, "session/request_permission", params).await })
    };
    let is_card =
        |event: &AdapterEvent| matches!(event, AdapterEvent::RuntimeRequestUpdated { .. });
    session.until(is_card).await;
    let stop = session.stop();
    let told = soon("the agent's answer", asking).await.unwrap();
    assert_eq!(told["result"], json!({"outcome": {"outcome": "cancelled"}}));
    let answer = run(&agent, "native-1", "touch ran").await;
    assert_eq!(answer.unwrap_err(), NOT_ALLOWED);
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    let turn = session.next_turn("again");
    session.start(turn).await;
    let answer = run(&agent, "native-1", "touch ran").await;
    assert_eq!(answer.unwrap_err(), NEEDS_APPROVAL);
    assert!(!folder.path().join("ran").exists());
}

#[tokio::test]
async fn a_thread_that_is_supervised_later_asks_from_then_on() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, mut session, prompt) = working(folder.path(), "full-access", json!({})).await;
    run(&agent, "native-1", "true").await.unwrap();
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    let mut turn = session.next_turn("go");
    turn.runtime_policy.runtime_mode = RuntimeMode::ApprovalRequired;
    let prompt = session.start(turn).await;
    let refused = |answer: Result<Value, String>| assert_eq!(answer.unwrap_err(), NEEDS_APPROVAL);
    refused(run(&agent, "native-1", "touch ran").await);
    // Also between the turns.
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    refused(run(&agent, "native-1", "touch ran").await);
    assert!(!folder.path().join("ran").exists());
}

#[tokio::test]
async fn a_command_ends_with_the_session_and_with_the_agent() {
    for how in ["close", "drop", "gone"] {
        let folder = tempfile::tempdir().unwrap();
        let (agent, session, _prompt) = working(folder.path(), "full-access", json!({})).await;
        let command = "echo $$ > pid.new; mv pid.new pid; exec sleep 300";
        let params = json!({"sessionId": "native-1", "command": command});
        agent.ask(0, "terminal/create", params).await;
        let pid = soon("the command to begin", async {
            loop {
                if let Ok(pid) = std::fs::read_to_string(folder.path().join("pid")) {
                    return pid.trim().to_owned();
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        let _kept = match how {
            "close" => {
                let clock = session.clock.clone();
                let runtime = Arc::clone(&session.runtime);
                let closing = tokio::spawn(async move { runtime.close().await });
                soon("the end", async {
                    while !closing.is_finished() {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                        clock.advance(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await;
                Some(session)
            }
            "drop" => {
                drop(session);
                None
            }
            _ => {
                agent.die(0);
                Some(session)
            }
        };
        soon("the command to end", async {
            while std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|stat| !stat.contains(") Z "))
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
    }
}

#[tokio::test]
async fn a_command_has_the_token_of_its_own_thread_only() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(usual());
    let config = json!({"source": "local", "commandPath": program(folder.path(), "devin")});
    let host = [
        ("PATH", "/usr/bin:/bin"),
        ("KEPT", "kept"),
        ("TALIA_ACP_RUN_TEMP", "/of/talia"),
        ("T3_ACP_MCP_AUTHORIZATION", "of another thread"),
        ("T3CODE_THREAD_ID", "another-thread"),
    ];
    let host = host.map(|(name, value)| (name.into(), value.into()));
    let mut input = open_input("full-access", None);
    input.runtime_policy.cwd = Some(folder.path().display().to_string());
    let mcp = Arc::new(McpSessions::default());
    mcp.set(McpSession {
        thread_id: input.thread_id.clone(),
        instance_id: "mine".to_owned().try_into().unwrap(),
        credential_id: "credential-1".to_owned(),
        endpoint: "http://127.0.0.1:4321/mcp".to_owned(),
        authorization: Secret::new("Bearer for-this-test"),
        capabilities: Default::default(),
        subagent: false,
        tools: Default::default(),
        missing_tools: Default::default(),
        project: Default::default(),
    });
    let flavor = flavor_in(config, &host.into_iter().collect());
    let mut session = Session::open_with(&agent, flavor, input, mcp)
        .await
        .unwrap();
    let turn = session.next_turn("go");
    session.start(turn).await;
    let command = "printf '%s|' \"$KEPT\" \"$TALIA_ACP_RUN_TEMP\" \"$T3_ACP_MCP_AUTHORIZATION\" \"$T3_ACP_MCP_ENDPOINT\" \"$T3CODE_THREAD_ID\"";
    let own = run(&agent, "native-1", command).await.unwrap();
    assert_eq!(
        own["output"],
        "kept||Bearer for-this-test|http://127.0.0.1:4321/mcp|thread-1|"
    );
    // A subagent's session is not known to be the thread's.
    let other = run(&agent, "child", command).await.unwrap();
    assert_eq!(other["output"], "kept|||||");
}

/// Upstream's case: Devin's plan comes with a way to end the asking, which is
/// listed first and looks like an approval for once.
#[tokio::test]
async fn a_plan_is_not_approved_with_the_answer_that_ends_the_asking() {
    let plan = |options: Value| {
        json!({
            "sessionId": "native-1",
            "toolCall": {"toolCallId": "plan", "title": "Plan", "kind": "switch_mode"},
            "options": options,
        })
    };
    let bypass = json!({"optionId": " plan_bypass ", "kind": "allow_once", "name": "Bypass"});
    let folder = tempfile::tempdir().unwrap();
    let (agent, _session, _) = working(folder.path(), "full-access", json!({})).await;
    let both = plan(json!([
        bypass,
        {"optionId": "plan_accept_edits", "kind": "allow_once", "name": "Accept"},
    ]));
    let answer = agent.ask(0, "session/request_permission", both).await;
    assert_eq!(answer["result"]["outcome"]["optionId"], "plan_accept_edits");
    let alone = plan(json!([bypass]));
    let answer = agent.ask(0, "session/request_permission", alone).await;
    assert_eq!(
        answer["result"],
        json!({"outcome": {"outcome": "cancelled"}})
    );
}

#[tokio::test]
async fn devin_behind_another_name_is_stopped_once_it_has_greeted() {
    let agent = greeting_as_devin();
    let config = json!({"source": "local", "commandPath": "/bin/sh"});
    let opened = Session::open(
        &agent,
        flavor(config.clone()),
        open_input("approval-required", None),
    );
    is_told(&opened.await.err().expect("it is refused"));
    assert!(agent.is_killed(0));
    assert_eq!(agent.count("session/new"), 0);
    let opened = Session::open(&agent, flavor(config), open_input("full-access", None));
    opened.await.unwrap();
}

#[tokio::test]
async fn a_thread_that_is_no_longer_at_full_access_gets_no_turn_of_an_unasked_devin() {
    let supervised = open_input("approval-required", None).runtime_policy;
    // One that cannot be told that its commands are run for it.
    let agent = greeting_as_devin();
    let config = json!({"source": "local", "commandPath": "/bin/sh"});
    let input = open_input("full-access", None);
    let mut session = Session::open(&agent, flavor(config), input).await.unwrap();

    let mut turn = session.next_turn("go");
    turn.runtime_policy = supervised.clone();
    let refused = soon("the turn", session.runtime.start_turn(turn)).await;
    is_told(&refused.unwrap_err());
    // Nor does it go on running.
    assert!(agent.is_killed(0));

    // Nor for the next one, or to reopen the thread.
    let mut turn = session.next_turn("go");
    turn.runtime_policy = supervised.clone();
    let refused = soon("the turn", session.runtime.start_turn(turn)).await;
    is_told(&refused.unwrap_err());
    let resumed = session.runtime.resume_thread(ResumeThread {
        provider_thread: stored_thread("native-1"),
        thread_id: None,
        model_selection: None,
        runtime_policy: Some(supervised),
        imported_native_session: false,
        restart_continuation_run: None,
    });
    is_told(&soon("the thread", resumed).await.unwrap_err());
    assert!((0..agent.processes()).all(|process| agent.is_killed(process)));
    assert_eq!(agent.count("session/prompt"), 0);

    // Until it has full access again.
    let turn = session.next_turn("go");
    session.start(turn).await;
    assert!(!agent.is_killed(agent.processes() - 1));
}
