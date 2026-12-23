//! A turn Codex gave up is tried again: the cases of `CodexAdapter.test.ts`
//! ("retries capacity and late-interrupt failures" and those after it).

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2TurnItemStatus as Status;
use talia_provider::{AdapterError, AdapterEvent, SteerTurn, TerminalStatus};

use crate::codex::from;
use crate::play::{Play, settle, soon};

const LATE: &str = r#"{"type":"error","status":400,"error":{"message":"no active upstream websocket for response.interrupt","type":"invalid_request_error"}}"#;

fn capacity() -> Value {
    json!({
        "message": "Selected model is at capacity. Please try a different model.",
        "codexErrorInfo": "serverOverloaded", "additionalDetails": null,
    })
}

fn late() -> Value {
    json!({ "message": LATE, "codexErrorInfo": "other", "additionalDetails": null })
}

/// Codex records the prompt.
async fn records(play: &mut Play, turn: &str) {
    let text = json!({ "type": "text", "text": "Go on.", "text_elements": [] });
    let item = json!({ "type": "userMessage", "id": turn, "content": [text] });
    play.item("native", turn, item).await;
}

async fn works(play: &mut Play, turn: &str) {
    let item = json!({
        "type": "reasoning", "id": format!("thought of {turn}"),
        "summary": ["Progress"], "content": [],
    });
    play.item("native", turn, item).await;
}

fn names(ended: &[TerminalStatus]) -> Vec<&'static str> {
    { ended.iter() }
        .map(|end| match end {
            TerminalStatus::Completed { .. } => "completed",
            TerminalStatus::Interrupted { .. } => "interrupted",
            TerminalStatus::Cancelled { .. } => "cancelled",
            TerminalStatus::Failed(_) => "failed",
        })
        .collect()
}

#[tokio::test]
async fn an_overloaded_model_is_asked_again() {
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    assert_eq!(play.retries().await, [(1, 5, Status::Running)]);
    play.passes(1_999).await;
    assert_eq!(names(&play.ended().await), [""; 0]);
    play.passes(1).await;
    let asked = play.begins("turn-1").await;
    assert_eq!(asked["input"], json!([]));
    assert!(asked.get("turnTrigger").is_none());
    play.ends("native", "turn-1", "completed", Value::Null)
        .await;
    assert_eq!(names(&play.ended().await), ["completed"]);
    assert_eq!(play.retries().await, [(1, 5, Status::Completed)]);

    // Each turn has a record of its own.
    let ordinals: Vec<_> = { play.seen().await.iter() }
        .filter_map(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => {
                Some((turn.ordinal, format!("{:?}", turn.status)))
            }
            _ => None,
        })
        .collect();
    let ordinals: Vec<_> = { ordinals.iter() }
        .map(|(ordinal, status)| (*ordinal, status.as_str()))
        .collect();
    let expected = [
        (1, "Running"),
        (1, "Failed"),
        (2, "Running"),
        (2, "Completed"),
    ];
    assert_eq!(ordinals, expected);
}

#[tokio::test]
async fn a_model_that_stays_overloaded_fails_the_run() {
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    for (attempt, delay) in [2_000, 4_000, 8_000, 16_000, 30_000].iter().enumerate() {
        play.fails(&format!("turn-{attempt}"), &capacity()).await;
        assert!(play.ended().await.is_empty());
        play.passes(*delay).await;
        play.begins(&format!("turn-{}", attempt + 1)).await;
        settle().await;
    }
    play.fails("turn-5", &capacity()).await;
    let ended = play.ended().await;
    let [TerminalStatus::Failed(failure)] = &ended[..] else {
        panic!("{ended:?}");
    };
    let code = failure.failure.code.as_ref().map(|code| code.as_str());
    assert_eq!(code, Some("serverOverloaded"));
    assert_eq!(failure.retry.as_ref().map(|it| it.attempt), Some(5));
    assert_eq!(play.retries().await, [(5, 5, Status::Interrupted)]);
}

#[tokio::test]
async fn a_late_interrupt_is_tried_again_while_the_turns_get_anywhere() {
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    records(&mut play, "turn-0").await;
    play.fails("turn-0", &late()).await;
    play.passes(2_000).await;
    play.begins("turn-1").await;
    settle().await;
    works(&mut play, "turn-1").await;
    // The model works again, so the next failure has a row of its own.
    assert_eq!(play.retries().await, [(1, 2, Status::Completed)]);
    play.fails("turn-1", &late()).await;
    play.passes(4_000).await;
    play.begins("turn-2").await;
    settle().await;
    works(&mut play, "turn-2").await;
    play.fails("turn-2", &late()).await;
    assert_eq!(names(&play.ended().await), ["failed"]);
    let rows = [(1, 2, Status::Completed), (2, 2, Status::Completed)];
    assert_eq!(play.retries().await, rows);
}

#[tokio::test]
async fn a_late_interrupt_without_progress_ends_the_run() {
    // Codex never recorded the prompt, so going on would lose it.
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    works(&mut play, "turn-0").await;
    play.fails("turn-0", &late()).await;
    assert_eq!(names(&play.ended().await), ["failed"]);
    assert_eq!(play.retries().await, []);

    // The second turn did nothing.
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    records(&mut play, "turn-0").await;
    play.fails("turn-0", &late()).await;
    play.passes(2_000).await;
    play.begins("turn-1").await;
    settle().await;
    play.fails("turn-1", &late()).await;
    assert_eq!(names(&play.ended().await), ["failed"]);

    // An overloaded model has not read the prompt a second time.
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    records(&mut play, "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    play.begins("turn-1").await;
    settle().await;
    play.fails("turn-1", &late()).await;
    play.passes(2_000).await;
    play.begins("turn-2").await;
    settle().await;
    play.ends("native", "turn-2", "completed", Value::Null)
        .await;
    assert_eq!(names(&play.ended().await), ["completed"]);
}

#[tokio::test]
async fn other_failures_and_a_compaction_are_not_tried_again() {
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    let error = json!({ "message": "Broken.", "codexErrorInfo": "internalServerError" });
    play.fails("turn-0", &error).await;
    assert_eq!(names(&play.ended().await), ["failed"]);
    play.start(" /Compact ", "turn-1").await;
    play.fails("turn-1", &capacity()).await;
    assert_eq!(names(&play.ended().await), ["failed", "failed"]);
}

#[tokio::test]
async fn a_stop_ends_a_run_that_waits_for_its_second_try() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    // Codex is not asked: its turn is over.
    soon(play.stops(&turn)).await.unwrap().unwrap();
    assert_eq!(names(&play.ended().await), ["interrupted"]);
    assert_eq!(play.retries().await, [(1, 5, Status::Interrupted)]);
    play.passes(60_000).await;
    play.start("next", "turn-1").await;
}

#[tokio::test]
async fn a_stop_with_the_first_id_reaches_the_second_try() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    play.begins("turn-1").await;
    settle().await;
    let stop = play.stops(&turn);
    let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
    assert_eq!(asked["turnId"], "turn-1");
    play.ends("native", "turn-1", "interrupted", Value::Null)
        .await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(names(&play.ended().await), ["interrupted"]);
}

#[tokio::test]
async fn a_stop_while_the_second_try_is_prepared_keeps_it_from_starting() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    let config = soon(play.codex.asked("config/read")).await;
    soon(play.stops(&turn)).await.unwrap().unwrap();
    assert_eq!(names(&play.ended().await), ["interrupted"]);
    assert_eq!(play.retries().await, [(1, 5, Status::Interrupted)]);
    let answer = json!({ "id": config, "result": { "config": {} } });
    play.codex.say(answer).await;
    // The next request is that of the next run.
    let asked = {
        play.start("next", "turn-1").await;
        play.ended().await
    };
    assert_eq!(names(&asked), ["interrupted"]);
}

#[tokio::test]
async fn a_stop_while_codex_starts_the_second_try_is_delivered_late() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    let id = soon(play.codex.asked("turn/start")).await;
    let stop = play.stops(&turn);
    settle().await;
    assert!(!stop.is_finished());
    play.passes(10_000).await;
    let error = soon(stop).await.unwrap().unwrap_err();
    assert!(matches!(error, AdapterError::InterruptTimeout { .. }));
    assert_eq!(names(&play.ended().await), [""; 0]);

    let native = json!({ "id": "turn-1", "items": [], "status": "inProgress", "startedAt": 1 });
    let answer = json!({ "id": id, "result": { "turn": native } });
    play.codex.say(answer).await;
    // Codex refuses the interrupt, but ends the turn.
    let id = soon(play.codex.asked("turn/interrupt")).await;
    let error = json!({ "code": -32000, "message": "Stop failed" });
    play.codex.say(json!({ "id": id, "error": error })).await;
    settle().await;
    assert_eq!(names(&play.ended().await), [""; 0]);
    play.ends("native", "turn-1", "interrupted", Value::Null)
        .await;
    assert_eq!(names(&play.ended().await), ["interrupted"]);
}

#[tokio::test]
async fn a_stop_is_over_when_codex_refuses_the_second_try_or_loses_its_thread() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    let id = soon(play.codex.asked("turn/start")).await;
    let stop = play.stops(&turn);
    settle().await;
    let error = json!({ "code": -32603, "message": "Start failed" });
    play.codex.say(json!({ "id": id, "error": error })).await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(names(&play.ended().await), ["interrupted"]);

    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    soon(play.codex.asked("turn/start")).await;
    let stop = play.stops(&turn);
    settle().await;
    let (left, ()) = tokio::join!(
        play.runtime.unload_thread(&play.thread, false),
        play.codex
            .answers("thread/unsubscribe", json!({ "status": "unsubscribed" })),
    );
    left.unwrap();
    soon(stop).await.unwrap().unwrap();
    assert_eq!(names(&play.ended().await), ["interrupted"]);
}

#[tokio::test]
async fn a_second_try_that_does_not_start_fails_the_run() {
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    let id = soon(play.codex.asked("turn/start")).await;
    let error = json!({ "code": -32603, "message": "Start failed" });
    play.codex.say(json!({ "id": id, "error": error })).await;
    settle().await;
    let ended = play.ended().await;
    let [TerminalStatus::Failed(failure)] = &ended[..] else {
        panic!("{ended:?}");
    };
    // What the user reads is why the first turn failed.
    let code = failure.failure.code.as_ref().map(|code| code.as_str());
    assert_eq!(code, Some("serverOverloaded"));
    assert_eq!(play.retries().await, [(1, 5, Status::Failed)]);
}

fn steer(play: &Play, turn: &talia_model::ProviderTurnId, options: &Value) -> SteerTurn {
    SteerTurn {
        thread_id: from(json!("thread")),
        run_id: from(json!("run go")),
        provider_thread: play.thread.clone(),
        provider_turn_id: turn.clone(),
        message: Play::message("Smaller."),
        model_selection: Some(from(
            json!({ "instanceId": "codex", "model": "gpt", "options": options }),
        )),
        app_context: Vec::new(),
        requeued_if_unread: false,
    }
}

#[tokio::test]
async fn a_steer_waits_for_the_second_try() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.fails("turn-0", &capacity()).await;
    let steered = {
        let (runtime, input) = (play.runtime.clone(), steer(&play, &turn, &json!([])));
        tokio::spawn(async move { runtime.steer_turn(input).await })
    };
    play.passes(2_000).await;
    play.begins("turn-1").await;
    let asked = soon(play.codex.takes("turn/steer", json!({}))).await;
    assert_eq!(asked["expectedTurnId"], "turn-1");
    soon(steered).await.unwrap().unwrap();
    play.ends("native", "turn-1", "completed", Value::Null)
        .await;
    assert_eq!(names(&play.ended().await), ["completed"]);
}

#[tokio::test]
async fn a_speed_chosen_meanwhile_stays_for_the_second_try() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    let options = json!([{ "id": "serviceTier", "value": "flex" }]);
    let steered = {
        let (runtime, input) = (play.runtime.clone(), steer(&play, &turn, &options));
        tokio::spawn(async move { runtime.steer_turn(input).await })
    };
    let asked = soon(play.codex.takes("thread/settings/update", json!({}))).await;
    assert_eq!(
        asked,
        json!({ "threadId": "native", "serviceTier": "flex" })
    );
    soon(play.codex.takes("turn/steer", json!({}))).await;
    soon(steered).await.unwrap().unwrap();
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    assert_eq!(play.begins("turn-1").await["serviceTier"], "flex");
}

/// A subagent of the first turn that ends after the run.
async fn with_a_late_child(end: &str, error: Value) -> Play {
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    play.spawns("turn-0", "child").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    play.begins("turn-1").await;
    settle().await;
    play.ends("native", "turn-1", end, error).await;
    if let [TerminalStatus::Failed(failure)] = &play.ended().await[..] {
        assert!(failure.child_turns_continue);
    }
    let item = json!({ "type": "agentMessage", "id": "reply", "text": "CHILD_DONE" });
    play.item("child", "turn of child", item).await;
    play.ends("child", "turn of child", "completed", Value::Null)
        .await;
    play
}

#[tokio::test]
async fn a_subagent_of_the_first_turn_belongs_to_the_run() {
    let mut play = with_a_late_child("completed", Value::Null).await;
    assert_eq!(names(&play.ended().await), ["completed"]);
    let wake = soon(play.wakes.recv()).await.unwrap();
    assert!(wake.detail.unwrap().contains("CHILD_DONE"));

    let error = json!({ "message": "Broken.", "codexErrorInfo": "internalServerError" });
    let mut play = with_a_late_child("failed", error).await;
    assert_eq!(names(&play.ended().await), ["failed"]);
    assert!(play.wakes.try_recv().is_err());
}

#[tokio::test]
async fn a_stop_ends_the_subagents_of_the_first_turn_too() {
    let mut play = Play::new().await;
    let turn = play.start("go", "turn-0").await;
    play.spawns("turn-0", "child").await;
    play.fails("turn-0", &capacity()).await;
    play.passes(2_000).await;
    let id = soon(play.codex.asked("turn/start")).await;
    // Codex has not named the second turn, and the subagent need not wait.
    let stop = play.stops(&turn);
    let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
    assert_eq!(asked["threadId"], "child");
    let next = json!({ "id": "turn-1", "items": [], "status": "inProgress", "startedAt": 1 });
    play.codex
        .say(json!({ "id": id, "result": { "turn": next } }))
        .await;
    let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
    assert_eq!(asked["turnId"], "turn-1");
    play.ends("native", "turn-1", "interrupted", Value::Null)
        .await;
    assert_eq!(names(&play.ended().await), [""; 0]);
    play.ends("child", "turn of child", "interrupted", Value::Null)
        .await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(names(&play.ended().await), ["interrupted"]);
    assert!(!play.runtime.has_background_work(None).await);
}

/// Codex goes on with a goal, or says what became of it.
async fn goal(play: &mut Play, turn: &str, status: &str) {
    let goal = json!({
        "threadId": "native", "objective": "Green tests", "status": status,
        "tokenBudget": null, "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1,
        "updatedAt": 1,
    });
    let params = json!({ "threadId": "native", "turnId": turn, "goal": goal });
    play.says("thread/goal/updated", params).await;
}

/// The turn ends well with an active goal, and Codex begins the next by itself.
async fn goes_on(play: &mut Play, turn: &str, next: &str) {
    goal(play, turn, "active").await;
    play.ends("native", turn, "completed", Value::Null).await;
    let started = json!({ "id": next, "items": [], "status": "inProgress", "startedAt": 1 });
    let params = json!({ "threadId": "native", "turn": started });
    play.says("turn/started", params).await;
    goal(play, next, "complete").await;
}

/// The modes "goal-progress", "first-in-goal" and "progress-before-goal".
#[tokio::test]
async fn a_turn_of_a_goal_is_tried_again_too() {
    // The turn that Codex goes on after, and whether it or the next one works.
    for (goal_after, works_before) in [(1, false), (0, false), (1, true)] {
        let mut play = Play::new().await;
        play.start("go", "turn-0").await;
        records(&mut play, "turn-0").await;
        for index in 0..3 {
            let mut turn = format!("turn-{index}");
            if index == goal_after {
                if works_before {
                    works(&mut play, &turn).await;
                }
                goes_on(&mut play, &turn, "follow-up").await;
                turn = "follow-up".to_owned();
                if index == 0 {
                    works(&mut play, &turn).await;
                }
            }
            if index > 0 && !(works_before && index == goal_after) {
                works(&mut play, &turn).await;
            }
            if index == 2 {
                play.ends("native", &turn, "completed", Value::Null).await;
                break;
            }
            play.fails(&turn, &late()).await;
            assert_eq!(
                play.ended().await,
                [],
                "{goal_after} {works_before} {index}"
            );
            play.passes(2_000 << index).await;
            play.begins(&format!("turn-{}", index + 1)).await;
            settle().await;
        }
        assert_eq!(names(&play.ended().await), ["completed"]);
        let rows = [(1, 2, Status::Completed), (2, 2, Status::Completed)];
        assert_eq!(play.retries().await, rows);
    }
}
