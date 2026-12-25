use serde_json::{Value, json};

use super::*;

#[test]
fn a_server_has_the_name_the_web_app_shows() {
    let expected: Vec<(String, String)> = serde_json::from_str(include_str!(
        "../../tests/upstream/expected/mcp_sign_in.json"
    ))
    .expect("expected");
    assert!(expected.len() > 10);
    for (server, shown) in expected {
        assert_eq!(display_name(&server), shown, "{server:?}");
    }
}

fn item(notice: &Value) -> TurnItem {
    serde_json::from_value(json!({
        "id": "item-1",
        "threadId": "thread-1",
        "providerThreadId": "provider-1",
        "type": "system_notice",
        "updatedAt": "2026-07-27T10:00:00.000Z",
        "mcpSignIn": notice,
    }))
    .expect("an item")
}

#[test]
fn only_a_notice_that_asks_is_a_card() {
    let (asked, requested) =
        read(&item(&json!({"server": "logs", "requested": true}))).expect("asked");
    assert_eq!(
        (asked.thread.as_str(), asked.provider_thread.as_str()),
        ("thread-1", "provider-1")
    );
    assert_eq!(asked.at, time::millis("2026-07-27T10:00:00.000Z").unwrap());
    assert!(requested);
    let warned = read(&item(&json!({"server": "logs"})));
    assert_eq!(warned, Some((asked, false)));
    assert_eq!(read(&item(&Value::Null)), None);
    let mut agentless = item(&json!({"server": "logs", "requested": true}));
    agentless.provider_thread_id = None;
    assert_eq!(read(&agentless), None);
}

#[test]
fn the_address_goes_into_one_request_and_is_not_printed() {
    let (asked, _) = read(&item(&json!({"server": "logs", "requested": true}))).expect("asked");
    assert!(asked.complete("  ").is_none());
    assert!(asked.complete(&"a".repeat(CALLBACK_MAX + 1)).is_none());
    let call = asked
        .complete(" http://127.0.0.1:1/callback?code=hunter2 \n")
        .expect("a call");
    assert_eq!(
        call.payload,
        json!({
            "threadId": "thread-1",
            "providerThreadId": "provider-1",
            "server": "logs",
            "callbackUrl": "http://127.0.0.1:1/callback?code=hunter2",
        })
    );
    assert!(!call.asks_again());
    assert!(!format!("{call:?}").contains("hunter2"));
}

#[test]
fn another_client_has_signed_in_only_through_the_gateway() {
    let listed = |enabled: bool, sign_in: &str| {
        Gateway::read(&json!({"enabled": enabled, "servers": [
            {"name": "logs", "summary": "https://logs.example/mcp", "signIn": sign_in},
        ]}))
    };
    assert!(listed(true, "signed-in").signed_in("logs"));
    assert!(!listed(false, "signed-in").signed_in("logs"));
    assert!(!listed(true, "signed-out").signed_in("logs"));
    assert!(!listed(true, "signed-in").signed_in("other"));
    assert_eq!(
        listed(true, "signed-out").summary("logs"),
        Some("https://logs.example/mcp")
    );
}
