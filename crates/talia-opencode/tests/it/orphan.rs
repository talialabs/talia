//! A turn nobody ended, as one whose run was stopped while it began, does not
//! refuse the thread's next message.

use serde_json::json;
use talia_provider::{AdapterEvent, TerminalStatus};

use super::fake::Opened;
use super::second::Second;

#[tokio::test]
async fn the_next_turn_stops_it_on_opencode_1() {
    let mut opened = Opened::new(false).await;
    opened.start("one").await;
    for round in 0..3 {
        opened.start(&format!("again {round}")).await;
        let status = opened
            .event(|event| match event {
                AdapterEvent::TurnTerminal { status, .. } => Some(status),
                _ => None,
            })
            .await;
        assert!(matches!(status, TerminalStatus::Interrupted { .. }));
    }
    let abort = format!("POST /session/{}/abort", opened.native());
    assert_eq!(opened.fake.world().requests(&abort).len(), 3);
    assert_eq!(opened.prompted().len(), 4);
}

/// The stopped execution says that it ended only later: that is not the end of
/// the turn that stopped it.
#[tokio::test]
async fn the_next_turn_stops_it_on_opencode_2() {
    let mut second = Second::open().await;
    second.start("one").await;
    second.execution("session.execution.started");
    second.said("first").await;

    second.start("two").await;
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Interrupted { .. }
    ));
    second.execution("session.execution.interrupted");
    second.execution("session.execution.started");
    second.said("second").await;
    second.execution("session.execution.succeeded");
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Completed { .. }
    ));
    assert_eq!(second.requests("/interrupt"), 1);
    assert_eq!(second.requests("/prompt"), 2);
}

/// The abort of the stopped execution can say so only after the next prompt
/// went: that is not the end of its turn.
#[tokio::test]
async fn a_late_abort_does_not_end_the_turn_that_stopped_it() {
    let mut opened = Opened::new(false).await;
    opened.start("one").await;
    opened.start("two").await;
    let native = opened.native();
    let ended = |event| match event {
        AdapterEvent::TurnTerminal { status, .. } => Some(status),
        _ => None,
    };
    assert!(matches!(
        opened.event(ended).await,
        TerminalStatus::Interrupted { .. }
    ));
    let properties = json!({
        "sessionID": native,
        "error": {"name": "MessageAbortedError", "data": {"message": "aborted"}},
    });
    opened
        .fake
        .push(json!({"type": "session.error", "properties": properties}));
    // The server takes the prompt, is busy with it and is done.
    let prompt = format!("POST /session/{native}/prompt_async");
    let sent = opened.fake.world().requests(&prompt);
    let id = sent.last().unwrap()["messageID"].clone();
    let info = json!({"id": id, "role": "user", "sessionID": native, "time": {"created": 5}});
    opened.fake.push(json!({
        "type": "message.updated",
        "properties": {"sessionID": native, "info": info},
    }));
    for status in ["busy", "idle"] {
        opened.fake.push(json!({
            "type": "session.status",
            "properties": {"sessionID": native, "status": {"type": status}},
        }));
    }
    assert!(matches!(
        opened.event(ended).await,
        TerminalStatus::Completed { .. }
    ));
}

/// The fake is a server that the person runs: it gets none of talia's tools.
#[tokio::test]
async fn an_agent_on_a_server_of_the_persons_own_is_told_how_to_ask() {
    let mut opened = Opened::new(false).await;
    opened.start("one").await;
    let prompt = format!("POST /session/{}/prompt_async", opened.native());
    let sent = opened.fake.world().requests(&prompt);
    let told = sent[0]["system"].as_str().unwrap_or_default();
    assert!(told.contains(talia_agent_names::ASK_ANY), "{told}");
    assert!(!told.contains(talia_agent_names::WHOSE_TOOLS), "{told}");
}
