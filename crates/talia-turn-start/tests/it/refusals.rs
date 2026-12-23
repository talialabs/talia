//! Starts that end on an error, where the recordings cannot say how.

use serde_json::json;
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

#[tokio::test]
async fn a_reason_written_for_the_user_is_shown() {
    let explained = scenario(|s| s.agent.open = Some("explained".into()));
    let (message, _) = refused(explained).await;
    assert_eq!(message, "Try again later.");
}

#[tokio::test]
async fn a_signed_out_agent_is_told_on_the_run() {
    let signed_out = scenario(|s| s.agent.open = Some("signed-out".into()));
    let (message, _) = refused(signed_out).await;
    assert_eq!(
        message,
        "The provider needs you to sign in. Sign in from its provider settings or with its own \
         CLI or app, then retry the turn."
    );
}

#[tokio::test]
async fn an_agent_that_exits_while_it_opens_is_told_on_the_run() {
    let exited = scenario(|s| s.agent.open = Some("exited".into()));
    let (message, _) = refused(exited).await;
    assert_eq!(
        message,
        "The provider session could not be opened: the provider process exited with code 1. \
         Check the server logs for the provider's output, then retry the turn."
    );
}
