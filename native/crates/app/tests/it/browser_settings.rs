//! The settings page Browser, and what each of its rows does in the panel.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::scenes;
use talia_native_client::browser_settings::profiles::{DEFAULT, PROFILES};
use talia_native_client::browser_settings::{self, AUTO_SHOW, ENGINE, FRAME_RATE, VIEWPORT};
use talia_native_client::client::NOT_REACHED;
use talia_native_client::{Action, Event, Refusal, Store};

use crate::window::{actions, main_of, toasted};
use crate::{SIZE, enter, scene, scene_with, settle};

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

/// "Add profile", "Blank profile".
fn blank_profile(runtime: &mut Runtime<App>) {
    press(runtime, "browser-profile-new-trigger");
    press(runtime, "browser-profile-blank");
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
        main.open_settings(talia_native::app::settings::Page::Home);
        main.preferences.search.replace_text("recording");
    });
    settle(&mut runtime);
    let found = |id: &str| {
        ["found", "setting"]
            .iter()
            .any(|of| runtime.find(&format!("{of}-{id}")).is_some())
    };
    assert!(found("browser-recording-frame-rate"));
    assert_eq!(
        found("browser-recording-key-presses"),
        browser_settings::PRESSES_RECORDED
    );
}

/// The settings in a folder of their own: other tests save servers in the one they share.
fn alone() -> (tempfile::TempDir, Runtime<App>) {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let runtime = scene_with(folder, "settings-browser", SIZE, || scenes::NOW);
    (home, runtime)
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
    heard(runtime);
}

/// What the window does when something woke it, and then comes to rest.
fn heard(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn text_of(runtime: &Runtime<App>, key: &str) -> Option<String> {
    { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some(key))
        .and_then(|one| one.text)
}

/// Opens the question about a profile and answers it with yes.
fn confirm(runtime: &mut Runtime<App>, key: &str) {
    press(runtime, key);
    read_the_question(runtime);
    press(runtime, "browser-profile-confirm");
}

fn lost() -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection was lost.".to_owned(),
    }
}

#[test]
fn a_profile_is_made_named_chosen_and_used() {
    let mut runtime = scene("settings-browser");
    blank_profile(&mut runtime);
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
fn every_button_of_a_profile_stays_on_a_narrow_page() {
    for width in [700.0, SIZE.0] {
        let size = (width, 1100.0);
        let mut runtime = crate::scene_in("settings-browser", size, || scenes::NOW);
        blank_profile(&mut runtime);
        let all = runtime.elements();
        let rect = |key: &str| {
            let one = (all.iter()).filter(|one| !one.exiting);
            let mut one = one.filter(|one| one.key.as_deref() == Some(key));
            one.next()
                .unwrap_or_else(|| panic!("no {key} at {width}"))
                .rect
        };
        let [left, _, wide, _] = rect("setting-browser-profiles");
        for key in ["choose", "clear", "remove"] {
            let [x, _, w, _] = rect(&format!("browser-profile-{key}:profile-1"));
            assert!(
                x >= left - 0.5 && x + w <= left + wide + 0.5,
                "{key} from {x} for {w} leaves the page at {width}"
            );
        }
    }
}

#[test]
fn a_profile_is_removed_only_once_the_server_has_deleted_its_data() {
    let (_home, mut runtime) = alone();
    blank_profile(&mut runtime);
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
    // The second press and Escape do nothing while it is on its way.
    runtime.click("browser-profile-confirm");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "preview.clearProfile").len(), 1);
    assert!(runtime.find("browser-profile-question").is_some());
    answer(&mut runtime, "preview.clearProfile", Err(lost()));
    assert_eq!(
        text_of(&runtime, "browser-profile-question-error").as_deref(),
        Some("No answer came about New profile; it may have been done")
    );
    assert!(runtime.find("browser-profile:profile-1").is_some());

    // Pressed again, later than the second press of a double click would come.
    read_the_question(&mut runtime);
    press(&mut runtime, "browser-profile-confirm");
    answer(&mut runtime, "preview.clearProfile", Ok(Value::Null));
    assert!(runtime.find("browser-profile-question").is_none());
    assert!(runtime.find("browser-profile:profile-1").is_none());
}

#[test]
fn clearing_a_profile_says_when_it_is_done_and_keeps_it() {
    let mut runtime = scene("settings-browser");
    confirm(&mut runtime, "browser-profile-clear:default");
    assert!(runtime.find("browser-profile-question").is_none());
    assert_eq!(
        calls(&runtime, "preview.clearProfile"),
        [json!({"profileId": "default"})]
    );
    answer(&mut runtime, "preview.clearProfile", Ok(Value::Null));
    let said = toasted(&runtime).expect("said").0;
    assert_eq!(said, "Cleared Default's cookies and cache");
    assert!(runtime.find("browser-profile:default").is_some());
}

#[test]
fn the_default_goes_back_when_its_profile_is_removed() {
    let mut runtime = scene("settings-browser");
    blank_profile(&mut runtime);
    press(&mut runtime, "browser-profile-choose:profile-1");
    confirm(&mut runtime, "browser-profile-remove:profile-1");
    answer(&mut runtime, "preview.clearProfile", Ok(Value::Null));
    assert_eq!(main_of(&runtime).device().value(DEFAULT), Value::Null);
    assert!(runtime.find("browser-profile-default:default").is_some());
}

/// The settings with the server "Far" connected beside the one that is shown.
fn two_servers() -> (tempfile::TempDir, Runtime<App>) {
    let (home, mut runtime) = alone();
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "settings-browser")
            .expect("the scene");
        fill(app);
        app.scripted_aside("env-far").expect("Far").environment = "Far".into();
    });
    settle(&mut runtime);
    (home, runtime)
}

fn far_clears(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    let Server::Scripted(actions) = &far.server else {
        panic!("a scripted server");
    };
    let number = { actions.iter().rev() }.find_map(|action| match action {
        Action::Call { number, call } if call.method == "preview.clearProfile" => Some(*number),
        _ => None,
    });
    let number = number.expect("Far was asked");
    far.heard(Event::Answered { number, answer });
    heard(runtime);
}

#[test]
fn a_profile_leaves_only_when_every_server_has_deleted_its_data() {
    let (_home, mut runtime) = two_servers();
    blank_profile(&mut runtime);
    press(&mut runtime, "browser-profile-remove:profile-1");
    assert_eq!(
        text_of(&runtime, "browser-profile-also").as_deref(),
        Some("Also on: Far.")
    );
    read_the_question(&mut runtime);
    press(&mut runtime, "browser-profile-confirm");
    answer(&mut runtime, "preview.clearProfile", Ok(Value::Null));
    assert!(runtime.find("browser-profile:profile-1").is_some());
    let refused = Refusal {
        tag: "PreviewClearProfileError".to_owned(),
        text: "no".to_owned(),
    };
    far_clears(&mut runtime, Err(refused));
    assert_eq!(
        text_of(&runtime, "browser-profile-question-error").as_deref(),
        Some("New profile's data could not be deleted on Far. Try again.")
    );
    assert!(runtime.find("browser-profile:profile-1").is_some());

    read_the_question(&mut runtime);
    press(&mut runtime, "browser-profile-confirm");
    far_clears(&mut runtime, Ok(Value::Null));
    answer(&mut runtime, "preview.clearProfile", Ok(Value::Null));
    assert!(runtime.find("browser-profile:profile-1").is_none());
}

#[test]
fn a_server_that_is_not_reached_is_named_in_the_question() {
    let (_home, mut runtime) = two_servers();
    runtime.update(|app, _| {
        let far = app.scripted_aside("env-far").expect("Far");
        far.set_config(&json!({}));
    });
    press(&mut runtime, "browser-profile-clear:default");
    assert_eq!(text_of(&runtime, "browser-profile-also"), None);
    assert_eq!(
        text_of(&runtime, "browser-profile-unreached").as_deref(),
        Some("Not reached, so its data stays there: Far.")
    );
}

#[test]
fn an_answer_that_comes_after_a_switch_of_servers_is_still_said() {
    let mut runtime = scene("settings-browser");
    confirm(&mut runtime, "browser-profile-clear:default");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "settings-browser")
            .expect("the scene");
        fill(app);
    });
    settle(&mut runtime);
    far_clears(&mut runtime, Ok(Value::Null));
    let said = toasted(&runtime).expect("said").0;
    assert_eq!(said, "Cleared Default's cookies and cache");
}

/// Answers the last `preview.open` with a tab as the server lists it.
fn opened(runtime: &mut Runtime<App>, tab: &str, profile: &str) {
    let url = format!("https://{tab}.example/");
    let snapshot = json!({"tabId": tab, "runtime": "server", "profileId": profile,
        "navStatus": {"_tag": "Success", "url": url, "title": tab}});
    answer(runtime, "preview.open", Ok(snapshot));
}

#[test]
fn a_tab_is_reopened_in_the_profile_it_had() {
    let mut runtime = scene("browser");
    for profile in ["incognito", "work"] {
        open_tab(&mut runtime);
        opened(&mut runtime, profile, profile);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            main.close_surface(&format!("browser:{profile}"));
        });
        settle(&mut runtime);
        runtime.update(|app, _| {
            app.main_mut().expect("main").reopen_tab();
        });
        settle(&mut runtime);
        let again = calls(&runtime, "preview.open").pop().expect("opened again");
        assert_eq!(again["profileId"], profile);
        assert_eq!(again["url"], format!("https://{profile}.example/"));
        opened(&mut runtime, &format!("{profile}-again"), profile);
    }
}

#[test]
fn the_new_tab_opens_a_browser_in_a_chosen_profile() {
    let mut runtime = scene("browser");
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('t'),
        mods,
    });
    settle(&mut runtime);
    press(&mut runtime, "open-profiles");
    press(&mut runtime, "open-profile:incognito");
    let call = calls(&runtime, "preview.open").pop().expect("a tab");
    assert_eq!(call["profileId"], "incognito");
}

#[test]
fn what_another_running_app_kept_is_not_written_over() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("settings-browser");
    let store = Store::in_home(home.path());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.load_preferences(store.clone());
    });
    settle(&mut runtime);
    let theirs = json!([{"id": "theirs", "name": "Theirs", "kind": "persistent"}]);
    { Store::in_home(home.path()).change_device(PROFILES, |_| theirs) }.expect("written");
    blank_profile(&mut runtime);
    let kept = store.device().value(PROFILES);
    let names: Vec<&Value> = kept.as_array().into_iter().flatten().collect();
    assert_eq!(names.len(), 2, "{kept}");
}

#[test]
fn with_auto_show_off_the_page_floats_only_when_asked_to() {
    let mut runtime = scene("browser");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference(AUTO_SHOW, false.into());
    });
    settle(&mut runtime);
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        alt: true,
        ..Mods::default()
    };
    let side_pane = |runtime: &mut Runtime<App>| {
        let key = Key::Command('b');
        runtime.key(KeyEvent { key, mods });
        settle(runtime);
    };
    side_pane(&mut runtime);
    assert!(runtime.find("browser-float").is_none());
    side_pane(&mut runtime);
    press(&mut runtime, "browser-float-button");
    assert!(runtime.find("browser-float").is_some());
}

#[test]
fn a_report_the_server_does_not_take_is_said() {
    let mut runtime = scene("settings-browser");
    blank_profile(&mut runtime);
    let refused = Refusal {
        // No error of its own: the server died on it.
        tag: String::new(),
        text: "A name is too long.".to_owned(),
    };
    answer(&mut runtime, "preview.reportProfiles", Err(refused));
    let said = toasted(&runtime).expect("said").0;
    assert_eq!(said, "The server did not take the browser settings");
}
