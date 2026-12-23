use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    let words = include_str!("../../tests/upstream/expected/link_request.json");
    serde_json::from_str(words).expect("the recorded answers")
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

#[test]
fn an_address_leads_where_the_web_app_says() {
    let all = list(&expected()["destinations"]);
    assert_eq!(all.len(), 12);
    for one in all {
        let (address, leads) = (one[0].as_str().unwrap(), one[1].as_str().unwrap());
        assert_eq!(destination(address), leads, "{address}");
    }
}

#[test]
fn a_card_reads_as_the_web_apps_does() {
    let all = list(&expected()["cards"]);
    assert_eq!(all.len(), 160);
    for one in all {
        let mut item = one["item"].clone();
        item["id"] = "item".into();
        item["threadId"] = "thread".into();
        item["type"] = "link_request".into();
        item["ordinal"] = 1.into();
        item["status"] = "waiting".into();
        let item: TurnItem = serde_json::from_value(item).expect("an item");
        let asked = read(&item, one["local"] == true).expect("a card");
        match one["shown"]["kind"].as_str().unwrap() {
            "pending" => assert_eq!(asked.state, State::Pending),
            _ => {
                // The recorded line names the access by itself: the picker names it.
                let mut label = one["shown"]["label"].as_str().unwrap().to_owned();
                label = label.replace("· full-access", "· Full access");
                assert_eq!(asked.state.outcome(), label, "{}", one["item"]);
            }
        }
    }
}

#[test]
fn what_answers_it_is_what_the_web_app_sends() {
    let all = list(&expected()["answers"]);
    assert_eq!(all.len(), 4);
    for one in all {
        let (answer, sent) = (&one[0], &one[1]);
        let call = match answer["type"].as_str().unwrap() {
            "decline" => Some(decline("thread", "item")),
            _ => link(
                "thread",
                "item",
                None,
                answer["target"]["url"].as_str().unwrap(),
                answer["access"].as_str().unwrap(),
                answer["pairingCode"].as_str().unwrap(),
            ),
        };
        assert_eq!(call.map_or(Value::Null, |call| call.payload), *sent);
    }
}

#[test]
fn the_machine_the_agent_named_goes_along() {
    let call = link(
        "thread",
        "item",
        Some("studio"),
        "https://box",
        "auto",
        "PAIR",
    )
    .expect("both are there");
    assert_eq!(call.payload["answer"]["environmentId"], json!("studio"));
}

#[test]
fn a_pairing_code_is_not_printed_and_its_request_is_not_sent_again() {
    let call = link(
        "thread",
        "item",
        None,
        "https://box.example",
        "auto",
        "PAIR-CODE-1",
    )
    .expect("both are there");
    assert_eq!(call.payload["answer"]["pairingCode"], json!("PAIR-CODE-1"));
    assert!(!format!("{call:?}").contains("PAIR-CODE-1"));
    assert!(!call.asks_again());
}

#[test]
fn only_a_session_that_manages_access_may_answer() {
    let session = |key: &str, held: &str| json!({ "authenticated": true, key: [held] });
    assert!(may_answer(&session("scopes", "access:write")));
    assert!(!may_answer(&session("scopes", "orchestration:operate")));
    // Where the server names permissions, those count and the scopes do not.
    let mut both = session("scopes", "access:write");
    both["permissions"] = json!([]);
    assert!(!may_answer(&both));
    assert!(!may_answer(
        &json!({ "authenticated": false, "scopes": ["access:write"] })
    ));
}

#[test]
fn a_reason_of_the_server_is_told_in_a_sentence() {
    let refused = json!({"_tag": "PeerLinkRequestError", "reason": "not_found"});
    assert_eq!(
        failure(&refused.to_string()),
        Some("This link request no longer exists.")
    );
    assert_eq!(failure(r#"{"reason":"newer"}"#), None);
    assert_eq!(failure("not JSON"), None);
}
