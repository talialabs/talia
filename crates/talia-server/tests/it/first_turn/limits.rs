//! What each Claude account has left: as its check finds it, as a turn moves
//! it, and read again on request.

use talia_contracts_rpc::ServerRefreshProvidersRpc;

use super::accounts::{config_folder, use_two_accounts};
use super::*;

/// Each account's session limit, as far as it is spent.
async fn spent(client: &mut Client, ask: Value) -> (Value, Value) {
    let listed = client.call::<ServerRefreshProvidersRpc>(ask).await;
    let listed = serde_json::to_value(listed.expect("the providers")).expect("JSON");
    let of = |id: &str| {
        let mut all = listed["providers"].as_array().expect("a list").iter();
        let one = all.find(|one| one["instanceId"] == id);
        let one = one.unwrap_or_else(|| panic!("no {id} in {listed}"));
        one["usageLimits"].clone()
    };
    (of("claude_work"), of("claude_home"))
}

/// The list as it is, without a check: a refresh for one folder is only for its
/// skills, which talia does not list per folder.
fn as_listed() -> Value {
    json!({"instanceId": "claude_work", "cwd": "/"})
}

#[tokio::test]
async fn each_account_shows_what_it_has_left_and_a_turn_moves_it() {
    let home = Home::new();
    use_two_accounts(&home);
    let work = config_folder(&home, "work");
    std::fs::create_dir_all(&work).expect("a folder");
    let usage = json!({"rate_limits_available": true, "rate_limits": {
        "five_hour": {"utilization": 42, "resets_at": "2030-01-01T00:00:00Z"},
    }});
    std::fs::write(work.join("usage.json"), talia_json::stringify(&usage)).expect("usage");
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };

    let (found, other) = spent(&mut path.client, json!({})).await;
    assert_eq!(found["windows"][0]["label"], "Session", "{found}");
    assert_eq!(found["windows"][0]["usedPercent"], 42, "{found}");
    assert_eq!(found["windows"][0]["resetsAt"], "2030-01-01T00:00:00.000Z");
    assert_eq!(other["unavailable"]["reason"], "unsupported", "{other}");

    path.create_project().await;
    path.create_on(THREAD, "claude_work").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    path.dispatch(json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": "command-spent", "threadId": THREAD, "messageId": "message-spent",
        "text": "The account is nearly spent", "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    }))
    .await;
    let run = path.run_of("spent");
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let (moved, still) = spent(&mut path.client, as_listed()).await;
    assert_eq!(moved["windows"][0]["usedPercent"], 93, "{moved}");
    assert_eq!(moved["windows"][0]["resetsAt"], "2100-01-01T00:00:00.000Z");
    // Its time can be a later one: the check at the start may end during the turn.
    for field in ["windows", "unavailable"] {
        assert_eq!(still[field], other[field], "{still}");
    }

    // Read again, the account's own answer is the newer one.
    let asked = path
        .client
        .call::<ServerRefreshProvidersRpc>(json!({"limitsOnly": true}))
        .await;
    assert!(asked.is_some(), "{}", path.client.report);
    let (read, _) = spent(&mut path.client, as_listed()).await;
    assert_eq!(read["windows"][0]["usedPercent"], 42, "{read}");
}
