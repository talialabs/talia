//! `orchestration.searchThread` and `searchThreadStream`.

use anyhow::Result;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest};

use crate::fixture::Server;

const UNARY: &str = "orchestration.searchThread";
const STREAM: &str = "orchestration.searchThreadStream";

fn recorded() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/thread-find.json"
    ))?)
}

async fn frames(server: &Server, request: &Value) -> Result<Vec<Value>, RpcError> {
    let mut frames: Vec<Value> = Vec::new();
    let request = RpcRequest::local(STREAM, request.clone());
    server.app.rpc.stream(request, &mut frames).await?;
    Ok(frames)
}

/// As text: the order of the keys counts too.
fn texts(frames: &[Value]) -> Vec<String> {
    frames.iter().map(talia_json::stringify).collect()
}

#[tokio::test]
async fn find_answers_as_upstream() -> Result<()> {
    let recorded = recorded()?;
    let provider = serde_json::from_value(recorded["provider"].clone())?;
    let server = Server::with_providers(&recorded["tables"], 0, vec![provider]).await?;
    let cases = recorded["cases"].as_array().cloned().unwrap_or_default();
    assert!(!cases.is_empty(), "nothing was recorded");
    let mut different = Vec::new();
    for case in &cases {
        let request = &case["request"];
        if let Some(tag) = case["error"].as_str() {
            let answer = frames(&server, request).await;
            let cause = match &answer {
                Err(RpcError::Fail(error)) => error["cause"]["cause"]["name"].as_str(),
                _ => None,
            };
            if cause != Some(tag) {
                different.push(format!("{request}: {answer:?}, upstream fails with {tag}"));
            }
            continue;
        }
        let theirs = texts(case["frames"].as_array().map_or(&[][..], Vec::as_slice));
        let ours = texts(&frames(&server, request).await?);
        // Upstream answers a query it has already counted in one frame; here
        // the first match is sent again.
        let same = match case["fresh"].as_bool() {
            Some(true) => ours == theirs,
            _ => ours.last() == theirs.last(),
        };
        if !same {
            different.push(format!("{request}:\n  {ours:?}\n  {theirs:?}"));
        }
        let last = server
            .app
            .rpc
            .call(RpcRequest::local(UNARY, request.clone()))
            .await?;
        if Some(&talia_json::stringify(&last)) != theirs.last() {
            different.push(format!("{request}: the unary answer {last}"));
        }
    }
    assert!(
        different.is_empty(),
        "{} of {} differ:\n{}",
        different.len(),
        cases.len(),
        different[..different.len().min(8)].join("\n")
    );
    Ok(())
}

#[tokio::test]
async fn a_changed_thread_is_read_again() -> Result<()> {
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let request = json!({ "threadId": "thread:auth", "query": "pineapple", "skills": [] });
    let before = frames(&server, &request).await?;
    assert_eq!(
        before.last().map(|last| &last["totalMatches"]),
        Some(&json!(0))
    );
    server
        .write(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = json_set(payload_json, '$.text', 'a pineapple')
             WHERE turn_item_id = 'item:1';
             INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
               stream_version, event_type, occurred_at, actor_kind, payload_json,
               metadata_json, application_event_version)
             VALUES ('event:later', 'thread', 'thread:auth', 1000, 'turn-item.updated',
               '2026-09-28T00:00:00.000Z', 'server', '{}', '{}', 2);",
        )
        .await?;
    let after = frames(&server, &request).await?;
    assert_eq!(
        after.last().map(|last| &last["totalMatches"]),
        Some(&json!(1))
    );
    Ok(())
}
