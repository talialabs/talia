use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/upstream/expected/handoff_request.json"
    ))
    .expect("expected")
}

#[test]
fn a_card_reads_as_the_web_apps() {
    let cards = expected()["cards"].as_array().expect("cards").clone();
    assert_eq!(cards.len(), 16);
    for card in cards {
        let item: TurnItem = serde_json::from_value(card["item"].clone()).expect("an item");
        let state = read(&item, card["local"] == true).expect("a request").state;
        let shown = &card["shown"];
        assert_eq!(
            state == State::Pending,
            shown["kind"] == "pending",
            "{card}"
        );
        let words = shown["label"].as_str().unwrap_or_default();
        assert_eq!(state.outcome(), words, "{card}");
    }
    let later = serde_json::from_value::<TurnItem>(json!({"handoffStatus": "held"}));
    assert_eq!(read(&later.expect("an item"), true), None);
}

#[test]
fn the_card_starts_on_the_same_machine() {
    let expected = expected();
    let options = Options::read(&json!({"options": expected["options"]}));
    assert_eq!(options.targets.len(), 3);
    for wanted in expected["targets"].as_array().expect("targets") {
        let target = options.target(wanted[0].as_str());
        assert_eq!(
            target.map(|target| target.id.as_str()),
            wanted[1].as_str(),
            "{wanted}"
        );
    }
    assert_eq!(options.targets[1].line(), ": It is offline.");
    assert_eq!(options.targets[2].line(), "");
}

#[test]
fn a_move_names_the_request_and_the_project_only_when_one_is_chosen() {
    assert_eq!(
        start("thread-1", "item-1", "studio", None).payload,
        json!({"threadId": "thread-1", "environmentId": "studio", "turnItemId": "item-1"})
    );
    assert_eq!(
        start("thread-1", "item-1", "studio", Some("p")).payload["projectId"],
        "p"
    );
    assert!(!start("thread-1", "item-1", "studio", None).asks_again());
    assert_eq!(
        cancel("thread-1", "item-1").payload,
        json!({"threadId": "thread-1", "turnItemId": "item-1"})
    );
}

#[test]
fn only_a_session_that_runs_agents_may_move() {
    let session = |key: &str, held: &str| json!({ "authenticated": true, key: [held] });
    assert!(may_move(&session("scopes", "orchestration:operate")));
    assert!(!may_move(&session("scopes", "orchestration:read")));
    let mut both = session("scopes", "orchestration:operate");
    both["permissions"] = json!([]);
    assert!(!may_move(&both));
    assert!(!may_move(&json!({ "authenticated": false })));
}
