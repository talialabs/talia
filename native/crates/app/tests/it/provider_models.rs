//! "Models" of a provider instance: shown and hidden, the order, the favourites and own models.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;

use crate::providers::{
    WHOLE, answer, as_it_is, asked, close_message, press, return_key, sized, type_in,
};
use crate::settle;
use crate::window::{actions, main_of, toast, toasted};

const WORK: &str = "claude_work";
const OPUS: &str = "claude-opus-5-5";
const SONNET: &str = "claude-sonnet-5-5";
const OWN: &str = "claude-lantern-preview";

/// Tall enough for the whole list under the instance's card.
fn open() -> Runtime<App> {
    sized("providers-models", WHOLE)
}

fn hidden(runtime: &Runtime<App>) -> Vec<String> {
    main_of(runtime).model_preferences(WORK).hidden
}

/// Where the line of a model stands.
fn height(runtime: &Runtime<App>, slug: &str) -> f32 {
    let line = runtime.find(&format!("model-name-{slug}"));
    line.unwrap_or_else(|| panic!("no line of {slug}")).1
}

/// The server's settings after it took `edit`.
fn with(runtime: &Runtime<App>, edit: impl FnOnce(&mut Value)) -> Value {
    let mut settings = as_it_is(runtime);
    edit(&mut settings);
    settings
}

#[test]
fn a_switch_hides_a_model_at_once_and_a_refusal_shows_it_again() {
    let mut runtime = open();
    let switch = format!("model-shown-{SONNET}");
    let before = height(&runtime, SONNET);
    press(&mut runtime, &switch);
    let (number, payload) = asked(&runtime);
    assert_eq!(
        payload,
        json!({"patch": {"setModelsHidden":
            [{"provider": WORK, "model": SONNET, "hidden": true}]}})
    );
    assert_eq!(hidden(&runtime), ["claude-opus-4-6", SONNET]);
    // It stays where it was, to be switched back.
    assert!((height(&runtime, SONNET) - before).abs() < 0.5);

    let refused = "The settings file is read only.";
    answer(&mut runtime, number, Err(refused));
    assert_eq!(hidden(&runtime), ["claude-opus-4-6"]);
    assert_eq!(
        toasted(&runtime),
        toast("Model preferences not saved", refused)
    );

    close_message(&mut runtime);
    press(&mut runtime, &switch);
    let (number, _) = asked(&runtime);
    let saved = with(&runtime, |settings| {
        settings["providerModelPreferences"][WORK]["hiddenModels"] =
            json!(["claude-opus-4-6", SONNET]);
    });
    answer(&mut runtime, number, Ok(saved));
    assert_eq!(hidden(&runtime), ["claude-opus-4-6", SONNET]);
    press(&mut runtime, &switch);
    let (_, payload) = asked(&runtime);
    assert_eq!(payload["patch"]["setModelsHidden"][0]["hidden"], false);

    // An own model is always shown.
    let sent = actions(&runtime).len();
    press(&mut runtime, &format!("model-shown-{OWN}"));
    assert_eq!(actions(&runtime).len(), sent);
}

#[test]
fn all_models_are_hidden_and_shown_at_once() {
    let mut runtime = open();
    press(&mut runtime, "models-bulk");
    let (_, payload) = asked(&runtime);
    let all = payload["patch"]["setModelsHidden"].as_array().expect("all");
    assert_eq!(all.len(), 8);
    assert!(all.iter().all(|one| one["hidden"] == true));
    // The same button now shows them all again.
    press(&mut runtime, "models-bulk");
    let (_, payload) = asked(&runtime);
    let all = payload["patch"]["setModelsHidden"].as_array().expect("all");
    assert!(all.iter().all(|one| one["hidden"] == false));
    assert!(hidden(&runtime).is_empty());
}

#[test]
fn a_star_takes_a_model_to_the_top_and_the_arrows_order_the_rest() {
    let mut runtime = open();
    assert!(height(&runtime, OPUS) < height(&runtime, SONNET));
    press(&mut runtime, &format!("model-star-{SONNET}"));
    let (number, payload) = asked(&runtime);
    assert_eq!(
        payload,
        json!({"patch": {"setModelFavorites":
            [{"provider": WORK, "model": SONNET, "favorite": true}]}})
    );
    assert!(height(&runtime, SONNET) < height(&runtime, "claude-haiku-5-5"));
    answer(&mut runtime, number, Err("No."));
    assert_eq!(toasted(&runtime), toast("Favorites not saved", "No."));
    close_message(&mut runtime);

    press(&mut runtime, &format!("model-down-{SONNET}"));
    let (_, payload) = asked(&runtime);
    let order = &payload["patch"]["setProviderModelOrder"];
    assert_eq!(order["provider"], WORK);
    let order = order["modelOrder"].as_array().expect("an order");
    let at = |slug: &str| order.iter().position(|one| one == slug);
    assert!(at("claude-haiku-5-5") < at(SONNET), "{order:?}");
    assert!(height(&runtime, "claude-haiku-5-5") < height(&runtime, SONNET));
}

#[test]
fn an_own_model_is_added_once_the_server_has_it() {
    let mut runtime = open();
    let sent = actions(&runtime).len();
    press(&mut runtime, "models-add");
    return_key(&mut runtime);
    type_in(&mut runtime, "models-new", OPUS);
    return_key(&mut runtime);
    assert!(runtime.find("models-error").is_some());
    assert_eq!(actions(&runtime).len(), sent);

    type_in(&mut runtime, "models-new", "  claude-kite ");
    assert!(runtime.find("models-error").is_none());
    return_key(&mut runtime);
    let (number, payload) = asked(&runtime);
    let mutation = &payload["providerInstanceMutation"];
    assert_eq!(mutation["instanceId"], WORK);
    let config = &mutation["instance"]["config"];
    assert_eq!(config["customModels"], json!([OWN, "claude-kite"]));
    // Nothing is taken from the instance.
    assert_eq!(config["homePath"], "/home/keeper/.claude-work");
    // A second press sends no second time.
    press(&mut runtime, "models-new-add");
    return_key(&mut runtime);
    assert_eq!(actions(&runtime).len(), sent + 1);

    answer(&mut runtime, number, Err("No."));
    assert!(runtime.find("models-new").is_some());
    close_message(&mut runtime);
    press(&mut runtime, "models-new-add");
    let (number, payload) = asked(&runtime);
    let instance = payload["providerInstanceMutation"]["instance"].clone();
    let saved = with(&runtime, |settings| {
        settings["providerInstances"][WORK] = instance;
    });
    answer(&mut runtime, number, Ok(saved));
    assert!(runtime.find("models-new").is_none());
    assert!(runtime.find("model-claude-kite").is_some());
}

#[test]
fn an_own_model_is_removed_with_its_place_and_its_star() {
    let mut runtime = open();
    press(&mut runtime, &format!("model-star-{OWN}"));
    let sent = actions(&runtime).len();
    press(&mut runtime, &format!("model-remove-{OWN}"));
    assert!(runtime.find(&format!("model-{OWN}")).is_none());
    let patches: Vec<Value> = actions(&runtime)[sent..]
        .iter()
        .map(|action| match action {
            talia_native_client::Action::Call { call, .. } => call.payload.clone(),
            other => panic!("not a call: {other:?}"),
        })
        .collect();
    assert_eq!(patches.len(), 3, "{patches:?}");
    let entry = &patches[0]["providerInstanceMutation"]["instance"];
    assert_eq!(entry["config"]["customModels"], json!([]));
    assert_eq!(
        patches[1]["patch"]["setProviderModelOrder"]["modelOrder"],
        json!([])
    );
    assert_eq!(
        patches[2]["patch"]["setModelFavorites"][0]["favorite"],
        false
    );
}

#[test]
fn a_long_list_is_filtered_and_escape_takes_the_filter_away() {
    let mut runtime = open();
    let line = |runtime: &Runtime<App>, slug: &str| {
        let key = format!("model-name-{slug}");
        runtime.find(&key).is_some()
    };
    type_in(&mut runtime, "models-filter", "sonnet");
    assert!(line(&runtime, SONNET));
    assert!(!line(&runtime, OPUS) && !line(&runtime, OWN));
    // What is filtered is not moved.
    assert!(runtime.find(&format!("model-down-{SONNET}")).is_none());
    type_in(&mut runtime, "models-filter", "zebra");
    assert!(runtime.find("models-empty").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(line(&runtime, OPUS) && line(&runtime, SONNET));
    // Only the filter was left: the page is still open.
    assert!(runtime.find("models-filter").is_some());
}

/// The entry of the added models that a change asks the server to keep.
fn kept(payload: &Value) -> &Value {
    &payload["providerInstanceMutation"]["instance"]["config"]["customModels"]
}

#[test]
fn an_own_model_gets_a_name_and_options_and_the_editor_stays_until_the_server_has_them() {
    let mut runtime = open();
    let edit = format!("model-edit-{OWN}");
    let sent = actions(&runtime).len();
    // Escape leaves what was typed.
    press(&mut runtime, &edit);
    type_in(&mut runtime, "model-edit-name", "Half");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("model-edit-name").is_none());
    assert_eq!(actions(&runtime).len(), sent);

    press(&mut runtime, &edit);
    type_in(&mut runtime, "model-edit-name", "Lantern");
    press(&mut runtime, "model-option-add");
    press(&mut runtime, "model-edit-save");
    assert!(runtime.find("model-edit-error").is_some());
    assert_eq!(actions(&runtime).len(), sent);

    press(&mut runtime, "model-option-remove-1");
    assert!(runtime.find("model-edit-error").is_none());
    press(&mut runtime, "model-option-add-effort");
    // A ready one is not offered twice.
    assert!(runtime.find("model-option-add-effort").is_none());
    press(&mut runtime, "model-edit-save");
    let (number, payload) = asked(&runtime);
    let model = &kept(&payload)[0];
    assert_eq!(model["slug"], OWN);
    assert_eq!(model["name"], "Lantern");
    let options = &model["capabilities"]["optionDescriptors"];
    assert_eq!(options[0]["id"], "effort");
    assert_eq!(options[0]["currentValue"], "high");

    answer(&mut runtime, number, Err("No."));
    assert!(runtime.find("model-edit-name").is_some());
    close_message(&mut runtime);
    type_in(&mut runtime, "model-edit-name", "Lantern");
    return_key(&mut runtime);
    let (number, payload) = asked(&runtime);
    let instance = payload["providerInstanceMutation"]["instance"].clone();
    let saved = with(&runtime, |settings| {
        settings["providerInstances"][WORK] = instance;
    });
    answer(&mut runtime, number, Ok(saved));
    assert!(runtime.find("model-edit-name").is_none());

    // Opened again it has what was saved, and saving that sends nothing.
    press(&mut runtime, &edit);
    assert!(runtime.find("model-option-1").is_some());
    let sent = actions(&runtime).len();
    press(&mut runtime, "model-edit-save");
    assert_eq!(actions(&runtime).len(), sent);
    assert!(runtime.find("model-edit-name").is_none());
}
