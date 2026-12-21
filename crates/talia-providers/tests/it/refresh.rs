//! Refreshing, settings changes and the config stream.

use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::{Value, json};
use talia_app::{ClientSession, ConfigPart, RpcError, RpcRequest, Unary};
use talia_prims::ManualClock;
use talia_providers::{Config, Providers, REFRESH, Refresh, Source, Timeouts};

use crate::machine::Machine;

const NOW: i64 = 1_800_000_000_000;

/// A machine with one Claude, `claudeAgent` on the `PATH`, and the rest off.
fn one_claude() -> (Machine, Arc<Providers>) {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let providers = machine.providers(&Arc::new(ManualClock::at(NOW)), Timeouts::default());
    (machine, providers)
}

fn claude(list: &[Value]) -> &Value {
    list.iter()
        .find(|provider| provider["instanceId"] == "claudeAgent")
        .expect("there is a built-in Claude instance")
}

async fn refresh(providers: &Arc<Providers>, payload: Value) -> Result<Vec<Value>, RpcError> {
    let providers = Arc::clone(providers);
    let source: Source = Arc::new(move || Arc::clone(&providers));
    let answer = Refresh(source)
        .call(RpcRequest::local(REFRESH, payload))
        .await?;
    Ok(answer["providers"]
        .as_array()
        .expect("the answer lists providers")
        .clone())
}

#[tokio::test]
async fn refreshes_at_the_same_time_share_one_check() {
    let (machine, providers) = one_claude();
    assert_eq!(claude(&providers.current())["installed"], false);
    let (first, second) = tokio::join!(
        providers.refresh(None),
        providers.refresh(Some("claudeAgent"))
    );
    assert_eq!(claude(&first)["status"], "ready");
    assert_eq!(first, second);
    assert_eq!(machine.version_runs("claudeAgent"), 1);
    providers.refresh(Some("claudeAgent")).await;
    assert_eq!(machine.version_runs("claudeAgent"), 2);
}

#[tokio::test]
async fn the_refresh_method_answers_as_upstreams() {
    let (machine, providers) = one_claude();
    for payload in [
        json!({"limitsOnly": true}),
        json!({"modelCatalogOnly": true}),
    ] {
        assert_eq!(
            refresh(&providers, payload).await.unwrap(),
            Vec::<Value>::new()
        );
    }
    assert_eq!(machine.version_runs("claudeAgent"), 0);

    let all = refresh(&providers, json!({})).await.unwrap();
    assert_eq!(all, providers.current());
    assert_eq!(claude(&all)["models"].as_array().unwrap().len(), 17);

    let omitted = refresh(&providers, json!({"omitProviders": true})).await;
    assert_eq!(omitted.unwrap(), Vec::<Value>::new());
    assert_eq!(machine.version_runs("claudeAgent"), 2);

    // For a folder: nothing is checked, and only the folder's part is sent.
    let folder = refresh(
        &providers,
        json!({"instanceId": "claudeAgent", "cwd": "/work", "workspaceSnapshotsOnDemand": true}),
    )
    .await
    .unwrap();
    assert_eq!(machine.version_runs("claudeAgent"), 2);
    assert_eq!(folder.len(), 1);
    assert_eq!(folder[0]["instanceId"], "claudeAgent");
    for key in ["models", "slashCommands", "skills", "workspaceSnapshots"] {
        assert_eq!(folder[0][key], json!([]), "{key}");
    }
}

/// A check that fails after one that succeeded keeps what was offered.
#[tokio::test]
async fn one_failed_check_keeps_the_models() {
    let (machine, providers) = one_claude();
    let ready = providers.refresh(None).await;
    let case = machine.root.join("cases/claudeAgent");
    std::fs::write(case.join("init-exit"), "1").unwrap();
    let failed = providers.refresh(None).await;
    let (ready, failed) = (claude(&ready), claude(&failed));
    assert_eq!(failed["status"], "warning");
    assert_eq!(failed["modelsRetained"], true);
    assert_eq!(failed["models"].as_array().unwrap().len(), 17);
    assert_eq!(ready["modelsRetained"], Value::Null);
    // The second failure in a row is believed; the models stay listed.
    let again = providers.refresh(None).await;
    assert_eq!(claude(&again)["models"].as_array().unwrap().len(), 17);
}

#[tokio::test]
async fn the_stream_sends_the_list_when_it_changes() {
    let (machine, providers) = one_claude();
    let shared = Arc::clone(&providers);
    let part = Config(Arc::new(move || Arc::clone(&shared)));
    let session = ClientSession::default();
    let mut events = part.events(&session, &Value::Null);
    assert_eq!(
        part.current(&session, &Value::Null)["providers"],
        Value::from(providers.current())
    );

    providers.refresh(None).await;
    let event = events.next().await.expect("the stream stays open");
    assert_eq!(event["type"], "providerStatuses");
    assert_eq!(event["version"], 1);
    assert_eq!(
        event["payload"]["providers"],
        Value::from(providers.current())
    );

    // A setting that turns Claude off is checked and sent.
    machine.configure(|instances| {
        instances.retain(|_, entry| entry["driver"] != "claudeAgent");
        instances.insert(
            "claudeAgent".into(),
            json!({"driver": "claudeAgent", "enabled": false}),
        );
    });
    // Someone reads the list before the providers hear of the change.
    assert_eq!(claude(&providers.current())["status"], "disabled");
    providers.settings_changed().await;
    let event = events.next().await.expect("the stream stays open");
    let list = event["payload"]["providers"].as_array().unwrap();
    assert_eq!(claude(list)["status"], "disabled");
}
