//! The commands a reply leaves running, which the thread goes on listing (the
//! roster cases of upstream's `AntigravityAdapter.test.ts`).

use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Session, settle};
use talia_provider::{AdapterEvent, ContinuationRequest, TerminalStatus};

use crate::session::turn;
use crate::watch::{agent, log, prompted};

const USER_INPUT: i64 = 14;
const PLANNER_RESPONSE: i64 = 15;
/// A planner's response with words and no call.
const REPLY: [u8; 6] = [0xa2, 0x01, 0x03, 0x0a, 0x01, 0x41];

fn command(status: &str) -> Value {
    json!({
        "sessionUpdate": if status == "in_progress" { "tool_call" } else { "tool_call_update" },
        "toolCallId": "cmd-1", "title": "sleep 100", "kind": "execute", "status": status,
        "rawInput": {"CommandLine": "sleep 100"},
    })
}

fn waited_for() -> Value {
    json!([{"taskId": "cmd-1", "kind": "command", "description": "sleep 100", "awaited": true}])
}

/// What the last record of the thread among `events` lists. The session keeps
/// that record, as the server stores it.
fn listed(session: &mut Session, events: &[AdapterEvent]) -> Value {
    let thread = events.iter().rev().find_map(|event| match event {
        AdapterEvent::ThreadUpdated { thread, .. } => Some(thread),
        _ => None,
    });
    let thread = thread.expect("a record of the thread");
    session.thread = (**thread).clone();
    let record = serde_json::to_value(thread).unwrap();
    record["pendingBackgroundTasks"].clone()
}

fn over(event: &AdapterEvent) -> bool {
    matches!(event, AdapterEvent::TurnTerminal { .. })
}

/// The events of the turn that ends next, which completes.
async fn completes(session: &mut Session) -> Vec<AdapterEvent> {
    let events = session.until(over).await;
    let Some(AdapterEvent::TurnTerminal { status, .. }) = events.last() else {
        unreachable!("the last event is the one wanted");
    };
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    events
}

async fn pass(session: &mut Session, seconds: u64) {
    settle().await;
    session.clock.advance(Duration::from_secs(seconds)).await;
}

/// The reply is over and the command runs: the turn ends, its prompt never
/// answered.
async fn left_running(folder: &tempfile::TempDir) -> (Agent, Session, std::path::PathBuf) {
    let agent = agent();
    let (mut session, prompt, profile) = prompted(folder.path(), &agent).await;
    agent.update(prompt.process, "native-1", command("in_progress"));
    log(
        &profile,
        &[(USER_INPUT, 3, b"go"), (PLANNER_RESPONSE, 3, &REPLY)],
    );
    replies(&agent, &mut session, "It runs.").await;
    pass(&mut session, 11).await;
    let events = completes(&mut session).await;
    assert_eq!(listed(&mut session, &events), waited_for());
    assert!(session.runtime.has_background_work(None).await);
    (agent, session, profile)
}

/// The command ends between the turns, which asks for a turn.
async fn ends(agent: &Agent, session: &mut Session) -> ContinuationRequest {
    agent.update(0, "native-1", command("completed"));
    session.wake().await
}

#[tokio::test]
async fn a_command_left_running_is_listed_until_the_turn_its_end_asks_for() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, mut session, _) = left_running(&folder).await;

    // A message meanwhile is answered beside it.
    let next = turn(&mut session, "and?", "antigravity-default");
    let prompt = session.start(next).await;
    replies(&agent, &mut session, "It still runs.").await;
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session
        .until(|event| matches!(event, AdapterEvent::MessageUpdated(message) if !message.streaming))
        .await;
    pass(&mut session, 3).await;
    let events = completes(&mut session).await;
    assert_eq!(listed(&mut session, &events), waited_for());

    ends(&agent, &mut session).await;
    session.rest().await;
    let wake = turn(
        &mut session,
        "Background task completed.",
        "antigravity-default",
    );
    session.start_woken(wake).await;
    let events = session.rest().await;
    assert_eq!(listed(&mut session, &events), json!([]));
    replies(&agent, &mut session, "The command is done.").await;
    pass(&mut session, 3).await;
    let events = completes(&mut session).await;
    assert_eq!(listed(&mut session, &events), json!([]));
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_turn_that_is_asked_for_and_never_runs_takes_the_command_off_the_list() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, mut session, _) = left_running(&folder).await;
    let asked = ends(&agent, &mut session).await;
    // Until it runs, the list holds the thread.
    let events = session.rest().await;
    let cleared = events.iter().any(|event| {
        matches!(event, AdapterEvent::ThreadUpdated { thread, .. }
            if serde_json::to_value(thread).unwrap()["pendingBackgroundTasks"] == json!([]))
    });
    assert!(!cleared, "{events:?}");

    (asked.retire)();
    let events = session.rest().await;
    assert_eq!(listed(&mut session, &events), json!([]));
    let record = serde_json::to_value(&session.thread).unwrap();
    assert_eq!(record["status"], "idle");
}

#[tokio::test]
async fn a_command_silent_for_half_an_hour_is_waited_for_no_more() {
    let folder = tempfile::tempdir().unwrap();
    let (_agent, mut session, _) = left_running(&folder).await;
    pass(&mut session, 29 * 60).await;
    assert!(
        !session
            .rest()
            .await
            .iter()
            .any(|event| { matches!(event, AdapterEvent::ThreadUpdated { .. }) })
    );
    pass(&mut session, 2 * 60).await;
    let events = session.rest().await;
    assert_eq!(listed(&mut session, &events), json!([]));
    let record = serde_json::to_value(&session.thread).unwrap();
    assert_eq!(record["status"], "idle");
}

#[tokio::test]
async fn stop_after_the_turn_ends_the_commands_and_the_list() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, mut session, _) = left_running(&folder).await;
    session.stop().await.unwrap().unwrap();
    let events = session.rest().await;
    assert_eq!(listed(&mut session, &events), json!([]));
    agent.killed(0).await;
    assert!(!session.runtime.has_background_work(None).await);
}

/// Words and the usage that ends a reply. What follows from it has happened
/// then: agy's records are read on another thread, so the test waits for what is
/// said after that before it moves the clock.
async fn replies(agent: &Agent, session: &mut Session, text: &str) {
    session.rest().await;
    let words = json!({"type": "text", "text": text});
    let words = json!({"sessionUpdate": "agent_message_chunk", "content": words});
    agent.update(0, "native-1", words);
    let usage = json!({"sessionUpdate": "usage_update", "used": 2, "size": 100});
    agent.update(0, "native-1", usage);
    session
        .until(|event| matches!(event, AdapterEvent::ThreadUpdated { .. }))
        .await;
}

/// Upstream's #60043.
#[tokio::test]
async fn a_command_of_a_turn_that_was_asked_for_keeps_agy_after_its_hold() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, mut session, profile) = left_running(&folder).await;
    ends(&agent, &mut session).await;
    session.rest().await;
    let wake = turn(
        &mut session,
        "Background task completed.",
        "antigravity-default",
    );
    session.start_woken(wake).await;
    let build = json!({
        "sessionUpdate": "tool_call", "toolCallId": "cmd-2", "title": "node long_build.mjs",
        "kind": "execute", "status": "in_progress",
    });
    agent.update(0, "native-1", build);
    replies(&agent, &mut session, "The build runs.").await;
    log(&profile, &[(PLANNER_RESPONSE, 3, &REPLY)]);
    pass(&mut session, 31 * 60).await;
    completes(&mut session).await;

    let question = turn(&mut session, "is it done?", "antigravity-default");
    session.start(question).await;
    replies(&agent, &mut session, "It still runs.").await;
    log(
        &profile,
        &[
            (USER_INPUT, 3, b"is it done?"),
            (PLANNER_RESPONSE, 3, &REPLY),
        ],
    );
    pass(&mut session, 11).await;
    completes(&mut session).await;

    let last = turn(&mut session, "and now?", "antigravity-default");
    session.start(last).await;
    assert_eq!(
        agent.processes(),
        1,
        "agy was restarted while the build ran"
    );
}
