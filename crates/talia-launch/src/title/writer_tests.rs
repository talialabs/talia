//! Who is asked for a text, against upstream's own `TextGeneration`
//! (`tests/upstream/text-writer.mjs`).

use serde_json::{Value, json};

use super::*;

#[test]
fn another_agent_writes_when_upstream_asks_another() {
    let recorded: Value = serde_json::from_str(include_str!("../../tests/text-writer.json"))
        .expect("the recorded cases");
    let cases = recorded["cases"].as_array().expect("cases");
    assert!(cases.len() > 40);
    for case in cases {
        let read = |key: &str| case[key].clone();
        let settings: ServerSettings = serde_json::from_value(read("settings")).unwrap();
        let providers: Vec<ProviderSnapshot> = serde_json::from_value(read("providers")).unwrap();
        let selection: ModelSelection = serde_json::from_value(read("selection")).unwrap();
        let situation = Situation {
            settings: &settings,
            providers: &providers,
            project: case["project"].as_str(),
            now: recorded["now"].as_i64().unwrap(),
            writes: &|_| true,
        };
        let (asked, error) = match situation.stand_in(&selection) {
            Ok(None) => (read("selection"), Value::Null),
            Ok(Some(writer)) => (json!(writer.selection), Value::Null),
            Err(error) => (Value::Null, json!(error.0)),
        };
        assert_eq!(asked, case["asked"], "{}", case["name"]);
        assert_eq!(error, case["error"], "{}", case["name"]);
    }
}

/// The same for a review guide, which only an agent that reads the checkout
/// writes.
#[test]
fn a_guide_is_asked_of_whom_upstream_asks() {
    let recorded: Value = serde_json::from_str(include_str!("../../tests/text-writer.json"))
        .expect("the recorded cases");
    let cases = recorded["guides"].as_array().expect("cases");
    assert!(cases.len() > 50);
    for case in cases {
        let read = |key: &str| case[key].clone();
        let settings: ServerSettings = serde_json::from_value(read("settings")).unwrap();
        let providers: Vec<ProviderSnapshot> = serde_json::from_value(read("providers")).unwrap();
        let selection: ModelSelection = serde_json::from_value(read("selection")).unwrap();
        // As it is stored: what a test case does not set is not there.
        let mut written = read("settings");
        if written["providerInstances"].is_null() {
            written["providerInstances"] = json!({});
        }
        let project = case["project"].as_str().unwrap();
        let now = recorded["now"].as_i64().unwrap();
        let writer = guide_writer(&settings, &written, &providers, project, &selection, now);
        let (asked, error) = match writer {
            Ok(writer) => (json!(writer.selection), Value::Null),
            Err(error) => (Value::Null, json!(error.0)),
        };
        assert_eq!(asked, case["asked"], "{}", case["name"]);
        assert_eq!(error, case["error"], "{}", case["name"]);
    }
}

/// The one chosen for source control, not the one for titles, decides whether
/// `CLAUDE.md` goes along.
#[test]
fn claude_writes_where_the_chosen_writer_is_claude() {
    let claude = |instance: &str, set: Value| {
        let mut settings = json!({
            "providerInstances": { "work": { "driver": "claudeAgent" } },
            "textGenerationModelSelection": { "instanceId": "codex", "model": "m" },
            "sourceControlWriterModelSelection": { "instanceId": instance, "model": "m" },
        });
        for (key, value) in set.as_object().into_iter().flatten() {
            settings[key] = value.clone();
        }
        let typed: ServerSettings = serde_json::from_value(settings.clone()).unwrap();
        let own = Some("sourceControlWriterModelSelection");
        choose(&typed, &settings, "p", own, &|_| true)
            .unwrap_or_else(|error| panic!("{}", error.0))
            .is_claude()
    };
    assert!(claude("claudeAgent", json!({})));
    assert!(claude("work", json!({})));
    assert!(!claude("codex", json!({})));
    assert!(!claude("opencode", json!({})));
    // Turned off, it is not the one that writes.
    let off = json!({ "providerInstances": {
        "claudeAgent": { "driver": "claudeAgent", "enabled": false },
    } });
    assert!(!claude("claudeAgent", off));
}
