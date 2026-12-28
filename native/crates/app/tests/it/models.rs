//! The open list of models: searching it, its favourites and providers, its keys, and a mark that
//! a real server keeps.

use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native::field::Menu;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::forks::Origins;
use talia_native_client::shell::Access;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, PATIENCE, Server as Talia};

use crate::{scene, settle, ways};

fn main_of(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn stroke(runtime: &mut Runtime<App>, event: KeyEvent) {
    runtime.key(event);
    settle(runtime);
}

/// ⌘ on a Mac and Ctrl elsewhere, with a key.
fn command(key: Key, shift: bool) -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    KeyEvent {
        key,
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            shift,
            ..Mods::default()
        },
    }
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    element.label.clone()
}

/// The keys of the model rows, from the top.
fn rows(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let keys = elements.into_iter().filter_map(|one| one.key);
    keys.filter(|key| key.starts_with("model:")).collect()
}

fn model(runtime: &Runtime<App>) -> (String, String) {
    let chosen = main_of(runtime).selection().expect("a model");
    (chosen.instance_id.clone(), chosen.model.clone())
}

fn open(runtime: &Runtime<App>) -> bool {
    main_of(runtime).menu() == Some(Menu::Model)
}

/// The changes of settings that were asked for.
fn saves(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let of = |action: &Action| match action {
        Action::Call { number, call } if call.method == "server.updateSettings" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    };
    actions.iter().filter_map(of).collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

/// A scene of the open list, with the keys in its search field as a press on the control leaves
/// them.
fn listed(name: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    press(&mut runtime, "model-search");
    runtime
}

#[test]
fn the_control_of_the_field_opens_the_list_ready_to_be_searched() {
    let mut runtime = listed("model-favourites");
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    press(&mut runtime, "model");
    type_in(&mut runtime, "kim");
    assert_eq!(rows(&runtime), ["model:opencode:openrouter/kimi-k3"]);
}

#[test]
fn three_letters_find_a_model_and_return_takes_it() {
    let mut runtime = listed("model-favourites");
    type_in(&mut runtime, "kim");
    assert_eq!(rows(&runtime), ["model:opencode:openrouter/kimi-k3"]);
    // The tabs are away while every provider is searched.
    assert!(runtime.find("model-tabs").is_none());
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert!(!open(&runtime));
    assert_eq!(
        model(&runtime),
        ("opencode".into(), "openrouter/kimi-k3".into())
    );
    // The message field has the keys again.
    type_in(&mut runtime, "x");
    assert_eq!(main_of(&runtime).draft.text, "x");
}

#[test]
fn the_arrows_move_over_what_was_found_and_escape_leaves_the_model_as_it_was() {
    let mut runtime = listed("model-favourites");
    let before = model(&runtime);
    type_in(&mut runtime, "gpt");
    assert_eq!(
        rows(&runtime),
        ["model:codex:gpt-6", "model:codex:gpt-6-mini"]
    );
    stroke(&mut runtime, KeyEvent::from(Key::Down));
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(!open(&runtime));
    assert_eq!(model(&runtime), before);
    press(&mut runtime, "model");
    type_in(&mut runtime, "gpt");
    stroke(&mut runtime, KeyEvent::from(Key::Down));
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert_eq!(model(&runtime), ("codex".into(), "gpt-6-mini".into()));
}

#[test]
fn a_list_that_was_only_opened_changes_nothing_on_return() {
    let mut runtime = listed("model-favourites");
    let before = model(&runtime);
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert!(open(&runtime), "no line is marked");
    assert_eq!(model(&runtime), before);
    // The arrows go round, from the first or the last.
    stroke(&mut runtime, KeyEvent::from(Key::Up));
    stroke(&mut runtime, KeyEvent::from(Key::Down));
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert_eq!(
        model(&runtime),
        ("claudeAgent".into(), "claude-sonnet-5-5".into())
    );
}

/// The models the server was told to give the thread, with the number of each call.
fn given(runtime: &Runtime<App>) -> Vec<(u64, String)> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let of = |action: &Action| match action {
        Action::Call { number, call } if call.payload["type"] == "thread.model-selection.set" => {
            let model = call.payload["modelSelection"]["model"].as_str();
            Some((*number, model.expect("a model").to_owned()))
        }
        _ => None,
    };
    actions.iter().filter_map(of).collect()
}

/// The open thread runs on `model` from place `sequence` of the server's events on.
fn runs_on(runtime: &mut Runtime<App>, model: &str, sequence: i64) {
    runs_with(runtime, sequence, |selection| {
        selection.model = model.to_owned();
    });
}

fn runs_with(runtime: &mut Runtime<App>, sequence: i64, with: impl FnOnce(&mut ModelSelection)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let id = main.thread_id().expect("a thread").to_owned();
        let mut view = main.view.clone();
        let shell = std::sync::Arc::make_mut(&mut view.shell);
        shell.sequence = Some(sequence);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == id);
        let row = std::sync::Arc::make_mut(row.expect("its row"));
        with(&mut row.selection);
        main.show_at_once(view);
    });
    settle(runtime);
}

fn pick(runtime: &mut Runtime<App>, slug: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.choose_model("claudeAgent", slug);
    });
    settle(runtime);
}

#[test]
fn a_chosen_model_is_the_threads_at_once_and_what_another_window_chooses_later_is_followed() {
    let mut runtime = scene("model-favourites");
    let (sonnet, haiku) = ("claude-sonnet-5-5", "claude-haiku-5-5");
    pick(&mut runtime, sonnet);
    pick(&mut runtime, haiku);
    let calls = given(&runtime);
    let models: Vec<&str> = calls.iter().map(|(_, model)| model.as_str()).collect();
    assert_eq!(models, [sonnet, haiku]);
    // The first answer is not the last pick's, and until the list has it the pick is shown.
    answer(&mut runtime, calls[0].0, Ok(json!({"sequence": 70})));
    runs_on(&mut runtime, sonnet, 70);
    assert_eq!(model(&runtime).1, haiku);
    answer(&mut runtime, calls[1].0, Ok(json!({"sequence": 71})));
    assert_eq!(model(&runtime).1, haiku);
    runs_on(&mut runtime, haiku, 71);
    runs_on(&mut runtime, sonnet, 72);
    assert_eq!(model(&runtime).1, sonnet, "another window's");
    // The same again is nothing to save, and another account's model waits for a message.
    pick(&mut runtime, sonnet);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.choose_model("codex", "gpt-6");
    });
    settle(&mut runtime);
    assert_eq!(given(&runtime).len(), 2);
    assert_eq!(model(&runtime).1, "gpt-6");
}

#[test]
fn a_model_that_was_not_saved_is_said_and_goes_with_the_next_message() {
    let mut runtime = scene("model-favourites");
    pick(&mut runtime, "claude-haiku-5-5");
    let (number, _) = given(&runtime).pop().expect("a save");
    let refusal = Refusal {
        tag: "OrchestrationV2DispatchCommandError".to_owned(),
        text: "The thread is busy.".to_owned(),
    };
    answer(&mut runtime, number, Err(refusal));
    let elements = runtime.elements();
    let said = |words: &str| {
        let mut texts = elements.iter().filter_map(|one| one.text.as_deref());
        texts.any(|text| text.contains(words))
    };
    assert!(said("Could not apply model selection"));
    assert!(said("This model pick was not saved."));
    assert_eq!(sent_model(&mut runtime), Some("claude-haiku-5-5".into()));
}

/// It may wait for its turn, and what is chosen after it is for those after it.
#[test]
fn every_message_names_the_model_it_was_written_for() {
    let mut runtime = scene("model-favourites");
    runtime.update(|app, _| app.main_mut().expect("the main screen").close_menu());
    let own = model(&runtime).1;
    assert_eq!(sent_model(&mut runtime), Some(own));
    pick(&mut runtime, "claude-haiku-5-5");
    let (number, _) = given(&runtime).pop().expect("a save");
    answer(&mut runtime, number, Ok(json!({"sequence": 70})));
    runs_on(&mut runtime, "claude-haiku-5-5", 70);
    assert_eq!(sent_model(&mut runtime), Some("claude-haiku-5-5".into()));
}

#[test]
fn a_pick_whose_answer_was_lost_with_the_connection_gives_way_to_the_thread() {
    let mut runtime = scene("model-favourites");
    let (sonnet, haiku) = ("claude-sonnet-5-5", "claude-haiku-5-5");
    pick(&mut runtime, haiku);
    runtime.update(|app, _| {
        let main = app.main().expect("the main screen");
        let (view, config) = (main.view.clone(), main.server_config().value().clone());
        let thread = main.thread_id().expect("a thread").to_owned();
        app.replace_scripted();
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
        main.show_at_once(view);
        main.act(Action::Open(Some(thread)));
    });
    settle(&mut runtime);
    runs_on(&mut runtime, haiku, 70);
    runs_on(&mut runtime, sonnet, 71);
    assert_eq!(model(&runtime).1, sonnet, "another window's");
}

/// Sends a message, and says which model goes with it.
fn sent_model(runtime: &mut Runtime<App>) -> Option<String> {
    let model = sent_selection(runtime)?;
    Some(model["model"].as_str().expect("a model").to_owned())
}

fn sent_selection(runtime: &mut Runtime<App>) -> Option<Value> {
    press(runtime, "message");
    type_in(runtime, "Go on.");
    stroke(runtime, KeyEvent::from(Key::Enter));
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let mut sent = actions.iter().rev().filter_map(|action| match action {
        Action::Send { message, .. } => Some(message.model.clone()),
        _ => None,
    });
    sent.next().expect("a message")
}

#[test]
fn a_thread_whose_model_is_gone_shows_and_sends_one_of_the_list() {
    let mut runtime = scene("model-favourites");
    runtime.update(|app, _| app.main_mut().expect("the main screen").close_menu());
    runs_on(&mut runtime, "claude-opus-3", 60);
    assert_eq!(model(&runtime).1, "claude-opus-5-5");
    let button = label(&runtime, "model").expect("the model button");
    assert_eq!(button, "Model: Opus 5.5");
    assert!(given(&runtime).is_empty(), "looking changes nothing");
    assert_eq!(sent_model(&mut runtime), Some("claude-opus-5-5".into()));
}

/// As refurnish, whose stored options go with whatever model is shown.
#[test]
fn the_model_in_the_place_of_one_that_is_gone_keeps_the_effort() {
    let mut runtime = scene("model-provider-missing");
    runs_with(&mut runtime, 60, |selection| {
        selection.model = "claude-opus-3".into();
        let effort = json!([{"id": "effort", "value": "high"}, {"id": "lost", "value": true}]);
        selection.options = serde_json::from_value(effort).expect("options");
    });
    assert_eq!(
        sent_selection(&mut runtime),
        Some(
            json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5",
            "options": [{"id": "effort", "value": "high"}]})
        )
    );
}

/// The open thread is on an account that the machine no longer has, whose program was `driver`.
/// `hands_over`: another program can go on with it.
fn on_a_gone_account(
    runtime: &mut Runtime<App>,
    model: &str,
    driver: Option<&str>,
    hands_over: bool,
) {
    runtime.update(|app, _| app.main_mut().expect("the main screen").close_menu());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_mut().expect("a thread");
        let origins = Origins {
            driver: driver.map(str::to_owned),
            hands_over,
            ..Origins::default()
        };
        std::sync::Arc::make_mut(thread).origins = std::sync::Arc::new(origins);
        main.show_at_once(view);
    });
    runs_with(runtime, 60, |selection| {
        selection.instance_id = "claude_work".into();
        selection.model = model.to_owned();
    });
}

#[test]
fn a_thread_whose_account_is_gone_goes_on_with_another_of_its_program() {
    for (own, taken) in [
        ("claude-sonnet-5-5", "claude-sonnet-5-5"),
        ("claude-opus-3", "claude-opus-5-5"),
    ] {
        let mut runtime = scene("model-favourites");
        on_a_gone_account(&mut runtime, own, Some("claudeAgent"), false);
        assert_eq!(model(&runtime), ("claudeAgent".into(), taken.into()));
        assert!(given(&runtime).is_empty(), "looking changes nothing");
        let sent = sent_selection(&mut runtime).expect("a model");
        assert_eq!(sent, json!({"instanceId": "claudeAgent", "model": taken}));
    }
}

/// The server hands the conversation over, as where a person picks another program.
#[test]
fn a_thread_of_a_program_without_an_account_goes_on_with_another_program() {
    let mut runtime = scene("model-favourites");
    let mut config = main_of(&runtime).server_config().value().clone();
    config["providers"][0]["enabled"] = json!(false);
    config["settings"]["providerInstances"]["claudeAgent"] =
        json!({"driver": "claudeAgent", "enabled": false});
    on_a_gone_account(&mut runtime, "claude-sonnet-5-5", Some("claudeAgent"), true);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
    });
    settle(&mut runtime);
    let sent = sent_selection(&mut runtime).expect("a model");
    assert_eq!(sent, json!({"instanceId": "codex", "model": "gpt-6"}));
}

/// It goes to the account that the field showed when the thread was left.
#[test]
fn a_waiting_message_of_a_thread_that_was_left_keeps_its_account() {
    let mut runtime = scene("model-favourites");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let mut config = main_of(&runtime).server_config().value().clone();
    config["providers"][0]["enabled"] = json!(false);
    config["settings"]["providerInstances"]["claudeAgent"] =
        json!({"driver": "claudeAgent", "enabled": false});
    on_a_gone_account(&mut runtime, "claude-sonnet-5-5", Some("claudeAgent"), true);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
    });
    let upload = ways::attaching(&mut runtime);
    press(&mut runtime, "message");
    type_in(&mut runtime, "Go on.");
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert!(ways::sent(&runtime).is_empty(), "it waits for its file");
    let other = if thread == "t3" { "t2" } else { "t3" };
    ways::open(&mut runtime, other);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.thread = None;
        // Another window gives the thread less access meanwhile, which is not taken back.
        let shell = std::sync::Arc::make_mut(&mut view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == thread);
        std::sync::Arc::make_mut(row.expect("its row")).access = Access::Supervised;
        main.show_at_once(view);
    });
    ways::reply(&mut runtime, upload, Ok(Value::Null));
    let (to, message) = ways::sent(&runtime).pop().expect("a message");
    assert_eq!(to, thread);
    let codex = json!({"instanceId": "codex", "model": "gpt-6"});
    assert_eq!(message.model, Some(codex));
    assert_eq!(message.access, None);
}

/// Where no other program can go on with it.
#[test]
fn a_thread_that_cannot_be_handed_over_keeps_its_account() {
    for driver in [None, Some("grok")] {
        let mut runtime = scene("model-favourites");
        on_a_gone_account(&mut runtime, "claude-sonnet-5-5", driver, false);
        let own = ("claude_work".into(), "claude-sonnet-5-5".into());
        assert_eq!(model(&runtime), own);
    }
}

/// The person picked another account of the same program, which was turned off since.
#[test]
fn a_pick_for_an_account_that_is_off_keeps_its_model() {
    let mut runtime = scene("model-favourites");
    let mut config = main_of(&runtime).server_config().value().clone();
    let mut work = config["providers"][0].clone();
    work["instanceId"] = json!("claude_work");
    config["providers"]
        .as_array_mut()
        .expect("providers")
        .push(work);
    config["settings"]["providerInstances"]["claude_work"] =
        json!({"driver": "claudeAgent", "enabled": true});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
        main.choose_model("claude_work", "claude-haiku-5-5");
    });
    assert_eq!(model(&runtime).0, "claude_work");
    let last = config["providers"].as_array().expect("providers").len() - 1;
    config["providers"][last]["enabled"] = json!(false);
    config["settings"]["providerInstances"]["claude_work"]["enabled"] = json!(false);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
    });
    settle(&mut runtime);
    let kept = ("claudeAgent".into(), "claude-haiku-5-5".into());
    assert_eq!(model(&runtime), kept);
}

fn tabs(runtime: &Runtime<App>) -> Vec<String> {
    let keys = runtime.elements().into_iter().filter_map(|one| one.key);
    keys.filter_map(|key| key.strip_prefix("models-tab:").map(str::to_owned))
        .collect()
}

/// The project of the open thread, or another, switches an account off or on for itself.
fn switch(runtime: &mut Runtime<App>, project: Option<&str>, account: &str, on: bool) {
    let own = main_of(runtime).thread_row().expect("a thread");
    let project = project.unwrap_or(&own.project_id).to_owned();
    let mut config = main_of(runtime).server_config().value().clone();
    config["settings"]["projectSettingsOverrides"][project]["providerInstances"][account] =
        json!({"enabled": on});
    runtime.update(move |app, _| {
        app.main_mut().expect("the main screen").set_config(&config);
    });
    settle(runtime);
}

#[test]
fn an_account_that_the_threads_project_has_off_is_not_in_the_list() {
    let mut runtime = listed("model-favourites");
    let codex = "model:codex:gpt-6".to_owned();
    assert!(rows(&runtime).contains(&codex));
    let all = tabs(&runtime);
    assert!(all.contains(&"codex".to_owned()));

    switch(&mut runtime, Some("another-project"), "codex", false);
    assert_eq!(tabs(&runtime), all, "it is off elsewhere");

    switch(&mut runtime, None, "codex", false);
    let mut left = all.clone();
    left.retain(|one| one != "codex");
    assert_eq!(tabs(&runtime), left);
    assert!(!rows(&runtime).contains(&codex), "nor as a favourite");
    type_in(&mut runtime, "gpt");
    assert!(!rows(&runtime).iter().any(|row| row.contains("codex")));

    switch(&mut runtime, None, "codex", true);
    press(&mut runtime, &codex);
    assert_eq!(model(&runtime), ("codex".into(), "gpt-6".into()));

    // What was picked goes to another account when it is switched off after.
    switch(&mut runtime, None, "codex", false);
    assert_ne!(model(&runtime).0, "codex");
}

#[test]
fn an_account_that_only_the_threads_project_has_on_is_in_the_list() {
    let mut runtime = listed("model-favourites");
    let mut config = main_of(&runtime).server_config().value().clone();
    for one in config["providers"].as_array_mut().expect("providers") {
        if one["instanceId"] == "codex" {
            one["enabled"] = json!(false);
        }
    }
    config["settings"]["providerInstances"]["codex"] = json!({"driver": "codex", "enabled": false});
    runtime.update(move |app, _| {
        app.main_mut().expect("the main screen").set_config(&config);
    });
    settle(&mut runtime);
    assert!(!tabs(&runtime).contains(&"codex".to_owned()));
    switch(&mut runtime, None, "codex", true);
    assert!(tabs(&runtime).contains(&"codex".to_owned()));
}

#[test]
fn a_search_that_finds_nothing_says_so() {
    let mut runtime = listed("model-favourites");
    type_in(&mut runtime, "zzz");
    assert!(rows(&runtime).is_empty());
    assert!(runtime.find("no-models").is_some());
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert!(open(&runtime), "there is nothing to take");
}

#[test]
fn the_favourites_stand_first_and_a_star_takes_one_away() {
    let mut runtime = scene("model-favourites");
    let sonnet = "model:claude-sonnet-5-5";
    assert_eq!(rows(&runtime), [sonnet, "model:codex:gpt-6"]);
    press(&mut runtime, "star:claudeAgent:claude-sonnet-5-5");
    assert!(open(&runtime), "a star does not take the model");
    let (number, asked) = saves(&runtime).pop().expect("a save");
    assert_eq!(
        asked,
        json!({"patch": {"setModelFavorites": [
            {"provider": "claudeAgent", "model": "claude-sonnet-5-5", "favorite": false}]}})
    );
    let kept = json!({"favorites": [{"provider": "codex", "model": "gpt-6"}]});
    answer(&mut runtime, number, Ok(kept));
    assert_eq!(rows(&runtime), ["model:codex:gpt-6"]);
}

#[test]
fn a_favourite_is_the_first_of_its_providers_models() {
    let runtime = scene("model-provider");
    assert_eq!(
        rows(&runtime),
        [
            "model:claude-sonnet-5-5",
            "model:claude-opus-5-5",
            "model:claude-haiku-5-5"
        ]
    );
}

#[test]
fn a_mark_the_server_refuses_is_said() {
    let mut runtime = scene("model-provider");
    press(&mut runtime, "star:claudeAgent:claude-opus-5-5");
    let (number, asked) = saves(&runtime).pop().expect("a save");
    assert_eq!(asked["patch"]["setModelFavorites"][0]["favorite"], true);
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The server is away.".to_owned(),
    };
    answer(&mut runtime, number, Err(refusal));
    assert_eq!(
        main_of(&runtime).notice.as_deref(),
        Some("Not saved. The server is away.")
    );
}

#[test]
fn a_new_model_and_older_ones_are_marked_and_put_away() {
    let mut runtime = scene("model-provider");
    let sonnet = label(&runtime, "model:claude-sonnet-5-5").expect("a row");
    assert!(sonnet.ends_with(", new"), "{sonnet}");
    assert!(runtime.find("model:claude-opus-4-5").is_none());
    press(&mut runtime, "older:claudeAgent");
    assert!(runtime.find("model:claude-opus-4-5").is_some());
    press(&mut runtime, "older:claudeAgent");
    assert!(runtime.find("model:claude-opus-4-5").is_none());
}

#[test]
fn a_provider_that_is_not_ready_says_why_and_offers_nothing() {
    let runtime = scene("model-not-ready");
    assert!(rows(&runtime).is_empty());
    let tip = label(&runtime, "models-tab:cursor").expect("its tab");
    assert!(
        tip.ends_with("Unavailable. Sign in to Cursor to use its models."),
        "{tip}"
    );
}

#[test]
fn a_provider_that_the_server_can_set_up_leads_to_its_card() {
    let mut runtime = scene("model-setup");
    assert!(runtime.find("no-models").is_none());
    let said = label(&runtime, "model-setup:cursor").expect("why");
    assert_eq!(said, "Sign in to Cursor to use its models.");
    press(&mut runtime, "model-setup-open:cursor");
    assert!(!open(&runtime));
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert_eq!(main_of(&runtime).shown_provider(), Some("cursor"));
}

#[test]
fn a_backend_that_cannot_be_used_says_why() {
    let runtime = scene("model-backends");
    assert!(runtime.find("model:opencode:openrouter/kimi-k3").is_some());
    let zen = label(&runtime, "backend:opencode:Zen").expect("a heading");
    assert!(zen.contains("No credit is left."), "{zen}");
    assert!(runtime.find("model:opencode:zen/glm-6").is_none());
}

#[test]
fn a_model_that_needs_an_update_is_said_under_its_provider_and_leads_to_the_settings() {
    let mut runtime = listed("model-favourites");
    let note = "model-update:codex";
    assert!(runtime.find(note).is_none(), "not under the favourites");
    press(&mut runtime, "models-tab:codex");
    assert_eq!(
        label(&runtime, note).as_deref(),
        Some("Update the Codex CLI to v0.150.0 or newer to use GPT-7.")
    );
    press(&mut runtime, "models-tab:claudeAgent");
    assert!(runtime.find(note).is_none());
    // A search says it when it is about that model.
    type_in(&mut runtime, "gpt-7");
    assert!(runtime.find(note).is_some());
    press(&mut runtime, "model-settings:codex");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert!(!open(&runtime));
}

#[test]
fn the_keys_open_the_list_walk_its_tabs_and_take_a_numbered_model() {
    let mut runtime = listed("model-favourites");
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    stroke(&mut runtime, command(Key::Command('m'), true));
    assert!(open(&runtime));
    assert!(runtime.find("model:codex:gpt-6").is_some(), "favourites");
    assert!(runtime.find("model-jump:gpt-6").is_some(), "its keys");
    stroke(&mut runtime, command(Key::Down, true));
    assert!(runtime.find("model:claude-opus-5-5").is_some(), "Claude");
    stroke(&mut runtime, command(Key::Down, true));
    assert!(runtime.find("model:codex:gpt-6-mini").is_some(), "Codex");
    stroke(&mut runtime, command(Key::Up, true));
    stroke(&mut runtime, command(Key::Up, true));
    assert!(runtime.find("model:claude-opus-5-5").is_none(), "back");
    stroke(&mut runtime, command(Key::Command('2'), false));
    assert!(!open(&runtime));
    assert_eq!(model(&runtime), ("codex".into(), "gpt-6".into()));
    stroke(&mut runtime, command(Key::Command('m'), true));
    stroke(&mut runtime, command(Key::Command('m'), true));
    assert!(!open(&runtime), "the same key closes it");
}

/// Draws as a screen would until `done`. The server needs real time for its part.
/// Where the search field of each open list is drawn.
fn searches(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let found = elements
        .iter()
        .filter(|one| one.key.as_deref() == Some("model-search"));
    found.map(|one| one.path.to_string()).collect()
}

#[test]
fn the_list_stays_in_its_pane_and_closes_when_the_keyboard_leaves_it() {
    let mut runtime = scene("beside-streaming");
    let main = runtime.state.main_mut().expect("the main screen");
    let right = main.pane_of("t3").expect("a second pane");
    let place = main.pane_ref(right).expect("the pane").place().to_owned();
    main.open_menu(Menu::Model);
    settle(&mut runtime);
    assert_eq!(searches(&runtime).len(), 1);
    assert!(!searches(&runtime)[0].contains(&format!("pane:{place}/")));
    let main = runtime.state.main_mut().expect("the main screen");
    main.focus_pane(right);
    settle(&mut runtime);
    assert!(searches(&runtime).is_empty());
    assert!(!open(&runtime));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_menu(Menu::Model);
    settle(&mut runtime);
    let found = searches(&runtime);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains(&format!("pane:{place}/")), "{found:?}");
    assert!(!rows(&runtime).is_empty());
    press(&mut runtime, "model-search");
    type_in(&mut runtime, "zzz");
    assert!(rows(&runtime).is_empty());
}

fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "{what} did not happen");
        runtime.frame(crate::FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The app, started as it starts on a screen.
fn started(store: Store) -> Runtime<App> {
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(crate::FRAME);
    runtime
}

fn has_a_thread(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main();
    main.is_some_and(|main| {
        main.thread().is_some() && main.catalog().provider("claudeAgent").is_some()
    })
}

#[test]
fn a_real_server_keeps_a_favourite_over_a_new_start_of_the_app() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("home");
    let mut runtime = started(Store::in_home(&folder));
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "the thread", has_a_thread);
    let sonnet = "model:claude-sonnet-5-5";
    runtime.click("model");
    until(&mut runtime, "its models", |runtime| {
        runtime.find(sonnet).is_some()
    });
    let top = rows(&runtime).remove(0);
    assert_ne!(top, sonnet, "it is not on top by itself");
    runtime.click("star:claudeAgent:claude-sonnet-5-5");
    until(&mut runtime, "the mark", |runtime| {
        rows(runtime).first().is_some_and(|row| row == sonnet)
    });
    drop(runtime);

    let mut runtime = started(Store::in_home(&folder));
    until(&mut runtime, "the thread again", has_a_thread);
    runtime.click("model");
    until(&mut runtime, "the favourites", |runtime| {
        runtime.find(sonnet).is_some()
    });
    assert_eq!(rows(&runtime), [sonnet], "the list opens on them");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Every element of the line with this key, its words among them.
fn parts(runtime: &Runtime<App>, key: &str) -> Vec<[f32; 4]> {
    let elements = runtime.elements();
    let found = elements
        .iter()
        .filter(|one| one.path.split('/').any(|step| step == key));
    found.map(|one| one.rect).collect()
}

/// Why a provider cannot be used is read to its end, however long, in a narrow window too.
#[test]
fn the_reason_a_provider_cannot_be_used_is_shown_whole() {
    let lines = [
        ("cursor", "no-models"),
        ("opencode", "backend:opencode:Zen"),
    ];
    for (tab, line) in lines {
        let size = (760.0, 700.0);
        let mut runtime = crate::scene_in("model-long-reason", size, || talia_native::scenes::NOW);
        press(&mut runtime, &format!("models-tab:{tab}"));
        let parts = parts(&runtime, line);
        let list = runtime.elements().into_iter();
        let [left, _, width, _] = list
            .filter(|one| one.key.as_deref() == Some("model-lines"))
            .map(|one| one.rect)
            .next()
            .expect("the list");
        assert!(left + width <= 760.0, "{tab}: the list leaves the window");
        for [x, _, w, _] in &parts {
            assert!(
                x + w <= left + width + 0.5,
                "{tab}: cut off at the right: {parts:?}"
            );
        }
        // Far too long for one line.
        assert!(parts.iter().any(|one| one[3] > 40.0), "{tab}: {parts:?}");
    }
}

#[test]
fn a_provider_that_is_not_installed_still_names_the_model_and_offers_its_effort() {
    let mut runtime = scene("model-provider-missing");
    let says = |runtime: &Runtime<App>, key: &str| label(runtime, key);
    assert_eq!(says(&runtime, "model").as_deref(), Some("Model: Opus 5.5"));
    assert_eq!(says(&runtime, "effort").as_deref(), Some("Effort: Medium"));
    press(&mut runtime, "effort");
    press(&mut runtime, "option:effort:High");
    assert_eq!(says(&runtime, "effort").as_deref(), Some("Effort: High"));
}

/// Its account is there and lists no models: what was chosen is still told, and nothing of it can
/// be changed.
#[test]
fn a_model_that_is_unavailable_says_so_and_what_was_chosen_for_it() {
    let mut runtime = scene("model-unavailable");
    let says = |runtime: &Runtime<App>, key: &str| label(runtime, key);
    assert_eq!(
        says(&runtime, "model").as_deref(),
        Some("Model: gpt-6 (Unavailable)")
    );
    assert!(runtime.find("unavailable").is_some(), "no badge");
    assert_eq!(
        says(&runtime, "effort").as_deref(),
        Some("Effort: high · fast")
    );
    let lines = |runtime: &Runtime<App>| {
        let elements = runtime.elements().into_iter();
        let texts: Vec<String> = elements.filter_map(|one| one.text).collect();
        ["Reasoning effort", "Service Tier"].map(|name| texts.iter().any(|one| one == name))
    };
    assert_eq!(lines(&runtime), [true; 2]);
    let elements = runtime.elements();
    let rows = elements.iter().filter(|one| one.role == "menuitemradio");
    let rows: Vec<_> = rows.map(|one| (one.key.as_deref(), one.disabled)).collect();
    let saved = ["saved:reasoningEffort", "saved:serviceTier"];
    assert_eq!(rows, saved.map(|key| (Some(key), true)));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(lines(&runtime), [false; 2]);
}

/// The whole list is in sight where the window has the room, and its usual level says so.
#[test]
fn all_that_a_model_can_be_set_to_is_in_sight() {
    let runtime = scene("effort-list");
    let elements = runtime.elements();
    let of = |key: &str| {
        let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [_, top, _, high] = of("menu");
    for key in [
        "option:effort:Low",
        "option:ultracode:Off",
        "option:fastMode:On",
        "option:fastMode:Off",
    ] {
        let [_, y, _, tall] = of(key);
        assert!(y >= top && y + tall <= top + high, "{key} is out of sight");
    }
    let usual = elements
        .iter()
        .filter(|one| one.text.as_deref() == Some("Default"));
    assert_eq!(usual.count(), 1);
}

/// In a window too low for it the list scrolls, and the line the keyboard is on is in sight.
#[test]
fn a_list_that_is_too_long_scrolls_with_the_keyboard() {
    let mut runtime = crate::scene_in("effort-list", (1360.0, 320.0), || scenes::NOW);
    let of = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let inside = |runtime: &Runtime<App>, key: &str| {
        let ([_, top, _, high], [_, y, _, tall]) = (of(runtime, "menu"), of(runtime, key));
        assert!(top >= 0.0, "the list leaves the window");
        y >= top && y + tall <= top + high
    };
    // Closed, and opened by a press, which gives it the keyboard.
    press(&mut runtime, "effort");
    press(&mut runtime, "effort");
    assert!(inside(&runtime, "option:effort:Medium"));
    assert!(!inside(&runtime, "option:fastMode:Off"), "it all fits");
    runtime.key(KeyEvent::from(Key::End));
    settle(&mut runtime);
    assert!(inside(&runtime, "option:fastMode:Off"));
    assert!(!inside(&runtime, "option:effort:Low"));
}

#[test]
fn the_keys_go_to_the_rail_and_back_and_it_ends_in_add_provider() {
    let mut runtime = listed("model-favourites");
    let at = |runtime: &Runtime<App>, key: &str| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.focused && one.key.as_deref() == Some(key))
    };
    // The key of the field is on its box; the caret is in the editor inside it.
    let typing = |runtime: &Runtime<App>| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.focused && one.path.contains("/model-search/"))
    };
    let tab = "models-tab:favorites";
    let shift_tab = KeyEvent {
        key: Key::Tab,
        mods: Mods::SHIFT,
    };
    for back in [KeyEvent::from(Key::Left), shift_tab] {
        stroke(&mut runtime, back);
        assert!(at(&runtime, tab), "to the tab that is shown");
        // Up and Down go round the rail, whose last is "Add provider".
        stroke(&mut runtime, KeyEvent::from(Key::Up));
        assert!(at(&runtime, "models-add-provider"));
        stroke(&mut runtime, KeyEvent::from(Key::Down));
        assert!(at(&runtime, tab));
        stroke(&mut runtime, KeyEvent::from(Key::Right));
        assert!(typing(&runtime));
        assert!(open(&runtime));
    }
    // With words in the field, Left moves the caret.
    type_in(&mut runtime, "k");
    stroke(&mut runtime, KeyEvent::from(Key::Left));
    assert!(typing(&runtime));
    stroke(&mut runtime, KeyEvent::from(Key::Escape));

    let mut runtime = listed("model-favourites");
    press(&mut runtime, "models-add-provider");
    assert!(!open(&runtime));
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert!(main_of(&runtime).adding_provider().is_some());
}

#[test]
fn a_session_that_may_not_manage_the_providers_is_offered_none_to_add() {
    let mut runtime = listed("model-favourites");
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .may_manage(Some(false))
    });
    settle(&mut runtime);
    assert!(runtime.find("model-tabs").is_some());
    assert!(runtime.find("models-add-provider").is_none());
}

/// The account's tab inside the element keyed `of`: the name a screen reader hears, and the
/// letters drawn on it.
fn account_tab(runtime: &Runtime<App>, of: &str) -> Option<(String, String)> {
    let elements = runtime.elements();
    let badge = elements.iter().find(|one| {
        one.key.as_deref() == Some("provider-badge") && one.path.split('/').any(|part| part == of)
    })?;
    let inside = format!("{}/", badge.path);
    let mut within = elements.iter().filter(|one| one.path.starts_with(&inside));
    let letters = within.find_map(|one| one.text.clone())?;
    Some((badge.accessible_name.clone()?, letters))
}

/// Made-up accounts of Claude, the first without a name of its own.
fn accounts(runtime: &mut Runtime<App>, more: &[&str]) {
    runtime.update(|app, _| {
        let model = json!({"slug": "claude-opus-5-5", "name": "Claude Opus 5.5"});
        let one = |id: &str, name: Option<&str>| {
            let mut one = json!({"instanceId": id, "driver": "claudeAgent", "enabled": true,
                "installed": true, "status": "ready", "models": [model]});
            if let Some(name) = name {
                one["displayName"] = json!(name);
            }
            one
        };
        let others = more.iter().enumerate();
        let others = others.map(|(at, name)| one(&format!("claude_{at}"), Some(name)));
        let all: Vec<Value> = [one("claudeAgent", None)]
            .into_iter()
            .chain(others)
            .collect();
        let main = app.main_mut().expect("a screen");
        main.set_config(&json!({ "providers": all }));
    });
    settle(runtime);
}

#[test]
fn the_model_button_and_the_rail_say_which_of_two_accounts_it_is() {
    let mut runtime = scene("two-accounts");
    let says = |name: &str, letters: &str| Some((name.to_owned(), letters.to_owned()));
    assert_eq!(account_tab(&runtime, "model"), says("Claude", "CL"));
    let button = label(&runtime, "model").expect("the model button");
    assert_eq!(button, "Model: Opus 5.5, Claude");
    press(&mut runtime, "model");
    let tab = |runtime: &Runtime<App>, id: &str| account_tab(runtime, &format!("models-tab:{id}"));
    assert_eq!(tab(&runtime, "claudeAgent"), says("Claude", "CL"));
    assert_eq!(tab(&runtime, "claude_work"), says("Claude Work", "CW"));
    // The only account of its kind has none.
    assert_eq!(tab(&runtime, "codex"), None);
    // With one account of Claude there is none either.
    accounts(&mut runtime, &[]);
    assert_eq!(tab(&runtime, "claudeAgent"), None);
    assert_eq!(account_tab(&runtime, "model"), None);
    let button = label(&runtime, "model").expect("the model button");
    assert_eq!(button, "Model: Opus 5.5");
}

/// The account and the access of the open thread's next message.
fn starts_with(runtime: &Runtime<App>) -> (String, &'static str) {
    let access = main_of(runtime).access().expect("an access");
    (model(runtime).0, access)
}

/// Leaves the new thread for one of its project's, whose own account is `claude_1`, and presses
/// "New thread" there.
fn leave_and_begin_again(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let project = main.thread_row().expect("a thread").project_id.clone();
        let shell = std::sync::Arc::make_mut(&mut main.view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.project_id == project);
        let row = std::sync::Arc::make_mut(row.expect("a thread of the project"));
        row.selection.instance_id = "claude_1".to_owned();
        row.selection.model = "claude-opus-5-5".to_owned();
        let id = row.id.clone();
        main.open_thread(&id);
    });
    settle(runtime);
    assert_eq!(model(runtime).0, "claude_1");
    runtime.update(|app, _| app.main_mut().expect("the main screen").new_thread());
    settle(runtime);
}

/// The default account is chosen in the settings; an account picked in a new thread that was left
/// empty is not in the way of it, nor is that of the thread "New thread" is pressed in.
#[test]
fn an_empty_new_thread_that_is_taken_again_starts_with_the_default_model() {
    let mut runtime = scene("new-thread");
    accounts(&mut runtime, &["Work", "Spare"]);
    let settings = |runtime: &mut Runtime<App>, default: Value| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut config = main.server_config().value().clone();
            config["settings"]["defaultModelSelection"] = default;
            // The server works with no account that its settings do not have.
            for account in ["claude_0", "claude_1"] {
                let on = json!({"driver": "claudeAgent", "enabled": true});
                config["settings"]["providerInstances"][account] = on;
            }
            main.set_config(&config);
        });
        settle(runtime);
    };
    let default = json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"});
    settings(&mut runtime, default.clone());
    let id = main_of(&runtime).thread_id().map(str::to_owned);
    let (first, access) = starts_with(&runtime);
    assert_eq!(first, "claudeAgent");
    let other = if access == "approval-required" {
        "full-access"
    } else {
        "approval-required"
    };
    let pick = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.choose_model("claude_0", "claude-opus-5-5");
            main.choose_access(other);
        });
        settle(runtime);
    };
    pick(&mut runtime);
    // Pressed while it is open, it stays as it is.
    runtime.update(|app, _| app.main_mut().expect("the main screen").new_thread());
    settle(&mut runtime);
    assert_eq!(starts_with(&runtime), ("claude_0".to_owned(), other));
    leave_and_begin_again(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), id.as_deref());
    // The access stays as it was picked: a prompt that comes back is sent with no more than that.
    assert_eq!(starts_with(&runtime), ("claudeAgent".to_owned(), other));
    // Without a default it is the account of the thread it is begun from.
    pick(&mut runtime);
    settings(&mut runtime, Value::Null);
    leave_and_begin_again(&mut runtime);
    assert_eq!(starts_with(&runtime), ("claude_1".to_owned(), other));

    // One that stands open on a server that is not on the window is left as well.
    settings(&mut runtime, default);
    pick(&mut runtime);
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let far = app.scripted_aside("env-far").expect("the server");
        far.new_thread();
        assert_eq!(far.thread_id(), id.as_deref());
        let selection = far.selection().expect("a model");
        assert_eq!(selection.instance_id, "claudeAgent");
    });
}

#[test]
fn the_rail_of_many_accounts_shows_no_half_of_a_sign() {
    let mut runtime = scene("two-accounts");
    accounts(
        &mut runtime,
        &[
            "Ash", "Birch", "Cedar", "Elm", "Fir", "Larch", "Oak", "Pine",
        ],
    );
    press(&mut runtime, "model");
    let elements = runtime.elements();
    let [_, top, _, height] = elements
        .iter()
        .find(|one| one.key.as_deref() == Some("model-tabs"))
        .expect("the rail")
        .rect;
    let end = top + height;
    let tabs: Vec<[f32; 4]> = elements
        .iter()
        .filter(|one| {
            let key = one.key.as_deref();
            key.is_some_and(|key| key.starts_with("models-tab:"))
        })
        .map(|one| one.rect)
        .collect();
    assert!(
        tabs.iter().any(|one| one[1] >= end),
        "more than fit: {tabs:?}"
    );
    for [_, y, _, h] in &tabs {
        assert!(
            y + h <= end + 0.5 || *y >= end - 0.5,
            "half a sign at the end {end}: {tabs:?}"
        );
    }
}
