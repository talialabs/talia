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

fn listed(value: &Value) -> Option<Vec<ProjectAction>> {
    let list = value.as_array()?;
    Some(list.iter().filter_map(ProjectAction::read).collect())
}

fn raws(actions: &[ProjectAction]) -> Vec<Value> {
    actions.iter().map(|action| action.raw.clone()).collect()
}

#[test]
fn the_same_list_is_shown() {
    let cases = &expected()["scripts"];
    for case in cases.as_array().expect("cases") {
        let own = listed(&case["own"]).expect("a list");
        let found = resolve(&case["settings"], "p", &raws(&own));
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
        let list = with(&raws(&actions), &case["saved"]);
        assert_eq!(
            list[0], case["left"],
            "{} {}",
            case["script"], case["saved"]
        );
        assert_eq!(list[1], case["saved"]);
    }
}

#[test]
fn the_menu_names_the_actions_and_picks_the_first_as_upstream_does() {
    let cases = &expected()["menus"];
    for case in cases.as_array().expect("cases") {
        let actions = listed(&case["scripts"]).expect("a list");
        let labels: Vec<String> = actions.iter().map(ProjectAction::label).collect();
        assert_eq!(json!(labels), case["labels"]);
        let found = primary(&actions, None).map(|at| actions[at].id());
        assert_eq!(json!(found), case["primary"], "{}", case["scripts"]);
    }
}

#[test]
fn the_form_builds_the_action_upstream_builds() {
    let cases = &expected()["built"];
    for case in cases.as_array().expect("cases") {
        let input = &case["input"];
        let flag = |key: &str| input[key] == true;
        let draft = Draft {
            name: "n".to_owned(),
            command: "c".to_owned(),
            setup: flag("runOnWorktreeCreate"),
            wait: flag("waitForSetup"),
            on_settle: flag("runOnSettle"),
            stop_on_settle: flag("stopOnSettle"),
            ..Draft::default()
        };
        // An edit of an action that had everything on: what is off now is taken out again.
        let before = json!({"id": "i", "name": "o", "command": "o", "icon": "play",
            "runOnWorktreeCreate": true, "async": false, "runOnSettle": true, "stopOnSettle": true});
        assert_eq!(draft.over(&before), case["script"], "{input}");
        let built = listed(&json!([case["script"]])).expect("a list");
        let again = Draft::of(&built[0]);
        assert_eq!(again.over(&case["script"]), case["script"], "{input}");
    }
}

#[test]
fn the_icon_and_the_address_are_saved_as_upstream_saves_them() {
    let cases = &expected()["served"];
    for case in cases.as_array().expect("cases") {
        let input = &case["input"];
        let draft = Draft {
            name: "n".to_owned(),
            command: "c".to_owned(),
            icon: input["icon"].as_str().expect("an icon").to_owned(),
            preview_url: input["previewUrl"].as_str().unwrap_or_default().to_owned(),
            open_preview: input["autoOpenPreview"] == true,
            ..Draft::default()
        };
        // An edit of an action that had another address: what is gone is taken out.
        let before = json!({"id": "i", "name": "o", "command": "o", "icon": "play",
            "runOnWorktreeCreate": false, "previewUrl": "http://old", "autoOpenPreview": true});
        assert_eq!(draft.over(&before), case["script"], "{input}");
        let built = listed(&json!([case["script"]])).expect("a list");
        assert_eq!(Draft::of(&built[0]), draft);
    }
}

#[test]
fn an_address_is_opened_where_upstream_opens_it() {
    let cases = &expected()["addresses"];
    for case in cases.as_array().expect("cases") {
        let written = case["written"].as_str().expect("a text");
        let (opened, refused) = match address::normalize(written) {
            Ok(url) => (Some(url), None),
            Err(address::Refused::Empty) => (None, Some("empty")),
            Err(address::Refused::Parse) => (None, Some("parse")),
            Err(address::Refused::Scheme) => (None, Some("unsupported-protocol")),
        };
        assert_eq!(json!(opened), case["opened"], "{written:?}");
        assert_eq!(json!(refused), case["refused"], "{written:?}");
    }
}

#[test]
fn a_host_is_on_the_private_network_where_upstream_says_so() {
    let cases = &expected()["hosts"];
    for case in cases.as_array().expect("cases") {
        let host = case["host"].as_str().expect("a host");
        assert_eq!(json!(address::is_private(host)), case["private"], "{host}");
    }
}

#[test]
fn an_edit_keeps_what_the_form_does_not_show() {
    let actions = listed(&json!([
        {"id": "a", "name": "A", "command": "a", "icon": "build", "runOnWorktreeCreate": false,
         "previewUrl": "http://localhost:1"},
        {"id": "b", "name": "B", "command": "b"},
    ]))
    .expect("a list");
    let mut draft = Draft::of(&actions[0]);
    draft.name = "C".to_owned();
    let changed = draft.over(&actions[0].raw);
    assert_eq!(changed["previewUrl"], "http://localhost:1");
    assert_eq!(changed["autoOpenPreview"], false);
    assert_eq!(changed["icon"], "build");
    assert_eq!(with(&raws(&actions), &changed)[0], changed);
    assert_eq!(without(&raws(&actions), "a"), [actions[1].raw.clone()]);
    // The one run last stands for the list, while it is there.
    assert_eq!(primary(&actions, Some("b")), Some(1));
    assert_eq!(primary(&actions, Some("gone")), Some(0));
}

#[test]
fn saving_keeps_the_projects_other_settings() {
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
        file[0].action(&raws(&taken)),
        json!({"id": "dev", "name": "Dev", "command": "run dev", "icon": "build",
            "runOnWorktreeCreate": true, "async": false, "previewUrl": "http://localhost:2",
            "autoOpenPreview": false})
    );
}

#[test]
fn what_cannot_be_read_stays_in_the_list_and_keeps_its_id() {
    let odd = json!({"id": "greet", "command": 5, "added-later": true});
    let good = json!({"id": "a", "name": "A", "command": "a"});
    let list = json!([odd, good]);
    for settings in [
        json!({"projectSettingsOverrides": {"p": {"defaultProjectScripts": list}}}),
        json!({"defaultProjectScripts": list, "projectSettingsFolded": true}),
        json!({"projectScriptOverrides": {"p": list}}),
    ] {
        let written = written(&settings, "p", &[]);
        assert_eq!(written, [odd.clone(), good.clone()], "{settings}");
        assert_eq!(resolve(&settings, "p", &[]).len(), 1);
    }
    let own = written(&json!({}), "p", &[odd.clone(), good.clone()]);
    assert_eq!(own, [odd.clone(), good.clone()]);
    let mut changed = good.clone();
    changed["command"] = "b".into();
    assert_eq!(with(&own, &changed), [odd.clone(), changed]);
    assert_eq!(without(&own, "a"), std::slice::from_ref(&odd));
    let new = ProjectAction::new("Greet", "echo", &own);
    assert_eq!(new.raw["id"], "greet-2");
    let all = everywhere(&json!({"defaultProjectScripts": [odd.clone()]}));
    assert_eq!(all, [odd]);
}

#[test]
fn what_cannot_be_seen_in_a_command_is_written_out() {
    let spoofed = "echo \u{202e}live lruc\u{202c} end\u{200b}";
    assert_eq!(
        visible(spoofed),
        "echo \\u{202e}live lruc\\u{202c} end\\u{200b}"
    );
    let plain = "printf 'héllo — 世界'\n\tls";
    assert_eq!(visible(plain), plain);
}
