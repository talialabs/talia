//! When the app of an MCP call is read, and what is left of one that is not.
//! What the rows and the requests of apps say is compared with upstream by
//! `parity/run 76-codex-mcp-apps`.

use std::path::Path;

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2TurnItemStatus as Status;
use talia_model::{ProviderTurnId, TurnItem};
use talia_provider::*;

use crate::play::Play;

const HTML: &str = "<!doctype html><p>card</p>";

async fn at_work(home: &Path) -> (Play, ProviderTurnId) {
    let mut play = Play::with(home, |_| {}).await;
    let turn = play.start("show it", "t1").await;
    (play, turn)
}

async fn calls(play: &mut Play, id: &str) {
    let call = json!({
        "type": "mcpToolCall", "id": id, "server": "walk", "tool": "show",
        "status": "completed", "arguments": {},
        "mcpAppUi": { "resourceUri": "ui://walk/card" },
        "result": { "content": [], "structuredContent": null }, "error": null,
    });
    play.item("native", "t1", call).await;
}

/// The next read of a document; its answer is for later.
async fn read(play: &mut Play) -> Value {
    play.codex.asked("mcpServer/resource/read").await
}

async fn answer(play: &mut Play, id: Value) {
    let contents = json!([{
        "uri": "ui://walk/card", "mimeType": "text/html;profile=mcp-app", "text": HTML,
    }]);
    play.codex
        .say(json!({ "id": id, "result": { "contents": contents } }))
        .await;
}

/// The next tool row, and the attachment its app is kept as.
async fn row(play: &mut Play) -> (Status, Option<String>) {
    let mut found = None;
    play.until(|event| {
        let AdapterEvent::TurnItemUpdated { item, .. } = event else {
            return false;
        };
        let TurnItem::DynamicTool(row) = &**item else {
            return false;
        };
        let output = row.output.clone().flatten().unwrap_or_default();
        let app = output["t3McpApp"]["attachmentId"].as_str();
        found = Some((row.status, app.map(str::to_owned)));
        true
    })
    .await;
    found.unwrap()
}

fn kept(home: &Path) -> usize {
    std::fs::read_dir(home.join("attachments")).map_or(0, Iterator::count)
}

#[tokio::test]
async fn apps_read_after_their_turn_are_shown_and_waited_for() {
    let home = tempfile::tempdir().unwrap();
    let (mut play, _) = at_work(home.path()).await;
    calls(&mut play, "one").await;
    let first = read(&mut play).await;
    calls(&mut play, "two").await;
    let second = read(&mut play).await;
    play.ends("native", "t1", "completed", Value::Null).await;
    assert!(play.runtime.has_background_work(None).await);

    // Each is shown as soon as it is read, whatever the order of the calls.
    answer(&mut play, second).await;
    let (status, two) = row(&mut play).await;
    assert_eq!(status, Status::Completed);
    assert!(play.runtime.has_background_work(None).await);
    answer(&mut play, first).await;
    let (_, one) = row(&mut play).await;
    assert!(one.is_some() && two.is_some() && one != two);
    assert!(!play.runtime.has_background_work(None).await);
    assert_eq!(kept(home.path()), 2);
}

#[tokio::test]
async fn a_turn_that_is_cut_short_keeps_a_plain_row_and_no_document() {
    let home = tempfile::tempdir().unwrap();
    let (mut play, _) = at_work(home.path()).await;
    calls(&mut play, "one").await;
    let asked = read(&mut play).await;
    play.ends("native", "t1", "interrupted", Value::Null).await;
    assert_eq!(row(&mut play).await, (Status::Completed, None));
    assert!(!play.runtime.has_background_work(None).await);

    answer(&mut play, asked).await;
    play.passes(1).await;
    assert_eq!(kept(home.path()), 0);
}

#[tokio::test]
async fn a_read_that_hangs_is_given_up() {
    let home = tempfile::tempdir().unwrap();
    let (mut play, _) = at_work(home.path()).await;
    calls(&mut play, "one").await;
    read(&mut play).await;
    play.passes(20_000).await;
    assert_eq!(row(&mut play).await, (Status::Completed, None));
}
