//! Against what the web app's code answered for the same input (`tests/upstream/secret.mjs`).

use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    let text = include_str!("../../tests/upstream/expected/secret.json");
    serde_json::from_str(text).expect("the recorded answers")
}

fn request(item: &Value) -> Request {
    let mut item: TurnItem = serde_json::from_value(item.clone()).expect("an item");
    item.secret_status = Some("pending".to_owned());
    read(&mut item, true).expect("a request")
}

#[test]
fn a_reason_links_to_the_same_page() {
    let mut wrong = Vec::new();
    for case in expected()["reasons"].as_array().expect("cases") {
        let reason = case["reason"].as_str().expect("a reason").to_owned();
        let url = case["url"].as_str().map(str::to_owned);
        let asked = json!({"reason": reason, "url": url});
        let parts = request(&asked).reason_parts();
        let link = parts
            .link
            .map(|link| json!({"href": link.href, "host": link.host}));
        let found = json!({"before": parts.before, "link": link, "after": parts.after});
        if found != case["parts"] {
            wrong.push(format!("{reason:?} {url:?}: {found} != {}", case["parts"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_card_has_the_same_fields_and_sends_the_same() {
    for card in expected()["cards"].as_array().expect("cases") {
        let asked = request(&card["item"]);
        assert_eq!(asked.privacy_label(), card["privacy"]);
        assert_eq!(asked.privacy_note(), card["note"]);
        let inputs: Vec<Value> = (asked.inputs.iter())
            .map(|input| {
                json!({"key": input.key, "label": input.label, "placeholder": input.placeholder,
                    "secret": input.secret, "optional": input.optional})
            })
            .collect();
        assert_eq!(Value::from(inputs), card["inputs"]);
        for save in card["saves"].as_array().expect("cases") {
            let typed = save["typed"].as_array().expect("typed");
            let typed = typed.iter().map(|one| one.as_str().expect("a text"));
            let payload = asked.save("item-1", typed);
            assert_eq!(payload.unwrap_or(Value::Null), save["payload"], "{save}");
        }
        assert_eq!(asked.decline("item-1"), card["decline"]);
    }
}

#[test]
fn what_is_typed_is_not_in_the_debug_of_the_request() {
    let asked = request(&json!({"label": "A token"}));
    let payload = asked
        .save("item-1", ["hunter2"].into_iter())
        .expect("complete");
    let printed = format!("{:?}", crate::Call::change(METHOD, payload).private());
    assert!(!printed.contains("hunter2"), "{printed}");
}

#[test]
fn a_fork_cannot_answer_and_an_unknown_status_is_no_card() {
    let asked = json!({"label": "A token", "secretStatus": "pending"});
    let item = || serde_json::from_value::<TurnItem>(asked.clone()).expect("an item");
    assert!(read(&mut item(), true).expect("a request").open());
    assert!(!read(&mut item(), false).expect("a request").open());
    let mut later = item();
    later.secret_status = Some("held".to_owned());
    assert_eq!(read(&mut later, true), None);
    assert_eq!(read(&mut item(), true).expect("a request").prefix(), None);
}

#[test]
fn a_reason_of_the_server_is_told_in_a_sentence() {
    let refused = |fields: Value| failure(&fields.to_string());
    assert_eq!(
        refused(json!({"_tag": "SecretRequestError", "reason": "agent_stopped"})).as_deref(),
        Some("The agent that asked has stopped, so this secret can't be used.")
    );
    let named = json!({"reason": "reference_unreadable", "provider": "1Password"});
    assert!(refused(named).is_some_and(|said| said.contains("\"1Password\". Unlock it")));
    assert_eq!(refused(json!({"reason": "newer"})), None);
    assert_eq!(failure("not JSON"), None);
}
