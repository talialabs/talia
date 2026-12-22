//! What talia does where upstream hands history over: a plain error on the run,
//! never a turn that lacks part of the conversation.

use serde_json::{Value, json};
use talia_model::RunStatus;

use crate::world::{Scenario, World};

/// A recorded scenario to change; what upstream did with it is not compared.
fn scenario(change: impl FnOnce(&mut Scenario)) -> Scenario {
    let mut scenario = Scenario::read(include_str!("../upstream/recorded/second-turn.json"));
    change(&mut scenario);
    scenario
}

/// The message on the run after a start that ended it, and the calls made.
async fn refused(scenario: Scenario) -> (String, Vec<String>) {
    let world = World::new(scenario);
    let done = world.play().await;
    assert_eq!(done["failed"], false);
    let events = &done["writes"][0]["events"];
    assert_eq!(events[0]["type"], "turn-item.updated");
    assert_eq!(events[1]["payload"]["status"], "failed");
    let message = &events[0]["payload"]["failure"]["message"];
    (message.as_str().unwrap().to_owned(), world.called())
}

/// The agent must copy its session for this run.
fn native_fork(status: &str) -> Value {
    json!([{
        "id": "context-transfer:1", "type": "fork", "sourceThreadId": "thread:0",
        "targetThreadId": "thread:1", "sourcePoint": { "threadId": "thread:0" },
        "basePoint": null, "sourceProviderInstanceId": "claude-1",
        "targetProviderInstanceId": "claude-1", "targetRunId": "run:thread%3A1:2",
        "status": status, "resolution": null, "createdBy": "user", "error": null,
        "createdAt": "2026-01-02T03:04:01.000Z", "updatedAt": "2026-01-02T03:04:01.000Z",
        "consumedAt": null,
    }])
}

#[tokio::test]
async fn a_native_fork_stops_the_turn_before_the_session_opens() {
    let pending = scenario(|s| s.records["contextTransfers"] = native_fork("pending"));
    let (message, calls) = refused(pending).await;
    assert!(message.contains("cannot do yet"), "{message}");
    assert_eq!(calls, [""; 0]);

    let superseded = scenario(|s| s.records["contextTransfers"] = native_fork("superseded"));
    let world = World::new(superseded);
    world.play().await;
    assert_eq!(world.called().last().unwrap(), "startTurn");
}

/// The conversation starts in another thread, which no summary here has.
fn forked(s: &mut Scenario) {
    let point = json!({ "type": "run", "threadId": "thread:0", "runId": "run:thread%3A0:1" });
    s.records["thread"]["forkedFrom"] = point;
}

#[tokio::test]
async fn a_lost_fork_is_not_continued_in_an_empty_session() {
    let lost = |will_retry| {
        scenario(|s| {
            forked(s);
            s.agent.resume = Some("resume".into());
            s.will_retry = will_retry;
        })
    };
    let (message, calls) = refused(lost(false)).await;
    assert!(message.contains("Start a new thread"), "{message}");
    assert_eq!(calls, ["forkBaseline", "open", "resumeThread"]);

    let world = World::new(lost(true));
    let done = world.play().await;
    assert_eq!(
        (&done["failed"], &done["writes"]),
        (&json!(true), &json!([]))
    );
}

#[tokio::test]
async fn a_fork_lost_on_start_keeps_the_conversation() {
    let world = World::new(scenario(|s| {
        forked(s);
        s.agent.start = vec!["session-lost".into()];
    }));
    let done = world.play().await;
    assert_eq!(done["rootRun"]["recovered"], Value::Null);
    let calls = world.called();
    assert_eq!(calls, ["forkBaseline", "open", "resumeThread", "startTurn"]);
}

#[tokio::test]
async fn a_resume_without_an_answer_is_not_repeated() {
    let (_, calls) = refused(scenario(|s| {
        s.agent.resume = Some("no-answer".into());
        s.will_retry = true;
    }))
    .await;
    assert_eq!(calls, ["forkBaseline", "open", "resumeThread"]);
}

#[tokio::test]
async fn missing_records_are_recorded_on_the_run_by_the_last_attempt() {
    let broken = |will_retry| {
        scenario(|s| {
            s.records["messages"] = json!([]);
            s.will_retry = will_retry;
        })
    };
    let world = World::new(broken(true));
    assert_eq!(world.play().await["failed"], true);
    assert_eq!(
        world.records.lock().unwrap().runs[1].status,
        RunStatus::Starting
    );

    let (message, calls) = refused(broken(false)).await;
    assert!(message.contains("check the server logs"), "{message}");
    assert_eq!(calls, [""; 0]);
}
