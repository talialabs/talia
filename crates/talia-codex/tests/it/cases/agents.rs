//! Subagents: what a late one brings, what is shown of it, and how it ends.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_provider::{
    AdapterError, AdapterEvent, ContinuationDelivery, RollbackTarget, RollbackThread,
    TerminalStatus,
};

use super::{ROOT, completes, ends, woken};
use crate::codex::from;
use crate::play::{Play, settle, soon};

/// The turn of the subagent.
const CHILD: (&str, &str) = ("child", "turn of child");

async fn says(play: &mut Play, turn: &str, text: &str) {
    let item = json!({ "type": "agentMessage", "id": format!("said in {turn}"), "text": text });
    play.item(CHILD.0, turn, item).await;
}

async fn is_done(play: &mut Play, text: &str) {
    says(play, CHILD.1, text).await;
    play.ends(CHILD.0, CHILD.1, "completed", Value::Null).await;
}

async fn result(play: &mut Play) -> Value {
    play.subagents().await.pop().unwrap()["result"].take()
}

// 6045
#[tokio::test]
async fn a_late_subagent_wakes_the_thread() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.spawns(ROOT.1, CHILD.0).await;
    completes(&mut play).await;
    assert!(play.wakes.try_recv().is_err());
    is_done(&mut play, "NATIVE_CHILD_DONE").await;
    assert_eq!(result(&mut play).await, "NATIVE_CHILD_DONE");
    let wake = play.wakes.try_recv().unwrap();
    assert!(wake.detail.unwrap().contains("NATIVE_CHILD_DONE"));
    assert_eq!(wake.delivery, ContinuationDelivery::MessageText);
}

// 6100
#[tokio::test]
async fn a_late_subagent_does_not_wake_a_thread_that_works() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.spawns(ROOT.1, CHILD.0).await;
    completes(&mut play).await;
    play.start("second", "second").await;
    is_done(&mut play, "CHILD_DURING_SECOND_TURN").await;
    play.ends(ROOT.0, "second", "completed", Value::Null).await;
    assert_eq!(result(&mut play).await, "CHILD_DURING_SECOND_TURN");
    assert!(woken(&mut play).is_empty());
}

// 6142
#[tokio::test]
async fn a_subagent_outlives_the_second_try_of_its_turn() {
    for status in ["completed", "failed"] {
        let mut play = Play::new().await;
        play.start("go", ROOT.1).await;
        play.spawns(ROOT.1, CHILD.0).await;
        let error = json!({
            "message": "Selected model is at capacity.", "codexErrorInfo": "serverOverloaded",
        });
        play.ends(ROOT.0, ROOT.1, "failed", error).await;
        play.passes(2000).await;
        play.begins("again").await;
        let error = match status {
            "failed" => {
                json!({ "message": "Recovery failed.", "codexErrorInfo": "internalServerError" })
            }
            _ => Value::Null,
        };
        play.ends(ROOT.0, "again", status, error).await;
        assert_eq!(ends(&mut play).await, [status]);
        if let TerminalStatus::Failed(failure) = &play.ended().await[0] {
            assert!(failure.child_turns_continue);
        }
        is_done(&mut play, "CAPACITY_CHILD_DONE").await;
        let agents = play.subagents().await;
        assert_eq!(agents.last().unwrap()["status"], "completed");
        let woken = woken(&mut play);
        assert_eq!(woken.len(), usize::from(status == "completed"));
        assert!(woken.iter().all(|it| it.contains("CAPACITY_CHILD_DONE")));
    }
}

/// The effort in the options of a chosen model.
fn effort(selection: &Value) -> Option<String> {
    let mut options = selection["options"].as_array()?.iter();
    let effort = options.find(|option| option["id"] == "reasoningEffort")?;
    effort["value"].as_str().map(str::to_owned)
}

async fn agents_are(play: &mut Play, id: &str, tool: &str, status: &str, more: Value) {
    let mut item = json!({
        "type": "collabAgentToolCall", "id": id, "tool": tool, "status": "completed",
        "senderThreadId": ROOT.0, "receiverThreadIds": [CHILD.0],
        "agentsStates": { CHILD.0: { "status": status, "message": null } },
    });
    let fields = item.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    play.item(ROOT.0, ROOT.1, item).await;
}

async fn begins_child(play: &mut Play, model: Option<&str>) {
    let item = json!({
        "type": "subAgentActivity", "id": "activity", "kind": "started",
        "agentThreadId": CHILD.0, "agentPath": "/root/child",
    });
    play.item(ROOT.0, ROOT.1, item).await;
    let model = json!({ "thread": { "id": CHILD.0, "model": model } });
    play.codex.serves(|_, _| Ok(model.clone())).await;
}

// 6221
#[tokio::test]
async fn a_subagent_has_no_effort_of_its_parent() {
    for source in ["activity", "spawn", "both"] {
        let mut play = Play::new().await;
        let mut turn = play.input("go");
        turn.model_selection = from(json!({
            "instanceId": "codex", "model": "gpt",
            "options": [{ "id": "reasoningEffort", "value": "low" }],
        }));
        play.start_with(turn, ROOT.1).await;
        if source != "spawn" {
            begins_child(&mut play, None).await;
        }
        if source != "activity" {
            let more = json!({ "model": "gpt-5.4", "reasoningEffort": "high" });
            agents_are(&mut play, "spawn", "spawnAgent", "completed", more).await;
            play.codex
                .serves(|_, _| Ok(json!({ "thread": { "id": CHILD.0 } })))
                .await;
        }
        completes(&mut play).await;
        let created: Vec<_> = { play.seen().await.iter() }
            .filter_map(|event| match event {
                AdapterEvent::AppThreadCreated { thread, .. } => Some(&thread.model_selection),
                _ => None,
            })
            .map(|selection| effort(&serde_json::to_value(selection).unwrap()))
            .collect();
        let expected = (source == "spawn").then(|| "high".to_owned());
        assert_eq!(created, [expected], "{source}");
        if source != "activity" {
            let agents = play.subagents().await;
            let done = agents.iter().find(|it| it["status"] == "completed");
            let chosen = effort(&done.unwrap()["modelSelection"]);
            assert_eq!(chosen.as_deref(), Some("high"), "{source}");
        }
    }
}

// 6284
#[tokio::test]
async fn an_empty_last_word_takes_no_result_away() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.spawns(ROOT.1, CHILD.0).await;
    // What it says to the first agent makes no subagent of that.
    let item = json!({
        "type": "subAgentActivity", "id": "to root", "kind": "interacted",
        "agentThreadId": ROOT.0, "agentPath": "/root",
    });
    play.item(CHILD.0, CHILD.1, item).await;
    says(&mut play, CHILD.1, "CODEX_FIRST_DONE").await;
    let empty = json!({ "type": "agentMessage", "id": "empty", "text": "" });
    play.item(CHILD.0, CHILD.1, empty).await;
    play.ends(CHILD.0, CHILD.1, "completed", Value::Null).await;
    completes(&mut play).await;
    let created = { play.seen().await.iter() }
        .filter(|event| matches!(event, AdapterEvent::AppThreadCreated { .. }))
        .count();
    assert_eq!(created, 1);
    assert_eq!(result(&mut play).await, "CODEX_FIRST_DONE");
    assert!(!play.runtime.has_background_work(None).await);
    let turn = json!({ "id": "later", "items": [], "status": "inProgress", "startedAt": 2 });
    play.says("turn/started", json!({ "threadId": CHILD.0, "turn": turn }))
        .await;
    says(&mut play, "later", "CODEX_RESUME_DONE").await;
    play.ends(CHILD.0, "later", "completed", Value::Null).await;
    assert_eq!(result(&mut play).await, "CODEX_RESUME_DONE");
    assert!(!play.runtime.has_background_work(None).await);
    assert_eq!(woken(&mut play).len(), 1);
}

// 6491
#[tokio::test]
async fn an_old_state_of_a_subagent_changes_nothing() {
    let cases = [
        (&["shutdown"][..], "cancelled"),
        (&["completed", "running"], "completed"),
        (&["completed", "completed"], "completed"),
    ];
    for (states, expected) in cases {
        let mut play = Play::new().await;
        play.start("go", ROOT.1).await;
        begins_child(&mut play, Some("gpt")).await;
        for (index, state) in states.iter().enumerate() {
            let id = format!("list {index}");
            agents_are(&mut play, &id, "listAgents", state, json!({})).await;
            play.passes(1000).await;
        }
        completes(&mut play).await;
        let agents = play.subagents().await;
        let last = agents.last().unwrap();
        assert_eq!(last["status"], expected);
        if expected == "completed" {
            let first = agents.iter().find(|it| it["status"] == expected).unwrap();
            assert_eq!(last["completedAt"], first["completedAt"]);
        }
    }
}

// 6545
#[tokio::test]
async fn an_undo_interrupts_a_subagent_that_still_runs() {
    let mut play = Play::new().await;
    let turn = play.start("go", ROOT.1).await;
    play.spawns(ROOT.1, CHILD.0).await;
    completes(&mut play).await;
    let record = json!({
        "id": turn, "providerThreadId": play.thread.id, "nodeId": "node",
        "runAttemptId": null, "ordinal": 1, "status": "completed",
        "nativeTurnRef": { "driver": "codex", "nativeId": ROOT.1, "strength": "strong" },
        "startedAt": null, "completedAt": null,
    });
    let input = RollbackThread {
        provider_thread: play.thread.clone(),
        target: RollbackTarget::ThreadStart {
            checkpoint: from(json!("checkpoint")),
        },
        turns: vec![from(record)],
    };
    let runtime = Arc::clone(&play.runtime);
    let undo = tokio::spawn(async move { runtime.rollback_thread(input).await });
    let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
    assert_eq!(asked["threadId"], CHILD.0);
    play.ends(CHILD.0, CHILD.1, "interrupted", Value::Null)
        .await;
    let turns = play.turns().await;
    let child = { turns.iter() }.rfind(|it| it["nativeTurnRef"]["nativeId"] == CHILD.1);
    assert_eq!(child.unwrap()["status"], "interrupted");
    let served = play.codex.serves(|method, _| {
        Ok(match method {
            "thread/turns/list" => json!({ "data": [{ "id": ROOT.1 }], "nextCursor": null }),
            _ => json!({ "thread": {
                "id": ROOT.0, "historyMode": "paginated", "status": { "type": "idle" },
                "createdAt": 1, "updatedAt": 1,
            } }),
        })
    });
    served.await;
    soon(undo).await.unwrap().unwrap();
}

// 5669
#[tokio::test]
async fn a_stop_counts_for_a_subagent_that_ends_by_itself() {
    let mut play = Play::new().await;
    let turn = play.start("go", ROOT.1).await;
    play.spawns(ROOT.1, CHILD.0).await;
    play.command(CHILD, "command", "57682", "inProgress").await;
    let stop = play.stops(&turn);
    soon(play.codex.takes("turn/interrupt", json!({}))).await;
    play.ends(ROOT.0, ROOT.1, "interrupted", Value::Null).await;
    play.ends(CHILD.0, CHILD.1, "completed", Value::Null).await;
    let done = |method: &str, _: &Value| {
        Ok(match method {
            "thread/backgroundTerminals/terminate" => json!({ "terminated": true }),
            _ => json!({}),
        })
    };
    play.codex.serves(done).await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(ends(&mut play).await, ["interrupted"]);
    let agents = play.subagents().await;
    assert_eq!(agents.last().unwrap()["status"], "interrupted");
    let worked = |it: &Value| it["status"] == "running" && it["progress"].is_string();
    assert!(agents.iter().any(worked), "{agents:?}");
    assert!(!play.runtime.has_background_work(None).await);

    // A turn it starts after that is interrupted, and nothing waits for it.
    let late = json!({ "id": "late", "items": [], "status": "inProgress", "startedAt": 2 });
    play.says("turn/started", json!({ "threadId": CHILD.0, "turn": late }))
        .await;
    let asked = soon(play.codex.request()).await;
    assert_eq!(asked["method"], "turn/interrupt");
    assert_eq!(asked["params"]["turnId"], "late");
    play.says("thread/name/updated", json!({})).await;
    let turns = play.turns().await;
    assert!(
        !turns
            .iter()
            .any(|it| it["nativeTurnRef"]["nativeId"] == "late")
    );
}

// 6748
#[tokio::test]
async fn a_turn_stays_open_until_its_stop_is_confirmed() {
    for ending in ["later", "unloaded", "second stop fails"] {
        let mut play = Play::new().await;
        let turn = play.start("go", ROOT.1).await;
        let stop = play.stops(&turn);
        soon(play.codex.takes("turn/interrupt", json!({}))).await;
        settle().await;
        play.passes(10_000).await;
        let error = soon(stop).await.unwrap().unwrap_err();
        assert!(
            matches!(error, AdapterError::InterruptTimeout { .. }),
            "{error:?}"
        );
        assert!(ends(&mut play).await.is_empty());
        if ending == "second stop fails" {
            let stop = play.stops(&turn);
            let error = "internal error";
            soon(play.codex.refuses_with("turn/interrupt", -32603, error)).await;
            soon(stop).await.unwrap().unwrap_err();
            assert!(ends(&mut play).await.is_empty(), "{ending}");
        }
        if ending == "unloaded" {
            let gone = json!({ "status": "unsubscribed" });
            let (unloaded, _) = soon(async {
                tokio::join!(
                    play.runtime.unload_thread(&play.thread, false),
                    play.codex.takes("thread/unsubscribe", gone),
                )
            })
            .await;
            unloaded.unwrap();
        } else {
            completes(&mut play).await;
        }
        assert_eq!(ends(&mut play).await, ["interrupted"], "{ending}");
    }
}

/// `recordCodexSteers`: a subagent's turn has the input of its parent's.
#[tokio::test]
async fn only_the_prompt_itself_says_that_carried_steers_were_read() {
    let mut play = Play::new().await;
    let mut turn = play.input("go");
    turn.message.carried_steers = vec![from(json!("unread"))];
    let runtime = Arc::clone(&play.runtime);
    let started = tokio::spawn(async move { runtime.start_turn(turn).await });
    let sent = play.begins(ROOT.1).await;
    assert_eq!(sent["clientUserMessageId"], "message go");
    soon(started).await.unwrap().unwrap();
    play.spawns(ROOT.1, CHILD.0).await;
    let prompt = json!({
        "type": "userMessage", "id": "prompt", "clientId": "message go",
        "content": [{ "type": "text", "text": "go" }],
    });
    play.item(CHILD.0, CHILD.1, prompt.clone()).await;
    assert!(play.steers().await.is_empty());
    play.begins_item(ROOT.0, ROOT.1, prompt.clone()).await;
    play.item(ROOT.0, ROOT.1, prompt).await;
    let read = ("unread".to_owned(), "completed".to_owned());
    assert_eq!(play.steers().await, [read]);
}
