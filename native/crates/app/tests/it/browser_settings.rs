//! The settings page Browser, and what each of its rows does in the panel.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::browser_settings::{self, ENGINE, FRAME_RATE, VIEWPORT};
use talia_native_client::client::NOT_REACHED;
use talia_native_client::{Action, Event, Refusal};

use crate::window::{actions, main_of};
use crate::{enter, scene, settle};

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_center(key.to_owned()));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

fn choose(runtime: &mut Runtime<App>, id: &str, option: usize) {
    press(runtime, &format!("set-{id}-trigger"));
    press(runtime, &format!("set-{id}-option-{option}"));
}

fn type_over(runtime: &mut Runtime<App>, key: &str, words: &str) {
    press(runtime, key);
    let all = Mods {
        cmd: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Text("a".to_owned()),
        mods: all,
    });
    enter(runtime, words);
    settle(runtime);
}

fn open_tab(runtime: &mut Runtime<App>) -> Value {
    runtime.update(|app, _| app.main_mut().expect("main").new_browser_tab(None));
    settle(runtime);
    calls(runtime, "preview.open").pop().expect("a tab")
}

#[test]
fn what_is_chosen_is_what_a_new_tab_gets() {
    let mut runtime = scene("settings-browser");
    let plain = open_tab(&mut runtime);
    assert_eq!(plain["viewport"], json!({"_tag": "fill"}));
    assert_eq!(plain["colorScheme"], "system");

    // Responsive, then a typed width, turned.
    press(&mut runtime, "set-browser-default-viewport-trigger");
    press(
        &mut runtime,
        "set-browser-default-viewport-option-responsive",
    );
    type_over(&mut runtime, "browser-width", "400");
    press(&mut runtime, "browser-size-turn");
    // What no page can be goes back.
    type_over(&mut runtime, "browser-width", "20");
    assert_eq!(
        main_of(&runtime).device().value(VIEWPORT),
        json!({"_tag": "freeform", "width": 800, "height": 400})
    );
    // 33%, dark.
    choose(&mut runtime, "browser-default-zoom", 1);
    choose(&mut runtime, "browser-default-appearance", 2);
    let tab = open_tab(&mut runtime);
    assert_eq!(tab["viewport"]["width"], 800);
    assert_eq!(tab["zoomFactor"], json!(0.33));
    assert_eq!(tab["colorScheme"], "dark");

    press(&mut runtime, "reset-browser-default-viewport");
    press(&mut runtime, "reset-browser-default-zoom");
    let tab = open_tab(&mut runtime);
    assert_eq!(tab["viewport"], json!({"_tag": "fill"}));
    assert_eq!(tab["zoomFactor"], json!(1.0));
}

#[test]
fn a_frame_rate_is_told_to_the_server_once() {
    let mut runtime = scene("settings-browser");
    let told = calls(&runtime, "preview.reportProfiles");
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["recordingFrameRate"], 30);
    choose(&mut runtime, "browser-recording-frame-rate", 1);
    let told = calls(&runtime, "preview.reportProfiles");
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[1]["recordingFrameRate"], 60);
    let kept = browser_settings::recording(main_of(&runtime).device());
    assert_eq!(kept.frame_rate, 60);
    assert_eq!(main_of(&runtime).device().value(FRAME_RATE), 60);
}

#[test]
fn the_search_engine_is_what_the_address_bar_searches() {
    let mut runtime = scene("browser");
    runtime.update(|app, _| {
        app.main_mut()
            .expect("main")
            .keep_preference(ENGINE, "google".into());
    });
    settle(&mut runtime);
    runtime.click("browser-address");
    enter(&mut runtime, "lamp oil");
    settle(&mut runtime);
    let said: Vec<Value> = { actions(&runtime).iter() }
        .filter_map(|action| match action {
            Action::Tell { message, .. } => serde_json::from_str(message).ok(),
            _ => None,
        })
        .collect();
    let went = json!({"type": "navigate", "url": "https://www.google.com/search?q=lamp%20oil"});
    assert!(said.contains(&went), "{said:?}");
}

#[test]
fn an_address_of_ones_own_is_typed_and_checked() {
    let mut runtime = scene("settings-browser-changed");
    assert!(runtime.find("browser-search-url").is_some());
    type_over(
        &mut runtime,
        "browser-search-url",
        " https://s.example/?q=%s ",
    );
    let device = main_of(&runtime).device().clone();
    assert_eq!(
        browser_settings::search_template(&device),
        "https://s.example/?q=%s"
    );
    // The engine's arrow takes the address with it.
    press(&mut runtime, "reset-browser-search-engine");
    assert!(runtime.find("browser-search-url").is_none());
    let device = main_of(&runtime).device();
    assert_eq!(device.value(browser_settings::CUSTOM_URL), Value::Null);
}

#[test]
fn the_device_toolbar_starts_with_the_chosen_size() {
    let mut runtime = scene("browser");
    runtime.update(|app, _| {
        let phone = json!({"_tag": "preset", "presetId": "iphone-se", "width": 375, "height": 667});
        app.main_mut()
            .expect("main")
            .keep_preference(VIEWPORT, phone);
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut()
            .expect("main")
            .toggle_browser_devices("tab-1");
    });
    settle(&mut runtime);
    let resized = calls(&runtime, "preview.resize").pop().expect("a size");
    assert_eq!(resized["viewport"]["presetId"], "iphone-se");
}

/// A row that would change nothing yet is neither drawn nor found.
#[test]
fn what_does_nothing_yet_is_not_shown() {
    let mut runtime = scene("settings-browser");
    for (id, there) in [
        (
            "browser-recording-key-presses",
            browser_settings::PRESSES_RECORDED,
        ),
        (
            "browser-auto-show-floating-preview",
            browser_settings::PREVIEW_FLOATS,
        ),
    ] {
        assert_eq!(
            runtime.find(&format!("setting-{id}")).is_some(),
            there,
            "{id}"
        );
    }
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.preferences.search.replace_text("recording");
    });
    settle(&mut runtime);
    assert!(runtime.find("found-browser-recording-frame-rate").is_some());
    assert_eq!(
        runtime
            .find("found-browser-recording-key-presses")
            .is_some(),
        browser_settings::PRESSES_RECORDED
    );
}

/// Long enough that a press is not the second one of a double click.
fn read_the_question(runtime: &mut Runtime<App>) {
    for _ in 0..80 {
        runtime.frame(crate::FRAME);
    }
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let number = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    let number = number.expect("a call");
    let main = runtime.state.main_mut().expect("main");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

#[test]
fn a_profile_is_made_named_chosen_and_used() {
    let mut runtime = scene("settings-browser");
    press(&mut runtime, "browser-profile-new");
    type_over(&mut runtime, "browser-profile-name:profile-1", "Work");
    press(&mut runtime, "browser-profile-choose:profile-1");
    let tab = open_tab(&mut runtime);
    assert_eq!(tab["profileId"], "profile-1");
    let told = calls(&runtime, "preview.reportProfiles")
        .pop()
        .expect("told");
    assert_eq!(told["defaultProfileId"], "profile-1");
    assert_eq!(told["profiles"][0]["name"], "Work");
}

#[test]
fn a_profile_is_removed_only_once_the_server_has_deleted_its_data() {
    let mut runtime = scene("settings-browser");
    press(&mut runtime, "browser-profile-new");
    // The press that opened the question, pressed again, answers nothing.
    runtime.click("browser-profile-remove:profile-1");
    runtime.frame(crate::FRAME);
    runtime.click("browser-profile-confirm");
    settle(&mut runtime);
    assert!(calls(&runtime, "preview.clearProfile").is_empty());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    // Cancel has the keyboard, so Return says no.
    press(&mut runtime, "browser-profile-remove:profile-1");
    read_the_question(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("browser-profile-question").is_none());
    assert!(calls(&runtime, "preview.clearProfile").is_empty());

    press(&mut runtime, "browser-profile-remove:profile-1");
    read_the_question(&mut runtime);
    press(&mut runtime, "browser-profile-confirm");
    assert_eq!(
        calls(&runtime, "preview.clearProfile"),
        [json!({"profileId": "profile-1"})]
    );
    // A lost answer: the profile stays, and the words do not say that nothing was done.
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection was lost.".to_owned(),
    };
    answer(&mut runtime, "preview.clearProfile", Err(lost));
    let said = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("browser-profile-error"))
        .and_then(|one| one.text);
    assert_eq!(
        said.as_deref(),
        Some("No answer came; it may have been done")
    );
    assert!(runtime.find("browser-profile:profile-1").is_some());

    press(&mut runtime, "browser-profile-confirm");
    answer(&mut runtime, "preview.clearProfile", Ok(Value::Null));
    assert!(runtime.find("browser-profile-question").is_none());
    assert!(runtime.find("browser-profile:profile-1").is_none());
}
