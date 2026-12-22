//! A turn that stays open while `agy` works, and the turns it asks for by
//! itself.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Session};
use talia_provider::{AdapterEvent, TerminalStatus};

use crate::at_work::lay;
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
    let rows = command_rows(&events);
    assert!(!rows.iter().any(|row| row.1 == "completed"), "{rows:?}");
}

/// The rows of commands that were written: run and status.
fn command_rows(events: &[AdapterEvent]) -> Vec<(String, String)> {
    let rows = events.iter().filter_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(item).unwrap();
            let text = |key: &str| item[key].as_str().unwrap().to_owned();
            (item["type"] == "command_execution").then(|| (text("runId"), text("status")))
        }
        _ => None,
    });
    rows.collect()
}

fn row(run: &str, status: &str) -> Vec<(String, String)> {
    vec![(run.to_owned(), status.to_owned())]
}

/// A command ran for half an hour with nothing to say: its turn ended.
async fn given_up(agent: &Agent, session: &mut Session) {
    held_by_a_command(agent, session).await;
    pass(session, 30 * 60).await;
    session.terminal().await;
    session.rest().await;
}

fn printed(line: &str) -> Value {
    json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "cmd-1", "status": "in_progress",
        "content": [{"type": "content", "content": {"type": "text", "text": line}}],
    })
}

#[tokio::test]
async fn a_command_that_was_given_up_keeps_its_old_row() {
    let (_folder, agent, mut session) = open().await;
    given_up(&agent, &mut session).await;
    // A server that logs again keeps nothing busy and asks for nothing.
    say(&agent, printed("GET /"));
    let rows = command_rows(&session.rest().await);
    assert_eq!(rows, row("run-1", "running"));
    assert!(!session.was_woken().await);
    assert!(!session.runtime.has_background_work(None).await);
    say(&agent, command("completed"));
    session.wake().await;
    let rows = command_rows(&session.rest().await);
    assert_eq!(rows, row("run-1", "completed"));
}

#[tokio::test]
async fn a_later_turn_is_not_reopened_by_a_command_that_was_given_up() {
    let (_folder, agent, mut session) = open().await;
    given_up(&agent, &mut session).await;
    let next = turn(&mut session, "and now", "antigravity-default");
    let prompt = session.start(next).await;
    say(&agent, words("Sure."));
    say(&agent, reply_over());
    say(&agent, printed("GET /"));
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    // Nothing is waited for: the turn ends with the usual quiet time.
    pass(&mut session, 3).await;
    let status = session.terminal().await;
    assert!(completed(&status), "{status:?}");
}

#[tokio::test]
async fn stop_ends_the_row_of_a_command_given_up_in_an_earlier_turn() {
    let (_folder, agent, mut session) = open().await;
    given_up(&agent, &mut session).await;
    let next = turn(&mut session, "and now", "antigravity-default");
    let prompt = session.start(next).await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    let events = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    stop.await.unwrap().unwrap();
    assert_eq!(command_rows(&events), row("run-1", "interrupted"));
}

#[tokio::test]
async fn a_command_that_was_given_up_fails_with_its_process() {
    let (_folder, agent, mut session) = open().await;
    given_up(&agent, &mut session).await;
    agent.die(0);
    pass(&mut session, 2).await;
    let rows = command_rows(&session.rest().await);
    assert_eq!(rows, row("run-1", "failed"));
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
    // The command runs on in the agent until it is told.
    assert_eq!(agent.count("session/cancel"), 1, "{:?}", agent.methods());
}

#[tokio::test]
async fn a_new_message_ends_a_held_turn_and_leaves_its_command_alone() {
    let (_folder, agent, mut session) = open().await;
    held_by_a_command(&agent, &mut session).await;
    let message = session.replace();
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Interrupted { .. }),
        "{status:?}"
    );
    message.await.unwrap().unwrap();
    assert_eq!(agent.count("session/cancel"), 0, "{:?}", agent.methods());
}

#[tokio::test]
async fn a_stopped_run_asks_for_no_turn_again() {
    let (_folder, agent, mut session) = open().await;
    let prompt = begin(&mut session).await;
    say(&agent, command("in_progress"));
    // Stop while the prompt runs: what `agy` says before its answer, and
    // after it, is of the stopped run.
    let stop = session.stop();
    agent.heard("session/cancel").await;
    say(&agent, command("completed"));
    say(&agent, words("Stopped."));
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    session.terminal().await;
    stop.await.unwrap().unwrap();
    say(&agent, words("One last word."));
    say(&agent, command("failed"));
    assert!(!session.was_woken().await);
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_request_that_is_on_its_way_falls_with_a_stop() {
    let (_folder, agent, mut session) = open().await;
    let prompt = begin(&mut session).await;
    say(&agent, reply_over());
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    say(&agent, words("The build passed."));
    let asked = session.wake().await;
    assert!((asked.current)());
    // Stop with no turn: the process with the work is ended.
    let stop = session.stop();
    stop.await.unwrap().unwrap();
    assert!(!(asked.current)());
    assert!(!session.runtime.has_background_work(None).await);
    assert!(agent.is_killed(0));
}

#[tokio::test]
async fn stop_with_nothing_at_work_after_a_turn_leaves_agy_alone() {
    let (_folder, agent, mut session) = open().await;
    let prompt = begin(&mut session).await;
    say(&agent, reply_over());
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    session.stop().await.unwrap().unwrap();
    assert!(!agent.is_killed(0));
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
async fn a_request_that_fails_keeps_what_agy_said_for_the_next() {
    let (_folder, agent, mut session) = open().await;
    let prompt = begin(&mut session).await;
    say(&agent, reply_over());
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    say(&agent, words("The build passed."));
    let asked = session.wake().await;
    assert!(session.runtime.has_background_work(None).await);
    // One thread has no work of its own to show.
    let thread = session.thread.clone();
    assert!(!session.runtime.has_background_work(Some(&thread)).await);
    // No run could be made of it.
    (asked.retire)();
    say(&agent, words(" All of it."));
    session.wake().await;
    session.rest().await;
    woken(&mut session).await;
    reply_ends(&agent, &mut session).await;
    pass(&mut session, 3).await;
    let events = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    let text = events.iter().rev().find_map(|event| match event {
        AdapterEvent::MessageUpdated(message) => Some(message.text.clone()),
        _ => None,
    });
    assert_eq!(text.unwrap(), "The build passed. All of it.");
}

/// A session whose `agy` has these files about its subagents from the start.
async fn open_with(files: Value) -> (tempfile::TempDir, PathBuf, Agent, Session) {
    let folder = tempfile::tempdir().unwrap();
    let flavor = flavor(folder.path());
    let profile = flavor.instance.profile.clone();
    write(&profile, files);
    let agent = Agent::new(agy());
    let session = Session::open(&agent, flavor, opening(None)).await.unwrap();
    (folder, profile, agent, session)
}

fn write(profile: &Path, files: Value) {
    lay(profile, &json!({ "files": files }));
}

const SUBAGENT: &str = "native-1/.system_generated/subagents/child-1.json";
const LAUNCH: &str = "child-1/.system_generated/messages/launch.json";
const REPORT: &str = "native-1/.system_generated/messages/report.json";
const MEMBERS: &str = "native-1/.system_generated/swarm/members.json";

/// The records of one child that `tool` launched.
fn child(tool: &str, arguments: Value) -> Value {
    let record = json!({
        "conversationId": "child-1",
        "subagentDescriptor": {"typeName": "self", "role": "Watcher"},
        "state": "SUBAGENT_STATE_ALIVE",
    });
    let call = json!({"id": "call-9", "name": tool, "argumentsJson": arguments.to_string()});
    let launch = json!({
        "id": "launch", "sender": "native-1", "timestamp": "2026-01-01T00:00:00Z",
        "content": "Watch.",
        "sourceMetadata": {"tool": {"conversationId": "native-1", "toolCall": call}},
    });
    json!({ SUBAGENT: record.to_string(), LAUNCH: launch.to_string() })
}

/// The roster of a swarm whose one worker is that child.
fn members(wake_mode: &str, phase: &str) -> Value {
    let worker = json!({"conversation_id": "child-1", "phase": phase, "wake_mode": wake_mode});
    json!({ MEMBERS: json!({"members": {"monitor": worker}}).to_string() })
}

/// What is said of the subagent: its state, whether it sleeps, and whether that
/// belongs to no turn.
fn subagent_states(events: &[AdapterEvent]) -> Vec<(String, bool, bool)> {
    let said = events.iter().filter_map(|event| match event {
        AdapterEvent::SubagentUpdated {
            subagent,
            session_scoped,
        } => {
            let subagent = serde_json::to_value(subagent).unwrap();
            let status = subagent["status"].as_str().unwrap().to_owned();
            Some((status, subagent["parked"] == true, *session_scoped))
        }
        _ => None,
    });
    said.collect()
}

async fn until_subagent(session: &mut Session) -> Vec<(String, bool, bool)> {
    let events = session
        .until(|event| matches!(event, AdapterEvent::SubagentUpdated { .. }))
        .await;
    subagent_states(&events)
}

fn state(status: &str, parked: bool, session_scoped: bool) -> Vec<(String, bool, bool)> {
    vec![(status.to_owned(), parked, session_scoped)]
}

#[tokio::test]
async fn a_child_the_records_show_holds_the_turn_until_it_reports() {
    let files = child(
        "invoke_subagent",
        json!({"Role": "Watcher", "Prompt": "Watch."}),
    );
    let (_folder, profile, agent, mut session) = open_with(files).await;
    let prompt = begin(&mut session).await;
    say(&agent, words("Running it."));
    say(&agent, reply_over());
    assert_eq!(
        until_subagent(&mut session).await,
        state("running", false, false)
    );
    // The text was closed when the subagent was shown.
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    is_open(&mut session, "with the child at work").await;
    let report = json!({
        "id": "report", "sender": "child-1", "timestamp": "2026-01-01T00:01:00Z",
        "content": "Watched.",
    });
    write(&profile, json!({ REPORT: report.to_string() }));
    // The records are looked at by and by.
    pass(&mut session, 1).await;
    assert_eq!(
        until_subagent(&mut session).await,
        state("idle", false, false)
    );
    pass(&mut session, 3).await;
    let status = session.terminal().await;
    assert!(completed(&status), "{status:?}");
}

/// A turn that is over, with a swarm worker asleep.
async fn with_a_sleeping_worker() -> (tempfile::TempDir, PathBuf, Agent, Session) {
    let mut files = child(
        "swarm",
        json!({"action": "add", "name": "monitor", "brief": "Watch."}),
    );
    let roster = members("mentions", "RUNNING");
    files[MEMBERS] = roster[MEMBERS].clone();
    let (folder, profile, agent, mut session) = open_with(files).await;
    let prompt = begin(&mut session).await;
    say(&agent, reply_over());
    assert_eq!(
        until_subagent(&mut session).await,
        state("idle", true, false)
    );
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    assert!(completed(&status), "{status:?}");
    (folder, profile, agent, session)
}

#[tokio::test]
async fn a_sleeping_worker_that_wakes_gets_a_turn() {
    let (_folder, profile, agent, mut session) = with_a_sleeping_worker().await;
    pass(&mut session, 3).await;
    assert!(!session.was_woken().await, "it still sleeps");
    write(&profile, members("working", "RUNNING"));
    pass(&mut session, 3).await;
    session.wake().await;
    woken(&mut session).await;
    assert_eq!(
        until_subagent(&mut session).await,
        state("running", false, false)
    );
    is_open(&mut session, "with the worker at work").await;
    write(&profile, members("working", "KILLED"));
    pass(&mut session, 1).await;
    assert_eq!(
        until_subagent(&mut session).await,
        state("idle", false, false)
    );
    pass(&mut session, 3).await;
    let status = session.terminal().await;
    assert!(completed(&status), "{status:?}");
    assert_eq!(agent.count("session/prompt"), 1);
}

#[tokio::test]
async fn a_sleeping_worker_that_is_killed_is_no_longer_watched() {
    let (_folder, profile, _agent, mut session) = with_a_sleeping_worker().await;
    write(&profile, members("mentions", "KILLED"));
    pass(&mut session, 3).await;
    assert_eq!(
        until_subagent(&mut session).await,
        state("idle", false, true)
    );
    assert!(!session.was_woken().await);
}

#[tokio::test]
async fn a_question_with_no_turn_waits_for_one() {
    let (_folder, agent, mut session) = open().await;
    let prompt = begin(&mut session).await;
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    let asking = agent.clone();
    let answer = tokio::spawn(async move {
        let params = json!({
            "sessionId": "native-1",
            "toolCall": {"toolCallId": "cmd-2", "title": "Run run_command?", "kind": "execute"},
            "options": [{"optionId": "yes", "kind": "allow_once", "name": "Allow"}],
        });
        asking.ask(0, "session/request_permission", params).await
    });
    session.wake().await;
    assert!(!answer.is_finished(), "it is not answered without a turn");
    woken(&mut session).await;
    let answer = talia_acp::testing::soon("the answer", answer)
        .await
        .unwrap();
    assert_eq!(answer["result"]["outcome"]["optionId"], "yes", "{answer}");
}
