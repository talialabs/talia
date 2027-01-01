//! `orchestration.searchThreads` and an agent's search.

use anyhow::Result;
use serde_json::{Map, Value, json};
use talia_app::{RpcError, RpcRequest};
use talia_kernel::{ThreadHit, ThreadHitSource};
use talia_model::ProjectId;

use crate::fixture::Server;

const METHOD: &str = "orchestration.searchThreads";

fn recorded() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/search.json"
    ))?)
}

async fn server(recorded: &Value) -> Result<Server> {
    let now = recorded["now"].as_i64().unwrap_or_default();
    Server::new(&recorded["tables"], now).await
}

fn assert_none(different: &[String], of: usize) {
    assert!(of > 0, "nothing was recorded");
    assert!(
        different.is_empty(),
        "{} of {of} differ:\n{}",
        different.len(),
        different[..different.len().min(12)].join("\n")
    );
}

#[tokio::test]
async fn a_client_search_answers_as_upstream() -> Result<()> {
    let recorded = recorded()?;
    let server = server(&recorded).await?;
    let cases = recorded["client"].as_array().cloned().unwrap_or_default();
    let mut different = Vec::new();
    for case in &cases {
        let request = RpcRequest::local(METHOD, case["request"].clone());
        let mut ours = server.app.rpc.call(request).await?;
        if let Some(threads) = ours.get_mut("threads").and_then(Value::as_array_mut) {
            *threads = threads.iter().map(|row| row["id"].clone()).collect();
        }
        // As text: the order of the keys counts too.
        let ours = talia_json::stringify(&ours);
        let theirs = talia_json::stringify(&case["expected"]);
        if ours != theirs {
            different.push(format!("{}:\n  {ours:?}\n  {theirs:?}", case["request"]));
        }
    }
    assert_none(&different, cases.len());
    Ok(())
}

/// A hit as `t3_thread_search` answers it.
fn hit(hit: ThreadHit) -> Value {
    let mut out = Map::new();
    out.insert("threadId".to_owned(), json!(hit.thread_id));
    out.insert("projectId".to_owned(), json!(hit.project_id));
    out.insert("title".to_owned(), hit.title.into());
    match hit.source {
        ThreadHitSource::Title => {
            out.insert("source".to_owned(), "title".into());
        }
        ThreadHitSource::Message {
            from_user,
            snippet,
            message_created_at,
        } => {
            let source = if from_user { "user" } else { "assistant" };
            out.insert("source".to_owned(), source.into());
            out.insert("snippet".to_owned(), snippet.into());
            out.insert("messageCreatedAt".to_owned(), json!(message_created_at));
        }
    }
    Value::Object(out)
}

#[tokio::test]
async fn an_agent_search_answers_as_upstream() -> Result<()> {
    let recorded = recorded()?;
    let server = server(&recorded).await?;
    let search = server.search()?;
    let cases = recorded["agent"].as_array().cloned().unwrap_or_default();
    let mut different = Vec::new();
    for case in &cases {
        let request = &case["request"];
        let project = match request["projectId"].as_str() {
            Some(id) => Some(ProjectId::new(id)?),
            None => None,
        };
        let hits = search
            .search_threads(
                request["query"].as_str().unwrap_or_default(),
                request["limit"].as_u64(),
                project.as_ref(),
            )
            .await
            .map_err(|error| anyhow::anyhow!("{error}"));
        let ours: Value = hits?.into_iter().map(hit).collect();
        if ours != case["expected"] {
            different.push(format!("{request}:\n  {ours}\n  {}", case["expected"]));
        }
    }
    assert_none(&different, cases.len());
    Ok(())
}

/// A client that knows what a retry sent again does not show it, so nothing leads there. This is
/// what upstream's redesign does (`ThreadSearch.ts`); the pinned one does not store it.
#[tokio::test]
async fn what_a_retry_sent_again_is_not_found() -> Result<()> {
    let recorded = recorded()?;
    let server = server(&recorded).await?;
    let found = async || -> Result<Value> {
        let request = RpcRequest::local(METHOD, json!({ "query": "token refresh" }));
        let found = server.app.rpc.call(request).await?;
        let matches = found["matches"].as_array().cloned().unwrap_or_default();
        Ok(matches.iter().map(|one| one["messageId"].clone()).collect())
    };
    assert_eq!(found().await?, json!(["message:3"]));
    server
        .write(
            "UPDATE orchestration_v2_projection_messages
             SET payload_json = json_set(payload_json, '$.retryOfRunId', 'run:before')
             WHERE message_id = 'message:3';",
        )
        .await?;
    assert_eq!(found().await?, json!([]));
    Ok(())
}

#[tokio::test]
async fn input_the_contract_refuses_dies() -> Result<()> {
    let recorded = recorded()?;
    let server = server(&recorded).await?;
    for payload in [
        json!({ "query": "a" }),
        json!({ "query": "  a  " }),
        json!({ "query": "a".repeat(201) }),
        json!({ "query": "auth", "limit": 0 }),
        json!({ "query": "auth", "limit": 51 }),
        json!({}),
    ] {
        let request = RpcRequest::local(METHOD, payload.clone());
        let answer = server.app.rpc.call(request).await;
        assert!(
            matches!(answer, Err(RpcError::Die(_))),
            "{payload}: {answer:?}"
        );
    }
    Ok(())
}
