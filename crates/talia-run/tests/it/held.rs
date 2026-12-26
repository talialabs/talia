//! The database takes no writes for a while after a run has ended, and a subagent
//! that outlived it goes on meanwhile (upstream #65778).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::Subagent;

use crate::upstream::Play;

const FULL: i32 = 13;
const CONSTRAINT: i32 = 19;
/// Of the scenario: the subagent begins, and what ends the run around it.
const BEGINS: usize = 7;
const RUN_ENDS: std::ops::Range<usize> = 0..12;

/// A run that has ended, with a subagent still at work.
async fn outlived() -> Play {
    let mut play = Play::begin("died-after-the-end", Arc::new(|_, _| None)).await;
    for index in RUN_ENDS {
        let step = play.at(index);
        play.step(&step).await;
        play.world.pass(0).await;
    }
    assert_eq!(play.world.status(), "completed");
    assert_eq!(subagent(&play), "running");
    play
}

fn subagent(play: &Play) -> &'static str {
    let row: Subagent = play.world.payload("subagent", "node:talia:subagent");
    let status = json!(row.status);
    ["running", "completed", "interrupted"]
        .into_iter()
        .find(|name| status == *name)
        .unwrap()
}

fn with_status(play: &Play, status: &str, completed_at: Value) -> Value {
    let mut step = play.at(BEGINS);
    step["emit"]["subagent"]["status"] = json!(status);
    step["emit"]["subagent"]["completedAt"] = completed_at;
    step
}

const LATER: &str = "1970-01-01T00:00:05.000Z";

#[tokio::test]
async fn an_end_is_stored_once_the_disk_has_room_again() {
    let mut play = outlived().await;
    play.world.refuse_writes(Some(FULL));
    let end = with_status(&play, "completed", json!(LATER));
    play.step(&end).await;
    play.world.pass(60_000).await;
    assert_eq!(subagent(&play), "running");
    play.world.refuse_writes(None);
    play.world.pass(30_000).await;
    assert_eq!(subagent(&play), "completed");
}

#[tokio::test]
async fn a_write_that_never_succeeds_is_passed_over() {
    let mut play = outlived().await;
    play.world.refuse_writes(Some(CONSTRAINT));
    let again = with_status(&play, "running", Value::Null);
    play.step(&again).await;
    play.world.pass(0).await;
    play.world.refuse_writes(None);
    let end = with_status(&play, "completed", json!(LATER));
    play.step(&end).await;
    play.world.pass(0).await;
    assert_eq!(subagent(&play), "completed");
}

#[tokio::test]
async fn a_held_write_does_not_open_what_a_stop_ended_meanwhile() {
    let mut play = outlived().await;
    play.world.refuse_writes(Some(FULL));
    let again = with_status(&play, "running", Value::Null);
    play.step(&again).await;
    play.world.pass(0).await;
    play.world.refuse_writes(None);
    let mut stopped = with_status(&play, "interrupted", json!(LATER));
    let stopped = stopped["emit"]["subagent"].take();
    let event = json!({ "type": "subagent.updated", "payload": stopped });
    play.world.store(&[event]);
    play.world.pass(30_000).await;
    assert_eq!(subagent(&play), "interrupted");
}

#[tokio::test]
async fn a_stopping_server_does_not_wait_for_the_disk() {
    let mut play = outlived().await;
    play.world.refuse_writes(Some(FULL));
    let end = with_status(&play, "completed", json!(LATER));
    play.step(&end).await;
    play.world.pass(0).await;
    for (_, stop) in &play.app.stop {
        stop().await.unwrap();
    }
    assert_eq!(subagent(&play), "running");
}
