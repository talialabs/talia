//! A turn that stays open while `agy` works, and the turns it asks for by
//! itself.

use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Session};
use talia_provider::{AdapterEvent, TerminalStatus};

use crate::session::{agy, flavor, opening, turn};

const SECOND: Duration = Duration::from_secs(1);

async fn open() -> (tempfile::TempDir, Agent, Session) {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let session = Session::open(&agent, flavor(folder.path()), opening(None))
        .await
        .unwrap();
    (folder, agent, session)
}

async fn begin(session: &mut Session) -> Heard {
    let first = turn(session, "go", "antigravity-default");
    session.start(first).await
}

fn say(agent: &Agent, update: Value) {
    agent.update(0, "native-1", update);
}

fn command(status: &str) -> Value {
    json!({
        "sessionUpdate": if status == "in_progress" { "tool_call" } else { "tool_call_update" },
        "toolCallId": "cmd-1", "title": "sleep 100", "kind": "execute", "status": status,
    })
}

fn reply_over() -> Value {
    json!({"sessionUpdate": "usage_update", "used": 1, "size": 10})
}

fn words(text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})
}

/// The turn has not ended with what is there.
async fn is_open(session: &mut Session, when: &str) {
    let events = session.rest().await;
    let ended = events
        .iter()
        .any(|event| matches!(event, AdapterEvent::TurnTerminal { .. }));
    assert!(!ended, "{when}");
}

/// A reply ends, and what follows from it has happened: the records are read on
/// another thread, so the test waits for what is said after that.
async fn reply_ends(agent: &Agent, session: &mut Session) {
    session.rest().await;
    say(agent, reply_over());
    session
        .until(|event| matches!(event, AdapterEvent::ThreadUpdated { .. }))
        .await;
}

/// Answers the prompt of a turn that stays open: its text is closed then.
async fn answer_and_hold(agent: &Agent, session: &mut Session, prompt: &Heard) {
    say(agent, words("Running it."));
    reply_ends(agent, session).await;
    agent.reply(prompt, json!({"stopReason": "end_turn"}));
    session
        .until(|event| matches!(event, AdapterEvent::MessageUpdated(message) if !message.streaming))
        .await;
}

async fn pass(session: &mut Session, seconds: u64) {
    talia_acp::testing::settle().await;
    session
        .clock
        .advance(SECOND * u32::try_from(seconds).unwrap())
        .await;
}

fn completed(status: &TerminalStatus) -> bool {
    matches!(status, TerminalStatus::Completed { .. })
}

/// Starts the turn `agy` asked for.
async fn woken(session: &mut Session) {
    let input = turn(session, "Background task completed.", "antigravity-default");
    session.start_woken(input).await;
}

/// A command runs when the prompt is answered.
async fn held_by_a_command(agent: &Agent, session: &mut Session) {
    let prompt = begin(session).await;
    say(agent, command("in_progress"));
    answer_and_hold(agent, session, &prompt).await;
    is_open(session, "with the command running").await;
}

#[tokio::test]
async fn a_command_holds_the_turn_until_it_and_the_reply_are_over() {
    let (_folder, agent, mut session) = open().await;
    held_by_a_command(&agent, &mut session).await;
    pass(&mut session, 600).await;
    is_open(&mut session, "ten minutes on").await;
    assert!(!session.runtime.has_background_work(None).await);
    say(&agent, command("completed"));
    say(&agent, words("It is done."));
    reply_ends(&agent, &mut session).await;
    pass(&mut session, 2).await;
    is_open(&mut session, "before the debounce is over").await;
    pass(&mut session, 1).await;
    let status = session.terminal().await;
    assert!(completed(&status), "{status:?}");
}

#[tokio::test]
async fn a_reply_that_is_not_over_is_waited_for_two_minutes() {
    let (_folder, agent, mut session) = open().await;
    held_by_a_command(&agent, &mut session).await;
    say(&agent, command("completed"));
    say(&agent, words("Let me see."));
    pass(&mut session, 119).await;
    is_open(&mut session, "a second before the limit").await;
    pass(&mut session, 1).await;
    let status = session.terminal().await;
    assert!(completed(&status), "{status:?}");
}

#[tokio::test]
async fn a_command_that_says_nothing_is_given_up_and_runs_on() {
    let (_folder, agent, mut session) = open().await;
    held_by_a_command(&agent, &mut session).await;
    pass(&mut session, 30 * 60 - 1).await;
    is_open(&mut session, "a second before the hold is over").await;
    pass(&mut session, 1).await;
    let events = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    // It is not said to have ended.
    let ended = events.iter().any(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(item).unwrap();
            item["type"] == "command_execution" && item["status"] == "completed"
        }
        _ => false,
    });
    assert!(!ended, "{events:?}");
}

#[tokio::test]
async fn stop_ends_a_held_turn() {
    let (_folder, agent, mut session) = open().await;
    held_by_a_command(&agent, &mut session).await;
    let stop = session.stop();
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Interrupted { .. }),
        "{status:?}"
    );
    stop.await.unwrap().unwrap();
    assert_eq!(agent.count("session/cancel"), 0, "{:?}", agent.methods());
}

#[tokio::test]
async fn a_held_turn_fails_when_agy_dies() {
    let (_folder, agent, mut session) = open().await;
    held_by_a_command(&agent, &mut session).await;
    agent.die(0);
    // What an agent leaves open is read for a while.
    pass(&mut session, 2).await;
    let status = session.terminal().await;
    assert!(matches!(status, TerminalStatus::Failed(_)), "{status:?}");
}

#[tokio::test]
async fn what_agy_says_by_itself_gets_a_turn() {
    let (_folder, agent, mut session) = open().await;
    let prompt = begin(&mut session).await;
    say(&agent, reply_over());
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    // Nothing that only reports on work asks for a turn.
    say(&agent, command("in_progress"));
    assert!(!session.was_woken().await);
    say(&agent, words("The build passed."));
    say(&agent, reply_over());
    say(&agent, words(" All of it."));
    let asked = session.wake().await;
    assert_eq!(asked.thread_id.as_str(), "thread-1");
    assert!(!session.was_woken().await, "one turn is asked for");
    assert!(session.runtime.has_background_work(None).await);
    say(&agent, command("completed"));
    session.rest().await;
    woken(&mut session).await;
    is_open(&mut session, "with the reply not over").await;
    reply_ends(&agent, &mut session).await;
    pass(&mut session, 3).await;
    let events = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    let text = events.iter().rev().find_map(|event| match event {
        AdapterEvent::MessageUpdated(message) => Some(message.text.clone()),
        _ => None,
    });
    let text = text.unwrap();
    assert!(text.contains("All of it."), "{text}");
    assert_eq!(agent.count("session/prompt"), 1);
}

#[tokio::test]
async fn a_turn_nobody_will_take_drops_what_it_held() {
    let (_folder, agent, mut session) = open().await;
    let prompt = begin(&mut session).await;
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    say(&agent, words("The build passed."));
    let asked = session.wake().await;
    (asked.retire)();
    assert!(!session.runtime.has_background_work(None).await);
    // The turn finds nothing and ends at once.
    woken(&mut session).await;
    let status = session.terminal().await;
    assert!(completed(&status), "{status:?}");
}
