//! Each agent and service has its own logo. That it is drawn in one file only is a rule of the source
//! (`agent_signs.rs` in `crates/talia-source-rules`).

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::providers::DRIVERS;

use crate::{scene, settle};

/// The signs inside the element keyed `place`, by their keys.
fn drawn(runtime: &Runtime<App>, place: &str) -> Vec<String> {
    let elements = runtime.elements();
    let inside = elements
        .iter()
        .filter(|one| one.path.split('/').any(|part| part == place));
    inside
        .filter_map(|one| one.key.clone())
        .filter(|key| key.starts_with("sign-"))
        .collect()
}

#[test]
fn every_agent_talia_knows_has_its_own_logo() {
    let mut runtime = scene("two-accounts");
    runtime.update(|app, _| {
        let model = json!({"slug": "made-up", "name": "Made up"});
        let all: Vec<Value> = DRIVERS
            .iter()
            .map(|driver| {
                json!({"instanceId": driver.kind, "driver": driver.kind, "enabled": true,
                    "installed": true, "status": "ready", "models": [model]})
            })
            .collect();
        let main = app.main_mut().expect("a screen");
        main.set_config(&json!({ "providers": all }));
    });
    settle(&mut runtime);
    runtime.click("model");
    settle(&mut runtime);
    for driver in DRIVERS {
        let sign = match driver.kind {
            "claudeAgent" => "sign-claude".to_owned(),
            kind => format!("sign-{kind}"),
        };
        let tab = format!("models-tab:{}", driver.kind);
        assert_eq!(drawn(&runtime, &tab), [sign], "{}", driver.kind);
    }
}

#[test]
fn a_text_generator_has_the_logo_of_the_service_it_reaches() {
    let runtime = scene("generators");
    assert_eq!(drawn(&runtime, "generator-openai"), ["sign-openai"]);
    // A server of one's own at Ollama's port.
    assert_eq!(drawn(&runtime, "generator-custom"), ["sign-ollama"]);

    let runtime = scene("generators-add");
    for service in ["openai", "openrouter", "anthropic"] {
        let choice = format!("generator-service-{service}");
        assert_eq!(drawn(&runtime, &choice), [format!("sign-{service}")]);
    }
}

/// A server that is no known service has its name's letters, marked with the protocol.
#[test]
fn a_server_of_ones_own_has_the_letters_of_its_name() {
    let mut runtime = scene("generators");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.set_config(&json!({
            "environment": {"label": "Lighthouse",
                "capabilities": {"textGeneratorUpdates": true}},
            "providers": [],
            "settings": {"textGenerators": {"box": {"kind": "openaiCompatible",
                "label": "Team Box", "baseUrl": "https://models.example.test/v1",
                "enabled": true}}},
        }));
    });
    settle(&mut runtime);
    assert_eq!(
        drawn(&runtime, "generator-box"),
        ["sign-custom", "sign-openai"]
    );
    let elements = runtime.elements();
    let letters = elements.iter().any(|one| {
        one.path.split('/').any(|part| part == "sign-custom") && one.text.as_deref() == Some("TB")
    });
    assert!(letters, "the letters of \"Team Box\"");
}
