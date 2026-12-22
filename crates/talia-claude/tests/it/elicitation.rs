//! What a yes to an MCP server's question sends, compared with
//! `tests/fixtures/elicitation.json`.

use serde_json::{Value, json};
use talia_claude::elicitation::{acceptance, offers_session};
use talia_claude_cli::ElicitationRequest;

#[test]
fn a_yes_and_a_choice_for_the_session_are_upstreams() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/elicitation.json")).unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let asked = &case["request"];
        let request: ElicitationRequest = serde_json::from_value(json!({
            "mcp_server_name": "s",
            "message": "m",
            "mode": asked["mode"],
            "url": asked["url"],
            "requested_schema": asked["requestedSchema"],
        }))
        .unwrap();
        let answer = acceptance(&request)
            .map(|content| json!({ "action": "accept", "content": content }));
        assert_eq!(json!(answer), case["acceptance"], "{asked}");
        assert_eq!(json!(offers_session(&request)), case["session"], "{asked}");
    }
}
