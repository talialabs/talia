//! Model selections, compared with `tests/fixtures/selections.json`.

use serde_json::{Value, json};
use talia_claude::catalog::{Catalog, Selection};
use talia_claude_events::Models;
use talia_model::ModelSelection;

fn compare(catalog: &Catalog, expected: &Value) {
    for case in expected["names"].as_array().unwrap() {
        let model = case["model"].as_str().unwrap();
        let actual = json!({
            "model": model,
            "slug": catalog.slug(model),
            "reportedSlug": catalog.reported_slug(model),
            "name": Models::name(catalog, model),
        });
        assert_eq!(&actual, case);
    }

    let cases = expected["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut compiled: Vec<Selection> = Vec::new();
    for case in cases {
        let mut selection = json!({ "instanceId": "claudeAgent", "model": case["model"] });
        if let Some(options) = case.get("options") {
            selection["options"] = options.clone();
        }
        let selection: ModelSelection = serde_json::from_value(selection).unwrap();
        let actual = catalog.compile(&selection);
        // The identity is compared as text, because upstream compares it so.
        assert_eq!(
            actual.query_identity,
            talia_json::stringify(&case["identity"]),
            "{case}"
        );
        assert_eq!(
            json!(actual.prompt_effort),
            case["promptEffort"],
            "prompt effort of {case}"
        );
        assert_eq!(actual.live_settings(), case["live"], "live of {case}");
        assert_eq!(
            json!(catalog.context_window(&selection)),
            case["contextWindow"],
            "context window of {case}"
        );
        assert_eq!(catalog.api_model_id(&selection), actual.api_model_id);
        compiled.push(actual);
    }

    for takeover in expected["takeovers"].as_array().unwrap() {
        let step = usize::try_from(takeover["step"].as_u64().unwrap()).unwrap();
        let actual: String = compiled
            .iter()
            .enumerate()
            .map(|(at, next)| {
                let live = &compiled[(at + step) % compiled.len()];
                if live.can_become(next) { '1' } else { '0' }
            })
            .collect();
        assert_eq!(json!(actual), takeover["canBecome"], "step {step}");
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/selections.json")).unwrap()
}

#[test]
fn the_shipped_models_compile_as_upstream_compiles_them() {
    compare(Catalog::bundled(), &fixture()["bundled"]);
}

#[test]
fn custom_models_join_the_catalog_as_upstream_adds_them() {
    let fixture = fixture();
    let custom = fixture["customModels"].as_array().unwrap();
    let catalog = Catalog::bundled().with_custom_models(custom);
    compare(&catalog, &fixture["scoped"]);
}

/// The stored form before options were a list.
#[test]
fn options_as_a_record_are_read_like_the_list() {
    let compile = |options: Value| {
        let selection = json!({ "instanceId": "claudeAgent", "model": "opus", "options": options });
        Catalog::bundled().compile(&serde_json::from_value(selection).unwrap())
    };
    let list = compile(json!([{ "id": "effort", "value": "high" }]));
    assert_eq!(compile(json!({ "effort": "high" })), list);
    assert_ne!(compile(json!({})), list);
}
