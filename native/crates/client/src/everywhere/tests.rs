use serde_json::{Value, json};

use super::{Change, Other, align, dropped, varied};
use crate::turns::resume::Mode;

fn patch_of(change: &Change, settings: &Value, project: Option<&str>) -> Value {
    change.payload(settings, project)["patch"].clone()
}

#[test]
fn each_server_keeps_what_else_its_project_has() {
    let there = json!({
        "sourceControlWritingStyle": {"mode": "auto", "customInstructions": "Short."},
        "projectSettingsOverrides": {"p9": {"branchNamePrefix": "sea/"}},
    });
    let change = Change::value("sourceControlWritingStyle.mode", json!("custom"));
    assert_eq!(
        patch_of(&change, &there, None),
        json!({"sourceControlWritingStyle": {"mode": "custom"}})
    );
    assert_eq!(
        patch_of(&change, &there, Some("p9")),
        json!({"projectSettingsOverrides": {"p9": {
            "branchNamePrefix": "sea/",
            "sourceControlWritingStyle": {"mode": "custom", "customInstructions": "Short."},
        }}})
    );
    let inherit = Change::Inherit {
        key: "branchNamePrefix".to_owned(),
    };
    assert_eq!(
        patch_of(&inherit, &there, Some("p9")),
        json!({"projectSettingsOverrides": {"p9": null}})
    );
}

#[test]
fn a_rule_goes_where_each_server_keeps_its_rules() {
    let change = Change::Rule {
        key: "worktreeOnMerge".to_owned(),
        value: json!(true),
    };
    let stored = json!({"storageCleanup": {"worktreeOnMerge": false, "worktreeAfterDays": 7}});
    assert_eq!(
        patch_of(&change, &stored, None),
        json!({"storageCleanup": {"worktreeOnMerge": true}})
    );
    let mut policy = stored.clone();
    policy["worktreeCleanup"] = json!({"mode": "off"});
    let sent = patch_of(&change, &policy, None);
    assert_eq!(sent["worktreeCleanup"]["mode"], "custom");
    let rules = &sent["worktreeCleanup"]["rules"];
    assert_eq!(rules["worktreeOnMerge"], true);
    // What was off there stays off.
    assert_eq!(rules["worktreeAfterDays"], Value::Null);
    let own = patch_of(&change, &stored, Some("p9"));
    let own = &own["projectSettingsOverrides"]["p9"]["worktreeCleanup"]["rules"];
    assert_eq!(own["worktreeOnMerge"], true);
    assert_eq!(own["worktreeAfterDays"], 7);
}

#[test]
fn an_older_server_is_told_of_compaction_in_its_own_way() {
    let change = Change::Compaction(Mode::Off);
    let new = json!({"idleCompaction": "onReturn"});
    assert_eq!(
        patch_of(&change, &new, None),
        json!({"idleCompaction": Mode::Off.wire()})
    );
    let old = json!({"compactIdleThreads": true});
    assert_eq!(
        patch_of(&change, &old, None),
        json!({"compactIdleThreads": false})
    );
}

#[test]
fn a_key_that_a_server_drops_is_found() {
    let payload = json!({"patch": {"guestSharingEnabled": true}});
    let before = json!({"branchNamePrefix": "sea/"});
    assert!(dropped(&payload, &before, &before));
    let saved = json!({"branchNamePrefix": "sea/", "guestSharingEnabled": true});
    assert!(!dropped(&payload, &before, &saved));
    // What was so already is not dropped.
    assert!(!dropped(&payload, &saved, &saved));
    // Nor is what a server trims.
    let payload = json!({"patch": {"branchNamePrefix": "sea/ "}});
    assert!(!dropped(&payload, &before, &before));
    let payload = json!({"patch": {"projectSettingsOverrides": {"p1": null}}});
    let before = json!({"projectSettingsOverrides": {"p1": {"branchNamePrefix": "a"}}});
    assert!(dropped(&payload, &before, &before));
    assert!(!dropped(
        &payload,
        &before,
        &json!({"projectSettingsOverrides": {}})
    ));
}

#[test]
fn settings_that_differ_are_named_with_their_servers() {
    let model = |account: &str| json!({"instanceId": account, "model": "claude-opus-5-5"});
    let mine = json!({
        "defaultModelSelection": model("claude_work"),
        "storageCleanup": {"worktreeOnMerge": false},
        "sourceControlWritingStyle": {"mode": "auto"},
    });
    let mut attic = mine.clone();
    attic["defaultModelSelection"] = model("claude_spare");
    // One that does not say it has the default.
    attic["sidebarAutoSettleOnMerge"] = super::held(&mine, "sidebarAutoSettleOnMerge");
    let mut shed = mine.clone();
    shed["storageCleanup"]["worktreeOnMerge"] = json!(true);
    shed["sourceControlWritingStyle"]["mode"] = json!("custom");
    let others = [("attic", &attic), ("shed", &shed)].map(|(name, settings)| Other {
        name,
        settings,
        project: None,
    });
    let found = varied(&mine, None, &others);
    let found: Vec<(&str, &str)> = found
        .iter()
        .map(|(key, found)| (*key, found.on[0].name.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            ("defaultModelSelection", "attic"),
            ("sourceControlWritingStyle.mode", "shed"),
            ("worktreeOnMerge", "shed"),
        ]
    );
}

#[test]
fn a_project_differs_by_what_it_has_of_its_own() {
    let mine = json!({"branchNamePrefix": "a", "projectSettingsOverrides": {}});
    let there = json!({
        "branchNamePrefix": "b",
        "projectSettingsOverrides": {"p9": {"branchNamingMode": "semantic"}},
    });
    let others = [Other {
        name: "attic",
        settings: &there,
        project: Some("p9"),
    }];
    let found = varied(&mine, Some("p1"), &others);
    let found: Vec<_> = (found.iter())
        .map(|(key, one)| (*key, one.on[0].value.as_str(), one.mixed, one.aligns))
        .collect();
    // The prefix is another there by what holds for all projects, which a project cannot bring in
    // line.
    assert_eq!(
        found,
        [
            ("branchNamePrefix", "b, as all projects", true, false),
            ("branchNamingMode", "Semantic prefix", true, true),
        ]
    );
}

/// What brings the others in line makes them the same, whichever row it is of.
#[test]
fn what_is_used_everywhere_is_the_same_everywhere() {
    let mine = json!({
        "defaultModelSelection": {"instanceId": "claude_work", "model": "claude-opus-5-5"},
        "storageCleanup": {"worktreeOnMerge": true, "worktreeAfterDays": 30},
        "backgroundActivity": {"profile": "custom", "baseProfile": "performance",
            "overrides": {"providerHealthRefreshInterval": 90_000}},
        "idleCompaction": "off",
    });
    // The tower's policy has all rules off, one that `mine` does not name among them.
    let there = json!({
        "storageCleanup": {"worktreeOnMerge": false, "worktreeAfterDays": null},
        "worktreeCleanup": {"mode": "off"},
        "backgroundActivity": {"profile": "balanced"},
        "idleCompaction": "onReturn",
    });
    let differ = |there: &Value| {
        let others = [Other {
            name: "attic",
            settings: there,
            project: None,
        }];
        varied(&mine, None, &others)
    };
    let keys: Vec<&str> = differ(&there).into_keys().collect();
    assert_eq!(keys.len(), 5, "{keys:?}");
    for key in keys {
        let payload = align(&mine, None, key).payload(&there, None);
        let mut after = there.clone();
        for (key, value) in payload["patch"].as_object().expect("a patch") {
            after[key.as_str()] = value.clone();
        }
        assert!(!differ(&after).contains_key(key), "{key}: {payload}");
    }
}
