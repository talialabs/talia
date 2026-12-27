//! The adapter with Antigravity's flavor against a scripted `agy`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::flavor::SubagentStatus;
use talia_acp::testing::{Agent, Reply, Session, open_input, soon, usual};
use talia_antigravity::catalog::Catalog;
use talia_antigravity::flavor::Antigravity;
use talia_antigravity::launch::Instance;
use talia_provider::{
    AdapterEvent, AwaitTasks, OpenSession, ResumeThread, StartTurn, TerminalStatus,
};

/// An executable file that is named as `agy` is.
pub fn program(folder: &Path, script: &str) -> String {
    let path = folder.join("agy");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

/// Antigravity with a profile and a home of its own in `folder`.
pub fn flavor(folder: &Path) -> Antigravity {
    let entry = json!({
        "environment": [{"name": "HOME", "value": folder}],
        "config": {"binaryPath": program(folder, "#!/bin/sh\n")},
    });
    let instance = Instance::read("antigravity", &entry, &Default::default(), folder, folder);
    Antigravity {
        instance: Arc::new(instance.unwrap()),
        catalog: Arc::new(Catalog::open(folder.join("catalog.json"), "oauth-personal")),
        attachments_dir: folder.to_owned(),
        random: Arc::new(talia_prims::SystemRandom),
        theirs: Default::default(),
    }
}

/// An agent whose sessions offer two models.
pub fn agy() -> impl Fn(&str, &Value) -> Reply + Send + Sync {
    let usual = usual();
    let models = json!([{
        "id": "model", "category": "model", "type": "select", "name": "Model",
        "currentValue": "m-1",
        "options": [{"value": "m-1", "name": "M1"}, {"value": "m-2", "name": "M2"}],
    }]);
    move |method, params| match usual(method, params) {
        Reply::Result(mut result) if matches!(method, "session/new" | "session/resume") => {
            result["configOptions"] = models.clone();
            Reply::Result(result)
        }
        other => other,
    }
}

pub fn opening(native: Option<&str>) -> OpenSession {
    let mut input = open_input("full-access", native);
    input.model_selection.model = "antigravity-default".parse().unwrap();
    input
}

pub fn turn(session: &mut Session, text: &str, model: &str) -> StartTurn {
    let mut turn = session.next_turn(text);
    turn.model_selection.model = model.parse().unwrap();
    turn
}

async fn answered(agent: &Agent, session: &mut Session, prompt: &talia_acp::testing::Heard) {
    agent.reply(prompt, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_stop_while_the_session_is_reopened_leaves_the_thread_usable() {
    let folder = tempfile::tempdir().unwrap();
    let agy = agy();
    let resumes = AtomicUsize::new(0);
    let agent = Agent::new(move |method, params| match method {
        "session/resume" if resumes.fetch_add(1, Ordering::SeqCst) == 0 => Reply::Later,
        _ => agy(method, params),
    });
    let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    // A turn that is stopped: the next one starts `agy` anew.
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    session.terminal().await;
    // Stop while the thread's session is being reopened: the start is given up.
    let again = turn(&mut session, "again", "antigravity-default");
    let runtime = Arc::clone(&session.runtime);
    let start = tokio::spawn(async move { runtime.start_turn(again).await });
    agent.heard("session/resume").await;
    start.abort();
    assert!(start.await.is_err());

    for text in ["one", "two", "three"] {
        let next = turn(&mut session, text, "m-2");
        let prompt = session.start(next).await;
        assert_eq!(prompt.params()["sessionId"], "native-1");
        answered(&agent, &mut session, &prompt).await;
    }
    assert_eq!(agent.count("session/resume"), 2);
}

/// The session is reopened but cannot be set up as asked: the next turn must
/// not take it for set up.
#[tokio::test]
async fn a_session_that_could_not_be_set_up_is_reopened_again() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    session.terminal().await;
    let unknown = turn(&mut session, "again", "not-offered");
    let refused = soon("the refusal", session.runtime.start_turn(unknown)).await;
    assert!(refused.is_err());
    let next = turn(&mut session, "once more", "m-2");
    let prompt = session.start(next).await;
    assert_eq!(agent.count("session/resume"), 2);
    answered(&agent, &mut session, &prompt).await;
}

#[tokio::test]
async fn work_agy_takes_up_by_itself_is_cancelled_before_it_is_continued() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let input = opening(Some("old"));
    let mut session = Session::open(&agent, flavor(folder.path()), input)
        .await
        .unwrap();
    let mut continued = turn(&mut session, "carry on", "antigravity-default");
    continued.restart_continuation_of = Some("run-0".to_owned().try_into().unwrap());
    let prompt = session.start(continued).await;
    let mut methods = agent.methods();
    assert_eq!(methods.pop().as_deref(), Some("session/prompt"));
    assert_eq!(methods.pop().as_deref(), Some("session/cancel"));
    answered(&agent, &mut session, &prompt).await;
}

/// What `agy` says when it starts a subagent: the call, still under way.
pub fn invoke_subagent() -> Value {
    json!({
        "sessionUpdate": "tool_call", "toolCallId": "call-1",
        "title": "Running invoke_subagent", "kind": "other", "status": "in_progress",
        "rawInput": {"Subagents": [{"Role": "Reviewer", "Prompt": "Read the change."}]},
    })
}

/// The states that the events give the subagents, in order.
fn states(events: &[AdapterEvent]) -> Vec<SubagentStatus> {
    let states = events.iter().filter_map(|event| match event {
        AdapterEvent::SubagentUpdated { subagent, .. } => Some(subagent.status),
        _ => None,
    });
    states.collect()
}

fn is_subagent(event: &AdapterEvent) -> bool {
    matches!(event, AdapterEvent::SubagentUpdated { .. })
}

#[tokio::test]
async fn a_subagent_is_a_thread_of_its_own_and_is_idle_when_its_reply_is_over() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    agent.update(0, "native-1", invoke_subagent());
    let began = session.until(is_subagent).await;
    assert_eq!(states(&began), [SubagentStatus::Running]);
    assert!(
        began
            .iter()
            .any(|event| matches!(event, AdapterEvent::AppThreadCreated { .. }))
    );
    let launched = json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "call-1",
        "status": "completed", "rawOutput": "Started.",
    });
    agent.update(0, "native-1", launched);
    // The reply is over, though the prompt is not answered yet.
    let usage = json!({"sessionUpdate": "usage_update", "used": 1, "size": 10});
    agent.update(0, "native-1", usage);
    let idle = session
        .until(|event| states(std::slice::from_ref(event)) == [SubagentStatus::Idle])
        .await;
    // What comes late does not set it to work again.
    agent.update(0, "native-1", invoke_subagent());
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let rest = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    assert_eq!(states(&rest), []);
    let shown: Vec<Value> = [began, idle, rest]
        .concat()
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::TurnItemUpdated { item, .. } => serde_json::to_value(item).ok(),
            AdapterEvent::TurnUpdated { turn, .. } => serde_json::to_value(turn).ok(),
            _ => None,
        })
        .collect();
    // The call is shown as the subagent, not as a tool that was used.
    let kinds: Vec<&str> = shown.iter().filter_map(|v| v["type"].as_str()).collect();
    assert!(kinds.contains(&"subagent"), "{kinds:?}");
    assert!(!kinds.contains(&"dynamic_tool"), "{kinds:?}");
    let usage = &shown.last().unwrap()["turnTokenUsage"];
    assert_eq!(usage["hasSubagents"], true, "{usage}");
}

#[tokio::test]
async fn a_stop_interrupts_a_subagent_at_work() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    agent.update(0, "native-1", invoke_subagent());
    session.until(is_subagent).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    let ended = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    assert_eq!(states(&ended), [SubagentStatus::Interrupted]);
}

#[tokio::test]
async fn a_command_that_is_not_waited_for_holds_the_turn_no_longer() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    let command = json!({
        "sessionUpdate": "tool_call", "toolCallId": "run-1", "title": "Running run_command",
        "kind": "execute", "status": "in_progress", "rawInput": {"CommandLine": "sleep 100"},
    });
    agent.update(0, "native-1", command);
    let usage = json!({"sessionUpdate": "usage_update", "used": 1, "size": 10});
    agent.update(0, "native-1", usage);
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.rest().await;

    assert!(session.runtime.features().await_background_tasks);
    let thread = session.thread.clone();
    let wait = |awaited| AwaitTasks {
        provider_thread: thread.clone(),
        task_ids: vec!["task-7".to_owned(), "task-7".to_owned()],
        awaited,
        needs_user_action: false,
        user_action: None,
    };
    // The calls name no task: any id stands for the commands that run.
    for (awaited, matched) in [(false, 1), (false, 0), (true, 1), (false, 1)] {
        let marked = session.runtime.await_background_tasks(wait(awaited)).await;
        let marked = marked.unwrap().unwrap();
        assert_eq!(marked, vec!["task-7"; matched], "{awaited}");
    }
    session.clock.advance(Duration::from_secs(4)).await;
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
}

/// The conversation of a stored or imported thread: `agy` is asked to go on
/// with it, and the next prompt goes into it. For one that is not there the
/// thread's resume fails with what `agy` said, and the history is handed over.
#[tokio::test]
async fn a_conversation_is_gone_on_with_or_said_to_be_missing() {
    for there in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let agy = agy();
        let agent = Agent::new(move |method, params| match method {
            "session/resume" if !there => Reply::Error(-32002, "Session not found".to_owned()),
            _ => agy(method, params),
        });
        let input = opening(Some("conversation-7"));
        let mut session = Session::open(&agent, flavor(folder.path()), input)
            .await
            .unwrap();
        let asked = agent.heard("session/resume").await;
        assert_eq!(asked.params()["sessionId"], "conversation-7");
        let resume = ResumeThread {
            provider_thread: session.thread.clone(),
            thread_id: session.thread.app_thread_id.clone(),
            model_selection: None,
            runtime_policy: None,
            imported_native_session: true,
            restart_continuation_run: None,
        };
        let resumed = session.runtime.resume_thread(resume).await;
        if there {
            resumed.unwrap();
            assert_eq!(agent.count("session/new"), 0);
            let next = turn(&mut session, "go on", "antigravity-default");
            let prompt = session.start(next).await;
            assert_eq!(prompt.params()["sessionId"], "conversation-7");
            answered(&agent, &mut session, &prompt).await;
        } else {
            let error = resumed.unwrap_err();
            let cause = std::error::Error::source(&error).unwrap().to_string();
            assert!(cause.contains("Session not found"), "{cause}");
        }
    }
}
