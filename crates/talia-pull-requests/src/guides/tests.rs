//! Held against what upstream's own code made of the same inputs
//! (`tests/upstream/guide.mjs`).

use serde_json::{Value, json};
use talia_contracts_rpc::PullRequestReviewGuide;

use super::{prompt, shape};

fn recorded() -> Value {
    let text = include_str!("../../tests/upstream/expected/guide.json");
    serde_json::from_str(text).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

#[test]
fn the_prompt_is_upstreams() {
    for case in recorded()["prompts"].as_array().unwrap() {
        let detail = &case["detail"];
        let layers = case["stack"].as_array().cloned().unwrap_or_default();
        let layers: Vec<prompt::Layer> = layers
            .iter()
            .map(|layer| prompt::Layer {
                number: layer["number"].as_u64().unwrap(),
                title: layer["title"].as_str().map(str::to_owned),
                head: layer["headSha"].as_str().map(str::to_owned),
                state: text(&layer["state"]).to_owned(),
            })
            .collect();
        let settled = prompt::settled_review(&case["activity"]);
        assert_eq!(settled, text(&case["settled"]), "#{}", detail["number"]);
        let built = prompt::build(&prompt::Input {
            number: detail["number"].as_u64().unwrap(),
            title: text(&detail["title"]),
            description: text(&detail["body"]),
            base_branch: text(&detail["baseBranch"]),
            base_commit: &"f".repeat(40),
            settled_review: &settled,
            instructions: text(&case["instructions"]),
            stack: &layers,
        });
        assert_eq!(built, text(&case["prompt"]), "#{}", detail["number"]);
        assert_eq!(prompt::SCHEMA, text(&case["schema"]));
    }
}

#[test]
fn an_answer_is_shaped_and_stored_as_upstream_does() {
    let recorded = recorded();
    let change = shape::parse_change(text(&recorded["names"]), text(&recorded["patch"]));
    for case in recorded["shaped"].as_array().unwrap() {
        let answer: shape::Answer = serde_json::from_value(case["answer"].clone()).unwrap();
        let guide = json!({
            "headSha": "a".repeat(40),
            "generatedAt": "2026-01-02T03:04:05.006Z",
            "modelSelection": {
                "instanceId": "codex",
                "model": "gpt-6-luna",
                "options": [{ "id": "reasoningEffort", "value": "high" }],
            },
            "stops": shape::normalize(&answer, &change),
        });
        let guide: PullRequestReviewGuide = serde_json::from_value(guide).unwrap();
        let stored = talia_json::stringify(&serde_json::to_value(guide).unwrap());
        assert_eq!(stored, text(&case["stored"]), "{}", case["name"]);
    }
}

#[test]
fn the_answers_upstreams_schema_refuses_are_refused() {
    for case in recorded()["refused"].as_array().unwrap() {
        let read = serde_json::from_value::<shape::Answer>(case["answer"].clone());
        assert_eq!(read.is_ok(), case["accepted"] == true, "{}", case["answer"]);
    }
}

/// Two checkouts of one repository: the preferred one, else the first.
#[test]
fn a_pull_request_is_read_from_the_preferred_checkout() {
    let checkout = |of: &str| {
        json!({
            "canonicalKey": format!("github.com/{of}"),
            "locator": {
                "source": "git-remote", "remoteName": "origin",
                "remoteUrl": format!("https://github.com/{of}.git"),
            },
            "provider": "github",
            "displayName": of,
        })
    };
    let projects = [
        ("other".to_owned(), checkout("acme/lib")),
        ("first".to_owned(), checkout("acme/app")),
        ("second".to_owned(), checkout("acme/app")),
    ];
    let held =
        |preferred| super::project_for_repository(&projects, "github.com", "Acme/App", preferred);
    assert_eq!(held(Some("second")).as_deref(), Some("second"));
    assert_eq!(held(Some("other")).as_deref(), Some("first"));
    assert_eq!(held(None).as_deref(), Some("first"));
    let none = super::project_for_repository(&projects, "github.com", "acme/none", None);
    assert_eq!(none, None);
}
