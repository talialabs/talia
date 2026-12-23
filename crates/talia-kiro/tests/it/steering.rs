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
    steer_saying(session, "and this", "steer-1")
}

fn steer_saying(
    session: &mut Session,
    text: &str,
    id: &str,
) -> JoinHandle<Result<(), AdapterError>> {
    let like = session.next_turn(text);
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().expect("a turn has begun"),
        message: session.message(text, id),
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
    let steered = steer(&mut session);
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
    session.clock.advance(Duration::from_secs(2)).await;
    failed(steered).await;
}

/// The call of a steer that did not end as sent.
async fn failed(steered: JoinHandle<Result<(), AdapterError>>) {
    let failed = soon("the steer", steered).await.expect("the call ends");
    assert!(
        matches!(failed, Err(AdapterError::Steer { .. })),
        "{failed:?}"
    );
}

/// Ends the turn and begins the next, which the steer of the first must
/// neither hold back nor take for its own.
async fn next_turn_begins(session: &mut Session, prompt: &Heard, stop_reason: &str) -> Heard {
    session
        .agent
        .reply(prompt, json!({"stopReason": stop_reason}));
    session.terminal().await;
    let turn = session.next_turn("next");
    session.start(turn).await
}

/// While its turn runs a steer waits for Kiro's answer however long that
/// takes; once the turn is over, two seconds more. Upstream waits for ever,
/// and the thread's next turn behind the steer with it.
#[tokio::test]
async fn a_steer_kiro_never_answers_is_given_up_after_its_turn() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let _unanswered = session.agent.heard("_session/steer").await;
    session.clock.advance(Duration::from_secs(60)).await;
    assert!(!steered.is_finished());
    let _next = next_turn_begins(&mut session, &prompt, "end_turn").await;
    session.clock.advance(Duration::from_millis(1999)).await;
    assert!(!steered.is_finished());
    session.clock.advance(Duration::from_millis(1)).await;
    failed(steered).await;
    assert_eq!(session.agent.count("_session/steer"), 1);
}

/// Unread, so the message is sent after the turn, although Kiro has a prompt
/// again: that one is the next turn's.
#[tokio::test]
async fn a_steer_answered_in_the_next_turn_is_not_taken_as_sent() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let heard = session.agent.heard("_session/steer").await;
    let _next = next_turn_begins(&mut session, &prompt, "end_turn").await;
    session
        .agent
        .reply(&heard, json!({"queued": true, "messageId": "m1"}));
    failed(steered).await;
}

/// But one Kiro says it read is sent, also when the turn is over.
#[tokio::test]
async fn a_steer_kiro_read_is_sent_although_the_next_turn_runs() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let heard = session.agent.heard("_session/steer").await;
    info(
        &session,
        json!({"kind": "steering_injected", "messageId": "m1"}),
    );
    let _next = next_turn_begins(&mut session, &prompt, "end_turn").await;
    session
        .agent
        .reply(&heard, json!({"queued": true, "messageId": "m1"}));
    soon("the steer", steered).await.unwrap().unwrap();
}

/// Also while Kiro is given the time to read it.
#[tokio::test]
async fn a_stop_does_not_wait_for_kiro_to_read_a_steer() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let heard = session.agent.heard("_session/steer").await;
    session
        .agent
        .reply(&heard, json!({"queued": true, "messageId": "m1"}));
    settle().await;
    let stop = session.stop();
    session.agent.heard("session/cancel").await;
    assert!(!steered.is_finished());
    session
        .agent
        .reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    failed(steered).await;
}

/// A message that takes the turn's place stops it the same way.
#[tokio::test]
async fn a_restart_of_the_turn_does_not_wait_for_a_steer() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let steered = steer(&mut session);
    let _unanswered = session.agent.heard("_session/steer").await;
    let replaced = session.replace();
    session.agent.heard("session/cancel").await;
    let _next = next_turn_begins(&mut session, &prompt, "cancelled").await;
    soon("the interrupt", replaced).await.unwrap().unwrap();
    session.clock.advance(Duration::from_secs(2)).await;
    failed(steered).await;
}

/// A steer that still waits for the prompt to run when Stop comes is not sent:
/// Kiro could keep it for the next prompt.
#[tokio::test]
async fn a_steer_a_stop_overtakes_before_the_prompt_runs_is_not_sent() {
    let (mut session, prompt) = running().await;
    let steered = steer(&mut session);
    settle().await;
    let stop = session.stop();
    settle().await;
    info(&session, json!({"kind": "turn_start"}));
    session.agent.heard("session/cancel").await;
    failed(steered).await;
    assert_eq!(session.agent.count("_session/steer"), 0);
    session
        .agent
        .reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
}

/// Nor one whose turn ends before the prompt showed that it runs.
#[tokio::test]
async fn a_steer_whose_turn_ends_before_the_prompt_runs_fails() {
    let (mut session, prompt) = running().await;
    let steered = steer(&mut session);
    settle().await;
    let _next = next_turn_begins(&mut session, &prompt, "end_turn").await;
    session.clock.advance(Duration::from_secs(2)).await;
    failed(steered).await;
}

/// Each of two steers at once is told apart by the id Kiro gave it.
#[tokio::test]
async fn two_steers_at_once_each_end_as_kiro_read_them() {
    let (mut session, prompt) = running().await;
    said(&session, "Working.");
    let first = steer_saying(&mut session, "one", "steer-1");
    let one = session.agent.heard("_session/steer").await;
    let second = steer_saying(&mut session, "two", "steer-2");
    let two = session.agent.heard("_session/steer").await;
    assert_eq!(two.params()["message"], "two");
    session
        .agent
        .reply(&one, json!({"queued": true, "messageId": "m1"}));
    session
        .agent
        .reply(&two, json!({"queued": true, "messageId": "m2"}));
    info(
        &session,
        json!({"kind": "steering_injected", "messageId": "m1"}),
    );
    soon("the first steer", first).await.unwrap().unwrap();
    assert!(!second.is_finished());
    session
        .agent
        .reply(&prompt, json!({"stopReason": "end_turn"}));
    failed(second).await;
}

#[tokio::test]
async fn a_session_closed_while_a_steer_is_out_fails_it() {
    for answered in [false, true] {
        let (mut session, _prompt) = running().await;
        said(&session, "Working.");
        let steered = steer(&mut session);
        let heard = session.agent.heard("_session/steer").await;
        if answered {
            session
                .agent
                .reply(&heard, json!({"queued": true, "messageId": "m1"}));
            settle().await;
        }
        soon("the close", session.runtime.close()).await;
        failed(steered).await;
    }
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
