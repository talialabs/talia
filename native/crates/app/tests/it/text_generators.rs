//! "Text generators" of the providers page: the list, the form, the question, the models and the
//! model each text task uses.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Action;

use crate::providers::{WHOLE, answer, as_it_is, close_message, press, return_key, sized, type_in};
use crate::settle;
use crate::window::{actions, toast, toasted};

const UPDATE: &str = "server.updateSettings";
const MODELS: &str = "server.listTextGeneratorModels";
const TITLES: &str = "textGenerationModelSelection";
/// The server's marker for a saved key.
const KEPT: &str = "••••••";

fn open() -> Runtime<App> {
    sized("generators", WHOLE)
}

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

/// The server's settings after it took `edit`.
fn with(runtime: &Runtime<App>, edit: impl FnOnce(&mut Value)) -> Value {
    let mut settings = as_it_is(runtime);
    edit(&mut settings);
    settings
}

fn said(runtime: &Runtime<App>, words: &str) -> bool {
    format!("{:?}", runtime.elements()).contains(words)
}

fn models_answer() -> Value {
    json!({"models": [{"id": "tide-small", "name": "Tide Small"},
        {"id": "tide-large", "name": "Tide Large"}]})
}

#[test]
fn a_switch_saves_at_once_and_a_refusal_takes_it_back() {
    let mut runtime = open();
    assert!(said(&runtime, "Enable OpenAI"));
    assert!(said(&runtime, "localhost:11434/v1"));
    press(&mut runtime, "generator-enable-openai");
    let (number, payload) = called(&runtime, UPDATE);
    assert_eq!(
        payload,
        json!({"patch": {"textGenerators": {"openai": {"update": {
            "kind": "openaiCompatible", "baseUrl": "https://api.openai.com/v1",
            "apiKey": KEPT, "enabled": false}}}}})
    );
    let on = |runtime: &Runtime<App>| {
        let all = crate::window::main_of(runtime).generators();
        all.iter()
            .find(|one| one.id == "openai")
            .map(|one| one.enabled())
    };
    assert_eq!(on(&runtime), Some(false));
    answer(&mut runtime, number, Err("The settings file is read only."));
    assert_eq!(on(&runtime), Some(true));
    assert_eq!(
        toasted(&runtime),
        toast(
            "Setting not saved",
            "Could not save on Lighthouse: The settings file is read only."
        )
    );
}

#[test]
fn a_new_generator_is_checked_saved_and_put_to_use() {
    let mut runtime = open();
    press(&mut runtime, "generators-add");
    press(&mut runtime, "generator-service-custom");
    let before = actions(&runtime).len();
    press(&mut runtime, "generator-connect");
    assert_eq!(actions(&runtime).len(), before, "no address yet");
    type_in(&mut runtime, "generator-url", "http://127.0.0.1:1234/v1");
    type_in(&mut runtime, "generator-name", "Shed");
    press(&mut runtime, "generator-connect");
    let entry = json!({"kind": "openaiCompatible", "label": "Shed",
        "baseUrl": "http://127.0.0.1:1234/v1", "apiKey": "", "enabled": true});
    let (number, payload) = called(&runtime, MODELS);
    // "custom" is taken by the one switched off.
    assert_eq!(payload, json!({"id": "custom-2", "config": entry}));
    assert!(said(&runtime, "Connecting"));
    // The form is dimmed as a whole, and a card in it not once more.
    let seen = |key: &str| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).opacity
    };
    assert!(seen("generator-body-0") < 1.0);
    assert!((seen("generator-service-custom") - seen("generator-body-0")).abs() < 0.001);
    answer(&mut runtime, number, Ok(models_answer()));
    let (number, payload) = called(&runtime, UPDATE);
    assert_eq!(
        payload,
        json!({"patch": {"textGenerators": {"custom-2": entry}}})
    );
    let saved = with(&runtime, |settings| {
        settings["textGenerators"]["custom-2"] = entry.clone();
    });
    answer(&mut runtime, number, Ok(saved));
    assert!(said(
        &runtime,
        "Shed is connected and lists 2 models. Switch any of these to it, or keep what they use now."
    ));
    // The lists of the other generators that are on are asked for, for the pickers.
    let (number, payload) = called(&runtime, MODELS);
    assert_eq!(payload, json!({"id": "openai"}));
    answer(&mut runtime, number, Ok(json!({"models": []})));

    assert!(runtime.find(&format!("generator-test-{TITLES}")).is_none());
    press(&mut runtime, &format!("generator-task-{TITLES}-trigger"));
    // The generators that are on stand in the rail among the accounts, the one that is off not.
    assert!(runtime.find("models-tab:claudeAgent").is_some());
    assert!(runtime.find("models-tab:openai").is_some());
    assert!(runtime.find("models-tab:custom").is_none());
    press(&mut runtime, "models-tab:custom-2");
    assert!(runtime.find("model:custom-2:tide-small").is_some());
    press(&mut runtime, "model:custom-2:tide-large");
    assert!(runtime.find("model-search").is_none(), "it closes");
    let (number, payload) = called(&runtime, UPDATE);
    let chosen = json!({"instanceId": "custom-2", "model": "tide-large"});
    assert_eq!(payload, json!({"patch": {TITLES: chosen}}));
    let saved = with(&runtime, |settings| settings[TITLES] = chosen.clone());
    answer(&mut runtime, number, Ok(saved));

    press(&mut runtime, &format!("generator-test-{TITLES}"));
    let (number, payload) = called(&runtime, MODELS);
    assert_eq!(
        payload,
        json!({"id": "custom-2", "test": true, "model": "tide-large"})
    );
    answer(&mut runtime, number, Ok(models_answer()));
    assert!(said(&runtime, "tide-large answered. It works."));
    press(&mut runtime, &format!("generator-test-{TITLES}"));
    let (number, _) = called(&runtime, MODELS);
    answer(&mut runtime, number, Err("Shed took too long to respond."));
    assert!(said(&runtime, "Shed took too long to respond."));

    press(&mut runtime, "generator-done");
    assert!(runtime.find("generator-dialog").is_none());
}

#[test]
fn a_key_is_read_from_a_secret_provider() {
    let mut runtime = sized("generators-key-source", WHOLE);
    let before = actions(&runtime).len();
    type_in(&mut runtime, "generator-key-reference", "op://Lighthouse");
    return_key(&mut runtime);
    assert!(said(
        &runtime,
        "Use a 1Password reference like op://vault/item/field."
    ));
    press(&mut runtime, "generator-connect");
    assert_eq!(actions(&runtime).len(), before, "the path does not read");

    let path = "op://Lighthouse/OpenAI/key";
    type_in(&mut runtime, "generator-key-reference", path);
    press(&mut runtime, "generator-connect");
    let (number, payload) = called(&runtime, MODELS);
    let from = json!({"provider": "team", "reference": path});
    assert_eq!(payload["config"]["apiKey"], from);
    answer(&mut runtime, number, Ok(models_answer()));
    let (_, payload) = called(&runtime, UPDATE);
    let saved = &payload["patch"]["textGenerators"]["openai-2"];
    assert_eq!(saved["apiKey"], from);
}

/// What the field of the key holds, if the form is open.
fn held_key(runtime: &Runtime<App>) -> Option<String> {
    let wizard = crate::window::main_of(runtime).generators.wizard.as_ref();
    wizard.map(|one| one.key.text.clone())
}

#[test]
fn a_typed_key_stays_until_it_is_saved_and_is_nowhere_to_be_read() {
    let word = "made-up-word-for-a-test";
    let mut runtime = open();
    press(&mut runtime, "generators-add");
    // A known service needs a key.
    let before = actions(&runtime).len();
    press(&mut runtime, "generator-connect");
    assert_eq!(actions(&runtime).len(), before);
    type_in(&mut runtime, "generator-key", word);
    press(&mut runtime, "generator-connect");
    let (number, payload) = called(&runtime, MODELS);
    assert_eq!(payload["id"], "openai-2");
    assert!(payload["config"]["apiKey"] == word);
    let shown = format!("{:?} {:?}", runtime.elements(), actions(&runtime));
    assert!(!shown.contains("made-up-word"), "the key can be read");

    // While the check is out, nothing of what is checked changes.
    type_in(&mut runtime, "generator-key", "x");
    type_in(&mut runtime, "generator-name", "x");
    press(&mut runtime, "generator-service-custom");
    assert!(runtime.find("generator-url").is_none());
    assert_eq!(held_key(&runtime).as_deref(), Some(word));

    let refused = "OpenAI turned the key down.";
    answer(&mut runtime, number, Err(refused));
    assert!(said(&runtime, refused));
    assert!(!said(&runtime, word), "the key can be read");

    // The next press sends the same key, also after a check that was not answered in time.
    for _ in 0..2 {
        press(&mut runtime, "generator-connect");
        let (number, payload) = called(&runtime, MODELS);
        assert!(payload["config"]["apiKey"] == word);
        answer(
            &mut runtime,
            number,
            Err("The server did not confirm it in time."),
        );
    }
    // With another service and so another address, it is still the new key that goes.
    press(&mut runtime, "generator-service-custom");
    type_in(&mut runtime, "generator-url", "http://127.0.0.1:1234/v1");
    press(&mut runtime, "generator-connect");
    let (number, payload) = called(&runtime, MODELS);
    assert!(payload["config"]["apiKey"] == word);
    answer(&mut runtime, number, Ok(models_answer()));
    // It stays while the save is out, and goes when the server saved it.
    let (number, payload) = called(&runtime, UPDATE);
    let id = "custom-2";
    let entry = payload["patch"]["textGenerators"][id].clone();
    assert!(entry["apiKey"] == word);
    assert_eq!(held_key(&runtime).as_deref(), Some(word));
    let saved = with(&runtime, |settings| {
        settings["textGenerators"][id] = entry.clone();
        settings["textGenerators"][id]["apiKey"] = KEPT.into();
    });
    answer(&mut runtime, number, Ok(saved));
    assert_eq!(held_key(&runtime).as_deref(), Some(""));

    // Closing the form lets it go.
    press(&mut runtime, "generator-done");
    press(&mut runtime, "generators-add");
    type_in(&mut runtime, "generator-key", word);
    press(&mut runtime, "generator-cancel");
    assert_eq!(held_key(&runtime), None);
    press(&mut runtime, "generators-add");
    assert_eq!(held_key(&runtime).as_deref(), Some(""));
}

#[test]
fn an_edit_keeps_the_saved_key_and_does_not_bring_a_removed_one_back() {
    let mut runtime = open();
    press(&mut runtime, "generator-more-openai");
    press(&mut runtime, "generator-edit");
    assert!(said(&runtime, "Edit OpenAI"));
    assert!(runtime.find("generator-services").is_none());
    assert!(runtime.find("generator-url").is_none());
    type_in(&mut runtime, "generator-name", "Work");
    press(&mut runtime, "generator-connect");
    let (number, payload) = called(&runtime, MODELS);
    assert_eq!(payload["id"], "openai");
    assert_eq!(payload["config"]["apiKey"], KEPT);

    // Removed elsewhere while the check is out.
    let without = with(&runtime, |settings| {
        settings["textGenerators"] = json!({});
    });
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["settings"] = without;
    main.set_config(&config);
    settle(&mut runtime);
    assert!(said(&runtime, "This text generator no longer exists."));
    let before = actions(&runtime).len();
    answer(&mut runtime, number, Ok(models_answer()));
    assert_eq!(actions(&runtime).len(), before, "it was saved back");
}

#[test]
fn a_generator_is_removed_only_after_the_question() {
    let mut runtime = open();
    let before = actions(&runtime).len();
    press(&mut runtime, "generator-more-openai");
    press(&mut runtime, "generator-remove");
    assert!(said(
        &runtime,
        "This deletes the API key stored on Lighthouse. Anything set to use this generator falls back to the text generation model."
    ));
    press(&mut runtime, "generator-keep");
    assert!(runtime.find("remove-generator").is_none());
    assert_eq!(actions(&runtime).len(), before);

    press(&mut runtime, "generator-more-openai");
    press(&mut runtime, "generator-remove");
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    press(&mut runtime, "generator-remove-confirm");
    let (number, payload) = called(&runtime, UPDATE);
    assert_eq!(
        payload,
        json!({"patch": {"textGenerators": {"openai": null}}})
    );
    assert!(runtime.find("generator-openai").is_none());
    answer(&mut runtime, number, Err("No."));
    assert!(runtime.find("generator-openai").is_some());
    close_message(&mut runtime);
}

#[test]
fn the_models_of_a_generator_are_listed_searched_and_asked_for_again() {
    let mut runtime = open();
    press(&mut runtime, "generator-more-openai");
    press(&mut runtime, "generator-models");
    assert!(said(&runtime, "Loading the model list."));
    let (number, payload) = called(&runtime, MODELS);
    assert_eq!(payload, json!({"id": "openai"}));
    answer(&mut runtime, number, Ok(models_answer()));
    assert!(said(
        &runtime,
        "2 models available. Pick one in a text generation model picker."
    ));
    // A short list has no search.
    assert!(runtime.find("generator-models-filter").is_none());

    press(&mut runtime, "generator-refresh");
    let (number, payload) = called(&runtime, MODELS);
    assert_eq!(payload, json!({"id": "openai", "refresh": true}));
    let many: Vec<Value> = (1..=9)
        .map(|at| json!({"id": format!("tide-{at}"), "name": format!("Tide {at}")}))
        .collect();
    answer(&mut runtime, number, Ok(json!({"models": many})));
    type_in(&mut runtime, "generator-models-filter", "tide 7");
    assert!(runtime.find("generator-model-tide-7").is_some());
    assert!(runtime.find("generator-model-tide-1").is_none());
    type_in(&mut runtime, "generator-models-filter", "nothing");
    assert!(said(&runtime, "No models match."));

    press(&mut runtime, "generator-refresh");
    let (number, _) = called(&runtime, MODELS);
    answer(&mut runtime, number, Err("The key was turned down."));
    assert_eq!(
        toasted(&runtime),
        toast("Couldn't load OpenAI models", "The key was turned down.")
    );
}
