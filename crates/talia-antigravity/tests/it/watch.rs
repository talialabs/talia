//! A prompt `agy` does not answer, or answers without saying that it failed
//! (the watch cases of upstream's `AntigravityAdapter.test.ts`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};
use talia_acp::testing::{Agent, Reply, Session, settle};
use talia_provider::{AdapterEvent, TerminalStatus};

use crate::session::{agy, flavor, opening, turn};

const USER_INPUT: i64 = 14;
const PLANNER_RESPONSE: i64 = 15;
const ERROR_MESSAGE: i64 = 17;

/// An agent of a version that takes a second prompt into a turn.
pub(crate) fn agent() -> Agent {
    let agy = agy();
    Agent::new(move |method, params| match agy(method, params) {
        Reply::Result(mut result) if method == "initialize" => {
            result["agentInfo"] = json!({"name": "antigravity", "version": "1.6.1"});
            Reply::Result(result)
        }
        other => other,
    })
}

/// A session with a turn whose prompt is out, and its profile.
pub(crate) async fn prompted(
    folder: &Path,
    agent: &Agent,
) -> (Session, talia_acp::testing::Heard, PathBuf) {
    let flavor = flavor(folder);
    let profile = flavor.instance.profile.clone();
    // `agy` has its folder of logs before it is sent a prompt.
    std::fs::create_dir_all(profile.join("antigravity-acp/conversations")).unwrap();
    let mut session = Session::open(agent, flavor, opening(None)).await.unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    (session, prompt, profile)
}

/// Adds steps to the log of the session: type, status and payload.
pub(crate) fn log(profile: &Path, steps: &[(i64, i64, &[u8])]) {
    let file = profile.join("antigravity-acp/conversations/native-1.db");
    let database = Connection::open(file).unwrap();
    let table = "CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER, \
                 status INTEGER, step_format INTEGER, step_payload BLOB)";
    database.execute(table, []).unwrap();
    for (kind, status, payload) in steps {
        let insert = "INSERT INTO steps (step_type, status, step_format, step_payload) \
                      VALUES (?1, ?2, 0, ?3)";
        let row = rusqlite::params![kind, status, payload];
        database.execute(insert, row).unwrap();
    }
}

fn chunk(agent: &Agent, process: usize, text: &str) {
    let content = json!({"type": "text", "text": text});
    let update = json!({"sessionUpdate": "agent_message_chunk", "content": content});
    agent.update(process, "native-1", update);
}

fn failure(status: &TerminalStatus) -> (&str, &str) {
    let TerminalStatus::Failed(failed) = status else {
        panic!("{status:?}");
    };
    let class = match serde_json::to_value(failed.failure.class) {
        Ok(Value::String(class)) => class,
        _ => unreachable!(),
    };
    (class.leak(), failed.failure.message.as_str())
}

fn ended(events: &[AdapterEvent]) -> bool {
    let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    events.iter().any(over)
}

#[tokio::test]
async fn a_prompt_that_says_nothing_for_fifteen_minutes_is_given_up() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let (mut session, prompt, _) = prompted(folder.path(), &agent).await;
    // Something is heard after ten minutes, which counts from there.
    session.clock.advance(Duration::from_secs(600)).await;
    chunk(&agent, prompt.process, "Still here.");
    settle().await;
    session.clock.advance(Duration::from_secs(14 * 60)).await;
    assert!(!ended(&session.rest().await));
    session.clock.advance(Duration::from_secs(120)).await;
    let status = session.terminal().await;
    let (class, message) = failure(&status);
    assert_eq!(class, "provider_error");
    assert_eq!(
        message,
        "Antigravity sent nothing for 15 minutes, so T3 Code stopped the turn and restarted the agent. Send a message to continue."
    );
    agent.killed(prompt.process).await;
}

#[tokio::test]
async fn a_reply_that_the_log_has_completes_its_unanswered_prompt() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let (mut session, prompt, profile) = prompted(folder.path(), &agent).await;
    chunk(&agent, prompt.process, "All done.");
    // A planner's response with words and no call.
    let payload = [0xa2, 0x01, 0x03, 0x0a, 0x01, 0x41];
    log(
        &profile,
        &[(USER_INPUT, 3, b"go"), (PLANNER_RESPONSE, 3, &payload)],
    );
    let usage = json!({"sessionUpdate": "usage_update", "used": 1, "size": 100});
    agent.update(prompt.process, "native-1", usage);
    settle().await;
    session.clock.advance(Duration::from_secs(9)).await;
    assert!(!ended(&session.rest().await));
    session.clock.advance(Duration::from_secs(2)).await;
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    agent.killed(prompt.process).await;
}

#[tokio::test]
async fn a_dropped_connection_sends_the_turn_on_once() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let (mut session, prompt, profile) = prompted(folder.path(), &agent).await;
    let dropped: &[u8] = b"There was a network issue connecting to the server, please try again.";
    log(
        &profile,
        &[
            (USER_INPUT, 3, b"go"),
            (PLANNER_RESPONSE, 3, b"reply"),
            (ERROR_MESSAGE, 3, dropped),
        ],
    );
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let again = agent.heard("session/prompt").await;
    assert!(
        again.params()["prompt"].to_string().contains("continue"),
        "{}",
        again.params()
    );
    let shown = |event: &AdapterEvent| format!("{event:?}").contains("Provider retry");
    session.until(shown).await;
    log(
        &profile,
        &[(PLANNER_RESPONSE, 3, b"reply"), (ERROR_MESSAGE, 3, dropped)],
    );
    agent.reply(&again, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    let (class, message) = failure(&status);
    assert_eq!(class, "transport_error");
    assert_eq!(
        message,
        "There was a network issue connecting to Antigravity. Retry this turn."
    );
    assert_eq!(agent.count("session/prompt"), 2);
}

/// The "continue" the adapter sends by itself is no message of the person: the
/// thread shows nothing as waiting to be read, whether it works or not.
#[tokio::test]
async fn what_the_adapter_sends_by_itself_is_no_message_of_the_person() {
    let dropped: &[u8] = b"There was a network issue connecting to the server, please try again.";
    for works in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let agent = agent();
        let (mut session, prompt, profile) = prompted(folder.path(), &agent).await;
        // Words that are not closed by a `usage_update` when the call drops.
        chunk(&agent, prompt.process, "Reading it.");
        log(
            &profile,
            &[(USER_INPUT, 3, b"go"), (PLANNER_RESPONSE, 3, b"reply")],
        );
        log(&profile, &[(ERROR_MESSAGE, 3, dropped)]);
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
        let again = agent.heard("session/prompt").await;
        chunk(&agent, again.process, " Done.");
        log(&profile, &[(PLANNER_RESPONSE, 3, b"reply")]);
        if !works {
            log(&profile, &[(ERROR_MESSAGE, 3, dropped)]);
        }
        agent.reply(&again, json!({"stopReason": "end_turn"}));
        let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
        let events = session.until(over).await;
        let steered = |event: &AdapterEvent| matches!(event, AdapterEvent::SteerUpdated { .. });
        assert!(!events.iter().any(steered), "{events:?}");
        let Some(AdapterEvent::TurnTerminal { status, .. }) = events.last() else {
            panic!("{events:?}");
        };
        let failed = matches!(status, TerminalStatus::Failed(_));
        assert_eq!(failed, !works, "{status:?}");
    }
}

#[tokio::test]
async fn an_error_that_only_the_log_has_fails_the_turn() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let (mut session, prompt, profile) = prompted(folder.path(), &agent).await;
    log(
        &profile,
        &[
            (USER_INPUT, 3, b"go"),
            (
                ERROR_MESSAGE,
                3,
                b"Error 400, Message: Request contains an invalid argument., Status: INVALID_ARGUMENT, Details: []",
            ),
        ],
    );
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    let (class, message) = failure(&status);
    assert_eq!(class, "provider_error");
    assert_eq!(message, "Request contains an invalid argument.");
    // The next turn starts the agent anew.
    let next = turn(&mut session, "again", "antigravity-default");
    let prompt = session.start(next).await;
    assert_eq!(prompt.process, 1);
}

#[tokio::test]
async fn the_finished_turn_names_the_model_that_the_transcript_reports() {
    let folder = tempfile::tempdir().unwrap();
    let agent = agent();
    let (mut session, prompt, profile) = prompted(folder.path(), &agent).await;
    let logs = profile.join("antigravity-acp/brain/native-1/.system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let lines = concat!(
        r#"{"step_index":0,"type":"USER_INPUT"}"#,
        "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","model":" gemini-9 "}"#,
        "\n",
    );
    std::fs::write(logs.join("transcript.jsonl"), lines).unwrap();
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let events = session.until(over).await;
    let named = events.iter().any(|event| {
        matches!(event, AdapterEvent::TurnUpdated { turn, .. }
            if serde_json::to_value(turn).unwrap()["model"] == "gemini-9")
    });
    assert!(named, "{events:?}");
}
