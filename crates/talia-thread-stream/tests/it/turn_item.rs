//! `getTurnItem` against what upstream's own handler answers over the rows of
//! the stream's fixtures (`upstream/make-turn-item-fixtures.mjs`).

use std::fmt::Write as _;
use std::sync::Arc;

use serde_json::Value;
use sha2::{Digest, Sha256};
use talia_app::{RpcError, RpcRequest, Unary as _};
use talia_thread_stream::GetTurnItem;

use crate::support::{database, difference};

/// A long string as the recordings write it.
const LONG: usize = 2000;

fn condense(value: &mut Value) {
    match value {
        Value::String(text) if text.len() > LONG => {
            let mut digest = String::new();
            for byte in Sha256::digest(text.as_bytes()) {
                let _ = write!(digest, "{byte:02x}");
            }
            *text = format!("<long {} {digest}>", text.len());
        }
        Value::Array(items) => items.iter_mut().for_each(condense),
        Value::Object(object) => object.values_mut().for_each(condense),
        _ => {}
    }
}

async fn check(name: &str, fixture: &str, recording: &str) -> anyhow::Result<()> {
    let fixture: Value = talia_json::from_str(fixture)?;
    let recording: Value = talia_json::from_str(recording)?;
    let (_directory, store) = database(&fixture["rows"]).await?;
    let store = Arc::new(store);
    let method = GetTurnItem::new(Arc::clone(&store));
    let cases = recording["cases"].as_array().cloned().unwrap_or_default();
    anyhow::ensure!(!cases.is_empty(), "{name} has no cases");
    let mut failures = Vec::new();
    for (number, case) in cases.iter().enumerate() {
        // A change to the rows, before this case and those after it.
        if let Some(change) = case["sql"].as_str() {
            let change = change.to_owned();
            let thread = case["input"]["threadId"].as_str().map(str::to_owned);
            store
                .write(move |tx| {
                    tx.execute(&change, [thread])?;
                    Ok::<_, talia_store::Error>(())
                })
                .await?;
        }
        let request = RpcRequest::local("orchestration.getTurnItem", case["input"].clone());
        let mut actual = match method.call(request).await {
            Ok(result) => result,
            Err(RpcError::Fail(error)) => error,
            Err(error) => anyhow::bail!("{name} {}: {error}", case["input"]),
        };
        condense(&mut actual);
        let expected: Value = talia_json::from_str(case["answer"].as_str().unwrap_or_default())?;
        if let Some(found) = difference(&expected, &actual, "result") {
            failures.push(format!("{name} #{number} {}: {found}", case["input"]));
        }
    }
    store.close().await;
    anyhow::ensure!(
        failures.is_empty(),
        "{} of the answers differ\n{}",
        failures.len(),
        failures.join("\n")
    );
    Ok(())
}

macro_rules! recordings {
    ($($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() -> anyhow::Result<()> {
                check(
                    stringify!($name),
                    include_str!(concat!("../fixtures/", stringify!($name), ".json")),
                    include_str!(concat!("../turn_item/", stringify!($name), ".json")),
                )
                .await
            }
        )*
    };
}

recordings!(
    kiro_fork_from_turn,
    subagent_v2,
    syn_bulky,
    todo_list,
    web_search,
);

/// The client says that the output is no longer available.
#[tokio::test]
async fn an_item_whose_output_was_deleted_is_answered_as_none() -> anyhow::Result<()> {
    let fixture: Value = talia_json::from_str(include_str!("../fixtures/syn_bulky.json"))?;
    let (_directory, store) = database(&fixture["rows"]).await?;
    let store = Arc::new(store);
    let (thread, item) = store
        .write(|tx| {
            let sql = "UPDATE orchestration_v2_projection_turn_items
                SET payload_json = json_set(payload_json, '$.outputExpired', json('true'))
                WHERE rowid = (SELECT MIN(rowid) FROM orchestration_v2_projection_turn_items
                  WHERE type = 'dynamic_tool')
                RETURNING thread_id, turn_item_id";
            let row = tx.query_row(sql, [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            Ok::<_, talia_store::Error>(row)
        })
        .await?;
    let input = serde_json::json!({ "threadId": thread, "itemId": item });
    let method = GetTurnItem::new(Arc::clone(&store));
    let request = RpcRequest::local("orchestration.getTurnItem", input);
    let answer = method.call(request).await;
    assert_eq!(answer.ok(), Some(serde_json::json!({ "item": null })));
    store.close().await;
    Ok(())
}
