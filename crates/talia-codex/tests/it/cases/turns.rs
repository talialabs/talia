//! Starting a turn, steering it and stopping it.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::ProviderInteractionMode;
use talia_provider::{AdapterError, SteerTurn};

use super::{ROOT, completes, ends};
use crate::codex::{from, resume};
use crate::play::{Done, Play, settle, soon};

/// The id the app gives the turn Codex calls this.
fn turn_id(native: &str) -> talia_model::ProviderTurnId {
    let driver = from(json!("codex"));
    talia_model::derive::provider_turn(&driver, native)
}

fn starts(play: &Play, turn: talia_provider::StartTurn) -> Done {
    let runtime = Arc::clone(&play.runtime);
    tokio::spawn(async move { runtime.start_turn(turn).await })
}

fn steers(play: &Play, text: &str, change: impl FnOnce(&mut SteerTurn)) -> Done {
    let mut steer = SteerTurn {
        thread_id: from(json!("thread")),
        run_id: from(json!("run go")),
        provider_thread: play.thread.clone(),
        provider_turn_id: turn_id(ROOT.1),
        message: Play::message(text),
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    change(&mut steer);
    let runtime = Arc::clone(&play.runtime);
    tokio::spawn(async move { runtime.steer_turn(steer).await })
}

fn answer(turn: &str, started_at: Value) -> Value {
    json!({ "turn": {
        "id": turn, "items": [], "status": "inProgress", "startedAt": started_at,
    } })
}

// 1361
#[tokio::test]
async fn a_wake_by_a_notification_is_not_typed_by_the_user() {
    let mut play = Play::new().await;
    let mut turn = play.input("Update on pull request #1");
    turn.message.created_by = "agent".to_owned();
    turn.message.creation_source = "server".to_owned();
    let started = starts(&play, turn);
    let asked = play.begins(ROOT.1).await;
    soon(started).await.unwrap().unwrap();
    let trigger = asked["turnTrigger"].as_str().unwrap();
    assert_ne!(trigger, "user");
}

// 1377
#[tokio::test]
async fn a_conversation_is_resumed_without_a_prompt() {
    let mut play = Play::new().await;
    let mut turn = play.input("Hello");
    turn.resume = true;
    turn.native_thread_has_turns = Some(true);
    let started = starts(&play, turn);
    let asked = play.begins(ROOT.1).await;
    soon(started).await.unwrap().unwrap();
    assert_eq!(asked["input"], json!([]));
    assert_eq!(asked.get("turnTrigger"), None);
    completes(&mut play).await;
    assert_eq!(ends(&mut play).await, ["completed"]);
}

// 1408
#[tokio::test]
async fn a_restart_sends_its_prompt_when_no_goal_is_active() {
    let mut play = Play::new().await;
    play.codex.closed().await;
    settle().await;
    let mut input = resume(&play.thread);
    input.restart_continuation_run = Some(from(json!("run Continue")));
    let (resumed, _) = soon(async {
        tokio::join!(
            play.runtime.resume_thread(input),
            play.codex.takes("thread/resume", crate::codex::native()),
        )
    })
    .await;
    resumed.unwrap();
    let mut turn = play.input("Continue");
    turn.restart_continuation_of = Some(from(json!("run before")));
    let started = starts(&play, turn);
    let no_goal = json!({ "goal": null });
    soon(play.codex.takes("thread/goal/get", no_goal)).await;
    let asked = play.begins(ROOT.1).await;
    soon(started).await.unwrap().unwrap();
    assert_eq!(asked["input"][0]["text"], "Continue");
}

// 1433
#[tokio::test]
async fn a_steer_goes_on_when_codex_refuses_its_speed() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let steer = steers(&play, "Hurry up.", |steer| {
        steer.model_selection = Some(from(json!({
            "instanceId": "codex", "model": "gpt",
            "options": [{ "id": "serviceTier", "value": "fast" }],
        })));
    });
    soon({ &mut play.codex }.refuses_with("thread/settings/update", -32601, "Method not found"))
        .await;
    soon(play.codex.takes("turn/steer", json!({ "turnId": ROOT.1 }))).await;
    soon(steer).await.unwrap().unwrap();
    completes(&mut play).await;
    assert_eq!(ends(&mut play).await, ["completed"]);
}

// 1469
#[tokio::test]
async fn a_steer_is_pending_until_codex_records_it() {
    let cases = [
        // Whether Codex records it, refuses it, and it is queued again if unread.
        (true, false, false, &["pending", "completed"][..]),
        (false, false, false, &["pending"]),
        (false, true, false, &["pending", "completed"]),
        (false, true, true, &["pending", "cancelled"]),
    ];
    for (is_recorded, is_refused, requeued, expected) in cases {
        let mut play = Play::new().await;
        play.start("go", ROOT.1).await;
        let steer = steers(&play, "Use the smaller change.", |steer| {
            steer.requeued_if_unread = requeued;
        });
        let id = soon(play.codex.asked("turn/steer")).await;
        if is_recorded {
            let item = json!({
                "type": "userMessage", "id": "steer",
                "clientId": "message Use the smaller change.",
                "content": [{ "type": "text", "text": "Use the smaller change." }],
            });
            play.begins_item(ROOT.0, ROOT.1, item.clone()).await;
            play.item(ROOT.0, ROOT.1, item).await;
        }
        play.codex
            .say(match is_refused {
                true => json!({ "id": id, "error": {
                    "code": -32600, "message": "no active turn to steer",
                } }),
                false => json!({ "id": id, "result": { "turnId": ROOT.1 } }),
            })
            .await;
        assert_eq!(soon(steer).await.unwrap().is_err(), is_refused);
        let end = match is_recorded || is_refused {
            true => "completed",
            false => "interrupted",
        };
        play.ends(ROOT.0, ROOT.1, end, Value::Null).await;
        assert_eq!(ends(&mut play).await, [end]);
        let steers = play.steers().await;
        let states: Vec<_> = steers.iter().map(|(_, state)| state.as_str()).collect();
        assert_eq!(states, expected);
        let ids = steers.iter().map(|(id, _)| id);
        assert!(
            ids.clone()
                .all(|id| id == "message Use the smaller change.")
        );
    }
}

// 1569
#[tokio::test]
async fn a_plan_that_is_cut_off_is_interrupted() {
    let mut play = Play::new().await;
    let mut turn = play.input("Plan the change.");
    turn.runtime_policy.interaction_mode = ProviderInteractionMode::Plan;
    play.start_with(turn, ROOT.1).await;
    let plan = json!({ "type": "plan", "id": "plan", "text": "" });
    play.begins_item(ROOT.0, ROOT.1, plan).await;
    let delta = json!({
        "threadId": ROOT.0, "turnId": ROOT.1, "itemId": "plan", "delta": "Partial plan",
    });
    play.says("item/plan/delta", delta).await;
    play.ends(ROOT.0, ROOT.1, "interrupted", Value::Null).await;
    assert_eq!(ends(&mut play).await, ["interrupted"]);
    let rows = play.latest("proposed_plan").await;
    let row = rows.last().unwrap();
    assert_eq!(row["markdown"], "Partial plan");
    assert_eq!(row["status"], "interrupted");
    assert_eq!(row["streaming"], false);
    assert!(row["completedAt"].is_string(), "{row}");
    let nodes = play.nodes().await;
    let node = nodes.iter().rfind(|node| node["kind"] == "plan").unwrap();
    assert_eq!(node["status"], "interrupted");
    assert!(node["completedAt"].is_string(), "{node}");
}

// 1611
//
// Upstream sends the new turn beside the old one; talia stops the old one first,
// which no run waits for any more. `is_stopped` is whether Codex ends it in time.
#[tokio::test]
async fn a_turn_of_an_earlier_run_is_no_new_one() {
    for is_stopped in [true, false] {
        let mut play = Play::new().await;
        play.start("work", "reused").await;
        let again = starts(&play, play.input("again"));
        let interrupted = json!({ "threadId": "native", "turnId": "reused" });
        let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
        assert_eq!(asked, interrupted);
        if is_stopped {
            play.ends("native", "reused", "interrupted", Value::Null)
                .await;
        } else {
            settle().await;
            play.passes(10_000).await;
        }
        let id = soon(play.codex.asked("turn/start")).await;
        let answer = json!({ "id": id, "result": answer("reused", json!(1)) });
        play.codex.say(answer).await;
        settle().await;
        let error = soon(again).await.unwrap().unwrap_err();
        let AdapterError::TurnStart { cause, .. } = &error else {
            panic!("{error:?}");
        };
        let cause = format!("{cause:?}");
        assert!(cause.contains("belonging to an earlier run"), "{cause}");
        if !is_stopped {
            play.ends("native", "reused", "interrupted", Value::Null)
                .await;
        }
        assert_eq!(ends(&mut play).await, ["interrupted"]);
        play.start("third", "other").await;
        play.ends("native", "other", "completed", Value::Null).await;
        assert_eq!(ends(&mut play).await, ["interrupted", "completed"]);
    }
}

/// Nobody stopped the turn before, but its run is over: the next turn of the
/// thread ends it and runs, however often.
#[tokio::test]
async fn a_turn_nobody_ended_does_not_refuse_the_next() {
    let mut play = Play::new().await;
    play.start("first", "turn 1").await;
    for round in 2..5 {
        let before = format!("turn {}", round - 1);
        let next = format!("turn {round}");
        let started = starts(&play, play.input(&next));
        let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
        assert_eq!(asked["turnId"], before.as_str());
        play.ends("native", &before, "interrupted", Value::Null)
            .await;
        play.begins(&next).await;
        soon(started).await.unwrap().unwrap();
    }
    play.ends("native", "turn 4", "completed", Value::Null)
        .await;
    let ended = ends(&mut play).await;
    assert_eq!(
        ended,
        ["interrupted", "interrupted", "interrupted", "completed"]
    );
}

// 1885
#[tokio::test]
async fn a_queued_turn_is_interrupted_when_codex_begins_it() {
    let mut play = Play::new().await;
    let started = starts(&play, play.input("Run a command."));
    let id = soon(play.codex.asked("turn/start")).await;
    let queued = json!({ "id": id, "result": answer(ROOT.1, Value::Null) });
    play.codex.say(queued).await;
    soon(started).await.unwrap().unwrap();
    let goal = json!({
        "threadId": ROOT.0, "objective": "Ship it", "status": "active",
        "createdAt": 1, "updatedAt": 1, "tokensUsed": 0, "timeUsedSeconds": 0,
    });
    let updated = json!({ "threadId": ROOT.0, "turnId": null, "goal": goal });
    play.says("thread/goal/updated", updated).await;
    let stop = play.stops(&turn_id(ROOT.1));
    // Codex never answers it, and hears of no interrupt.
    soon(play.codex.asked("thread/goal/set")).await;
    play.passes(10_000).await;
    let error = soon(stop).await.unwrap().unwrap_err();
    assert!(
        matches!(error, AdapterError::InterruptTimeout { .. }),
        "{error:?}"
    );
    assert!(ends(&mut play).await.is_empty());
    play.passes(60_000).await;
    let turn = answer(ROOT.1, json!(1))["turn"].take();
    play.says("turn/started", json!({ "threadId": ROOT.0, "turn": turn }))
        .await;
    let asked = soon(play.codex.request()).await;
    assert_eq!(asked["method"], "turn/interrupt");
    play.passes(15_000).await;
    assert!(ends(&mut play).await.is_empty());
    play.ends(ROOT.0, ROOT.1, "interrupted", Value::Null).await;
    assert_eq!(ends(&mut play).await, ["interrupted"]);
    assert!(!play.runtime.has_background_work(None).await);
}

// 1974
#[tokio::test]
async fn a_turn_whose_start_was_given_up_can_be_stopped() {
    let mut play = Play::new().await;
    let starting = starts(&play, play.input("Run a command."));
    let id = soon(play.codex.asked("turn/start")).await;
    starting.abort();
    settle().await;
    let accepted = json!({ "id": id, "result": answer(ROOT.1, json!(1)) });
    play.codex.say(accepted).await;
    let turn = answer(ROOT.1, json!(1))["turn"].take();
    play.says("turn/started", json!({ "threadId": ROOT.0, "turn": turn }))
        .await;
    let stop = play.stops(&turn_id(ROOT.1));
    soon(play.codex.takes("turn/interrupt", json!({}))).await;
    play.ends(ROOT.0, ROOT.1, "interrupted", Value::Null).await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(ends(&mut play).await, ["interrupted"]);
}
