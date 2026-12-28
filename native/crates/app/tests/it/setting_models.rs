//! The models that settings have, picked from the list the message field has: each place offers and
//! saves its own, and no thread is changed by it.

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native::scenes;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event};

use crate::archive::connection;
use crate::modal_keys::with;
use crate::window::{actions, main_of};
use crate::{scene, scene_in, settle};

const TOWER: &str = "env-tower";

fn press(runtime: &mut Runtime<App>, key: &str) {
    let seen = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_center(seen));
    settle(runtime);
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// A press on what stands in the open list.
fn take(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// Takes a model of an account from the open list, whose own rows go by the model alone.
pub fn take_model(runtime: &mut Runtime<App>, account: &str, model: &str) {
    let tab = format!("models-tab:{account}");
    let seen = tab.clone();
    runtime.update(move |_, tx| tx.scroll_into_view(seen));
    settle(runtime);
    take(runtime, &tab);
    let short = format!("model:{model}");
    let long = format!("model:{account}:{model}");
    let key = if runtime.find(&long).is_some() {
        long
    } else {
        short
    };
    take(runtime, &key);
}

fn stroke(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn saved(main: &Main) -> Vec<Value> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let of = |action: &Action| match action {
        Action::Call { call, .. } if call.method == "server.updateSettings" => {
            Some(call.payload["patch"].clone())
        }
        _ => None,
    };
    actions.iter().filter_map(of).collect()
}

fn last(runtime: &Runtime<App>) -> Value {
    saved(main_of(runtime)).pop().expect("a change")
}

fn element(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}"))
}

fn focused(runtime: &Runtime<App>, key: &str) -> bool {
    element(runtime, key).focused
}

/// The caret is in the search. The key of the field is on its box; what has the keyboard is the
/// editor inside it.
fn searching(runtime: &Runtime<App>) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.focused && one.path.contains("/model-search/"))
}

/// The accounts in the rail of the open list.
fn tabs(runtime: &Runtime<App>) -> Vec<String> {
    let keys = runtime.elements().into_iter().filter_map(|one| one.key);
    let tabs = keys.filter_map(|key| key.strip_prefix("models-tab:").map(str::to_owned));
    tabs.filter(|tab| tab != "favorites").collect()
}

/// What stands on a button.
fn words(runtime: &Runtime<App>, key: &str) -> Vec<String> {
    let path = element(runtime, key).path;
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.starts_with(&path))
        .filter_map(|one| one.text)
        .collect()
}

fn threads_model(runtime: &Runtime<App>) -> Value {
    let chosen = main_of(runtime).selection().expect("a thread");
    json!({"instanceId": chosen.instance_id, "model": chosen.model, "options": chosen.options.len()})
}

/// Every place with the key of its setting and the accounts that can do its job.
const PLACES: [(&str, &str, &str, &[&str]); 5] = [
    (
        "settings-model",
        "default",
        "defaultModelSelection",
        &["claudeAgent", "claude_spare", "codex", "words", "hands"],
    ),
    (
        "settings-model",
        "fallback",
        "fallbackModelSelection",
        &["claudeAgent", "claude_spare", "codex", "words", "hands"],
    ),
    (
        "settings-model",
        "text",
        "textGenerationModelSelection",
        &["claudeAgent", "claude_spare", "codex", "words"],
    ),
    (
        "settings-writer-model",
        "writer",
        "sourceControlWriterModelSelection",
        &["claudeAgent", "claude_spare", "codex", "words"],
    ),
    (
        "settings-writer-model",
        "guide",
        "reviewGuideModelSelection",
        &["claudeAgent", "claude_spare", "codex"],
    ),
];

#[test]
fn every_place_offers_the_accounts_that_can_do_its_job_and_saves_its_own_setting() {
    for (name, place, setting, offered) in PLACES {
        let mut runtime = scene(name);
        let thread = threads_model(&runtime);
        let trigger = format!("{place}-model-trigger");
        press(&mut runtime, &trigger);
        let mut found = tabs(&runtime);
        found.sort();
        let mut wanted: Vec<&str> = offered.to_vec();
        wanted.sort_unstable();
        assert_eq!(found, wanted, "{place}");
        // Neither adds an account from here, as in the web app.
        assert!(runtime.find("models-add-provider").is_none());

        take(&mut runtime, "models-tab:claudeAgent");
        type_in(&mut runtime, "sonnet");
        let rows = runtime.elements().into_iter().filter_map(|one| one.key);
        let rows: Vec<String> = rows.filter(|key| key.starts_with("model:")).collect();
        // The chosen account's rows go by the model alone.
        let row = { rows.iter() }.find(|key| key.contains("claudeAgent"));
        let row = row.or_else(|| rows.iter().find(|key| !key.contains("spare")));
        take(&mut runtime, row.expect("the model"));
        assert_eq!(
            last(&runtime),
            json!({setting: {"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"}}),
            "{place}"
        );
        assert!(runtime.find("model-search").is_none(), "it closes");
        assert!(focused(&runtime, &trigger), "{place}: the way back");
        assert_eq!(threads_model(&runtime), thread, "{place}");
    }
}

#[test]
fn an_option_is_saved_with_the_model_it_is_of() {
    for (name, place, setting) in [
        ("settings-model", "default", "defaultModelSelection"),
        (
            "settings-writer-model",
            "writer",
            "sourceControlWriterModelSelection",
        ),
        (
            "settings-writer-model",
            "guide",
            "reviewGuideModelSelection",
        ),
    ] {
        let mut runtime = scene(name);
        let thread = threads_model(&runtime);
        let trigger = format!("{place}-effort-trigger");
        assert_eq!(words(&runtime, &trigger), ["High"]);
        press(&mut runtime, &trigger);
        assert!(focused(&runtime, "option:effort:High"), "the chosen one");
        stroke(&mut runtime, Key::Up);
        assert!(focused(&runtime, "option:effort:Medium"), "the arrows");
        take(&mut runtime, "option:effort:Max");
        assert_eq!(
            last(&runtime),
            json!({setting: {"instanceId": "claude_spare", "model": "claude-opus-5-5",
                "options": [{"id": "effort", "value": "max"}]}}),
            "{place}"
        );
        assert!(focused(&runtime, &trigger), "{place}: the way back");
        assert_eq!(threads_model(&runtime), thread, "{place}");
    }
}

#[test]
fn the_chosen_model_taken_again_keeps_its_options() {
    let mut runtime = scene("settings-model");
    press(&mut runtime, "default-model-trigger");
    take(&mut runtime, "model:claude-opus-5-5");
    assert_eq!(
        last(&runtime)["defaultModelSelection"]["options"],
        json!([{"id": "effort", "value": "high"}])
    );
}

#[test]
fn a_setting_is_picked_with_the_keyboard_alone() {
    let mut runtime = scene("settings-model");
    press(&mut runtime, "default-model-trigger");
    assert!(searching(&runtime));
    // One that was only opened changes nothing.
    stroke(&mut runtime, Key::Enter);
    assert!(saved(main_of(&runtime)).is_empty());
    stroke(&mut runtime, Key::Escape);
    assert!(runtime.find("model-search").is_none());
    assert!(focused(&runtime, "default-model-trigger"));
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Threads));

    press(&mut runtime, "default-model-trigger");
    type_in(&mut runtime, "sol");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(
        last(&runtime),
        json!({"defaultModelSelection": {"instanceId": "codex", "model": "gpt-6-sol"}})
    );

    // To the rail and out of it.
    press(&mut runtime, "default-model-trigger");
    stroke(&mut runtime, Key::Left);
    assert!(focused(&runtime, "models-tab:claude_spare"));
    runtime.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::SHIFT,
    });
    settle(&mut runtime);
    assert!(runtime.find("model-search").is_none());
    assert!(focused(&runtime, "default-model-trigger"));
}

#[test]
fn the_number_keys_take_a_model_of_the_setting() {
    let mut runtime = scene("settings-model");
    let thread = threads_model(&runtime);
    press(&mut runtime, "default-model-trigger");
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Command('2'),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    });
    settle(&mut runtime);
    assert_eq!(
        last(&runtime),
        json!({"defaultModelSelection":
            {"instanceId": "claude_spare", "model": "claude-sonnet-5-5"}})
    );
    assert_eq!(threads_model(&runtime), thread);
    assert!(focused(&runtime, "default-model-trigger"));
}

#[test]
fn the_list_has_its_keys_wherever_the_keyboard_is_in_it() {
    let mut runtime = scene("settings-model");
    press(&mut runtime, "default-model-trigger");
    // On the rail.
    stroke(&mut runtime, Key::Left);
    assert!(focused(&runtime, "models-tab:claude_spare"));
    runtime.key(with(Key::Command('2'), false, false, true));
    settle(&mut runtime);
    assert_eq!(
        last(&runtime)["defaultModelSelection"]["model"],
        "claude-sonnet-5-5"
    );
    assert!(focused(&runtime, "default-model-trigger"));

    // On a model's own row.
    press(&mut runtime, "default-model-trigger");
    runtime.update(|_, tx| tx.focus("model:claude-opus-5-5", true));
    settle(&mut runtime);
    runtime.key(with(Key::Command('2'), false, false, true));
    settle(&mut runtime);
    assert!(runtime.find("model-search").is_none());
    assert_eq!(saved(main_of(&runtime)).len(), 2);
}

#[test]
fn the_way_back_is_seen_after_a_key_and_not_after_a_press() {
    let mut runtime = scene("settings-model");
    press(&mut runtime, "default-model-trigger");
    stroke(&mut runtime, Key::Escape);
    assert!(element(&runtime, "default-model-trigger").focus_visible);
    press(&mut runtime, "default-model-trigger");
    take(&mut runtime, "model:claude-sonnet-5-5");
    let button = element(&runtime, "default-model-trigger");
    assert!(button.focused && !button.focus_visible);
}

#[test]
fn a_mark_stays_on_its_model_when_the_list_changes_under_it() {
    let mut runtime = scene("settings-model");
    press(&mut runtime, "default-model-trigger");
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Down);
    // The favourites stand first, so the line that was the second is the first now.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["favorites"] =
            json!([{"provider": "claude_spare", "model": "claude-sonnet-5-5"}]);
        main.set_config(&config);
    });
    settle(&mut runtime);
    stroke(&mut runtime, Key::Enter);
    assert_eq!(
        last(&runtime)["defaultModelSelection"]["model"],
        "claude-sonnet-5-5"
    );
}

#[test]
fn without_a_fallback_its_list_opens_at_the_default_models_account() {
    let mut runtime = scene("settings-model");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["fallbackModelSelection"] = Value::Null;
        main.set_config(&config);
    });
    settle(&mut runtime);
    press(&mut runtime, "fallback-model-trigger");
    // Nothing is chosen, so its rows have the account in their keys.
    assert!(runtime.find("model:claude_spare:claude-opus-5-5").is_some());
    stroke(&mut runtime, Key::Enter);
    assert!(saved(main_of(&runtime)).is_empty());
}

#[test]
fn a_projects_model_is_picked_for_the_project_alone() {
    let own = |runtime: &Runtime<App>| {
        last(runtime)["projectSettingsOverrides"]["p1"]["defaultModelSelection"].clone()
    };
    let mut runtime = scene("project-model-list");
    let thread = threads_model(&runtime);
    let mut found = tabs(&runtime);
    found.sort();
    assert_eq!(
        found,
        ["claudeAgent", "claude_spare", "codex", "hands", "words"]
    );
    take_model(&mut runtime, "claudeAgent", "claude-sonnet-5-5");
    assert_eq!(
        own(&runtime),
        json!({"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"})
    );
    assert!(focused(&runtime, "project-model-trigger"));
    press(&mut runtime, "project-effort-trigger");
    take(&mut runtime, "option:effort:Max");
    assert_eq!(
        own(&runtime)["options"],
        json!([{"id": "effort", "value": "max"}])
    );
    assert_eq!(own(&runtime)["model"], "claude-sonnet-5-5");
    assert!(focused(&runtime, "project-effort-trigger"));
    assert_eq!(threads_model(&runtime), thread);
    let options = scene("project-model-effort");
    assert!(options.find("option:effort:High").is_some(), "the picture");
}

#[test]
fn a_tasks_model_is_kept_by_its_form() {
    let mut runtime = scene("task-model-list");
    let thread = threads_model(&runtime);
    let model = |runtime: &Runtime<App>| {
        let editor = main_of(runtime).task_editor().expect("the form");
        let model = editor.form.model.clone().expect("a model");
        (model.instance_id, model.model, model.options.len())
    };
    // Escape closes the list and leaves the form.
    stroke(&mut runtime, Key::Escape);
    assert!(runtime.find("model-search").is_none());
    assert!(main_of(&runtime).task_editor().is_some());
    press(&mut runtime, "task-form-model-trigger");
    assert!(searching(&runtime));
    take_model(&mut runtime, "claudeAgent", "claude-sonnet-5-5");
    let sonnet = |options| {
        (
            "claudeAgent".to_owned(),
            "claude-sonnet-5-5".to_owned(),
            options,
        )
    };
    assert_eq!(model(&runtime), sonnet(0));
    assert!(focused(&runtime, "task-form-model-trigger"));
    press(&mut runtime, "task-form-effort-trigger");
    take(&mut runtime, "option:effort:Max");
    assert_eq!(model(&runtime), sonnet(1));
    assert!(saved(main_of(&runtime)).is_empty(), "no setting");
    assert_eq!(threads_model(&runtime), thread);

    // The list goes with the form.
    press(&mut runtime, "task-form-model-trigger");
    runtime.update(|app, _| app.main_mut().expect("the main screen").close_task_editor());
    settle(&mut runtime);
    assert!(runtime.find("model-search").is_none());
    runtime.update(|app, _| app.main_mut().expect("the main screen").new_task());
    settle(&mut runtime);
    assert!(runtime.find("model-search").is_none());
}

#[test]
fn a_generator_is_picked_among_the_accounts_that_write_text() {
    let mut runtime = scene("generator-model-list");
    let thread = threads_model(&runtime);
    assert!(tabs(&runtime).contains(&"openai".to_owned()));
    take(&mut runtime, "model:openai:tide-3");
    assert_eq!(
        last(&runtime),
        json!({"textGenerationModelSelection": {"instanceId": "openai", "model": "tide-3"}})
    );
    let trigger = "generator-task-textGenerationModelSelection-trigger";
    assert_eq!(words(&runtime, trigger), ["tide-3"]);
    assert!(focused(&runtime, trigger));

    // A number key tells the server of the setting once, and of nothing else.
    press(&mut runtime, trigger);
    take(&mut runtime, "models-tab:openai");
    let (before, told) = (actions(&runtime).len(), saved(main_of(&runtime)).len());
    runtime.key(with(Key::Command('1'), false, false, true));
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), before + 1);
    assert_eq!(saved(main_of(&runtime)).len(), told + 1);
    assert_eq!(
        last(&runtime),
        json!({"textGenerationModelSelection":
            {"instanceId": "openai", "model": "gpt-6-luna"}})
    );
    assert_eq!(threads_model(&runtime), thread);
}

#[test]
fn another_server_has_to_have_the_model_for_the_same_job() {
    let mut runtime = scene("settings-model-not-everywhere");
    stroke(&mut runtime, Key::Escape);
    runtime.update(|app, _| {
        let tower = app.scripted_aside(TOWER).expect("the tower");
        let mut config = tower.server_config().value().clone();
        for one in config["providers"].as_array_mut().expect("providers") {
            one["supportsTextGeneration"] = false.into();
        }
        tower.set_config(&config);
    });
    settle(&mut runtime);
    for (place, refused) in [("default", false), ("text", true)] {
        press(&mut runtime, &format!("{place}-model-trigger"));
        take(&mut runtime, "models-tab:claudeAgent");
        let rows = runtime.elements().into_iter();
        let row = { rows }.find(|one| {
            let key = one.key.as_deref().unwrap_or_default();
            key.starts_with("model:") && key.ends_with("claude-sonnet-5-5")
        });
        assert_eq!(row.expect("the model").disabled, refused, "{place}");
        stroke(&mut runtime, Key::Escape);
    }
}

#[test]
fn a_favourite_is_marked_from_a_setting_and_the_list_stays() {
    let mut runtime = scene("settings-model");
    press(&mut runtime, "default-model-trigger");
    take(&mut runtime, "star:claude_spare:claude-opus-5-5");
    assert_eq!(
        last(&runtime),
        json!({"setModelFavorites": [
            {"provider": "claude_spare", "model": "claude-opus-5-5", "favorite": true}]})
    );
    assert!(runtime.find("model-search").is_some());
}

#[test]
fn a_model_whose_account_is_gone_is_still_named() {
    let mut runtime = scene("settings-model");
    let gone = json!({"instanceId": "attic", "model": "attic-model-1"});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        for key in ["defaultModelSelection", "textGenerationModelSelection"] {
            config["settings"][key] = gone.clone();
        }
        config["settings"]["fallbackModelSelection"] = Value::Null;
        main.set_config(&config);
    });
    settle(&mut runtime);
    for place in ["default", "text"] {
        let trigger = format!("{place}-model-trigger");
        assert_eq!(words(&runtime, &trigger), ["attic-model-1"], "{place}");
        assert!(runtime.find(&format!("{place}-effort-trigger")).is_none());
        // The list begins at an account that can be used.
        press(&mut runtime, &trigger);
        assert!(runtime.find("no-models").is_none(), "{place}");
        stroke(&mut runtime, Key::Escape);
    }
    assert_eq!(words(&runtime, "fallback-model-trigger"), ["None"]);
}

#[test]
fn a_model_another_server_lacks_says_so_and_cannot_be_taken() {
    let mut runtime = scene("settings-model-not-everywhere");
    let row = element(&runtime, "model:codex:gpt-6-sol");
    assert!(row.disabled, "{row:?}");
    crate::dimmed_once(&runtime, "model:codex:gpt-6-sol");
    take(&mut runtime, "model:codex:gpt-6-sol");
    take(&mut runtime, "model-search");
    type_in(&mut runtime, "sol");
    // The search finds this one too, by letters that lie apart. Return does not take it instead.
    assert!(runtime.find("model:claude-sonnet-5-5").is_some());
    stroke(&mut runtime, Key::Enter);
    assert!(saved(main_of(&runtime)).is_empty());
    assert!(runtime.find("model-search").is_some(), "it stays open");
}

#[test]
fn a_page_about_another_machine_offers_and_saves_that_ones() {
    let mut runtime = scene("settings-model-not-everywhere");
    stroke(&mut runtime, Key::Escape);
    press(&mut runtime, "settings-machine-trigger");
    take(&mut runtime, &format!("settings-machine-option-{TOWER}"));
    press(&mut runtime, "default-model-trigger");
    assert!(searching(&runtime));
    let mut found = tabs(&runtime);
    found.sort();
    assert_eq!(found, ["claudeAgent", "claude_spare"]);
    type_in(&mut runtime, "sonnet");
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Enter);
    assert!(saved(main_of(&runtime)).is_empty(), "the shown one");
    let tower = runtime.state.scripted_aside(TOWER).expect("the tower");
    let saved = saved(tower);
    assert_eq!(saved.len(), 1);
    assert_eq!(
        saved[0]["defaultModelSelection"]["model"],
        "claude-sonnet-5-5"
    );
    assert!(focused(&runtime, "default-model-trigger"));
}

#[test]
fn the_list_stays_in_a_small_window() {
    for size in [(400.0, 700.0), (900.0, 320.0)] {
        for place in ["default", "text"] {
            let mut runtime = scene_in("settings-model", size, || scenes::NOW);
            press(&mut runtime, &format!("{place}-model-trigger"));
            let [x, y, w, h] = element(&runtime, &format!("{place}-model-content")).target;
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1,
                "{place} in {size:?}: {x} {y} {w} {h}"
            );
            // The last line can be reached.
            let [_, top, _, high] = element(&runtime, "model-lines").target;
            assert!(high > 20.0 && top + high <= y + h, "{place} in {size:?}");
        }
    }
}

#[test]
fn a_model_picked_for_a_thread_changes_no_setting() {
    let mut runtime = scene("model-provider");
    take(&mut runtime, "model:claude-haiku-5-5");
    assert_eq!(
        main_of(&runtime).selection().expect("a thread").model,
        "claude-haiku-5-5"
    );
    assert!(saved(main_of(&runtime)).is_empty());
}

const LISTS: &str = "server.listTextGeneratorModels";
/// The settings that hold what writes a text, which a text generator can do.
const WRITERS: [(&str, &str, &str); 2] = [
    ("settings-model", "text", "textGenerationModelSelection"),
    (
        "settings-writer-model",
        "writer",
        "sourceControlWriterModelSelection",
    ),
];

fn api(address: &str, on: bool) -> Value {
    json!({"kind": "openaiCompatible", "baseUrl": address, "apiKey": "", "enabled": on})
}

const OPENAI: &str = "https://api.openai.com/v1";

fn change(main: &mut Main, edit: impl FnOnce(&mut Value)) {
    let mut config = main.server_config().value().clone();
    edit(&mut config);
    main.set_config(&config);
}

fn change_shown(runtime: &mut Runtime<App>, edit: impl FnOnce(&mut Value) + 'static) {
    runtime.update(|app, _| change(app.main_mut().expect("the main screen"), edit));
    settle(runtime);
}

/// One generator that is on and one that is off.
fn give_generators(config: &mut Value) {
    config["settings"]["textGenerators"] =
        json!({"openai": api(OPENAI, true), "attic": api("http://attic.test/v1", false)});
}

/// An account with a model that writes no text and one that does.
fn give_reef(config: &mut Value) {
    let models = config["providers"][0]["models"].as_array();
    let options = models.expect("models")[0]["capabilities"].clone();
    let reef = json!({"instanceId": "reef", "driver": "pi", "displayName": "Reef",
        "enabled": true, "installed": true, "status": "ready", "models": [
            {"slug": "reef-tide", "name": "Tide", "isDefault": true, "capabilities": options,
                "supportsTextGeneration": false},
            {"slug": "reef-buoy", "name": "Buoy", "capabilities": options}]});
    let providers = config["providers"].as_array_mut().expect("providers");
    providers.push(reef);
    config["settings"]["providerInstances"]["reef"] = json!({"driver": "pi", "enabled": true});
}

fn lists_asked(main: &Main) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let of = |action: &Action| match action {
        Action::Call { number, call } if call.method == LISTS => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    };
    actions.iter().filter_map(of).collect()
}

/// The server's answer to the last question for a generator's models.
fn give_list(main: &mut Main) {
    let number = lists_asked(main).last().expect("a question").0;
    let models = json!({"models": [{"id": "gpt-6-luna", "name": "GPT 6 Luna"},
        {"id": "wave-1", "name": "Wave"}]});
    main.heard(Event::Answered {
        number,
        answer: Ok(models),
    });
}

fn give_list_shown(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| give_list(app.main_mut().expect("the main screen")));
    settle(runtime);
}

/// The models in the open list, of the account whose tab is open.
fn rows(runtime: &Runtime<App>) -> Vec<String> {
    let keys = runtime.elements().into_iter().filter_map(|one| one.key);
    let rows = keys.filter_map(|key| key.strip_prefix("model:").map(str::to_owned));
    rows.map(|row| row.rsplit(':').next().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn a_text_generator_is_picked_in_each_setting_of_what_writes_a_text() {
    for (name, place, setting) in WRITERS {
        let mut runtime = scene(name);
        let thread = threads_model(&runtime);
        assert!(lists_asked(main_of(&runtime)).is_empty());
        change_shown(&mut runtime, give_generators);
        // Its list is asked for while the page is open, once, and not that of one that is off.
        change_shown(&mut runtime, |config| {
            config["settings"]["favorites"] = json!([]);
        });
        let asked = lists_asked(main_of(&runtime));
        assert_eq!(asked.len(), 1, "{place}: {asked:?}");
        assert_eq!(asked[0].1["id"], "openai", "{place}");
        give_list_shown(&mut runtime);

        let trigger = format!("{place}-model-trigger");
        press(&mut runtime, &trigger);
        let offered = tabs(&runtime);
        assert!(offered.contains(&"openai".to_owned()), "{place}");
        assert!(!offered.contains(&"attic".to_owned()), "{place}: it is off");
        take_model(&mut runtime, "openai", "wave-1");
        let wave = json!({"instanceId": "openai", "model": "wave-1"});
        assert_eq!(last(&runtime), json!({setting: wave}), "{place}");
        assert_eq!(threads_model(&runtime), thread, "{place}");

        // The server has it: it is named, and has no options.
        change_shown(&mut runtime, move |config| {
            config["settings"][setting] = wave;
        });
        assert_eq!(words(&runtime, &trigger), ["Wave"], "{place}");
        assert!(runtime.find(&format!("{place}-effort-trigger")).is_none());
    }
}

#[test]
fn a_text_generator_is_offered_for_nothing_but_texts() {
    for (name, place) in [
        ("settings-model", "default"),
        ("settings-model", "fallback"),
        ("settings-writer-model", "guide"),
    ] {
        let mut runtime = scene(name);
        change_shown(&mut runtime, give_generators);
        give_list_shown(&mut runtime);
        press(&mut runtime, &format!("{place}-model-trigger"));
        assert!(!tabs(&runtime).contains(&"openai".to_owned()), "{place}");
    }
}

#[test]
fn a_list_that_failed_is_asked_for_again_when_the_page_is_opened() {
    let mut runtime = scene("settings-model");
    change_shown(&mut runtime, |config| {
        give_generators(config);
        config["settings"]["textGenerationModelSelection"] =
            json!({"instanceId": "openai", "model": "wave-1"});
    });
    let number = lists_asked(main_of(&runtime))[0].0;
    crate::providers::answer(&mut runtime, number, Err("No answer."));
    // The model in use stays, and the server is not asked over and over.
    assert_eq!(words(&runtime, "text-model-trigger"), ["wave-1"]);
    change_shown(&mut runtime, |config| {
        config["settings"]["favorites"] = json!([]);
    });
    assert_eq!(lists_asked(main_of(&runtime)).len(), 1);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_settings(Page::SourceControl);
    });
    settle(&mut runtime);
    assert_eq!(lists_asked(main_of(&runtime)).len(), 2);

    // The same when the server was away meanwhile.
    let number = lists_asked(main_of(&runtime))[1].0;
    crate::providers::answer(&mut runtime, number, Err("Not connected."));
    let reason = "gone".into();
    connection(
        &mut runtime,
        Connection::Waiting {
            failures: 1,
            reason,
        },
    );
    assert_eq!(lists_asked(main_of(&runtime)).len(), 2);
    connection(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(lists_asked(main_of(&runtime)).len(), 3);
}

#[test]
fn a_choice_that_is_off_gives_way_to_the_next_in_line() {
    const TEXT: &str = "textGenerationModelSelection";
    const WRITER: &str = "sourceControlWriterModelSelection";
    const GUIDE: &str = "reviewGuideModelSelection";
    let sonnet = || json!({"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"});
    let wave = || json!({"instanceId": "openai", "model": "wave-1"});
    let sol = || json!({"instanceId": "codex", "model": "gpt-6-sol"});
    let qwen = || json!({"instanceId": "words", "model": "qwen-4"});
    let gone = || json!({"instanceId": "attic-account", "model": "old"});
    let mut runtime = scene("settings-writer-model");
    let named = |runtime: &Runtime<App>, place: &str| {
        words(runtime, &format!("{place}-model-trigger")).join(" ")
    };
    for (on, [text, writer, guide], [written, guided]) in [
        (true, [sonnet(), wave(), gone()], ["wave-1", "Opus 5.5"]),
        (
            false,
            [sonnet(), wave(), gone()],
            ["Sonnet 5.5", "Sonnet 5.5"],
        ),
        (false, [sonnet(), sol(), wave()], ["Sol", "Sol"]),
        (false, [sonnet(), gone(), sol()], ["Sonnet 5.5", "Sol"]),
        (true, [qwen(), gone(), gone()], ["Qwen 4", "Opus 5.5"]),
    ] {
        let said = format!("{on} {text} {writer} {guide}");
        change_shown(&mut runtime, move |config| {
            config["settings"]["textGenerators"] = json!({"openai": api(OPENAI, on)});
            config["settings"][TEXT] = text;
            config["settings"][WRITER] = writer;
            config["settings"][GUIDE] = guide;
        });
        let shown = named(&runtime, "writer");
        assert!(shown.contains(written), "{said}: {shown}");
        let shown = named(&runtime, "guide");
        assert!(shown.contains(guided), "{said}: {shown}");
    }
    assert!(
        saved(main_of(&runtime)).is_empty(),
        "a look changes nothing"
    );
}

#[test]
fn a_model_that_writes_no_text_is_not_offered_where_one_is_written() {
    let guide = (
        "settings-writer-model",
        "guide",
        "reviewGuideModelSelection",
    );
    for (name, place, setting) in WRITERS.into_iter().chain([guide]) {
        let mut runtime = scene(name);
        change_shown(&mut runtime, move |config| {
            give_reef(config);
            config["settings"][setting] = json!({"instanceId": "reef", "model": "reef-tide",
                "options": [{"id": "effort", "value": "high"}]});
        });
        // Another one of its account stands for it, with the options it has too.
        let trigger = format!("{place}-model-trigger");
        assert_eq!(words(&runtime, &trigger), ["Buoy"], "{place}");
        let effort = format!("{place}-effort-trigger");
        assert_eq!(words(&runtime, &effort), ["High"], "{place}");
        press(&mut runtime, &trigger);
        take(&mut runtime, "models-tab:reef");
        assert_eq!(rows(&runtime), ["reef-buoy"], "{place}");
        stroke(&mut runtime, Key::Escape);
        assert!(
            saved(main_of(&runtime)).is_empty(),
            "a look changes nothing"
        );
        press(&mut runtime, &effort);
        take(&mut runtime, "option:effort:Max");
        assert_eq!(
            last(&runtime),
            json!({setting: {"instanceId": "reef", "model": "reef-buoy",
                "options": [{"id": "effort", "value": "max"}]}}),
            "{place}"
        );
    }

    // Threads run on it as before.
    let mut runtime = scene("settings-model");
    change_shown(&mut runtime, |config| {
        give_reef(config);
        config["settings"]["defaultModelSelection"] =
            json!({"instanceId": "reef", "model": "reef-tide"});
    });
    assert_eq!(words(&runtime, "default-model-trigger"), ["Tide"]);
    press(&mut runtime, "default-model-trigger");
    assert_eq!(rows(&runtime).len(), 2);
}

#[test]
fn a_project_has_a_text_generator_of_its_own() {
    for (name, place, setting) in WRITERS {
        let mut runtime = scene(name);
        change_shown(&mut runtime, move |config| {
            give_generators(config);
            give_reef(config);
            config["settings"]["projectSettingsOverrides"]["p1"][setting] =
                json!({"instanceId": "reef", "model": "reef-tide"});
        });
        give_list_shown(&mut runtime);
        let trigger = format!("{place}-model-trigger");
        let everywhere = words(&runtime, &trigger);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.set_settings_scope(Some("p1".to_owned()));
        });
        settle(&mut runtime);
        assert_ne!(everywhere, ["Buoy"], "{place}");
        assert_eq!(words(&runtime, &trigger), ["Buoy"], "{place}: its own");
        press(&mut runtime, &trigger);
        assert_eq!(rows(&runtime), ["reef-buoy"], "{place}");
        take_model(&mut runtime, "openai", "wave-1");
        let sent = last(&runtime);
        assert_eq!(
            sent["projectSettingsOverrides"]["p1"][setting],
            json!({"instanceId": "openai", "model": "wave-1"}),
            "{place}"
        );
        assert!(sent[setting].is_null(), "{place}: not for all: {sent}");
    }
}

fn row_is_off(runtime: &Runtime<App>, model: &str) -> bool {
    let row = runtime.elements().into_iter().find(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("model:") && key.ends_with(model)
    });
    row.unwrap_or_else(|| panic!("no {model}")).disabled
}

#[test]
fn another_server_has_to_reach_the_same_generator_and_write_with_the_model() {
    let mut runtime = scene("settings-model-not-everywhere");
    stroke(&mut runtime, Key::Escape);
    change_shown(&mut runtime, |config| {
        give_generators(config);
        give_reef(config);
    });
    give_list_shown(&mut runtime);
    for (there, refused) in [
        (Some(api(OPENAI, true)), false),
        (Some(api("https://other.test/v1", true)), true),
        (Some(api(OPENAI, false)), true),
        (None, true),
    ] {
        let said = format!("{there:?}");
        runtime.update(move |app, _| {
            let tower = app.scripted_aside(TOWER).expect("the tower");
            change(tower, |config| {
                config["settings"]["textGenerators"] =
                    there.map_or(json!({}), |api| json!({"openai": api}));
            });
        });
        settle(&mut runtime);
        press(&mut runtime, "text-model-trigger");
        take(&mut runtime, "models-tab:openai");
        assert_eq!(row_is_off(&runtime, "wave-1"), refused, "{said}");
        stroke(&mut runtime, Key::Escape);
    }

    // Its server tells of the account as on, as some project there has it on.
    runtime.update(|app, _| {
        let tower = app.scripted_aside(TOWER).expect("the tower");
        change(tower, |config| {
            let settings = &mut config["settings"];
            settings["providerInstances"]["claudeAgent"] =
                json!({"driver": "claudeAgent", "enabled": false});
            settings["projectSettingsOverrides"]["pier"]["providerInstances"]["claudeAgent"] =
                json!({"enabled": true});
        });
    });
    settle(&mut runtime);
    press(&mut runtime, "default-model-trigger");
    take(&mut runtime, "models-tab:claudeAgent");
    assert!(row_is_off(&runtime, "claude-sonnet-5-5"));
    stroke(&mut runtime, Key::Escape);

    // The model writes here and not there.
    runtime.update(|app, _| {
        let tower = app.scripted_aside(TOWER).expect("the tower");
        change(tower, |config| {
            give_reef(config);
            let providers = config["providers"].as_array_mut().expect("providers");
            let reef = providers.last_mut().expect("the reef");
            reef["models"][1]["supportsTextGeneration"] = false.into();
        });
    });
    settle(&mut runtime);
    for (place, refused) in [("default", false), ("text", true)] {
        press(&mut runtime, &format!("{place}-model-trigger"));
        take(&mut runtime, "models-tab:reef");
        assert_eq!(row_is_off(&runtime, "reef-buoy"), refused, "{place}");
        stroke(&mut runtime, Key::Escape);
    }
}

#[test]
fn a_page_about_another_machine_offers_that_ones_generators() {
    let mut runtime = scene("settings-model-not-everywhere");
    stroke(&mut runtime, Key::Escape);
    runtime.update(|app, _| {
        let tower = app.scripted_aside(TOWER).expect("the tower");
        change(tower, give_generators);
    });
    settle(&mut runtime);
    press(&mut runtime, "settings-machine-trigger");
    take(&mut runtime, &format!("settings-machine-option-{TOWER}"));
    assert!(lists_asked(main_of(&runtime)).is_empty(), "the shown one");
    runtime.update(|app, _| give_list(app.scripted_aside(TOWER).expect("the tower")));
    settle(&mut runtime);
    press(&mut runtime, "text-model-trigger");
    take_model(&mut runtime, "openai", "wave-1");
    assert!(saved(main_of(&runtime)).is_empty(), "the shown one");
    let tower = runtime.state.scripted_aside(TOWER).expect("the tower");
    assert_eq!(
        saved(tower),
        [json!({"textGenerationModelSelection": {"instanceId": "openai", "model": "wave-1"}})]
    );
}

/// The project `p1` with an account switched off, or on where its server has it off.
fn switch(config: &mut Value, account: &str, on: bool) {
    config["settings"]["projectSettingsOverrides"]["p1"]["providerInstances"][account] =
        json!({"enabled": on});
}

fn look_at(runtime: &mut Runtime<App>, project: Option<&'static str>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_settings_scope(project.map(str::to_owned));
    });
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    { runtime.elements().into_iter() }.any(|one| one.text.iter().any(|text| text.contains(words)))
}

#[test]
fn an_account_that_a_project_has_off_is_not_offered_in_its_settings() {
    for (name, place, _, accounts) in PLACES {
        let mut runtime = scene(name);
        change_shown(&mut runtime, |config| switch(config, "claude_spare", false));
        let trigger = format!("{place}-model-trigger");
        // The fallback is one for all projects.
        let scopes: &[Option<&'static str>] = match place {
            "fallback" => &[None],
            _ => &[None, Some("p1"), None],
        };
        for scope in scopes {
            look_at(&mut runtime, *scope);
            press(&mut runtime, &trigger);
            let mut found = tabs(&runtime);
            found.sort();
            let mut wanted = accounts.to_vec();
            wanted.retain(|one| scope.is_none() || *one != "claude_spare");
            wanted.sort_unstable();
            assert_eq!(found, wanted, "{place} in {scope:?}");
            stroke(&mut runtime, Key::Escape);
        }
        assert!(
            saved(main_of(&runtime)).is_empty(),
            "a look changes nothing"
        );
    }

    let mut runtime = scene("project-model-list");
    change_shown(&mut runtime, |config| switch(config, "claude_spare", false));
    let mut found = tabs(&runtime);
    found.sort();
    assert_eq!(found, ["claudeAgent", "codex", "hands", "words"]);
}

#[test]
fn a_projects_choice_on_an_account_it_has_off_gives_way() {
    let spare = || json!({"instanceId": "claude_spare", "model": "claude-opus-5-5"});
    for (name, place, setting, _) in PLACES {
        if place == "fallback" {
            continue;
        }
        let mut runtime = scene(name);
        change_shown(&mut runtime, move |config| {
            switch(config, "claude_spare", false);
            let settings = &mut config["settings"];
            for key in [
                "defaultModelSelection",
                "textGenerationModelSelection",
                "sourceControlWriterModelSelection",
                "reviewGuideModelSelection",
            ] {
                settings[key] = json!({"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"});
            }
            settings["projectSettingsOverrides"]["p1"][setting] = spare();
        });
        look_at(&mut runtime, Some("p1"));
        let trigger = format!("{place}-model-trigger");
        let shown = words(&runtime, &trigger);
        assert_eq!(shown, ["CL", "Sonnet 5.5"], "{place}: the one for all");

        // Switched on again, its own holds as before.
        change_shown(&mut runtime, |config| switch(config, "claude_spare", true));
        assert_eq!(words(&runtime, &trigger), ["SP", "Opus 5.5"], "{place}");
        assert!(
            saved(main_of(&runtime)).is_empty(),
            "a look changes nothing"
        );
    }
}

#[test]
fn a_new_thread_starts_with_the_model_that_its_projects_page_names() {
    let mut runtime = scene("settings-model");
    change_shown(&mut runtime, |config| {
        // Another account of the same program is on: it is not what the page names.
        let providers = config["providers"].as_array_mut().expect("providers");
        let codex = providers.iter().find(|one| one["instanceId"] == "codex");
        let mut other = codex.expect("Codex").clone();
        other["instanceId"] = "codex_spare".into();
        providers.push(other);
        let settings = &mut config["settings"];
        settings["providerInstances"]["codex_spare"] = json!({"driver": "codex", "enabled": true});
        settings["defaultModelSelection"] =
            json!({"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"});
        settings["projectSettingsOverrides"]["p1"]["defaultModelSelection"] =
            json!({"instanceId": "codex", "model": "gpt-6-sol"});
    });
    for (on, account) in [(true, "codex"), (false, "claudeAgent")] {
        change_shown(&mut runtime, move |config| switch(config, "codex", on));
        let named = main_of(&runtime).project_defaults("p1").model;
        let named = named.expect("a default model");
        assert_eq!(named.instance_id, account);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.new_thread_in("p1");
        });
        settle(&mut runtime);
        let started = main_of(&runtime).selection().expect("a model");
        assert_eq!(started.instance_id, named.instance_id);
        assert_eq!(started.model, named.model);
    }
}

#[test]
fn the_choice_for_all_on_an_account_that_a_project_has_off() {
    // The default model stays named, with the reason. What writes a text goes to another.
    let mut runtime = scene("settings-project-account-off");
    assert_eq!(words(&runtime, "default-model-trigger"), ["SP", "Opus 5.5"]);
    assert!(says(&runtime, "Spare is turned off."));
    assert!(runtime.find("default-effort-trigger").is_none());
    let text = words(&runtime, "text-model-trigger");
    assert_eq!(text.last().map(String::as_str), Some("6 Luna"));
    look_at(&mut runtime, None);
    assert!(!says(&runtime, "is turned off."));
    assert!(runtime.find("default-effort-trigger").is_some());
    assert_eq!(words(&runtime, "text-model-trigger"), ["SP", "Opus 5.5"]);

    let mut runtime = scene("project-model-effort");
    assert!(runtime.find("project-effort-trigger").is_some());
    change_shown(&mut runtime, |config| {
        config["settings"]["projectSettingsOverrides"]["p1"] = json!({});
        switch(config, "claude_spare", false);
    });
    assert_eq!(words(&runtime, "project-model-trigger"), ["SP", "Opus 5.5"]);
    assert!(says(&runtime, "Spare is turned off."));
    assert!(runtime.find("project-effort-trigger").is_none());
}

#[test]
fn an_account_that_only_one_project_has_on_is_offered_there() {
    let mut runtime = scene("settings-model");
    change_shown(&mut runtime, |config| {
        // The server tells of it as on, as some project has it on.
        config["settings"]["providerInstances"]["claude_spare"]["enabled"] = false.into();
        switch(config, "claude_spare", true);
    });
    for (project, offered) in [(None, false), (Some("p1"), true)] {
        look_at(&mut runtime, project);
        press(&mut runtime, "text-model-trigger");
        let found = tabs(&runtime).contains(&"claude_spare".to_owned());
        assert_eq!(found, offered, "{project:?}");
        stroke(&mut runtime, Key::Escape);
    }
}
