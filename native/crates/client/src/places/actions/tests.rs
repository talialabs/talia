//! Against what upstream's code answered for the same input (`tests/upstream/places.mjs`).

use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    let text = include_str!("../../../tests/upstream/expected/places.json");
    serde_json::from_str(text).expect("the recorded answers")
}

fn raw(actions: &[ProjectAction]) -> Value {
    actions.iter().map(|action| action.raw.clone()).collect()
}

#[test]
fn the_same_list_is_shown() {
    let cases = &expected()["scripts"];
    for case in cases.as_array().expect("cases") {
        let own = listed(&case["own"]).expect("a list");
        let found = resolve(&case["settings"], "p", &own);
        assert_eq!(raw(&found), case["shown"], "{}", case["settings"]);
    }
}

#[test]
fn a_file_of_offers_is_read_as_upstream_reads_it() {
    let cases = &expected()["projectFiles"];
    for case in cases.as_array().expect("cases") {
        let text = case["text"].as_str().expect("a text");
        let read = read_file(text).map(|offers| {
            let offers = offers.iter();
            let offers = offers.map(|one| json!([one.name, one.command, one.icon]));
            offers.collect::<Vec<_>>()
        });
        assert_eq!(json!(read), case["scripts"], "{text:?}");
    }
}

#[test]
fn others_give_up_what_a_saved_action_claims() {
    let cases = &expected()["claimed"];
    for case in cases.as_array().expect("cases") {
        let actions = listed(&json!([case["script"].clone()])).expect("a list");
        let list = with(&actions, &case["saved"]);
        assert_eq!(
            list[0], case["left"],
            "{} {}",
            case["script"], case["saved"]
        );
        assert_eq!(list[1], case["saved"]);
    }
}

#[test]
fn an_action_is_edited_and_taken_out() {
    let actions = listed(&json!([
        {"id": "a", "name": "A", "command": "a", "runOnWorktreeCreate": true, "async": false,
         "previewUrl": "http://localhost:1"},
        {"id": "b", "name": "B", "command": "b"},
    ]))
    .expect("a list");
    let changed = edited(&actions[0].raw, "C", "c", false);
    assert_eq!(changed["previewUrl"], "http://localhost:1");
    assert_eq!(changed.get("async"), None);
    assert_eq!(with(&actions, &changed)[0], changed);
    assert_eq!(without(&actions, "a"), [actions[1].raw.clone()]);
    let settings = json!({"projectSettingsOverrides": {"p": {"defaultThreadEnvMode": "local"}}});
    let call = save(&settings, "p", &[]);
    assert_eq!(
        call.payload["patch"]["projectSettingsOverrides"]["p"],
        json!({"defaultThreadEnvMode": "local", "defaultProjectScripts": []})
    );
}

#[test]
fn an_offer_is_not_shown_twice_and_keeps_its_fields() {
    let file = offered(
        r#"{"scripts": [{"name": "Dev", "command": "run dev", "icon": "build",
            "runOnWorktreeCreate": true, "async": false, "previewUrl": "http://localhost:2"}]}"#,
    );
    let taken = listed(&json!([{"id": "x", "name": "DEV", "command": "other"}])).expect("a list");
    assert!(importable(&file, &taken).is_empty());
    assert_eq!(importable(&file, &[]).len(), 1);
    assert_eq!(
        file[0].action(&taken),
        json!({"id": "dev", "name": "Dev", "command": "run dev", "icon": "build",
            "runOnWorktreeCreate": true, "async": false, "previewUrl": "http://localhost:2",
            "autoOpenPreview": false})
    );
}
