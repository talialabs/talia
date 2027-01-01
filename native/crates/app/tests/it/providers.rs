//! Providers: several accounts, keys and variables, models, installing and updating.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, QuitResponse, Runtime};
use serde_json::{Value, json};
use talia_native::app::providers::{Scope, Text};
use talia_native::app::settings::Page;
use talia_native::app::{App, quit_requested};
use talia_native::{host_with, scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::{Home, PATIENCE, Server};

use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, enter, scene, settle};

/// Tall enough for a provider's whole card.
const TALL: (f32, f32) = (1360.0, 1800.0);
/// And for the list of its models.
pub(crate) const WHOLE: (f32, f32) = (1360.0, 2600.0);

/// Nothing like any word the app says itself.
const TYPED: &str = "zq-lantern-7731";

pub(crate) fn tall(name: &str) -> Runtime<App> {
    sized(name, TALL)
}

pub(crate) fn sized(name: &str, size: (f32, f32)) -> Runtime<App> {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW);
    let mut runtime = host.headless_runtime(size, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == name)
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// The cross of the message over the window; a tab has one of the same key.
fn cross(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    let cross = all.find(|one| one.path.contains("notice-") && one.path.ends_with("/close"));
    cross.map(|one| one.path)
}

pub(crate) fn close_message(runtime: &mut Runtime<App>) {
    let cross = cross(runtime).expect("a message");
    runtime.click(&cross);
    settle(runtime);
}

pub(crate) fn type_in(runtime: &mut Runtime<App>, key: &str, words: &str) {
    press(runtime, key);
    let mut all = KeyEvent::from(Key::Text("a".to_owned()));
    all.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    runtime.key(all);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

pub(crate) fn return_key(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

/// The last change that was asked of the server, with its number.
pub(crate) fn asked(runtime: &Runtime<App>) -> (u64, Value) {
    match actions(runtime).last() {
        Some(Action::Call { number, call }) => {
            assert_eq!(call.method, "server.updateSettings");
            (*number, call.payload.clone())
        }
        other => panic!("no change was asked for: {other:?}"),
    }
}

pub(crate) fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, &str>) {
    let answer = answer.map_err(|text| Refusal {
        tag: String::new(),
        text: text.into(),
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

/// Everything a screen reader, a test or a log could take from the window and what left it.
fn all_said(runtime: &Runtime<App>) -> String {
    format!("{:?} {:?}", runtime.elements(), actions(runtime))
}

pub(crate) fn words_of(runtime: &Runtime<App>, scope: Scope, which: Text) -> String {
    let edit = main_of(runtime).provider_text(scope, which);
    edit.expect("a field").text.clone()
}

/// How often the server was asked for something. What the app follows does not count.
fn calls_made(runtime: &Runtime<App>) -> usize {
    let calls = { actions(runtime).iter() }.filter(|one| matches!(one, Action::Call { .. }));
    calls.count()
}

#[test]
fn the_providers_are_looked_at_again_and_the_page_says_when() {
    let mut runtime = tall("settings-providers");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["providers"][0]["checkedAt"] = "2000-01-01T00:00:00.000Z".into();
    main.set_config(&config);
    settle(&mut runtime);
    assert!(all_said(&runtime).contains("Checked "));
    press(&mut runtime, "providers-refresh");
    let Some(Action::Call { number, call }) = actions(&runtime).last().cloned() else {
        panic!("nothing was asked");
    };
    assert_eq!(call.method, "server.refreshProviders");
    assert_eq!(
        call.payload,
        serde_json::json!({"refreshModels": true, "reloadSecrets": true})
    );
    assert!(all_said(&runtime).contains("Refreshing providers"));
    assert!(!call.asks_again());
    assert_eq!(call.waits(), std::time::Duration::from_secs(300));
    // The server did not move its own time, so the page says when the answer came.
    answer(&mut runtime, number, Ok(serde_json::json!({})));
    assert!(all_said(&runtime).contains("Checked just now"));
    press(&mut runtime, "providers-refresh");
    let Some(Action::Call { number, .. }) = actions(&runtime).last().cloned() else {
        panic!("nothing was asked");
    };
    answer(&mut runtime, number, Err("Sign in first."));
    assert!(format!("{:?}", toasted(&runtime)).contains("Sign in first."));
}

#[test]
fn the_wizard_adds_a_second_account() {
    let mut runtime = tall("settings-providers");
    let all = runtime.elements().into_iter();
    let adds = all.filter(|one| one.text.as_deref() == Some("Add provider"));
    assert_eq!(adds.count(), 1, "the page has one way to add, not two");
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-driver-claudeAgent");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-label", "Work");
    assert_eq!(words_of(&runtime, Scope::Add, Text::Id), "claudeAgent_work");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-config-homePath", "/home/keeper/work");
    press(&mut runtime, "add-instance");
    let (number, payload) = asked(&runtime);
    let mutation = &payload["providerInstanceMutation"];
    assert_eq!(mutation["operation"], "create");
    assert_eq!(mutation["instanceId"], "claudeAgent_work");
    assert_eq!(mutation["instance"]["driver"], "claudeAgent");
    assert_eq!(mutation["instance"]["displayName"], "Work");
    assert_eq!(
        mutation["instance"]["config"],
        json!({"homePath": "/home/keeper/work"})
    );

    let taken = "Provider instance 'claudeAgent_work' already exists.";
    answer(&mut runtime, number, Err(taken));
    assert_eq!(
        toasted(&runtime),
        toast("Could not add provider instance", taken)
    );
    assert!(runtime.find("add-provider-dialog").is_some());

    press(&mut runtime, "add-instance");
    let (again, _) = asked(&runtime);
    assert_ne!(again, number);
    let saved = json!({"providerInstances": {"claudeAgent_work": mutation["instance"]}});
    answer(&mut runtime, again, Ok(saved));
    assert!(runtime.find("add-provider-dialog").is_none());
    // Its page is open, and the server has yet to look at it.
    assert!(runtime.find("provider-checking").is_some());
    assert_eq!(
        toasted(&runtime),
        toast(
            "Provider instance added",
            "Claude instance 'claudeAgent_work' was added."
        )
    );
}

#[test]
fn an_id_that_is_taken_holds_the_wizard_at_its_identity() {
    let mut runtime = tall("settings-providers");
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-driver-claudeAgent");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-id", "claudeAgent");
    let before = actions(&runtime).len();
    press(&mut runtime, "add-next");
    assert!(runtime.find("add-id-error").is_some());
    assert!(runtime.find("add-instance").is_none());
    assert_eq!(actions(&runtime).len(), before);
}

#[test]
fn a_typed_variable_is_masked_sent_once_and_never_shown() {
    let mut runtime = tall("providers-second");
    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let id = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-name-{id}"), "PASS");
    type_in(&mut runtime, &format!("provider-var-value-{id}"), TYPED);
    assert!(!all_said(&runtime).contains(TYPED));
    let (first, _) = asked(&runtime);
    answer(&mut runtime, first, Err("Not connected."));
    assert_eq!(words_of(&runtime, Scope::Detail, Text::RowName(id)), "PASS");
    assert_eq!(words_of(&runtime, Scope::Detail, Text::RowValue(id)), TYPED);
    return_key(&mut runtime);

    let (number, payload) = asked(&runtime);
    let sent = &payload["providerInstanceMutation"]["instance"]["environment"];
    assert_eq!(
        sent,
        &json!([
            {"name": "ANTHROPIC_BASE_URL", "value": "https://api.example.com",
             "sensitive": false},
            // The saved one goes back as it came, and stays saved.
            {"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true, "valueRedacted": true},
            {"name": "PASS", "value": TYPED, "sensitive": true},
        ])
    );
    assert_eq!(words_of(&runtime, Scope::Detail, Text::RowValue(id)), "");
    assert!(!all_said(&runtime).contains(TYPED));
    // What the app keeps until the answer has no value in it.
    let kept = main_of(&runtime).provider_entry("claude_work", "claudeAgent");
    assert!(!Value::from(kept).to_string().contains(TYPED));

    answer(&mut runtime, number, Err(&format!("No room for {TYPED}.")));
    assert_eq!(
        toasted(&runtime),
        toast(
            "Could not update provider instance",
            "The settings update failed."
        )
    );
    assert!(!all_said(&runtime).contains(TYPED));
    // A variable the server never had stays.
    assert_eq!(words_of(&runtime, Scope::Detail, Text::RowName(id)), "PASS");
}

/// The value first, then the name: leaving the value saved nothing, for it had no name yet.
#[test]
fn escape_after_the_name_of_a_typed_variable_sends_its_value() {
    let mut runtime = tall("providers-second");
    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let id = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-value-{id}"), TYPED);
    type_in(&mut runtime, &format!("provider-var-name-{id}"), "PASS");
    let sent = calls_made(&runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert_eq!(main_of(&runtime).shown_provider(), None);
    assert_eq!(calls_made(&runtime), sent + 1);
    let payload = actions(&runtime).iter().rev().find_map(|one| match one {
        Action::Call { call, .. } => Some(call.payload.clone()),
        _ => None,
    });
    let payload = payload.expect("a change");
    let all = &payload["providerInstanceMutation"]["instance"]["environment"];
    assert_eq!(
        all[2],
        json!({"name": "PASS", "value": TYPED, "sensitive": true})
    );
}

/// Picks an entry of the select that is open.
pub(crate) fn pick(runtime: &mut Runtime<App>, select: &str, words: &str) {
    press(runtime, &format!("{select}-trigger"));
    let found = runtime
        .elements()
        .into_iter()
        .find(|one| one.role == "option" && one.accessible_name.as_deref() == Some(words));
    let path = found.unwrap_or_else(|| panic!("no option {words}")).path;
    runtime.click(&path);
    settle(runtime);
}

fn name_of(runtime: &Runtime<App>, key: &str) -> String {
    let tail = format!("/{key}");
    let found = runtime.elements().into_iter();
    let mut found = found.filter(|one| one.path.ends_with(&tail));
    let found = found.next().unwrap_or_else(|| panic!("no {key}"));
    found.accessible_name.unwrap_or_default()
}

/// The server takes the change: its settings are those that were sent.
fn take(runtime: &mut Runtime<App>, instance: &str) {
    let (number, payload) = asked(runtime);
    let mut settings = as_it_is(runtime);
    settings["providerInstances"][instance] =
        payload["providerInstanceMutation"]["instance"].clone();
    answer(runtime, number, Ok(settings));
}

#[test]
fn a_variable_is_read_from_a_secret_provider_checked_and_typed_again() {
    let mut runtime = tall("providers-sources");
    let id = row_id(&runtime, "ANTHROPIC_API_KEY");
    let row = format!("provider-var-{id}");
    let source = format!("provider-var-source-{id}");
    let path = format!("{row}-reference");
    type_in(&mut runtime, &format!("provider-var-value-{id}"), TYPED);
    pick(&mut runtime, &source, "Team vault");
    // Leaving the field for the picker sends what was typed, as any way out of it does. The
    // picking itself sends nothing, and the value is not kept behind the other field.
    let (number, payload) = asked(&runtime);
    assert_eq!(saved_variables(&payload)[1]["value"], TYPED);
    // As the server keeps it: the value is not said back.
    let mut settings = as_it_is(&runtime);
    let mut kept = payload["providerInstanceMutation"]["instance"].clone();
    kept["environment"][1]["value"] = json!("");
    kept["environment"][1]["valueRedacted"] = json!(true);
    settings["providerInstances"]["claude_work"] = kept;
    answer(&mut runtime, number, Ok(settings));
    let before = actions(&runtime).len();
    assert_eq!(words_of(&runtime, Scope::Detail, Text::RowValue(id)), "");
    assert!(runtime.find(&format!("{row}-check")).is_none());

    type_in(&mut runtime, &path, "op://Lighthouse");
    return_key(&mut runtime);
    assert!(runtime.find(&format!("{row}-wrong")).is_some());
    assert_eq!(actions(&runtime).len(), before);

    type_in(&mut runtime, &path, " op://Lighthouse/Anthropic/key");
    return_key(&mut runtime);
    assert!(runtime.find(&format!("{row}-wrong")).is_none());
    let (_, payload) = asked(&runtime);
    assert_eq!(
        saved_variables(&payload)[1],
        json!({"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true,
            "secret": {"provider": "team", "reference": "op://Lighthouse/Anthropic/key"}})
    );
    take(&mut runtime, "claude_work");

    let check = format!("{row}-check");
    let checked = "Check Environment variable value 2";
    assert_eq!(name_of(&runtime, &check), checked);
    press(&mut runtime, &check);
    let number = match actions(&runtime).last() {
        Some(Action::Call { number, call }) => {
            assert_eq!(call.method, "server.checkSecretSource");
            assert_eq!(
                call.payload,
                json!({"source": {"provider": "team",
                    "reference": "op://Lighthouse/Anthropic/key"}})
            );
            *number
        }
        other => panic!("nothing was checked: {other:?}"),
    };
    let failed = json!({"_tag": "Failed", "detail": "No such item."});
    answer(&mut runtime, number, Ok(failed));
    assert_eq!(
        name_of(&runtime, &check),
        format!("{checked} failed: No such item.")
    );

    pick(&mut runtime, &source, "Value");
    let (_, payload) = asked(&runtime);
    assert_eq!(
        saved_variables(&payload)[1],
        json!({"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true})
    );
    assert!(runtime.find(&path).is_none());
}

#[test]
fn a_key_a_driver_asks_for_is_read_from_a_provider_and_taken_away() {
    let mut runtime = tall("providers-field-source");
    let path = "provider-env-CURSOR_API_KEY-reference";
    let shown = words_of(&runtime, Scope::Detail, Text::EnvRef(0));
    assert_eq!(shown, "op://Lighthouse/Grok/key");
    type_in(&mut runtime, path, "op://Lighthouse/Grok/other");
    return_key(&mut runtime);
    let (_, payload) = asked(&runtime);
    assert_eq!(
        saved_variables(&payload),
        &json!([{"name": "CURSOR_API_KEY", "value": "", "sensitive": true,
            "secret": {"provider": "team", "reference": "op://Lighthouse/Grok/other"}}])
    );
    take(&mut runtime, "cursor_work");

    pick(&mut runtime, "provider-env-source-CURSOR_API_KEY", "Value");
    let (_, payload) = asked(&runtime);
    assert_eq!(saved_variables(&payload), &Value::Null);
    take(&mut runtime, "cursor_work");
    assert!(runtime.find(path).is_none());
    assert!(runtime.find("provider-env-CURSOR_API_KEY").is_some());
}

#[test]
fn a_server_password_is_read_from_a_provider_in_the_wizard_and_in_the_card() {
    let mut runtime = tall("providers-field-source");
    press(&mut runtime, "settings-back");
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-driver-opencode");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-label", "Work");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-config-serverPassword", TYPED);
    pick(
        &mut runtime,
        "add-config-source-serverPassword",
        "Team vault",
    );
    assert!(runtime.find("add-config-serverPassword").is_none());
    let path = "add-config-serverPassword-reference";
    type_in(&mut runtime, path, "op://Lighthouse/OpenCode/password");
    // No Return: the press takes the path as it stands.
    press(&mut runtime, "add-instance");
    let (_, payload) = asked(&runtime);
    let source = json!({"provider": "team", "reference": "op://Lighthouse/OpenCode/password"});
    let made = &payload["providerInstanceMutation"];
    assert_eq!(made["instance"]["config"]["serverPassword"], source);
    assert!(!payload.to_string().contains(TYPED));

    let id = made["instanceId"].as_str().expect("an id").to_owned();
    take(&mut runtime, &id);
    // The server's next snapshot lists the new account.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    let listed = json!({"instanceId": id, "driver": "opencode", "enabled": true,
        "installed": true, "status": "ready", "auth": {"status": "unknown"}, "models": []});
    config["providers"]
        .as_array_mut()
        .expect("a list")
        .push(listed);
    main.set_config(&config);
    main.show_provider(&id);
    settle(&mut runtime);
    let shown = Text::ConfigRef("serverPassword");
    assert_eq!(
        words_of(&runtime, Scope::Detail, shown),
        "op://Lighthouse/OpenCode/password"
    );
    pick(
        &mut runtime,
        "provider-config-source-serverPassword",
        "Value",
    );
    let (_, payload) = asked(&runtime);
    let left = &payload["providerInstanceMutation"]["instance"];
    assert_eq!(left["config"]["serverPassword"], Value::Null);
}

#[test]
fn taking_the_mask_off_does_not_show_what_was_typed() {
    let mut runtime = tall("providers-second");
    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let id = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-value-{id}"), TYPED);
    press(&mut runtime, &format!("provider-var-sensitive-{id}"));
    assert_eq!(words_of(&runtime, Scope::Detail, Text::RowValue(id)), "");
    assert!(!all_said(&runtime).contains(TYPED));
}

#[test]
fn a_stored_secret_is_not_unmasked_and_the_lock_says_why() {
    let mut runtime = tall("providers-second");
    let key = row_id(&runtime, "ANTHROPIC_API_KEY");
    let lock = format!("provider-var-sensitive-{key}");
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| one.key.as_deref() == Some(lock.as_str()));
    let one = one.expect("the lock");
    assert!(one.disabled);
    let why = "Stored as a secret. Remove the variable to keep it as plain text.";
    assert_eq!(one.help.as_deref(), Some(why));
    let sent = calls_made(&runtime);
    press(&mut runtime, &lock);
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let row = rows.iter().find(|one| one.id == key).expect("the row");
    assert!(row.sensitive);
    assert_eq!(calls_made(&runtime), sent);
}

#[test]
fn a_secret_that_is_refused_or_cannot_be_sent_is_spoken_of_when_its_card_is_left() {
    let mut runtime = tall("providers-second");
    let key = row_id(&runtime, "ANTHROPIC_API_KEY");
    let value = format!("provider-var-value-{key}");
    let connection = |runtime: &mut Runtime<App>, state: Connection| {
        runtime.update(|app, _| app.main_mut().expect("main").view.connection = state);
        settle(runtime);
    };
    let quit = |runtime: &mut Runtime<App>| {
        let mut answer = None;
        runtime.update(|app, tx| answer = Some(quit_requested(app, tx)));
        settle(runtime);
        answer.expect("an answer")
    };
    connection(&mut runtime, Connection::Connected { failures: 0 });
    type_in(&mut runtime, &value, TYPED);
    // With a connection the value goes, the quit waits for the answer and nothing is asked.
    assert_eq!(quit(&mut runtime), QuitResponse::Defer);
    let (number, payload) = asked(&runtime);
    assert!(payload.to_string().contains(TYPED));
    let saved = as_it_is(&runtime);
    answer(&mut runtime, number, Ok(saved));
    assert!(runtime.state.leaving().is_none());
    type_in(&mut runtime, &value, TYPED);
    let waiting = Connection::Waiting {
        failures: 2,
        reason: "gone".into(),
    };
    connection(&mut runtime, waiting);
    assert_eq!(quit(&mut runtime), QuitResponse::Defer);
    let said = format!("{:?}", runtime.elements());
    assert!(said.contains("the typed secret of "), "{said}");
    assert!(!said.contains(TYPED));
    press(&mut runtime, "parting-no");

    connection(&mut runtime, Connection::Connected { failures: 0 });
    type_in(&mut runtime, &value, TYPED);
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    settle(&mut runtime);
    // Other things are followed once the settings are gone, so the change is not the last.
    let mut changes = actions(&runtime).iter().rev();
    let (number, payload) = changes
        .find_map(|one| match one {
            Action::Call { number, call } if call.method == "server.updateSettings" => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .expect("the change");
    assert!(payload.to_string().contains(TYPED));
    answer(&mut runtime, number, Err(&format!("Bad key {TYPED}")));
    assert_eq!(
        toasted(&runtime),
        toast(
            "Could not update provider instance",
            "The settings update failed."
        )
    );
}

#[test]
fn a_password_of_the_wizard_is_masked_and_leaves_its_field() {
    let mut runtime = tall("settings-providers");
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-driver-opencode");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-label", "Work");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-config-serverPassword", TYPED);
    assert!(!all_said(&runtime).contains(TYPED));
    press(&mut runtime, "add-instance");
    let (number, payload) = asked(&runtime);
    let instance = &payload["providerInstanceMutation"]["instance"];
    assert_eq!(instance["config"]["serverPassword"], TYPED);
    let field = Text::Config("serverPassword");
    assert_eq!(words_of(&runtime, Scope::Add, field), "");
    assert!(!all_said(&runtime).contains(TYPED));
    answer(&mut runtime, number, Err(&format!("Bad password {TYPED}")));
    assert_eq!(
        toasted(&runtime),
        toast(
            "Could not add provider instance",
            "The settings update failed."
        )
    );
}

#[test]
fn an_instance_is_removed_only_after_the_question() {
    let mut runtime = tall("providers-second");
    let before = actions(&runtime).len();
    // The second press of a double click does not answer the question it opened.
    runtime.click("provider-delete");
    runtime.frame(FRAME);
    runtime.click("remove-confirm");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), before);
    press(&mut runtime, "remove-cancel");
    assert!(runtime.find("remove-provider").is_none());
    assert_eq!(actions(&runtime).len(), before);

    press(&mut runtime, "provider-delete");
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    press(&mut runtime, "remove-confirm");
    let (_, payload) = asked(&runtime);
    assert_eq!(
        payload["providerInstanceMutation"],
        json!({"operation": "remove", "instanceId": "claude_work"})
    );
    assert!(runtime.find("remove-provider").is_none());
}

/// The row of this variable.
fn row_id(runtime: &Runtime<App>, name: &str) -> u64 {
    let editor = main_of(runtime).provider_editor().expect("a card");
    let row = { editor.rows.iter() }.find(|one| one.name.text == name);
    row.unwrap_or_else(|| panic!("no row {name}")).id
}

/// A key is sent for a new variable and not yet answered.
fn send_a_key(runtime: &mut Runtime<App>) -> u64 {
    press(runtime, "provider-var-add");
    let rows = &main_of(runtime).provider_editor().expect("a card").rows;
    let id = rows.last().expect("the new row").id;
    type_in(runtime, &format!("provider-var-name-{id}"), "PASS");
    type_in(runtime, &format!("provider-var-value-{id}"), TYPED);
    let (first, _) = asked(runtime);
    return_key(runtime);
    let (number, _) = asked(runtime);
    assert_ne!(first, number);
    answer(runtime, first, Ok(as_it_is(runtime)));
    number
}

#[test]
fn a_value_is_typed_while_the_answer_to_its_name_arrives() {
    let mut runtime = tall("providers-second");
    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let id = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-name-{id}"), "PASS");
    // Leaving the name saves the row, and the answer comes before the first letter.
    press(&mut runtime, &format!("provider-var-value-{id}"));
    let (first, payload) = asked(&runtime);
    let mut settings = as_it_is(&runtime);
    settings["providerInstances"]["claude_work"]["environment"] = saved_variables(&payload).clone();
    answer(&mut runtime, first, Ok(settings));
    for letter in TYPED.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    return_key(&mut runtime);

    let (number, payload) = asked(&runtime);
    assert_ne!(first, number, "the value was not sent");
    assert_eq!(saved_variables(&payload)[2]["value"], TYPED);
}

#[test]
fn a_local_agents_program_and_arguments_are_set_up_on_its_card() {
    let mut runtime = tall("providers-agent-local");
    let arguments = |runtime: &Runtime<App>| {
        let editor = main_of(runtime).provider_editor().expect("a card");
        editor.arguments.iter().map(|one| one.0).collect::<Vec<_>>()
    };
    let sent = |payload: &Value| {
        payload["providerInstanceMutation"]["instance"]["config"]["commandArgs"].clone()
    };
    let take = |runtime: &mut Runtime<App>, number: u64, payload: &Value| {
        let mut settings = as_it_is(runtime);
        settings["providerInstances"]["agent"] =
            payload["providerInstanceMutation"]["instance"].clone();
        answer(runtime, number, Ok(settings));
    };
    // A new row is saved at once, and is the one that is then typed in.
    press(&mut runtime, "provider-arg-add");
    let (first, payload) = asked(&runtime);
    assert_eq!(sent(&payload), json!(["acp", ""]));
    let added = arguments(&runtime)[1];
    press(&mut runtime, &format!("provider-arg-{added}"));
    take(&mut runtime, first, &payload);
    for letter in "--stdio".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    return_key(&mut runtime);
    let (second, payload) = asked(&runtime);
    assert_eq!(sent(&payload), json!(["acp", "--stdio"]));
    take(&mut runtime, second, &payload);

    let kept = arguments(&runtime)[0];
    press(&mut runtime, &format!("provider-arg-remove-{kept}"));
    let (_, payload) = asked(&runtime);
    assert_eq!(sent(&payload), json!(["--stdio"]));
    assert_eq!(arguments(&runtime), [added]);
}

#[test]
fn an_installed_program_is_added_as_a_local_agent() {
    let mut runtime = tall("providers-add-registry");
    let step = |runtime: &Runtime<App>| main_of(runtime).adding_provider().expect("open").step;
    let instance = |payload: &Value| payload["providerInstanceMutation"]["instance"].clone();
    press(&mut runtime, "registry-local");
    press(&mut runtime, "add-next");
    assert_eq!(step(&runtime), 0, "there is no program yet");
    assert!(runtime.find("add-agent-error").is_some());
    type_in(&mut runtime, "add-config-commandPath", "dsh");
    press(&mut runtime, "add-arg-add");
    let id = main_of(&runtime).adding_provider().expect("open").arguments[0].0;
    type_in(&mut runtime, &format!("add-arg-{id}"), "acp");
    press(&mut runtime, "add-next");
    assert_eq!(step(&runtime), 1);
    press(&mut runtime, "add-instance");
    let (_, payload) = asked(&runtime);
    assert_eq!(instance(&payload)["driver"], "acpRegistry");
    assert_eq!(instance(&payload)["displayName"], "Local ACP");
    assert_eq!(
        instance(&payload)["config"],
        json!({"source": "local", "commandPath": "dsh", "commandArgs": ["acp"]})
    );
}

#[test]
fn an_agent_is_typed_in_by_its_registry_id() {
    let mut runtime = tall("providers-add-registry");
    let instance = |payload: &Value| payload["providerInstanceMutation"]["instance"].clone();
    press(&mut runtime, "registry-manual");
    type_in(&mut runtime, "add-config-agentId", "devin");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-label", "Night shift");
    press(&mut runtime, "add-instance");
    let (_, payload) = asked(&runtime);
    assert_eq!(instance(&payload)["displayName"], "Night shift");
    assert_eq!(instance(&payload)["config"], json!({"agentId": "devin"}));
}

/// The arguments of the local agent were changed somewhere else.
fn arguments_elsewhere(runtime: &mut Runtime<App>, to: Value) {
    let mut settings = as_it_is(runtime);
    settings["providerInstances"]["agent"]["config"]["commandArgs"] = to;
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["settings"] = settings;
    main.set_config(&config);
    settle(runtime);
}

#[test]
fn an_argument_being_typed_is_saved_when_it_is_left_and_stays_with_its_value() {
    let mut runtime = tall("providers-agent-local");
    let rows = |runtime: &Runtime<App>| {
        let editor = main_of(runtime).provider_editor().expect("a card");
        let rows = editor.arguments.iter();
        rows.map(|one| (one.0, one.1.text.clone()))
            .collect::<Vec<_>>()
    };
    let sent = |payload: &Value| {
        payload["providerInstanceMutation"]["instance"]["config"]["commandArgs"].clone()
    };
    let [(id, value)] = &rows(&runtime)[..] else {
        panic!("one argument: {:?}", rows(&runtime));
    };
    let (id, key) = (*id, format!("provider-arg-{id}"));
    assert_eq!(value, "acp");

    // Escape and then leaving the field saves nothing, for the program too.
    let before = calls_made(&runtime);
    for field in [key.as_str(), "provider-config-commandPath"] {
        type_in(&mut runtime, field, "half");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        press(&mut runtime, "provider-name");
    }
    assert_eq!(calls_made(&runtime), before);
    assert_eq!(rows(&runtime), [(id, "acp".to_owned())]);

    // Put before it elsewhere while it is typed in: nothing is dropped or doubled.
    type_in(&mut runtime, &key, "serve");
    arguments_elsewhere(&mut runtime, json!(["--quiet", "acp"]));
    assert_eq!(rows(&runtime)[1], (id, "serve".to_owned()));
    assert_eq!(rows(&runtime)[0].1, "--quiet");
    // Leaving the field saves it.
    press(&mut runtime, "provider-name");
    let (number, payload) = asked(&runtime);
    assert_eq!(sent(&payload), json!(["--quiet", "serve"]));
    let mut settings = as_it_is(&runtime);
    settings["providerInstances"]["agent"] =
        payload["providerInstanceMutation"]["instance"].clone();
    answer(&mut runtime, number, Ok(settings));

    // What was typed goes along when a row is added, and is not lost.
    type_in(&mut runtime, &key, "run");
    press(&mut runtime, "provider-arg-add");
    let (number, payload) = asked(&runtime);
    assert_eq!(sent(&payload), json!(["--quiet", "run", ""]));
    // Leaving the row saved it, and the press asked for the row: both are answered.
    let mut settings = as_it_is(&runtime);
    settings["providerInstances"]["agent"] =
        payload["providerInstanceMutation"]["instance"].clone();
    answer(&mut runtime, number - 1, Ok(settings.clone()));
    answer(&mut runtime, number, Ok(settings));

    // Changed elsewhere: nothing says where the typed text belongs.
    type_in(&mut runtime, &key, "walk");
    arguments_elsewhere(&mut runtime, json!(["--loud"]));
    let now: Vec<String> = rows(&runtime).into_iter().map(|one| one.1).collect();
    assert_eq!(now, ["--loud"]);
}

#[test]
fn next_says_what_is_missing_over_the_search_too() {
    let mut runtime = tall("providers-add-registry");
    press(&mut runtime, "registry-manual");
    press(&mut runtime, "registry-back");
    assert!(runtime.find("add-agent-error").is_none());
    press(&mut runtime, "add-next");
    assert!(runtime.find("registry-search").is_some());
    assert!(runtime.find("add-agent-error").is_some());
    // Typed in without a name, it is offered an id that leaves the registry's own free.
    press(&mut runtime, "registry-manual");
    type_in(&mut runtime, "add-config-agentId", "devin");
    press(&mut runtime, "add-next");
    assert_eq!(
        words_of(&runtime, Scope::Add, Text::Id),
        "acpRegistry_custom"
    );
}

/// The settings the server has, as an answer says them.
pub(crate) fn as_it_is(runtime: &Runtime<App>) -> Value {
    main_of(runtime).server_config().settings().clone()
}

fn rename(runtime: &mut Runtime<App>, to: &str) {
    type_in(runtime, "provider-name", to);
    return_key(runtime);
}

fn saved_variables(payload: &Value) -> &Value {
    &payload["providerInstanceMutation"]["instance"]["environment"]
}

fn server_variables() -> Value {
    json!([
        {"name": "ANTHROPIC_BASE_URL", "value": "https://api.example.com", "sensitive": false},
        {"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true, "valueRedacted": true},
    ])
}

#[test]
fn a_change_waits_for_a_key_and_is_made_on_what_the_server_has() {
    let mut runtime = tall("providers-second");
    let key = send_a_key(&mut runtime);
    let sent = calls_made(&runtime);
    rename(&mut runtime, "Night");
    assert_eq!(calls_made(&runtime), sent, "it was not held");

    answer(&mut runtime, key, Err("No."));
    let (number, payload) = asked(&runtime);
    assert_ne!(number, key);
    let instance = &payload["providerInstanceMutation"]["instance"];
    assert_eq!(instance["displayName"], "Night");
    // Neither the refused variable nor a claim that the server keeps it.
    assert_eq!(saved_variables(&payload), &server_variables());
}

#[test]
fn a_change_held_for_a_key_keeps_the_key_the_server_took() {
    let mut runtime = tall("providers-second");
    let key = send_a_key(&mut runtime);
    rename(&mut runtime, "Night");
    let mut stored = server_variables();
    let pass = json!({"name": "PASS", "value": "", "sensitive": true, "valueRedacted": true});
    stored.as_array_mut().expect("a list").push(pass);
    let entry = json!({"driver": "claudeAgent", "displayName": "Work",
        "config": {"homePath": "/home/keeper/.claude-work"}, "environment": stored});
    let settings = json!({"providerInstances": {"claude_work": entry}});
    answer(&mut runtime, key, Ok(settings));
    let (_, payload) = asked(&runtime);
    assert_eq!(saved_variables(&payload), &stored);
    let instance = &payload["providerInstanceMutation"]["instance"];
    assert_eq!(instance["displayName"], "Night");
}

#[test]
fn a_held_change_is_not_sent_later_after_a_broken_connection_or_closed_settings() {
    let mut runtime = tall("providers-second");
    let key = send_a_key(&mut runtime);
    rename(&mut runtime, "Night");
    let sent = calls_made(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let answer_of_nobody = Err(Refusal {
        tag: talia_native_client::NOT_REACHED.into(),
        text: "The connection broke before the server answered.".into(),
    });
    main.heard(Event::Answered {
        number: key,
        answer: answer_of_nobody,
    });
    settle(&mut runtime);
    assert_eq!(calls_made(&runtime), sent);
    let said = main_of(&runtime).notices_said();
    let unsent = "The connection broke, so your last change was not sent.";
    assert!(
        said.iter().any(|one| one.2.as_deref() == Some(unsent)),
        "{said:?}"
    );

    let mut runtime = tall("providers-second");
    let key = send_a_key(&mut runtime);
    rename(&mut runtime, "Night");
    let sent = calls_made(&runtime);
    press(&mut runtime, "close-settings");
    assert_eq!(
        toasted(&runtime),
        toast(
            "Could not update provider instance",
            "Your last change was not sent."
        )
    );
    answer(&mut runtime, key, Ok(json!({})));
    assert_eq!(calls_made(&runtime), sent);
}

#[test]
fn a_switch_stays_off_when_the_name_is_changed_before_the_answer() {
    let mut runtime = tall("providers-second");
    press(&mut runtime, "settings-back");
    press(&mut runtime, "enable-claude_work");
    let (_, payload) = asked(&runtime);
    assert_eq!(
        payload["providerInstanceMutation"]["instance"]["enabled"],
        false
    );
    press(&mut runtime, "provider-claude_work");
    rename(&mut runtime, "Night");
    let (_, payload) = asked(&runtime);
    let instance = &payload["providerInstanceMutation"]["instance"];
    assert_eq!(instance["displayName"], "Night");
    assert_eq!(instance["enabled"], false);
}

/// Presses "Confirm" once a double click is over.
fn remove_it(runtime: &mut Runtime<App>) -> u64 {
    press(runtime, "provider-delete");
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    press(runtime, "remove-confirm");
    asked(runtime).0
}

#[test]
fn nothing_is_sent_for_an_instance_that_is_being_removed() {
    let mut runtime = tall("providers-second");
    let key = send_a_key(&mut runtime);
    rename(&mut runtime, "Night");
    let removal = remove_it(&mut runtime);
    let sent = calls_made(&runtime);
    // Its card cannot be written in, and its switch does nothing.
    for gone in ["provider-name", "provider-var-add", "provider-delete"] {
        assert!(runtime.find(gone).is_none(), "{gone}");
    }
    press(&mut runtime, "settings-back");
    press(&mut runtime, "enable-claude_work");
    press(&mut runtime, "provider-claude_work");
    let settings = as_it_is(&runtime);
    answer(&mut runtime, key, Ok(settings));
    assert_eq!(calls_made(&runtime), sent);
    answer(&mut runtime, removal, Ok(json!({})));
    assert_eq!(calls_made(&runtime), sent);

    // A removal that is refused gives the card back, and what waited is then made.
    let mut runtime = tall("providers-second");
    let key = send_a_key(&mut runtime);
    rename(&mut runtime, "Night");
    let removal = remove_it(&mut runtime);
    let settings = as_it_is(&runtime);
    answer(&mut runtime, key, Ok(settings));
    let sent = calls_made(&runtime);
    answer(&mut runtime, removal, Err("No."));
    assert_eq!(calls_made(&runtime), sent + 1);
    let (_, payload) = asked(&runtime);
    let instance = &payload["providerInstanceMutation"]["instance"];
    assert_eq!(instance["displayName"], "Night");
    assert!(runtime.find("provider-name").is_some());
}

#[test]
fn a_cross_or_a_lock_that_cannot_be_sent_is_put_back() {
    let mut runtime = tall("providers-second");
    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let bad = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-name-{bad}"), "MY-KEY");
    let key = row_id(&runtime, "ANTHROPIC_API_KEY");
    let url = row_id(&runtime, "ANTHROPIC_BASE_URL");
    let sent = calls_made(&runtime);
    let blocked = toast("Fix the variable name first", "");

    press(&mut runtime, &format!("provider-var-remove-{key}"));
    assert_eq!(row_id(&runtime, "ANTHROPIC_API_KEY"), key);
    assert_eq!(toasted(&runtime), blocked);
    close_message(&mut runtime);

    press(&mut runtime, &format!("provider-var-sensitive-{url}"));
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let row = rows.iter().find(|one| one.id == url).expect("the row");
    assert!(!row.sensitive);
    assert_eq!(row.value.text, "https://api.example.com");
    assert_eq!(toasted(&runtime), blocked);
    close_message(&mut runtime);

    type_in(&mut runtime, &format!("provider-var-value-{key}"), TYPED);
    return_key(&mut runtime);
    assert_eq!(toasted(&runtime), blocked);
    assert_eq!(calls_made(&runtime), sent);
}

#[test]
fn a_wizard_that_was_closed_closes_no_other() {
    let mut runtime = tall("settings-providers");
    let open = |runtime: &mut Runtime<App>, label: &str| {
        press(runtime, "add-provider");
        press(runtime, "add-driver-claudeAgent");
        press(runtime, "add-next");
        type_in(runtime, "add-label", label);
        press(runtime, "add-next");
    };
    open(&mut runtime, "One");
    press(&mut runtime, "add-instance");
    let (first, _) = asked(&runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("add-provider-dialog").is_none());

    open(&mut runtime, "Two");
    answer(&mut runtime, first, Ok(json!({})));
    assert!(runtime.find("add-provider-dialog").is_some());
    assert_eq!(words_of(&runtime, Scope::Add, Text::Name), "Two");
}

#[test]
fn escape_in_what_the_server_runs_saves_nothing() {
    let mut runtime = tall("providers-second");
    let sent = calls_made(&runtime);
    for key in ["binaryPath", "launchArgs"] {
        type_in(&mut runtime, &format!("provider-config-{key}"), "/tmp/half");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert_eq!(words_of(&runtime, Scope::Detail, Text::Config(key)), "");
    }
    // Leaving the page after that sends nothing either.
    press(&mut runtime, "close-settings");
    assert_eq!(calls_made(&runtime), sent);
}

#[test]
fn escape_in_a_providers_name_saves_it_and_goes_back_to_the_list() {
    let mut runtime = tall("providers-second");
    let sent = calls_made(&runtime);
    type_in(&mut runtime, "provider-name", "Lamp room");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert_eq!(main_of(&runtime).shown_provider(), None);
    assert_eq!(calls_made(&runtime), sent + 1);
    let saved = actions(&runtime).iter().rev().find_map(|one| match one {
        Action::Call { call, .. } => Some(call.payload.to_string()),
        _ => None,
    });
    assert!(saved.is_some_and(|saved| saved.contains("\"displayName\":\"Lamp room\"")));
}

#[test]
fn a_window_that_is_none_says_why_it_is_not_saved() {
    let mut runtime = tall("providers-second");
    assert!(runtime.find("provider-window-error").is_none());
    type_in(&mut runtime, "provider-config-autoCompactWindow", "300,000");
    assert!(runtime.find("provider-window-error").is_some());
}

#[test]
fn every_change_of_a_usage_source_and_of_a_switch_arrives_at_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let settings = home.path().join("base/userdata/settings.json");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(WHOLE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the configuration", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
    });
    press(&mut runtime, "open-settings");
    press(&mut runtime, "nav-providers");

    // What the server answers with is what the page reads; no source is there before.
    let sources = |runtime: &Runtime<App>| main_of(runtime).usage_sources();
    assert!(sources(&runtime).is_empty());
    // A closed port of this machine: nothing is asked of anyone outside it.
    press(&mut runtime, "add-usage-hub");
    type_in(&mut runtime, "usage-url", "http://127.0.0.1:9");
    type_in(&mut runtime, "usage-key", TYPED);
    press(&mut runtime, "usage-source-add");
    until(&mut runtime, "the saved hub", |runtime| {
        sources(runtime).len() == 1
    });
    press(&mut runtime, "add-usage-http");
    type_in(&mut runtime, "usage-url", "http://127.0.0.1:9/quota");
    type_in(&mut runtime, "usage-label", "Lantern");
    press(&mut runtime, "usage-source-add");
    until(&mut runtime, "the saved endpoint", |runtime| {
        sources(runtime).len() == 2
    });
    let saved = main_of(&runtime).server_config().settings().clone();
    assert!(!saved.to_string().contains(TYPED));
    assert!(read(&settings).contains("127.0.0.1:9/quota"));
    assert!(!read(&settings).contains(TYPED));

    let hub = "cliproxy-127.0.0.1-9";
    press(&mut runtime, &format!("usage-source-remove-{hub}"));
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    press(&mut runtime, "usage-remove-confirm");
    until(&mut runtime, "the hub gone", |runtime| {
        sources(runtime).len() == 1
    });
    assert_eq!(sources(&runtime)[0].label, "Lantern");

    let enabled = |runtime: &Runtime<App>| {
        let providers = &main_of(runtime).server_config().value()["providers"];
        let mut all = providers.as_array().into_iter().flatten();
        all.find(|one| one["instanceId"] == "claudeAgent")
            .and_then(|one| one["enabled"].as_bool())
    };
    until(&mut runtime, "claude on", |runtime| {
        enabled(runtime) == Some(true)
    });
    press(&mut runtime, "enable-claudeAgent");
    until(&mut runtime, "claude off", |runtime| {
        enabled(runtime) == Some(false)
    });

    drop(runtime);
    tokio.block_on(server.kill());
}

/// Draws as a screen would until `done`. The server needs real time for its part.
/// A quit waits while a secret is on its way, and what waits behind it: the answer is heard before
/// the app is gone, and what waited is sent. What is not kept in time is named.
#[test]
fn a_quit_sends_the_secret_that_waited_for_the_one_before_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(TALL, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the providers", |runtime| {
        let config = runtime.state.main().map(|main| main.server_config());
        config.is_some_and(|config| config.value()["providers"].as_array().is_some())
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Providers);
    main.show_provider("claudeAgent");
    settle(&mut runtime);
    let typed = |runtime: &mut Runtime<App>, name: &str, value: &str| {
        press(runtime, "provider-var-add");
        let rows = &main_of(runtime).provider_editor().expect("a card").rows;
        let id = rows.last().expect("the new row").id;
        type_in(runtime, &format!("provider-var-name-{id}"), name);
        type_in(runtime, &format!("provider-var-value-{id}"), value);
    };

    // The server says nothing while both are typed, nor for a while after.
    server.freeze();
    typed(&mut runtime, "PASS_FIRST", "zq-lantern-111");
    return_key(&mut runtime);
    typed(&mut runtime, "PASS_SECOND", "zq-lantern-222");
    let asked = runtime.request_quit(rune::QuitReason::User);
    assert_eq!(asked, QuitResponse::Defer);
    settle(&mut runtime);
    assert!(runtime.find("quit-files").is_none(), "asked at once");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("quit-files").is_some()
    });
    let said = format!("{:?}", runtime.elements());
    assert!(said.contains("the typed secret of "), "{said}");

    server.go_on();
    let secrets = home.path().join("base/userdata/secrets");
    until(&mut runtime, "both kept and the app going", |runtime| {
        let both = ["zq-lantern-111", "zq-lantern-222"];
        let kept = both.iter().all(|one| !holding(&secrets, one).is_empty());
        kept && runtime.state.leaving().is_none()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The last change of the settings, whatever was asked for after it.
fn last_change(runtime: &Runtime<App>) -> (u64, Value) {
    let mut all = actions(runtime).iter().rev();
    let found = all.find_map(|one| match one {
        Action::Call { number, call } if call.method == "server.updateSettings" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    found.expect("a change")
}

/// A quit sends it first. A server that goes takes it along.
#[test]
fn a_typed_secret_is_named_before_its_server_is_removed() {
    let mut runtime = tall("providers-second");
    let state = Connection::Connected { failures: 0 };
    runtime.update(|app, _| app.main_mut().expect("main").view.connection = state);
    settle(&mut runtime);
    let loses = crate::environments_page::lost_on_removal(&mut runtime);
    assert!(!loses.contains("the typed secret"), "{loses}");
    let key = row_id(&runtime, "ANTHROPIC_API_KEY");
    type_in(&mut runtime, &format!("provider-var-value-{key}"), TYPED);
    let loses = crate::environments_page::lost_on_removal(&mut runtime);
    assert!(loses.contains("the typed secret of Work"), "{loses}");
    assert!(!loses.contains(TYPED));
}

/// What waits for a secret's answer goes with a quit, and with the settings closed before that
/// answer; a quit names what a server does not take.
#[test]
fn a_secret_that_waits_for_one_before_it_is_still_sent_or_named() {
    let typed_second = || {
        let mut runtime = tall("providers-second");
        let first = send_a_key(&mut runtime);
        let key = row_id(&runtime, "ANTHROPIC_API_KEY");
        let value = format!("provider-var-value-{key}");
        type_in(&mut runtime, &value, "zq-second");
        (runtime, first)
    };
    let quit = |runtime: &mut Runtime<App>| {
        let mut answer = None;
        runtime.update(|app, tx| answer = Some(quit_requested(app, tx)));
        settle(runtime);
        answer.expect("an answer")
    };

    // Typed and not left: the quit sends it once the one before it is answered.
    for refused in [false, true] {
        let (mut runtime, first) = typed_second();
        assert_eq!(quit(&mut runtime), QuitResponse::Defer);
        assert!(runtime.find("quit-files").is_none());
        let saved = as_it_is(&runtime);
        answer(&mut runtime, first, Ok(saved.clone()));
        let (number, payload) = last_change(&runtime);
        assert_ne!(number, first);
        assert!(payload.to_string().contains("zq-second"));
        assert!(runtime.state.leaving().is_some());
        if refused {
            answer(&mut runtime, number, Err("No room."));
            let said = format!("{:?}", runtime.elements());
            assert!(said.contains("the typed secret of Work"), "{said}");
            // It comes by itself, and is not answered at once.
            runtime.frame(1.0);
            press(&mut runtime, "quit-stay");
        } else {
            answer(&mut runtime, number, Ok(saved));
            assert!(runtime.find("quit-files").is_none());
        }
        assert!(runtime.state.leaving().is_none());
    }

    let (mut runtime, first) = typed_second();
    press(&mut runtime, "close-settings");
    assert_eq!(toasted(&runtime), None);
    let saved = as_it_is(&runtime);
    answer(&mut runtime, first, Ok(saved));
    let (number, payload) = last_change(&runtime);
    assert_ne!(number, first);
    assert!(payload.to_string().contains("zq-second"));
    // A refusal of it is still said, over the window.
    answer(&mut runtime, number, Err("No room."));
    assert_eq!(
        toasted(&runtime),
        toast("Could not update provider instance", "No room.")
    );
}

#[test]
fn a_typed_secret_is_not_lost_without_a_word_when_its_card_goes() {
    // A name that cannot be, and the page is left.
    let mut runtime = tall("providers-second");
    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let bad = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-value-{bad}"), TYPED);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    assert_eq!(
        toasted(&runtime),
        toast(
            "Fix the variable name first",
            "The typed value was not saved."
        )
    );

    // Removed on another device: it is not made again, and that is said.
    let mut runtime = tall("providers-second");
    let key = row_id(&runtime, "ANTHROPIC_API_KEY");
    type_in(&mut runtime, &format!("provider-var-value-{key}"), TYPED);
    let sent = calls_made(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    let all = config["settings"]["providerInstances"]
        .as_object_mut()
        .expect("instances");
    all.remove("claude_work");
    let listed = config["providers"].as_array_mut().expect("a list");
    listed.retain(|one| one["instanceId"] != "claude_work");
    main.set_config(&config);
    settle(&mut runtime);
    assert_eq!(calls_made(&runtime), sent);
    assert_eq!(
        toasted(&runtime),
        toast("The typed value was not saved", "Work is no longer there.")
    );

    // The card goes while its value is half typed: what is stored stays.
    let mut runtime = tall("providers-second");
    let key = row_id(&runtime, "ANTHROPIC_API_KEY");
    type_in(&mut runtime, &format!("provider-var-value-{key}"), TYPED);
    let sent = calls_made(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    let listed = config["providers"].as_array_mut().expect("a list");
    listed.retain(|one| one["instanceId"] != "claude_work");
    main.set_config(&config);
    settle(&mut runtime);
    assert_eq!(calls_made(&runtime), sent);
    assert_eq!(
        toasted(&runtime),
        toast(
            "The typed value was not saved",
            "It was typed for Work and not finished."
        )
    );
}

#[test]
fn a_secret_typed_in_the_wizard_is_asked_about_at_a_quit() {
    let mut runtime = tall("providers-second");
    // The card behind it has one too, which the missing name holds back: both are named.
    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let bad = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-value-{bad}"), TYPED);
    // No way back to the list first: that would leave the card.
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_add_provider();
    settle(&mut runtime);
    press(&mut runtime, "add-driver-opencode");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-label", "Night");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-config-serverPassword", TYPED);
    let mut quit = None;
    runtime.update(|app, tx| quit = Some(quit_requested(app, tx)));
    settle(&mut runtime);
    assert_eq!(quit, Some(QuitResponse::Defer));
    let said = format!("{:?}", runtime.elements());
    assert!(said.contains("the typed secret of Night"), "{said}");
    assert!(said.contains("the typed secret of Work"), "{said}");
    assert!(!said.contains(TYPED));
}

fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(
            start.elapsed() < PATIENCE,
            "{what} did not happen. {:?}",
            runtime
                .state
                .main()
                .map(talia_native::app::Main::notices_said)
        );
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The files under `folder` that have these words in them.
fn holding(folder: &Path, words: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return found;
    };
    for path in entries.filter_map(Result::ok).map(|entry| entry.path()) {
        if path.is_dir() {
            found.extend(holding(&path, words));
        } else {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if bytes
                .windows(words.len())
                .any(|part| part == words.as_bytes())
            {
                found.push(path);
            }
        }
    }
    found
}

/// Whether any file under `folder` holds these words.
fn holds(folder: &std::path::Path, words: &str) -> bool {
    !holding(folder, words).is_empty()
}

#[test]
fn a_second_claude_account_is_added_used_and_removed_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let settings = home.path().join("base/userdata/settings.json");
    let written: Value = serde_json::from_str(&read(&settings)).expect("the settings");
    let claude = &written["providerInstances"]["claudeAgent"]["config"]["binaryPath"];
    let claude = claude.as_str().expect("the scripted claude").to_owned();
    let work = home.path().join("work-account");
    std::fs::create_dir_all(&work).expect("a folder");

    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store.clone(), talia_native::clock);
    // Tall enough for the list of models under the card.
    let mut runtime = host.headless_runtime_with_on_ready(WHOLE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.server_config().loaded())
    });

    press(&mut runtime, "open-settings");
    press(&mut runtime, "nav-providers");
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-driver-claudeAgent");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-label", "Work");
    press(&mut runtime, "add-next");
    type_in(&mut runtime, "add-config-binaryPath", &claude);
    type_in(
        &mut runtime,
        "add-config-homePath",
        &work.display().to_string(),
    );
    press(&mut runtime, "add-instance");
    until(&mut runtime, "the new instance's card", |runtime| {
        let editor = runtime.state.main().and_then(|main| main.provider_editor());
        editor.is_some_and(|editor| editor.instance == "claudeAgent_work")
            && runtime.find("add-provider-dialog").is_none()
    });

    press(&mut runtime, "provider-var-add");
    let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
    let id = rows.last().expect("the new row").id;
    type_in(&mut runtime, &format!("provider-var-name-{id}"), "ACCOUNT");
    type_in(&mut runtime, &format!("provider-var-value-{id}"), TYPED);
    return_key(&mut runtime);
    until(&mut runtime, "the stored secret", |runtime| {
        let editor = runtime.state.main().and_then(|main| main.provider_editor());
        editor.is_some_and(|editor| {
            let mut saved = editor.rows.iter().filter_map(|row| row.saved.as_ref());
            saved.any(|one| one.name == "ACCOUNT" && one.saved_secret)
        })
    });
    assert!(!format!("{:?}", runtime.elements()).contains(TYPED));
    let stored = read(&settings);
    assert!(stored.contains("claudeAgent_work"), "{stored}");
    assert!(!stored.contains(TYPED));
    // Nor in any file of the app's home.
    assert!(!holds(&home.path().join("home"), TYPED));
    // Only the name changes: the server keeps the key, as the turn below shows.
    rename(&mut runtime, "Day");
    until(&mut runtime, "the new name", |_| {
        read(&settings).contains("\"Day\"")
    });
    assert!(!read(&settings).contains(TYPED));

    // The message that it was added lies over the corner. It goes by itself after five seconds, and
    // the clock is the real one.
    if cross(&runtime).is_some() {
        close_message(&mut runtime);
    }

    // The server takes an own model and each wish about the list.
    const OWN: &str = "claude-lantern-preview";
    const SONNET: &str = "claude-sonnet-5-5";
    let work_of = |key: &str| {
        let stored: Value = serde_json::from_str(&read(&settings)).unwrap_or_default();
        stored["providerModelPreferences"]["claudeAgent_work"][key].to_string()
    };
    press(&mut runtime, "models-add");
    type_in(&mut runtime, "models-new", OWN);
    return_key(&mut runtime);
    until(&mut runtime, "the own model", |runtime| {
        read(&settings).contains(OWN)
            && runtime.find("models-new").is_none()
            && runtime.find(&format!("model-{OWN}")).is_some()
    });
    press(&mut runtime, &format!("model-star-{OWN}"));
    until(&mut runtime, "the star", |_| {
        let stored: Value = serde_json::from_str(&read(&settings)).unwrap_or_default();
        stored["favorites"].to_string().contains(OWN)
    });
    press(&mut runtime, &format!("model-down-{SONNET}"));
    until(&mut runtime, "the order", |_| {
        work_of("modelOrder").contains(SONNET)
    });
    press(&mut runtime, &format!("model-shown-{SONNET}"));
    until(&mut runtime, "the hidden model", |_| {
        work_of("hiddenModels").contains(SONNET)
    });

    // The model picker follows at once: the added one is there, the hidden one is not.
    let model = format!("model:claudeAgent_work:{SONNET}");
    let added = format!("model:claudeAgent_work:{OWN}");
    let open_picker = |runtime: &mut Runtime<App>| {
        press(runtime, "close-settings");
        assert!(runtime.find("settings").is_none());
        press(runtime, "model");
        until(runtime, "the new account's tab", |runtime| {
            runtime.find("models-tab:claudeAgent_work").is_some()
        });
        press(runtime, "models-tab:claudeAgent_work");
    };
    open_picker(&mut runtime);
    until(&mut runtime, "the added model", |runtime| {
        runtime.find(&added).is_some()
    });
    assert!(runtime.find(&model).is_none());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);

    press(&mut runtime, "open-settings");
    press(&mut runtime, "nav-providers");
    press(&mut runtime, "provider-claudeAgent_work");
    press(&mut runtime, &format!("model-shown-{SONNET}"));
    until(&mut runtime, "the model shown again", |_| {
        !work_of("hiddenModels").contains(SONNET)
    });
    open_picker(&mut runtime);
    until(
        &mut runtime,
        "the model shown again in the picker",
        |runtime| runtime.find(&model).is_some(),
    );
    let model = model.as_str();
    // The list is longer than the menu: down to the model.
    for _ in 0..40 {
        let (x, y) = runtime.find(model).expect("the model");
        if y < WHOLE.1 - 100.0 {
            break;
        }
        runtime.wheel(x, WHOLE.1 - 200.0, -60.0);
        settle(&mut runtime);
    }
    press(&mut runtime, model);
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "the new account's answer", |runtime| {
        let main = runtime.state.main();
        let row = main.and_then(|main| main.thread_row());
        row.is_some_and(|row| row.selection.instance_id == "claudeAgent_work")
            && read(&work.join("sessions.jsonl")).contains(TYPED)
            && main.is_some_and(|main| !main.is_running())
    });

    press(&mut runtime, "open-settings");
    press(&mut runtime, "nav-providers");
    press(&mut runtime, "provider-claudeAgent_work");
    press(&mut runtime, &format!("model-remove-{OWN}"));
    until(&mut runtime, "the own model gone", |_| {
        !read(&settings).contains(OWN)
    });
    press(&mut runtime, "settings-back");
    press(&mut runtime, "enable-claudeAgent_work");
    until(&mut runtime, "the switch off", |_| {
        let stored: Value = serde_json::from_str(&read(&settings)).unwrap_or_default();
        stored["providerInstances"]["claudeAgent_work"]["enabled"] == false
    });
    press(&mut runtime, "provider-claudeAgent_work");
    assert!(runtime.find("provider-delete").is_some());
    press(&mut runtime, "provider-delete");
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    press(&mut runtime, "remove-confirm");
    until(&mut runtime, "the removal", |runtime| {
        !read(&settings).contains("claudeAgent_work")
            && runtime.find("enable-claudeAgent_work").is_none()
    });

    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn while_a_secret_is_checked_its_button_turns_and_keeps_the_keyboard() {
    let mut runtime = tall("providers-sources");
    let id = row_id(&runtime, "GITHUB_TOKEN");
    let check = format!("provider-var-{id}-check");
    let state = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(check.as_str()));
        let one = one.expect("the button");
        (one.busy, one.disabled, one.focusable)
    };
    press(&mut runtime, &check);
    assert_eq!(state(&runtime), (true, true, true));
    let asked = actions(&runtime).len();
    let Some(&Action::Call { number, .. }) = actions(&runtime).last() else {
        panic!("nothing was checked");
    };
    press(&mut runtime, &check);
    assert_eq!(
        actions(&runtime).len(),
        asked,
        "a second press asks nothing"
    );
    let failed = json!({"_tag": "Failed", "detail": "No such item."});
    answer(&mut runtime, number, Ok(failed));
    assert_eq!(state(&runtime), (false, false, true));
}

#[test]
fn a_session_without_the_right_is_told_it_cannot_check_a_secret() {
    let mut runtime = tall("providers-sources");
    let id = row_id(&runtime, "GITHUB_TOKEN");
    let check = format!("provider-var-{id}-check");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_may_check_secrets(false);
    settle(&mut runtime);
    assert!(all_said(&runtime).contains("You cannot check secrets on this environment"));
    let before = actions(&runtime).len();
    press(&mut runtime, &check);
    assert_eq!(actions(&runtime).len(), before);
}

#[test]
fn a_session_without_the_right_is_shown_the_providers_and_may_press_none_of_them() {
    let mut runtime = scene("settings-providers");
    let enable = "enable-codex".to_owned();
    let off = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(key));
        one.map(|one| one.disabled)
    };
    assert_eq!(off(&runtime, &enable), Some(false));
    assert_eq!(off(&runtime, "add-provider"), Some(false));
    assert_eq!(off(&runtime, "providers-read-only"), None);

    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .may_manage(Some(false));
    });
    settle(&mut runtime);
    assert!(
        off(&runtime, "providers-read-only").is_some(),
        "it says why"
    );
    assert_eq!(off(&runtime, "add-provider"), None);
    assert_eq!(off(&runtime, &enable), Some(true));
    let before = main_of(&runtime).server_config().settings().clone();
    let count = actions(&runtime).len();
    runtime.click(&enable);
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), count, "nothing was asked");
    assert_eq!(main_of(&runtime).server_config().settings(), &before);
    press(&mut runtime, "provider-codex");
    assert!(off(&runtime, "providers-read-only").is_some());
    assert_eq!(off(&runtime, "provider-name"), Some(true));
    assert_eq!(off(&runtime, "account-sign-in"), None);
}

/// What the line of a provider says: its version, what its version wants, its state and why.
#[test]
fn a_providers_line_says_its_state_with_the_reason_and_warns_of_its_version() {
    let runtime = tall("settings-providers-states");
    let said = |instance: &str| {
        let line = format!("/provider-line-{instance}/");
        let all = runtime.elements().into_iter();
        // The letters of an account's sign are not among the words.
        let words = all.filter(|one| one.path.contains(&line));
        let words = words.filter(|one| !one.path.contains("provider-badge"));
        words.filter_map(|one| one.text).collect::<Vec<_>>()
    };
    assert_eq!(
        said("codex"),
        ["Codex", "Authenticated · ChatGPT Plus Subscription"]
    );
    let work = said("claude_work");
    assert_eq!(work[..2], ["Work", "v2.1.0"]);
    assert!(work[2].starts_with("Not authenticated · Claude is not signed in. Sign in"));
    assert_eq!(
        said("opencode")[1..],
        ["v0.9.2", "Needs attention · The program answered late."]
    );
    // Off is no fault: nothing is said of why.
    assert_eq!(said("antigravity").last().expect("a state"), "Disabled");
    let signs: Vec<String> = { runtime.elements().into_iter() }
        .filter(|one| one.key.as_deref() == Some("provider-advisory"))
        .filter_map(|one| one.label)
        .collect();
    assert_eq!(signs, ["Unsupported version", "Update available"]);
}

/// A provider is a step of its own: the list is away while it is open, and the way back leads
/// there and to its line.
#[test]
fn a_provider_opens_as_its_own_page_and_leads_back_to_the_list() {
    for size in [(1360.0, 860.0), (760.0, 700.0)] {
        let mut runtime = sized("settings-providers", size);
        assert_eq!(main_of(&runtime).picked_provider(), None);
        assert!(runtime.find("provider-detail").is_none());
        press(&mut runtime, "provider-claudeAgent");
        assert!(runtime.find("provider-detail").is_some());
        assert!(runtime.find("providers").is_none());
        assert!(runtime.find("usage-sources-empty").is_none());

        // Escape and the button are the same way.
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
        assert!(runtime.find("providers").is_some());
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        let main = main_of(&runtime);
        assert_eq!(
            main.shown_provider(),
            Some("claudeAgent"),
            "its line had the keyboard"
        );
        press(&mut runtime, "settings-back");
        assert_eq!(main_of(&runtime).shown_provider(), None);

        // One that the server has no longer says so, and is not another one.
        press(&mut runtime, "provider-claudeAgent");
        let main = runtime.state.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        let listed = config["providers"].as_array_mut().expect("a list");
        listed.retain(|one| one["instanceId"] != "claudeAgent");
        main.set_config(&config);
        settle(&mut runtime);
        assert!(runtime.find("provider-gone").is_some());
        assert!(runtime.find("provider-detail").is_none());
        // Opened anew the page starts at its list.
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_settings(Page::Providers);
        settle(&mut runtime);
        assert!(runtime.find("providers").is_some());
    }
}

#[test]
fn a_hub_is_added_with_a_key_that_is_masked_and_sent_once_and_removed_after_a_question() {
    let mut runtime = tall("settings-providers");
    assert!(runtime.find("usage-sources-empty").is_some());

    press(&mut runtime, "add-usage-hub");
    let count = actions(&runtime).len();
    press(&mut runtime, "usage-source-add");
    assert_eq!(actions(&runtime).len(), count, "nothing to send yet");
    type_in(&mut runtime, "usage-url", "https://hub.example.net:8318");
    type_in(&mut runtime, "usage-key", TYPED);
    assert!(!all_said(&runtime).contains(TYPED));
    press(&mut runtime, "usage-source-add");
    let (number, payload) = asked(&runtime);
    let id = "cliproxy-hub.example.net-8318";
    let entry = json!({"kind": "cliproxy", "url": "https://hub.example.net:8318",
        "managementKey": TYPED, "enabled": true});
    assert_eq!(
        payload,
        json!({"patch": {"usageLimitSources": {id: entry}}})
    );
    assert!(runtime.find("usage-source-dialog").is_none());
    assert!(!all_said(&runtime).contains(TYPED));

    // The server answers with all settings, and keeps only a marker of the key.
    let mut saved = main_of(&runtime).server_config().settings().clone();
    saved["usageLimitSources"] = json!({id: {"kind": "cliproxy",
        "url": "https://hub.example.net:8318", "managementKey": "redacted", "enabled": true}});
    answer(&mut runtime, number, Ok(saved));
    assert!(runtime.find("usage-sources-empty").is_none());

    let remove = format!("usage-source-remove-{id}");
    press(&mut runtime, &remove);
    assert!(runtime.find("usage-remove").is_some());
    let count = actions(&runtime).len();
    press(&mut runtime, "usage-remove-cancel");
    assert_eq!(actions(&runtime).len(), count);
    press(&mut runtime, &remove);
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    press(&mut runtime, "usage-remove-confirm");
    let (_, payload) = asked(&runtime);
    assert_eq!(payload, json!({"patch": {"usageLimitSources": {id: null}}}));
    assert!(runtime.find("usage-remove").is_none());

    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .may_manage(Some(false));
    });
    settle(&mut runtime);
    assert!(runtime.find(&format!("usage-source-{id}")).is_some());
    assert!(runtime.find(&remove).is_none());
    assert!(runtime.find("add-usage-hub").is_none());
}

/// The server's answer on this session's right arrives, over whatever is open.
fn told(runtime: &mut Runtime<App>, may: bool) {
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .may_manage(Some(may));
    });
    settle(runtime);
}

#[test]
fn what_is_open_when_the_right_is_denied_goes_and_sends_nothing() {
    let mut runtime = tall("settings-providers");
    press(&mut runtime, "add-usage-hub");
    type_in(&mut runtime, "usage-url", "https://hub.example.net:8318");
    type_in(&mut runtime, "usage-key", TYPED);
    let count = actions(&runtime).len();
    told(&mut runtime, false);
    assert!(runtime.find("usage-source-dialog").is_none());
    assert_eq!(actions(&runtime).len(), count);
    told(&mut runtime, true);
    assert!(
        runtime.find("usage-source-dialog").is_none(),
        "it does not come back"
    );

    press(&mut runtime, "add-usage-hub");
    type_in(&mut runtime, "usage-url", "https://hub.example.net:8318");
    type_in(&mut runtime, "usage-key", TYPED);
    press(&mut runtime, "usage-source-add");
    let (number, payload) = asked(&runtime);
    let mut saved = main_of(&runtime).server_config().settings().clone();
    saved["usageLimitSources"] = payload["patch"]["usageLimitSources"].clone();
    answer(&mut runtime, number, Ok(saved));
    press(
        &mut runtime,
        "usage-source-remove-cliproxy-hub.example.net-8318",
    );
    assert!(runtime.find("usage-remove").is_some());
    let count = actions(&runtime).len();
    told(&mut runtime, false);
    assert!(runtime.find("usage-remove").is_none());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.remove_usage_source(10.0, 0.4);
    });
    assert_eq!(actions(&runtime).len(), count);

    told(&mut runtime, true);
    press(&mut runtime, "add-provider");
    assert!(main_of(&runtime).adding_provider().is_some());
    told(&mut runtime, false);
    assert!(main_of(&runtime).adding_provider().is_none());
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").add_provider(false);
    });
    assert_eq!(actions(&runtime).len(), count);
}

#[test]
fn without_the_right_the_text_generators_are_locked_and_a_yes_unlocks_them() {
    let mut runtime = sized("generators", WHOLE);
    press(&mut runtime, "generators-add");
    told(&mut runtime, false);
    assert!(runtime.find("generator-services").is_none());
    assert!(runtime.find("generators-add").is_none());
    let count = actions(&runtime).len();
    let switch = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some("generator-enable-openai"));
        one.map(|one| one.disabled)
    };
    assert_eq!(switch(&runtime), Some(true), "shown and off");
    runtime.click("generator-enable-openai");
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.switch_generator("openai", false);
        main.ask_remove_generator("openai");
        main.remove_generator(10.0, 0.4);
        main.open_generator_form(None);
    });
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), count);
    assert!(runtime.find("generator-remove-confirm").is_none());
    assert!(runtime.find("generator-services").is_none());

    told(&mut runtime, true);
    assert!(runtime.find("generators-add").is_some());
    assert_eq!(switch(&runtime), Some(false));
}

#[test]
fn favourites_need_only_the_right_to_write_settings() {
    let mut runtime = sized("settings-provider", WHOLE);
    let stars = |runtime: &Runtime<App>| {
        let all = runtime.elements().into_iter();
        let stars = all.filter(|one| {
            let key = one.key.as_deref();
            key.is_some_and(|key| key.starts_with("model-star-"))
        });
        stars
            .map(|one| (one.key.expect("a key"), one.disabled))
            .collect::<Vec<_>>()
    };
    assert!(!stars(&runtime).is_empty());
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .may_write(Some(true));
    });
    told(&mut runtime, false);
    assert!(stars(&runtime).iter().all(|(_, off)| !off), "not locked");
    assert!(
        runtime.find("models-add").is_none(),
        "a model of one's own is"
    );
    let (star, _) = stars(&runtime).remove(0);
    let count = actions(&runtime).len();
    press(&mut runtime, &star);
    assert!(actions(&runtime).len() > count);

    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .may_write(Some(false));
    });
    settle(&mut runtime);
    assert!(stars(&runtime).iter().all(|(_, off)| *off));
    told(&mut runtime, true);
    assert!(stars(&runtime).iter().all(|(_, off)| !off));
    assert!(runtime.find("models-add").is_some());
}

/// A value typed into a sensitive variable is kept however the field is left: for another field,
/// another page or provider, with the settings closed or the app quit. One left as it was found
/// keeps what is stored. The server's secrets are the only files that have a value.
#[test]
fn a_typed_secret_is_kept_however_its_field_is_left() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(TALL, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the providers", |runtime| {
        let config = runtime.state.main().map(|main| main.server_config());
        config.is_some_and(|config| config.value()["providers"].as_array().is_some())
    });

    let secrets = home.path().join("base/userdata/secrets");
    let kept_only_by_the_server = |value: &str| {
        let found = holding(home.path(), value);
        !found.is_empty() && found.iter().all(|file| file.starts_with(&secrets))
    };
    let card = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_settings(Page::Providers);
        main.show_provider("claudeAgent");
        settle(runtime);
    };
    type Leave = fn(&mut Runtime<App>);
    let ways: [(&str, Leave); 5] = [
        ("FIELD", |runtime| {
            runtime.key(KeyEvent::from(Key::Tab));
        }),
        ("PAGE", |runtime| {
            let main = runtime.state.main_mut().expect("the main screen");
            main.open_settings(Page::General);
        }),
        ("PROVIDER", |runtime| {
            let main = runtime.state.main_mut().expect("the main screen");
            main.show_provider("codex");
        }),
        ("CLOSE", |runtime| {
            let main = runtime.state.main_mut().expect("the main screen");
            main.close_settings();
        }),
        ("QUIT", |runtime| {
            runtime.update(talia_native::app::quit);
        }),
    ];
    let value = |way: usize| format!("zq-lantern-{way}{way}{way}");
    for (way, (name, leave)) in ways.iter().enumerate() {
        if *name == "QUIT" {
            // A stored secret whose field is only visited is not written over.
            card(&mut runtime);
            let id = row_id(&runtime, "PASS_FIELD");
            press(&mut runtime, &format!("provider-var-value-{id}"));
            runtime.key(KeyEvent::from(Key::Tab));
            let main = runtime.state.main_mut().expect("the main screen");
            main.close_settings();
            settle(&mut runtime);
        }
        card(&mut runtime);
        press(&mut runtime, "provider-var-add");
        let rows = &main_of(&runtime).provider_editor().expect("a card").rows;
        let id = rows.last().expect("the new row").id;
        let name_of_it = format!("PASS_{name}");
        type_in(
            &mut runtime,
            &format!("provider-var-name-{id}"),
            &name_of_it,
        );
        type_in(
            &mut runtime,
            &format!("provider-var-value-{id}"),
            &value(way),
        );
        leave(&mut runtime);
        settle(&mut runtime);
        let start = Instant::now();
        while !kept_only_by_the_server(&value(way)) {
            assert!(start.elapsed() < PATIENCE, "not kept: {name}");
            runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
        if *name != "QUIT" {
            // Heard, so the next change does not wait behind this one.
            until(&mut runtime, "the answer", |runtime| {
                let config = main_of(runtime).server_config().value();
                let entry = &config["settings"]["providerInstances"]["claudeAgent"];
                entry["environment"].to_string().contains(&name_of_it)
            });
        }
    }
    for (way, (name, _)) in ways.iter().enumerate() {
        assert!(
            kept_only_by_the_server(&value(way)),
            "no longer kept: {name}"
        );
    }
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_add_and_remove_dialogs_stay_inside_a_narrow_window() {
    for (name, key) in [
        ("providers-add", "add-provider-dialog"),
        ("providers-add-config", "add-provider-dialog"),
        ("providers-remove", "remove-provider"),
    ] {
        let mut runtime = crate::scene(name);
        runtime.set_viewport((320.0, 800.0), 1.0);
        crate::settle(&mut runtime);
        for element in runtime.elements() {
            let [x, _, width, _] = element.rect;
            let inside = element.path.contains(key) && !element.inert;
            assert!(
                !inside || (x >= 0.0 && x + width <= 320.0),
                "{name}: {} at {x}, {width} wide",
                element.path
            );
        }
        assert!(runtime.find(key).is_some(), "{name}");
    }
    // The window that updates everything, opened from the release pill.
    let mut runtime = crate::scene("update-server");
    press(&mut runtime, "release");
    runtime.set_viewport((320.0, 800.0), 1.0);
    crate::settle(&mut runtime);
    let card = (runtime.elements().into_iter())
        .find(|element| element.path.ends_with("updates-card"))
        .expect("the window");
    let [x, _, width, _] = card.rect;
    assert!(x >= 0.0 && x + width <= 320.0, "{width} wide at {x}");
}
