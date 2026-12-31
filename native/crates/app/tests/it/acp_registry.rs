//! The ACP Registry in "Add provider": the search, preparing the picked agent and adding it.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::providers::{Scope, Text};
use talia_native_client::Action;

use crate::providers::{WHOLE, answer, press, sized, words_of};
use crate::window::{actions, main_of};

const SEARCH: &str = "server.searchAcpRegistry";
const PREPARE: &str = "server.prepareAcpRegistryAgent";
const UPDATE: &str = "server.updateSettings";

/// The last call, which is of `method`: its number and payload.
fn called(runtime: &Runtime<App>, method: &str) -> (u64, Value) {
    match actions(runtime).last() {
        Some(Action::Call { number, call }) => {
            assert_eq!(call.method, method);
            (*number, call.payload.clone())
        }
        other => panic!("nothing was asked for: {other:?}"),
    }
}

fn said(runtime: &Runtime<App>, words: &str) -> bool {
    format!("{:?}", runtime.elements()).contains(words)
}

fn found() -> Value {
    json!({"agents": [
        {"id": "codex-acp", "name": "Codex Over ACP", "version": "1.0.0", "description": "",
         "distribution": "npx", "website": null, "repository": null, "icon": null},
        {"id": "goose", "name": "Goose", "version": "1.2.0", "description": "An agent of geese.",
         "distribution": "binary", "website": "https://goose.example", "repository": null,
         "icon": null},
    ]})
}

/// Whether another provider cannot be chosen now.
fn held(runtime: &Runtime<App>) -> Option<bool> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some("add-driver-codex"))
        .map(|one| one.disabled)
}

/// "Add provider" with "Show more" open and the registry's first list in it.
fn open() -> Runtime<App> {
    let mut runtime = sized("settings-providers", WHOLE);
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-more");
    let (number, payload) = called(&runtime, SEARCH);
    assert_eq!(payload, json!({"query": "", "limit": 512}));
    assert!(said(&runtime, "Searching the registry..."));
    answer(&mut runtime, number, Ok(found()));
    runtime
}

#[test]
fn a_picked_agent_is_prepared_and_added_under_its_name() {
    let mut runtime = open();
    assert!(said(&runtime, "An agent of geese."));
    // Codex has a provider of its own.
    assert!(!said(&runtime, "Codex Over ACP"));
    press(&mut runtime, "registry-add-goose");
    let (number, payload) = called(&runtime, PREPARE);
    assert_eq!(payload, json!({"agentId": "goose"}));
    assert!(said(&runtime, "Downloading Goose"));
    let before = actions(&runtime).len();
    runtime.click("registry-add-goose");
    assert_eq!(actions(&runtime).len(), before, "asked once");
    // The wizard waits for this one: the others are seen dimmed, and a press does nothing.
    let driver = main_of(&runtime).adding_provider().map(|one| one.driver);
    press(&mut runtime, "add-driver-codex");
    let now = main_of(&runtime).adding_provider().map(|one| one.driver);
    assert_eq!(now, driver);
    assert_eq!(held(&runtime), Some(true));

    let prepared = json!({"agentId": "goose", "version": "1.3.0", "distribution": "binary",
        "prepared": true});
    answer(&mut runtime, number, Ok(prepared));
    assert!(said(&runtime, "v1.3.0"));
    assert_eq!(words_of(&runtime, Scope::Add, Text::Name), "Goose");
    assert_eq!(
        words_of(&runtime, Scope::Add, Text::Id),
        "acpRegistry_goose"
    );

    press(&mut runtime, "add-instance");
    let (_, payload) = called(&runtime, UPDATE);
    assert_eq!(
        payload["providerInstanceMutation"],
        json!({"operation": "create", "instanceId": "acpRegistry_goose", "instance": {
            "driver": "acpRegistry", "enabled": true, "displayName": "Goose",
            "config": {"agentId": "goose", "distribution": "auto"}}})
    );
}

#[test]
fn an_agent_that_cannot_be_prepared_says_why_and_stays_to_be_tried_again() {
    let mut runtime = open();
    press(&mut runtime, "registry-add-goose");
    let (number, _) = called(&runtime, PREPARE);
    assert_eq!(held(&runtime), Some(true));
    answer(&mut runtime, number, Err("No room is left for it."));
    assert!(said(&runtime, "No room is left for it."));
    assert_eq!(held(&runtime), Some(false), "another can be chosen again");
    assert!(said(&runtime, "Add Goose"));
    press(&mut runtime, "registry-add-goose");
    let (again, _) = called(&runtime, PREPARE);
    assert_ne!(again, number);
}

#[test]
fn an_answer_for_a_closed_wizard_changes_no_other() {
    let mut runtime = open();
    press(&mut runtime, "registry-add-goose");
    let (number, _) = called(&runtime, PREPARE);
    // Escape closes the dialog; the answer comes after.
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_add_provider();
    crate::settle(&mut runtime);
    assert!(runtime.find("add-provider-dialog").is_none());
    press(&mut runtime, "add-provider");
    answer(&mut runtime, number, Ok(json!({"agentId": "goose"})));
    assert!(runtime.find("add-drivers").is_some());
    assert!(runtime.find("registry-picked").is_none());
}
