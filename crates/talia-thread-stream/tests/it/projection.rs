//! `getThreadProjection` against what upstream's own handler answers over the
//! rows of the stream's fixtures (`upstream/make-projection-fixtures.mjs`).

use std::sync::Arc;

use serde_json::Value;
use talia_app::{RpcError, RpcRequest, Unary as _};
use talia_thread_stream::GetThreadProjection;

use crate::support::{database, difference};

async fn check(name: &str, fixture: &str, recording: &str) -> anyhow::Result<()> {
    let fixture: Value = talia_json::from_str(fixture)?;
    let recording: Value = talia_json::from_str(recording)?;
    let (_directory, store) = database(&fixture["rows"]).await?;
    let store = Arc::new(store);
    let method = GetThreadProjection::new(Arc::clone(&store));
    let mut failures = Vec::new();
    for case in recording["cases"].as_array().into_iter().flatten() {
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
        let request = RpcRequest::local("orchestration.getThreadProjection", case["input"].clone());
        let actual = match method.call(request).await {
            Ok(projection) => projection,
            Err(RpcError::Fail(error)) => error,
            Err(error) => anyhow::bail!("{name} {}: {error}", case["input"]),
        };
        let number = case["answer"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok());
        let expected = number
            .and_then(|number| recording["answers"][number].as_str())
            .unwrap_or_default();
        let expected: Value = talia_json::from_str(expected)?;
        if let Some(found) = difference(&expected, &actual, "projection") {
            failures.push(format!("{name} {}: {found}", case["input"]));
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
                    include_str!(concat!("../projection/", stringify!($name), ".json")),
                )
                .await
            }
        )*
    };
}

recordings!(
    kiro_fork_from_turn,
    subagent_v2,
    syn_long_turn,
    syn_many_turns,
    thread_rollback,
    todo_list,
    web_search,
);
