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

fn handoff(target: &str, status: &str) -> Value {
    json!([{
        "id": "context-handoff:1", "threadId": "thread:1", "targetRunId": target,
        "fromProviderThreadIds": ["provider-thread:other"],
        "toProviderThreadId": "provider-thread:main",
        "coveredRunOrdinals": { "from": 1, "to": 1 },
        "strategy": "full_thread_summary", "status": status, "summaryMessageId": null,
        "summaryText": "Earlier.", "createdByProviderInstanceId": null,
        "createdAt": "2026-01-02T03:04:01.000Z", "updatedAt": "2026-01-02T03:04:01.000Z",
    }])
}

#[tokio::test]
async fn a_pending_handoff_stops_the_turn_before_the_session_opens() {
    let pending = scenario(|s| s.records["contextHandoffs"] = handoff("run:thread%3A1:2", "ready"));
    let (message, calls) = refused(pending).await;
    assert!(message.contains("cannot do yet"), "{message}");
    assert_eq!(calls, [""; 0]);

    let superseded = |s: &mut Scenario| {
        s.records["contextHandoffs"] = handoff("run:thread%3A1:2", "superseded");
    };
    let world = World::new(scenario(superseded));
    world.play().await;
    assert_eq!(world.called().last().unwrap(), "startTurn");
}

/// The first run failed before the agent got its message.
fn missed(s: &mut Scenario) {
    s.records["runs"][0]["status"] = json!("failed");
    s.records["providerTurns"] = json!([]);
}

#[tokio::test]
async fn a_message_the_agent_never_got_stops_the_next_one() {
    let (message, calls) = refused(scenario(missed)).await;
    assert!(message.contains("never reached the agent"), "{message}");
    assert_eq!(calls, [""; 0]);

    // Upstream sends commands without history too.
    let world = World::new(scenario(|s| {
        missed(s);
        s.records["messages"][1]["text"] = json!("/review it");
    }));
    world.play().await;
    assert_eq!(world.called().last().unwrap(), "startTurn");
}

#[tokio::test]
async fn references_are_not_sent_as_links() {
    let with = |text: &str| {
        let text = json!(text);
        scenario(|s| s.records["messages"][1]["text"] = text)
    };
    let link = with("See [Image](t3-context://v1/image/1)");
    let (message, calls) = refused(link).await;
    assert!(message.contains("plain text"), "{message}");
    assert_eq!(calls, [""; 0]);
}

#[tokio::test]
async fn a_lost_conversation_is_not_continued_in_an_empty_session() {
    let lost = |will_retry| {
        scenario(|s| {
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
async fn a_session_lost_on_start_keeps_the_conversation() {
    let world = World::new(scenario(|s| s.agent.start = vec!["session-lost".into()]));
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
