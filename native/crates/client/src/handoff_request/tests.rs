use serde_json::{Value, json};

use super::*;
use crate::handoff::{Known, WithRepository};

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
    let all = targets(&json!({"options": expected["options"]})).expect("machines");
    assert_eq!(all.len(), 3);
    for wanted in expected["targets"].as_array().expect("targets") {
        let found = target(&all, wanted[0].as_str());
        assert_eq!(
            found.map(|target| target.environment_id.as_str()),
            wanted[1].as_str(),
            "{wanted}"
        );
    }
    assert_eq!(line(&all[1]), ": It is offline.");
    assert_eq!(line(&all[2]), "");
}

#[test]
fn a_thread_goes_into_the_same_projects() {
    let expected = expected();
    let there = expected["there"].as_array().expect("projects");
    let there: Vec<WithRepository> = { there.iter() }
        .map(|one| {
            let key = one["repositoryIdentity"]["canonicalKey"].as_str();
            let project = serde_json::from_value(one.clone()).expect("a project");
            (project, key.map(str::to_owned))
        })
        .collect();
    let cases = expected["projects"].as_array().expect("cases");
    assert_eq!(cases.len(), 64);
    for case in cases {
        let case: Value = serde_json::from_str(case.as_str().expect("a case")).expect("a case");
        let target: Target = serde_json::from_value(json!({
            "environmentId": "c", "reason": "Choose.", "projectSelectionRequired": true,
            "projectChoices": case["projectChoices"],
        }))
        .expect("a machine");
        let machines = (case["known"] == true).then(|| ("c".to_owned(), there.clone()));
        let known = Known {
            repository: case["key"].as_str().map(str::to_owned),
            machines: machines.into_iter().collect(),
        };
        let offered: Vec<&str> = target
            .projects(&known)
            .into_iter()
            .map(|one| one.id.as_str())
            .collect();
        assert_eq!(json!(offered), case["shown"]["offered"], "{case}");
        let project = target.project(&known, case["picked"].as_str());
        let project = project.map(|one| one.id.as_str());
        assert_eq!(json!(project), case["shown"]["project"], "{case}");
    }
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
