//! Commands that go on after their turn, and how a Stop reaches them.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_codex::StoppedCommands;
use talia_kernel::CommandStops as _;
use talia_provider::AdapterEvent;

use super::{ROOT, completes, each, ends, listed, woken};
use crate::play::{Play, settle, soon};

const LIST: &str = "thread/backgroundTerminals/list";
const TERMINATE: &str = "thread/backgroundTerminals/terminate";

/// A turn that is over and whose commands Codex still runs.
async fn left(play: &mut Play, commands: &[(&str, &str)]) -> talia_model::ProviderTurnId {
    let turn = play.start("go", ROOT.1).await;
    for (id, process) in commands {
        play.command(ROOT, id, process, "inProgress").await;
    }
    completes(play).await;
    let processes: Vec<_> = commands.iter().map(|(_, process)| *process).collect();
    soon(play.codex.takes(LIST, listed(&processes))).await;
    settle().await;
    assert_eq!(ends(play).await, ["completed"]);
    assert!(play.runtime.has_background_work(None).await);
    turn
}

// 5219
#[tokio::test]
async fn the_end_of_a_command_wakes_the_thread() {
    let mut play = Play::new().await;
    left(&mut play, &[("command", "4242")]).await;
    play.command(ROOT, "command", "4242", "completed").await;
    let rows = play.rows("command_execution").await;
    assert_eq!(each(&rows, "status"), ["running", "completed"]);
    assert_eq!(each(&rows, "completionWake"), ["always", "always"]);
    assert_eq!(woken(&mut play).len(), 1);
}

// 5282
#[tokio::test]
async fn every_command_wakes_but_one_the_user_stopped() {
    for is_given_up in [false, true] {
        let stopped = Arc::new(StoppedCommands::default());
        let mut play = Play::told_of(Arc::clone(&stopped)).await;
        left(&mut play, &[("one", "4242"), ("other", "4243")]).await;
        stopped.stopping("unrelated");
        stopped.stopping("one");
        if is_given_up {
            stopped.abandoned("one");
        }
        play.command(ROOT, "other", "4243", "completed").await;
        play.command(ROOT, "one", "4242", "completed").await;
        assert!(!play.runtime.has_background_work(None).await);
        let expected = match is_given_up {
            true => &["other is done", "one is done"][..],
            false => &["other is done"],
        };
        let woken = woken(&mut play);
        let last = woken
            .iter()
            .map(|it| it.trim().lines().next_back().unwrap());
        assert_eq!(last.collect::<Vec<_>>(), expected);
    }
}

// 5378
#[tokio::test]
async fn a_command_whose_end_codex_did_not_tell_ends_with_its_terminal() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.command(ROOT, "command", "4242", "inProgress").await;
    completes(&mut play).await;
    soon(play.codex.takes(LIST, listed(&[]))).await;
    settle().await;
    play.command(ROOT, "command", "4242", "completed").await;
    let rows = play.rows("command_execution").await;
    assert_eq!(each(&rows, "status"), ["running", "cancelled", "completed"]);
    assert!(!play.runtime.has_background_work(None).await);
    assert_eq!(woken(&mut play).len(), 1);
}

// 5433
#[tokio::test]
async fn commands_end_with_their_thread() {
    let mut play = Play::new().await;
    left(&mut play, &[("command", "4242")]).await;
    let runtime = Arc::clone(&play.runtime);
    let thread = play.thread.clone();
    let unload = tokio::spawn(async move { runtime.unload_thread(&thread, true).await });
    let gone = json!({ "status": "unsubscribed" });
    soon(play.codex.takes("thread/unsubscribe", gone)).await;
    play.says("thread/closed", json!({ "threadId": "unrelated" }))
        .await;
    assert!(play.runtime.has_background_work(None).await);
    assert!(!unload.is_finished());
    play.says("thread/closed", json!({ "threadId": ROOT.0 }))
        .await;
    soon(unload).await.unwrap().unwrap();
    let rows = play.latest("command_execution").await;
    assert_eq!(rows[0]["status"], "interrupted");
    // What Codex says after that wakes nobody.
    play.command(ROOT, "command", "4242", "completed").await;
    assert!(!play.runtime.has_background_work(None).await);
    assert_eq!(play.latest("command_execution").await, rows);
    assert!(woken(&mut play).is_empty());
}

// 5506
#[tokio::test]
async fn a_command_can_be_stopped_after_its_turn() {
    for how in ["terminated", "still running", "unloaded"] {
        let mut play = Play::new().await;
        let turn = left(&mut play, &[("command", "4242")]).await;
        if how == "still running" {
            let stop = play.stops_rest(&turn);
            let served = play.codex.serves(|method, _| match method {
                LIST => Ok(listed(&["4242"])),
                TERMINATE => Ok(json!({ "terminated": false })),
                other => panic!("{other}"),
            });
            served.await;
            soon(stop).await.unwrap().unwrap_err();
            assert!(play.runtime.has_background_work(None).await);
        }
        let stop = play.stops_rest(&turn);
        let served = play.codex.serves(|method, _| match (method, how) {
            (LIST, _) => Ok(listed(&["4242"])),
            (TERMINATE, "unloaded") => {
                Err(json!({ "code": -32600, "message": "thread not found: native" }))
            }
            (TERMINATE, _) => Ok(json!({ "terminated": true })),
            (other, _) => panic!("{other}"),
        });
        served.await;
        soon(stop).await.unwrap().unwrap();
        let rows = play.latest("command_execution").await;
        assert_eq!(rows[0]["status"], "interrupted", "{how}");
        assert!(!play.runtime.has_background_work(None).await);
        assert!(woken(&mut play).is_empty());
    }
}

// 5579
#[tokio::test]
async fn the_session_fails_when_codex_exits() {
    let mut play = Play::new().await;
    left(&mut play, &[("command", "4242")]).await;
    play.codex.exits();
    assert!(play.is_lost().await);
}

// 5614
#[tokio::test]
async fn a_stop_ends_the_commands_that_start_meanwhile() {
    let mut play = Play::new().await;
    let turn = play.start("go", ROOT.1).await;
    play.command(ROOT, "first", "57680", "inProgress").await;
    let stop = play.stops(&turn);
    let id = soon(play.codex.asked("turn/interrupt")).await;
    play.command(ROOT, "second", "57681", "inProgress").await;
    play.ends(ROOT.0, ROOT.1, "interrupted", Value::Null).await;
    play.codex.say(json!({ "id": id, "result": {} })).await;
    let served = play.codex.serves(|method, _| {
        assert_eq!(method, TERMINATE);
        Ok(json!({ "terminated": true }))
    });
    served.await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(ends(&mut play).await, ["interrupted"]);
    let mut rows: Vec<Value> = { play.seen().await.iter() }
        .take_while(|event| !matches!(event, AdapterEvent::TurnTerminal { .. }))
        .filter_map(|event| match event {
            AdapterEvent::TurnItemUpdated { item, .. } => serde_json::to_value(&**item).ok(),
            _ => None,
        })
        .collect();
    rows.retain(|row| row["type"] == "command_execution" && row["status"] == "interrupted");
    let mut commands: Vec<_> = { rows.iter() }
        .map(|row| row["input"].as_str().unwrap())
        .collect();
    commands.sort_unstable();
    commands.dedup();
    assert_eq!(commands, ["run first", "run second"]);
    assert!(!play.runtime.has_background_work(None).await);
    assert!(woken(&mut play).is_empty());
}

// 5927
#[tokio::test]
async fn a_tool_that_waits_ends_with_its_turn_and_a_monitor_does_not() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let wait = |id: &str, status: &str| {
        json!({
            "type": "mcpToolCall", "id": id, "server": "t3-code", "tool": "t3_thread_wait",
            "status": status, "arguments": { "threadId": id },
            "result": { "content": [{ "type": "text", "text": "idle" }] },
        })
    };
    let monitor = |status: &str| {
        json!({
            "type": "dynamicToolCall", "id": "monitor", "namespace": "grok", "tool": "monitor",
            "status": status, "arguments": { "persistent": true, "command": "tail -f" },
        })
    };
    for item in [wait("done", "inProgress"), wait("open", "inProgress")] {
        play.begins_item(ROOT.0, ROOT.1, item).await;
    }
    play.item(ROOT.0, ROOT.1, wait("done", "completed")).await;
    play.begins_item(ROOT.0, ROOT.1, monitor("inProgress"))
        .await;
    completes(&mut play).await;
    let rows = play.rows("dynamic_tool").await;
    let states = |id: &str| -> Vec<Value> {
        { rows.iter() }
            .filter(|row| row["nativeItemRef"]["nativeId"] == id)
            .map(|row| row["status"].clone())
            .collect()
    };
    assert_eq!(states("done"), ["running", "completed"]);
    assert_eq!(states("open"), ["running", "cancelled"]);
    assert_eq!(states("monitor"), ["running"]);
    assert!(play.runtime.has_background_work(None).await);
    play.item(ROOT.0, ROOT.1, monitor("completed")).await;
    let rows = play.latest("dynamic_tool").await;
    assert_eq!(rows.last().unwrap()["status"], "completed");
    assert!(!play.runtime.has_background_work(None).await);
}
