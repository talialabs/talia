//! A message into a running turn, and what a Stop or a steer waits for,
//! against a stand-in agent.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Reply, Session, open_input, settle, soon};
use talia_provider::{AdapterError, SteerTurn, TerminalStatus};
use tokio::task::JoinHandle;

use crate::session::flavor;

const SESSION: &str = "native-1";

fn agent() -> Agent {
    Agent::new(|method, _| match method {
        "initialize" => Reply::Result(json!({"protocolVersion": 1, "agentCapabilities": {}})),
        "session/new" => Reply::Result(json!({"sessionId": SESSION, "configOptions": []})),
        "session/prompt" | "_session/steer" => Reply::Later,
        _ => Reply::Result(json!({})),
    })
}

async fn running() -> (Session, Heard) {
    let mut session = Session::open(&agent(), flavor(), open_input("full-access", None))
        .await
        .expect("the session opens");
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    (session, prompt)
}

fn info(session: &Session, kiro: Value) {
    let update = json!({"sessionUpdate": "session_info_update", "_meta": {"kiro": kiro}});
    session.agent.update(0, SESSION, update);
}

fn said(session: &Session, text: &str) {
    let update = json!({"sessionUpdate": "agent_message_chunk",
        "content": {"type": "text", "text": text}});
    session.agent.update(0, SESSION, update);
}

fn steer(session: &mut Session) -> JoinHandle<Result<(), AdapterError>> {
    let like = session.next_turn("and this");
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().expect("a turn has begun"),
        message: session.message("and this", "steer-1"),
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    let runtime = Arc::clone(&session.runtime);
    tokio::spawn(async move { runtime.steer_turn(steer).await })
}

/// The message is queued with Kiro's own request once Kiro runs the prompt,
/// and the call ends when Kiro says it read it.
#[tokio::test]
async fn a_steer_waits_for_the_prompt_to_run_and_then_to_be_read() {
    let (mut session, prompt) = running().await;
    let steered = steer(&mut session);
    settle().await;
    assert_eq!(session.agent.count("_session/steer"), 0);
    // An echo of the message does not show that the prompt runs.
    info(
        &session,
        json!({"kind": "user_message_id_assigned", "userMessageId": "u1"}),
    );
    settle().await;
    assert_eq!(session.agent.count("_session/steer"), 0);
    info(&session, json!({"kind": "turn_start"}));

    let heard = session.agent.heard("_session/steer").await;
    assert_eq!(
        *heard.params(),
        json!({"sessionId": SESSION, "message": "and this"})
    );
    session
        .agent
        .reply(&heard, json!({"queued": true, "messageId": "m1"}));
    settle().await;
    assert!(!steered.is_finished());
    info(
        &session,
        json!({"kind": "steering_injected", "messageId": "m1"}),
    );
    soon("the steer", steered).await.unwrap().unwrap();

    session
        .agent
        .reply(&prompt, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    assert_eq!(session.agent.count("session/prompt"), 1);
    assert_eq!(session.agent.count("session/cancel"), 0);
}

#[tokio::test]
async fn a_steer_the_turn_ended_before_reading_fails() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let heard = session.agent.heard("_session/steer").await;
    session
        .agent
        .reply(&heard, json!({"queued": true, "messageId": "m1"}));
    settle().await;
    session
        .agent
        .reply(&prompt, json!({"stopReason": "end_turn"}));
    let failed = soon("the steer", steered).await.unwrap();
    assert!(
        matches!(failed, Err(AdapterError::Steer { .. })),
        "{failed:?}"
    );
}

/// A message Kiro neither reads nor drops is taken as sent after two seconds.
#[tokio::test]
async fn a_steer_not_read_in_time_is_taken_as_sent() {
    let (mut session, _prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let heard = session.agent.heard("_session/steer").await;
    session
        .agent
        .reply(&heard, json!({"queued": true, "messageId": "m1"}));
    session.clock.advance(Duration::from_millis(1999)).await;
    assert!(!steered.is_finished());
    session.clock.advance(Duration::from_millis(1)).await;
    soon("the steer", steered).await.unwrap().unwrap();
}

#[tokio::test]
async fn a_steer_kiro_does_not_queue_fails() {
    let (mut session, _prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let heard = session.agent.heard("_session/steer").await;
    session.agent.reply(&heard, json!({"queued": false}));
    let failed = soon("the steer", steered).await.unwrap();
    assert!(
        matches!(failed, Err(AdapterError::Steer { .. })),
        "{failed:?}"
    );
}

/// Kiro's request takes words only: with files the turn is restarted.
#[tokio::test]
async fn a_message_with_a_file_is_not_steered() {
    let (mut session, _prompt) = running().await;
    let like = session.next_turn("look");
    let mut message = session.message("look", "steer-1");
    let file = json!({"type": "image", "id": "shot", "name": "a.png",
        "mimeType": "image/png", "sizeBytes": 1});
    message.attachments = vec![serde_json::from_value(file).expect("an attachment")];
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().expect("a turn has begun"),
        message,
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    let refused = session.runtime.steer_turn(steer).await;
    assert!(
        matches!(refused, Err(AdapterError::SteerUnsupported { .. })),
        "{refused:?}"
    );
}

/// Kiro can drop a cancel sent just after the prompt, so Stop holds it until
/// Kiro runs the prompt, or two seconds have passed since it was sent.
#[tokio::test]
async fn an_early_stop_is_held() {
    let (session, prompt) = running().await;
    let stop = session.stop();
    settle().await;
    assert_eq!(session.agent.count("session/cancel"), 0);
    session.clock.advance(Duration::from_millis(1999)).await;
    assert_eq!(session.agent.count("session/cancel"), 0);
    session.clock.advance(Duration::from_millis(1)).await;
    session.agent.heard("session/cancel").await;
    session
        .agent
        .reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
}

#[tokio::test]
async fn a_stop_of_a_running_prompt_is_not_held() {
    let (session, prompt) = running().await;
    info(&session, json!({"kind": "turn_start"}));
    settle().await;
    let stop = session.stop();
    session.agent.heard("session/cancel").await;
    session
        .agent
        .reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
}

/// The note Kiro's model writes about a steer is not part of the reply.
#[tokio::test]
async fn the_steering_note_is_left_out_of_the_reply() {
    let (mut session, prompt) = running().await;
    info(
        &session,
        json!({"kind": "steering_injected", "messageId": "m1"}),
    );
    said(&session, "Done. [STEER");
    said(&session, "ING steer-1: and this]");
    session
        .agent
        .reply(&prompt, json!({"stopReason": "end_turn"}));
    let events = session
        .until(|event| matches!(event, talia_provider::AdapterEvent::TurnTerminal { .. }))
        .await;
    let all = format!("{events:?}");
    assert!(all.contains("Done."), "{all}");
    assert!(!all.contains("STEER"), "{all}");
}
