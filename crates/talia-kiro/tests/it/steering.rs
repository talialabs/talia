//! A message into a running turn, and what a Stop or a steer waits for,
//! against a stand-in agent.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Reply, Session, open_input, settle, soon};
use talia_provider::{AdapterError, AdapterEvent, ForkThread, SteerTurn, TerminalStatus};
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

/// `/compact` is Kiro's own request and no prompt, where its greeting lists
/// that request.
#[tokio::test]
async fn compaction_is_asked_for_with_kiros_request() {
    let agent = Agent::new(|method, _| match method {
        "initialize" => Reply::Result(json!({"protocolVersion": 1, "agentCapabilities":
            {"_meta": {"kiro": {"extensionMethods": ["_kiro/session/compact"]}}}})),
        "session/new" => Reply::Result(json!({"sessionId": SESSION, "configOptions": []})),
        "_kiro/session/compact" => Reply::Later,
        _ => Reply::Result(json!({})),
    });
    let mut session = Session::open(&agent, flavor(), open_input("full-access", None))
        .await
        .expect("the session opens");
    let turn = session.next_turn("/compact");
    let compacting = Arc::clone(&session.runtime);
    soon("the turn to start", compacting.compact_thread(turn))
        .await
        .expect("the turn starts");
    let heard = session.agent.heard("_kiro/session/compact").await;
    assert_eq!(*heard.params(), json!({"sessionId": SESSION}));
    session.agent.reply(&heard, json!({"success": true}));
    let events = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    let all = format!("{events:?}");
    assert!(all.contains("Context compacted"), "{all}");
    assert_eq!(session.agent.count("session/prompt"), 0);
}

#[tokio::test]
async fn compaction_is_refused_where_kiro_does_not_list_it() {
    let (mut session, prompt) = running().await;
    session
        .agent
        .reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    let turn = session.next_turn("/compact");
    let refused = session.runtime.compact_thread(turn).await;
    assert!(
        matches!(refused, Err(AdapterError::CompactionUnsupported { .. })),
        "{refused:?}"
    );
    assert_eq!(session.agent.count("session/prompt"), 1);
}

/// A fork at an earlier turn carries the id Kiro gave that turn's prompt; one
/// at the newest turn is a fork of the session as it is.
#[tokio::test]
async fn a_fork_at_a_turn_names_the_prompt_kiro_gave_it() {
    let agent = Agent::new(|method, _| match method {
        "initialize" => Reply::Result(json!({"protocolVersion": 1, "agentCapabilities":
            {"sessionCapabilities": {"fork": {"_meta": {"kiro": {"messageId": true}}}}}})),
        "session/new" => Reply::Result(json!({"sessionId": SESSION, "configOptions": []})),
        "session/fork" => Reply::Result(json!({"sessionId": "native-2", "configOptions": []})),
        "session/prompt" => Reply::Later,
        _ => Reply::Result(json!({})),
    });
    let mut session = Session::open(&agent, flavor(), open_input("full-access", None))
        .await
        .expect("the session opens");
    let mut turns = Vec::new();
    for id in ["user-1", "user-2"] {
        let turn = session.next_turn("go");
        let prompt = session.start(turn).await;
        info(
            &session,
            json!({"kind": "user_message_id_assigned", "userMessageId": id}),
        );
        session
            .agent
            .reply(&prompt, json!({"stopReason": "end_turn"}));
        let events = session
            .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
            .await;
        let ran = events.iter().rev().find_map(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => Some(turn.clone()),
            _ => None,
        });
        turns.push(*ran.expect("the turn is told"));
    }
    for (turn, meta) in [
        (0, json!({"kiro": {"messageId": "user-1"}})),
        (1, Value::Null),
    ] {
        let fork = ForkThread {
            source: session.thread.clone(),
            source_turns: turns.clone(),
            turn: Some(turns[turn].id.clone()),
            message: None,
            target_thread: serde_json::from_value(json!("thread-2")).expect("an id"),
            owner_node: None,
            model_selection: None,
            runtime_policy: None,
        };
        soon("the fork", session.runtime.fork_thread(fork))
            .await
            .expect("Kiro forks");
        let heard = session.agent.heard("session/fork").await;
        assert_eq!(heard.params()["_meta"], meta, "from turn {turn}");
    }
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

/// Stop must not wait for a steer: one that Kiro has not answered would keep
/// the turn running for ever. Upstream's `steerTurn` takes no permit that
/// `interruptTurn` waits for, and both outboxes let a Stop pass a steer.
#[tokio::test]
async fn a_stop_does_not_wait_for_a_steer_kiro_never_answers() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let _steered = steer(&mut session);
    let _unanswered = session.agent.heard("_session/steer").await;
    let stop = session.stop();
    // Far past every bound that a steer or a Stop has.
    for _ in 0..60 {
        session.clock.advance(Duration::from_secs(10)).await;
        settle().await;
    }
    assert_eq!(
        session.agent.count("session/cancel"),
        1,
        "ten minutes after Stop the agent was not told to stop"
    );
    session
        .agent
        .reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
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
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    let all = format!("{events:?}");
    assert!(all.contains("Done."), "{all}");
    assert!(!all.contains("STEER"), "{all}");
}
