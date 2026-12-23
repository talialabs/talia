//! A Stop reaches everything below its turn, whatever Codex answers and
//! whoever waits for it.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_codex::StoppedCommands;
use talia_kernel::CommandStops as _;
use talia_model::RuntimeMode;
use talia_provider::{
    AdapterError, AdapterEvent, RequestResponse, RollbackTarget, RollbackThread, TerminalStatus,
};

use crate::codex::from;
use crate::play::{Play, settle, soon};

const INTERRUPT: &str = "turn/interrupt";

/// A turn with these subagents at work.
async fn at_work(children: &[&str]) -> (Play, talia_model::ProviderTurnId) {
    let mut play = Play::new().await;
    let turn = play.start("go", "root").await;
    for child in children {
        play.spawns("root", child).await;
    }
    (play, turn)
}

/// Codex is asked to interrupt this thread's turn, and says yes.
async fn told(play: &mut Play, thread: &str) {
    let asked = soon(play.codex.takes(INTERRUPT, json!({}))).await;
    assert_eq!(asked["threadId"], thread);
}

async fn interrupted(play: &mut Play, thread: &str, turn: &str) {
    play.ends(thread, turn, "interrupted", Value::Null).await;
}

async fn is_over(play: &mut Play) {
    let ended = play.ended().await;
    assert!(
        matches!(&ended[..], [TerminalStatus::Interrupted { .. }]),
        "{ended:?}"
    );
    assert!(!play.runtime.has_background_work(None).await);
}

/// A command that goes on after its turn, until it is ended.
async fn runs_a_command(play: &mut Play, thread: &str, turn: &str, process: &str) {
    let item = json!({
        "type": "commandExecution", "id": format!("command {process}"), "command": "sleep 600",
        "cwd": "/", "processId": process, "status": "inProgress", "commandActions": [],
        "aggregatedOutput": null, "exitCode": null, "durationMs": null,
    });
    let params = json!({ "threadId": thread, "turnId": turn, "item": item, "startedAtMs": 0 });
    play.says("item/started", params).await;
}

#[tokio::test]
async fn a_command_whose_end_codex_never_told_is_not_pending_work() {
    let mut play = Play::new().await;
    play.start("go", "root").await;
    runs_a_command(&mut play, "native", "root", "7").await;
    play.ends("native", "root", "completed", Value::Null).await;
    assert!(play.runtime.has_background_work(None).await);
    // Codex no longer lists the command and never said how it ended.
    let listed = json!({ "data": [], "nextCursor": null });
    soon(play.codex.takes("thread/backgroundTerminals/list", listed)).await;
    settle().await;
    assert!(!play.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_refused_interrupt_keeps_no_other_subagent_from_being_stopped() {
    let (mut play, turn) = at_work(&["a", "b"]).await;
    runs_a_command(&mut play, "b", "turn of b", "7").await;
    let stop = play.stops(&turn);
    told(&mut play, "native").await;
    interrupted(&mut play, "native", "root").await;
    // It still works, and Codex will not stop it.
    let asked = soon(play.codex.refuses(INTERRUPT)).await;
    assert_eq!(asked["threadId"], "a");
    told(&mut play, "b").await;
    interrupted(&mut play, "b", "turn of b").await;
    let params = soon(play.codex.takes(
        "thread/backgroundTerminals/terminate",
        json!({ "terminated": true }),
    ))
    .await;
    assert_eq!(params, json!({ "threadId": "b", "processId": "7" }));
    let error = soon(stop).await.unwrap().unwrap_err();
    assert!(matches!(error, AdapterError::Interrupt { .. }), "{error:?}");
    is_over(&mut play).await;
}

#[tokio::test]
async fn a_turn_that_ends_before_its_interrupt_comes_is_stopped_all_the_same() {
    let (mut play, turn) = at_work(&["a", "b"]).await;
    let stop = play.stops(&turn);
    let id = soon(play.codex.asked(INTERRUPT)).await;
    play.ends("native", "root", "completed", Value::Null).await;
    let error = json!({ "code": -32600, "message": "no active turn to interrupt" });
    play.codex.say(json!({ "id": id, "error": error })).await;
    for child in ["a", "b"] {
        told(&mut play, child).await;
        interrupted(&mut play, child, &format!("turn of {child}")).await;
    }
    soon(stop).await.unwrap().unwrap();
    assert!(!play.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_stop_that_is_cut_off_goes_on_by_itself() {
    let (mut play, turn) = at_work(&["a"]).await;
    let stop = play.stops(&turn);
    // Codex never answers it. The session manager waits fifteen seconds.
    soon(play.codex.asked(INTERRUPT)).await;
    stop.abort();
    told(&mut play, "a").await;
    // Whoever stops again asks again.
    let again = play.stops(&turn);
    told(&mut play, "native").await;
    told(&mut play, "a").await;
    interrupted(&mut play, "a", "turn of a").await;
    interrupted(&mut play, "native", "root").await;
    soon(again).await.unwrap().unwrap();
    is_over(&mut play).await;
}

#[tokio::test]
async fn an_undo_stops_what_a_cut_off_stop_left() {
    let (mut play, turn) = at_work(&["a"]).await;
    let stop = play.stops(&turn);
    soon(play.codex.asked(INTERRUPT)).await;
    stop.abort();
    told(&mut play, "a").await;
    let record = json!({
        "id": turn, "providerThreadId": play.thread.id, "nodeId": "node",
        "runAttemptId": null, "ordinal": 1, "status": "interrupted",
        "nativeTurnRef": { "driver": "codex", "nativeId": "root", "strength": "strong" },
        "startedAt": null, "completedAt": null,
    });
    // Codex said yes, but has ended neither turn.
    let undo = {
        let runtime = play.runtime.clone();
        let input = RollbackThread {
            provider_thread: play.thread.clone(),
            target: RollbackTarget::ThreadStart {
                checkpoint: from(json!("checkpoint")),
            },
            turns: vec![from(record)],
        };
        tokio::spawn(async move { runtime.rollback_thread(input).await })
    };
    told(&mut play, "a").await;
    let id = soon(play.codex.asked("thread/read")).await;
    let error = json!({ "code": -32600, "message": "that is enough" });
    play.codex.say(json!({ "id": id, "error": error })).await;
    soon(undo).await.unwrap().unwrap_err();
    interrupted(&mut play, "native", "root").await;
    assert!(!play.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_late_stop_takes_the_subagents_that_started_meanwhile() {
    let (mut play, turn) = at_work(&["old"]).await;
    let stop = play.stops(&turn);
    told(&mut play, "native").await;
    told(&mut play, "old").await;
    play.passes(10_000).await;
    let error = soon(stop).await.unwrap().unwrap_err();
    assert!(matches!(error, AdapterError::InterruptTimeout { .. }));
    play.spawns("root", "new").await;
    interrupted(&mut play, "native", "root").await;
    // The old one never ends, and is given up with the rest.
    told(&mut play, "new").await;
    settle().await;
    is_over(&mut play).await;
}

#[tokio::test]
async fn a_subagent_asks_the_person_who_wrote_again_meanwhile() {
    let mut play = Play::new().await;
    let mut first = play.input("go");
    first.runtime_policy.runtime_mode = RuntimeMode::ApprovalRequired;
    let first_turn = play.start_with(first, "root").await;
    play.spawns("root", "c").await;
    play.ends("native", "root", "completed", Value::Null).await;
    play.start("next", "root-2").await;
    let params = json!({
        "threadId": "c", "turnId": "turn of c", "itemId": "command", "startedAtMs": 0,
        "command": "touch it", "cwd": "/", "commandActions": [],
    });
    let request =
        json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": params });
    play.codex.say(request).await;
    let mut asked = None;
    play.until(|event| match event {
        AdapterEvent::RuntimeRequestUpdated { request, .. } => {
            assert_eq!(request.provider_turn_id.as_ref(), Some(&first_turn));
            asked = Some(request.id.clone());
            true
        }
        _ => false,
    })
    .await;
    let answer = RequestResponse {
        request_id: asked.unwrap(),
        decision: Some(from(json!("accept"))),
        feedback: None,
        answers: None,
    };
    play.runtime.respond_to_request(answer).await.unwrap();
    let answer = soon(play.codex.request()).await;
    assert_eq!(answer["id"], 7);
    assert_eq!(answer["result"], json!({ "decision": "accept" }));
}

/// So the server does not end a silent command after four hours, and says so on
/// the thread when one dies with the app-server.
#[tokio::test]
async fn a_command_that_goes_on_lives_as_long_as_the_app_server() {
    let (mut play, _) = at_work(&[]).await;
    runs_a_command(&mut play, "native", "root", "7").await;
    play.ends("native", "root", "completed", Value::Null).await;
    settle().await;
    assert!(play.runtime.has_background_work(None).await);
    assert!(play.runtime.features().background_tasks_end_with_process);
}

/// A command a person stops from outside its turn, as from the list of local
/// servers, asks for no turn when it ends; one that ends by itself does.
#[tokio::test]
async fn a_command_a_person_stopped_asks_for_no_turn() {
    let stopped = Arc::new(StoppedCommands::default());
    let mut play = Play::told_of(Arc::clone(&stopped)).await;
    play.start("go", "root").await;
    for process in ["1", "2", "3"] {
        runs_a_command(&mut play, "native", "root", process).await;
    }
    play.ends("native", "root", "completed", Value::Null).await;

    stopped.stopping("command 1");
    stopped.stopping("command 2");
    stopped.abandoned("command 2");
    for process in ["1", "2", "3"] {
        let item = json!({
            "type": "commandExecution", "id": format!("command {process}"),
            "command": format!("serve {process}"), "cwd": "/", "processId": process,
            "status": "completed",
            "commandActions": [], "aggregatedOutput": "", "exitCode": 143, "durationMs": 1,
        });
        play.item("native", "root", item).await;
    }
    let mut woken = Vec::new();
    while let Ok(request) = play.wakes.try_recv() {
        woken.push(request.detail.expect("what ended").to_string());
    }
    assert_eq!(woken.len(), 2, "{woken:?}");
    assert!(
        !woken.iter().any(|detail| detail.contains("serve 1")),
        "{woken:?}"
    );
}
