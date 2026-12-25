//! Settings, limits, accounts and the servers this app knows.

use std::borrow::Cow;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::app::trackers::Target;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::settings::{Appearance, defaults, providers};
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, PATIENCE, Server, call};

use crate::navigate::command;
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn said(runtime: &Runtime<App>, key: &str) -> String {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"));
    element.label.clone().unwrap_or_default()
}

#[test]
fn the_card_shows_what_is_left_of_the_limits() {
    let mut runtime = scene("limits");
    // Three windows: the week of them stands for the rest until they are opened.
    assert_eq!(said(&runtime, "limits-fold-0"), "Weekly, 59% left");
    // Nothing is low, so the thread list says nothing.
    assert!(runtime.find("low-limit").is_none());
    runtime.click("limits-fold-0");
    settle(&mut runtime);
    assert!(said(&runtime, "limit-five_hour").starts_with("Session: 54% left"));
    assert!(said(&runtime, "limit-seven_day").starts_with("Weekly: 59% left"));
}

#[test]
fn a_press_on_a_limit_opens_the_usage_page_on_the_limits() {
    let mut runtime = scene("limits-plain");
    runtime.click("limit-five_hour");
    settle(&mut runtime);
    assert_eq!(
        main_of(&runtime).page(),
        Some(talia_native::app::pages::Page::Usage)
    );
    assert_eq!(
        main_of(&runtime).usage.metric,
        talia_native::app::usage::Metric::Limits
    );
}

#[test]
fn a_nearly_spent_session_has_a_row_at_the_foot_of_the_list_until_it_is_hidden() {
    let folder = tempfile::tempdir().expect("a folder");
    let start = || {
        let path = folder.path().to_owned();
        crate::scene_with(path, "limits-low", SIZE, || scenes::NOW)
    };
    let mut runtime = start();
    let said = said(&runtime, "low-limit");
    assert_eq!(
        said,
        "Claude session: 14% left. Resets in 1h 35m. Open usage"
    );
    runtime.click("low-limit");
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.page(), Some(talia_native::app::pages::Page::Usage));
    let shown = main.usage.metric;
    assert_eq!(shown, talia_native::app::usage::Metric::Limits);

    // The page stands over the list.
    let mut runtime = start();
    runtime.click("hide-limit:claudeAgent:session:Session");
    settle(&mut runtime);
    // The week is not low, and the session stays hidden after a restart.
    assert!(runtime.find("low-limit").is_none());
    assert!(start().find("low-limit").is_none());
}

/// The key of a pane's own, and its element's label.
fn of_pane(runtime: &Runtime<App>, start: &str) -> Option<(String, String)> {
    let mut elements = runtime.elements().into_iter();
    elements.find_map(|one| {
        let key = one.key.filter(|key| key.starts_with(start))?;
        Some((key, one.label.unwrap_or_default()))
    })
}

fn reads(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| {
        one.text.as_deref() == Some(words) || one.accessible_name.as_deref() == Some(words)
    })
}

#[test]
fn the_command_shows_the_limits_and_is_not_sent() {
    let mut runtime = scene("limits");
    let sends = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|action| matches!(action, Action::Send { .. }))
            .count()
    };
    let words = |runtime: &Runtime<App>| main_of(runtime).draft_words();
    runtime.click("message");
    // The space puts the list of commands away, so that this is the message's own Return.
    enter(&mut runtime, "/usage-limits ");
    settle(&mut runtime);
    assert_eq!((sends(&runtime), words(&runtime).as_str()), (0, ""));
    assert!(of_pane(&runtime, "limits-panel").is_some());
    assert!(reads(&runtime, "Claude at 46% of the session window"));

    // With more words it is a message, and a message puts the limits away.
    enter(&mut runtime, "/usage-limits please");
    settle(&mut runtime);
    assert_eq!(sends(&runtime), 1);
    assert!(of_pane(&runtime, "limits-panel").is_none());
}

#[test]
fn the_command_is_there_for_an_account_that_is_not_signed_in() {
    let mut runtime = scene("limits");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = talia_native::settings_scenes::config(46);
        // The thread's own account reports nothing and has no models; another one does.
        let mut other = config["providers"][0].clone();
        other["instanceId"] = json!("claude_other");
        other["displayName"] = json!("Other");
        let own = &mut config["providers"][0];
        own["auth"] = json!({"status": "unauthenticated"});
        own["models"] = json!([]);
        own["usageLimits"] = Value::Null;
        config["providers"]
            .as_array_mut()
            .expect("a list")
            .push(other);
        main.set_config(&config);
    });
    runtime.click("message");
    crate::enter_text(&mut runtime, "/usage");
    assert!(runtime.find("suggestion:command:usage-limits").is_some());
    crate::enter_text(&mut runtime, "-limits ");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).draft_words(), "");
    assert!(of_pane(&runtime, "limits-panel").is_some());
    let mut sent = actions(&runtime).iter();
    assert!(!sent.any(|one| matches!(one, Action::Send { .. })));
}

#[test]
fn the_command_is_no_answer_to_a_question() {
    let mut runtime = scene("question");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&talia_native::settings_scenes::config(46));
    });
    runtime.click("message");
    crate::enter_text(&mut runtime, "/usage-limits ");
    let before = actions(&runtime).len();
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(of_pane(&runtime, "limits-panel").is_some());
    let mut since = actions(&runtime)[before..].iter();
    assert!(!since.any(|one| matches!(one, Action::Answer { .. } | Action::Send { .. })));
    assert!(main_of(&runtime).question().is_some());
}

#[test]
fn the_command_is_in_the_list_and_a_button_puts_the_limits_away() {
    let mut runtime = scene("limits");
    runtime.click("message");
    crate::enter_text(&mut runtime, "/usage");
    runtime.click("suggestion:command:usage-limits");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).draft_words(), "");
    let (_, label) = of_pane(&runtime, "limits-panel-dismiss").expect("the panel");
    assert_eq!(label, "Dismiss usage limits");
    crate::stands(&mut runtime);
    // Folded away and dismissed: asked for again, it is open again.
    runtime.click("pill-line");
    settle(&mut runtime);
    assert!(runtime.find("pill-more").is_none());
    crate::stands(&mut runtime);
    let (dismiss, _) = of_pane(&runtime, "limits-panel-dismiss").expect("its line");
    runtime.click(&dismiss);
    settle(&mut runtime);
    assert!(of_pane(&runtime, "limits-panel").is_none());
    runtime.update(|app, _| {
        assert!(app.main_mut().expect("the main screen").open_limits_panel());
    });
    settle(&mut runtime);
    assert!(runtime.find("pill-more").is_some());
}

fn page_of(runtime: &Runtime<App>) -> Option<Page> {
    main_of(runtime).settings_page()
}

fn in_the_search(runtime: &mut Runtime<App>) -> bool {
    let mut within = false;
    runtime.update(|_, tx| within = tx.focus_within("settings-search"));
    within
}

fn searched(runtime: &Runtime<App>) -> &str {
    &main_of(runtime).preferences.search.text
}

#[test]
fn slash_and_find_go_to_the_search_of_the_settings() {
    let mut runtime = scene("light");
    let typed = |runtime: &mut Runtime<App>, event: KeyEvent| {
        runtime.key(event);
        settle(runtime);
    };
    let text = |words: &str| KeyEvent::from(Key::Text(words.to_owned()));
    runtime.click("open-settings");
    settle(&mut runtime);

    // The "/" goes there without being written; in the field it is written.
    typed(&mut runtime, text("/"));
    assert!(in_the_search(&mut runtime));
    assert_eq!(searched(&runtime), "");
    typed(&mut runtime, text("a"));
    typed(&mut runtime, text("/"));
    assert_eq!(searched(&runtime), "a/");
    // "mod+f" goes there from anywhere on the page, the field too, and takes what was typed.
    typed(&mut runtime, command('f'));
    typed(&mut runtime, text("b"));
    assert_eq!(searched(&runtime), "b");
    // While something is searched for, the pages give way to what is found.
    assert!(runtime.find("nav-threads").is_none());
    typed(&mut runtime, KeyEvent::from(Key::Backspace));
    runtime.click("nav-threads");
    settle(&mut runtime);
    typed(&mut runtime, command('f'));
    assert!(in_the_search(&mut runtime));
    assert_eq!(page_of(&runtime), Some(Page::Home));

    // Without the page neither is for it.
    runtime.click("close-settings");
    settle(&mut runtime);
    typed(&mut runtime, text("/"));
    assert!(runtime.find("settings").is_none());
}

/// The last change that was asked of the server, with its number.
fn asked(runtime: &Runtime<App>) -> (u64, Value) {
    match actions(runtime).last() {
        Some(Action::Call { number, call }) => {
            assert_eq!(call.method, "server.updateSettings");
            (*number, call.payload.clone())
        }
        other => panic!("no change was asked for: {other:?}"),
    }
}

fn answer(runtime: &mut Runtime<App>, number: u64, settings: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Ok(settings);
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

#[test]
fn the_page_opens_from_the_sidebar_and_closes_again() {
    let mut runtime = scene("light");
    assert!(runtime.find("settings").is_none());
    runtime.click("open-settings");
    settle(&mut runtime);
    assert_eq!(page_of(&runtime), Some(Page::Home));
    runtime.click("nav-threads");
    settle(&mut runtime);
    assert_eq!(page_of(&runtime), Some(Page::Threads));
    // A step back leads to the list, and the cross out from anywhere.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(page_of(&runtime), Some(Page::Home));
    runtime.click("nav-threads");
    settle(&mut runtime);
    runtime.click("close-settings");
    settle(&mut runtime);
    assert!(runtime.find("settings").is_none());
    runtime.click("open-settings");
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("settings").is_none());
}

#[test]
fn a_default_is_changed_on_the_server_and_put_back() {
    let mut runtime = scene("settings-threads");
    // Nothing to put back while nothing was chosen.
    assert!(runtime.find("reset-access").is_none());
    runtime.click("default-access-trigger");
    settle(&mut runtime);
    runtime.click("default-access-option-auto");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(payload, json!({"patch": {"defaultRuntimeMode": "auto"}}));
    answer(&mut runtime, number, json!({"defaultRuntimeMode": "auto"}));
    assert_eq!(defaults(main_of(&runtime).server_config()).access, "auto");
    runtime.click("reset-access");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime);
    assert_eq!(
        payload,
        json!({"patch": {"defaultRuntimeMode": "full-access"}})
    );
}

#[test]
fn a_model_is_chosen_for_new_threads() {
    let mut runtime = scene("settings-threads");
    runtime.click("default-model-trigger");
    settle(&mut runtime);
    runtime.click("default-model-option-codex\ngpt-6-sol");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime);
    assert_eq!(
        payload,
        json!({"patch": {"defaultModelSelection": {"instanceId": "codex", "model": "gpt-6-sol"}}})
    );
}

#[test]
fn start_from_remote_is_switched_off_and_put_back() {
    let mut runtime = scene("settings-threads");
    // On unless somebody switched it off, so there is nothing to put back.
    assert!(runtime.find("reset-start-from-origin").is_none());
    runtime.click("start-from-origin");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(
        payload,
        json!({"patch": {"newWorktreesStartFromOrigin": false}})
    );
    answer(
        &mut runtime,
        number,
        json!({"newWorktreesStartFromOrigin": false}),
    );
    assert!(!defaults(main_of(&runtime).server_config()).from_origin);
    runtime.click("reset-start-from-origin");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime);
    assert_eq!(
        payload,
        json!({"patch": {"newWorktreesStartFromOrigin": true}})
    );
}

#[test]
fn a_provider_is_switched_off_and_a_refusal_is_said() {
    let mut runtime = scene("settings-providers");
    runtime.click("enable-claudeAgent");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(
        payload["providerInstanceMutation"]["instanceId"],
        "claudeAgent"
    );
    assert_eq!(
        payload["providerInstanceMutation"]["instance"]["enabled"],
        false
    );
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Err(talia_native_client::Refusal {
        tag: String::new(),
        text: "Not allowed here.".into(),
    });
    main.heard(Event::Answered { number, answer });
    settle(&mut runtime);
    assert_eq!(
        main_of(&runtime).settings_problem(),
        Some("Not allowed here.")
    );
}

#[test]
fn the_appearance_is_chosen_and_kept() {
    let folder = Home::new();
    let store = Store::new(folder.path());
    let host = host_with(store.clone(), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "settings")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime.click("theme-dark");
    settle(&mut runtime);
    assert_eq!(runtime.state.dark, Some(true));
    assert_eq!(store.appearance(), Appearance::Dark);
    runtime.click("theme-system");
    settle(&mut runtime);
    assert_eq!(runtime.state.dark, None);
    assert_eq!(store.appearance(), Appearance::System);
}

/// Draws as a screen would until `done`. The server needs real time for its part.
fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "{what} did not happen");
        runtime.frame(FRAME);
        crate::still::watch(runtime);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn claude_is_on(runtime: &Runtime<App>) -> Option<bool> {
    let config = runtime.state.main()?.server_config();
    let all = providers(config);
    let claude = all.iter().find(|one| one.instance == "claudeAgent")?;
    Some(claude.enabled)
}

fn access(runtime: &Runtime<App>) -> Option<String> {
    let config = runtime.state.main()?.server_config();
    config.loaded().then(|| defaults(config).access)
}

/// The config stream and the changes against a real server: what another client changes arrives
/// here, and what is changed here is taken.
#[test]
fn settings_are_the_servers() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the configuration", |runtime| {
        claude_is_on(runtime) == Some(true)
    });

    // Changed elsewhere, as the web app does.
    let change = json!({"patch": {"defaultRuntimeMode": "auto"}});
    tokio.block_on(call(&session, "server.updateSettings", &change));
    until(&mut runtime, "the other client's change", |runtime| {
        access(runtime).as_deref() == Some("auto")
    });

    // Changed here.
    runtime.click("open-settings");
    runtime.frame(FRAME);
    runtime.click("nav-threads");
    runtime.frame(FRAME);
    runtime.click("reset-access");
    until(&mut runtime, "the reset", |runtime| {
        access(runtime).as_deref() == Some("full-access")
    });
    runtime.click("settings-back");
    runtime.frame(FRAME);
    runtime.click("nav-providers");
    runtime.frame(FRAME);
    runtime.click("enable-claudeAgent");
    until(&mut runtime, "the provider going off", |runtime| {
        claude_is_on(runtime) == Some(false)
    });
    assert_eq!(main_of(&runtime).settings_problem(), None);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// What the server keeps, which is what the web app reads.
fn kept(home: &Home) -> Value {
    let settings = home.path().join("base/userdata/settings.json");
    let written = std::fs::read_to_string(settings).unwrap_or_default();
    serde_json::from_str(&written).unwrap_or_default()
}

/// The defaults set on the page are the server's, and a thread begun afterwards takes them.
#[test]
fn a_new_thread_takes_the_model_that_was_set_here() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the models", |runtime| {
        claude_is_on(runtime) == Some(true)
    });
    // The server looks at its providers after the app is connected.
    until(&mut runtime, "two models", |runtime| {
        let config = main_of(runtime).server_config();
        let catalog = config.catalog();
        let claude = catalog.provider("claudeAgent");
        defaults(config).effective.is_some() && claude.is_some_and(|one| one.models.len() > 1)
    });
    // A model the server would not pick by itself.
    let other = {
        let config = main_of(&runtime).server_config();
        let picked = defaults(config).effective.expect("a model").model;
        let catalog = config.catalog();
        let claude = catalog.provider("claudeAgent").expect("claude");
        let mut models = claude.models.iter().map(|model| model.slug.clone());
        models.find(|slug| *slug != picked).expect("a second model")
    };
    runtime.click("open-settings");
    runtime.frame(FRAME);
    runtime.click("nav-threads");
    runtime.frame(FRAME);
    runtime.click("default-model-trigger");
    runtime.frame(FRAME);
    runtime.click(&format!("default-model-option-claudeAgent\n{other}"));
    until(&mut runtime, "the default model", |_| {
        kept(&home)["defaultModelSelection"]["model"] == json!(other)
    });
    runtime.click("start-from-origin");
    until(&mut runtime, "the start from the local branch", |_| {
        kept(&home)["newWorktreesStartFromOrigin"] == json!(false)
    });
    runtime.click("close-settings");
    until(&mut runtime, "a new thread", |runtime| {
        runtime.find("new-thread").is_some()
    });
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    until(&mut runtime, "its model", |runtime| {
        let selection = main_of(runtime).selection();
        selection.is_some_and(|selection| selection.model == other)
    });
    assert_eq!(main_of(&runtime).settings_problem(), None);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_model_list_and_a_new_thread_follow_the_configuration() {
    let mut runtime = scene("new-thread");
    let mut config = talia_native::settings_scenes::config(46);
    config["settings"]["defaultThreadEnvMode"] = "local".into();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
    });
    settle(&mut runtime);
    // A provider that signs in brings its models with it, without a new connection.
    let providers = &main_of(&runtime).catalog().providers;
    assert!(providers.iter().any(|one| one.instance == "codex"));
    // The thread being written starts as the settings now say.
    runtime.click("message");
    enter(&mut runtime, "Go");
    settle(&mut runtime);
    let launch = actions(&runtime)
        .iter()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == "orchestration.launchThread" => {
                Some(call.payload.clone())
            }
            _ => None,
        })
        .expect("a launch");
    assert_eq!(launch["workspaceStrategy"], json!({"type": "root"}));
}

/// As when the server has just started: it looks at its providers after the app is connected.
#[test]
fn a_new_thread_gets_its_model_when_the_providers_are_known() {
    let mut runtime = scene("tools");
    let full = talia_native::settings_scenes::config(46);
    let mut early = full.clone();
    early["providers"] = json!([]);
    early["settings"]["defaultModelSelection"] = Value::Null;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&early);
        // No other thread's model is taken over.
        let shell = std::sync::Arc::make_mut(&mut main.view.shell);
        for row in &mut shell.threads {
            std::sync::Arc::make_mut(row).selection.model.clear();
        }
    });
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    settle(&mut runtime);
    let model = |runtime: &Runtime<App>| {
        let selection = main_of(runtime).selection().map(Cow::into_owned);
        selection.map(|one| one.model).unwrap_or_default()
    };
    assert_eq!(model(&runtime), "");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.configured(&json!({
            "type": "providerStatuses",
            "payload": {"providers": full["providers"]},
        }));
    });
    settle(&mut runtime);
    assert!(!model(&runtime).is_empty());
}

/// Beside its list a page is wide enough for the search, which begins on the page.
#[test]
fn a_search_beside_an_open_page_keeps_the_keyboard_and_leads_back() {
    let mut runtime = crate::scene_in("settings-general", (1720.0, 900.0), || scenes::NOW);
    runtime.click("settings-search");
    for letter in ["d", "i", "f", "f"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
        settle(&mut runtime);
    }
    assert_eq!(searched(&runtime), "diff");
    assert!(in_the_search(&mut runtime));
    assert!(runtime.find("setting-diff-layout").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(page_of(&runtime), Some(Page::General));
}

/// What is written on a page is not lost to the search beside it: the person is asked once, and
/// what they typed meanwhile is searched for.
#[test]
fn a_search_beside_a_form_asks_before_the_form_goes() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let clock = || scenes::NOW + PASSED.load(Ordering::SeqCst);
    let mut runtime = crate::scene_in("source-control", (1720.0, 900.0), clock);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.toggle_tracker_form(Target::Add("linear".to_owned()));
    });
    settle(&mut runtime);
    runtime.click("settings-search");
    for letter in ["d", "i", "f", "f"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
        settle(&mut runtime);
    }
    assert_eq!(searched(&runtime), "diff");
    assert!(main_of(&runtime).tracker_form().is_some());
    assert_eq!(page_of(&runtime), Some(Page::SourceControl));
    assert_eq!(main_of(&runtime).notices_said().len(), 1);
    // A question that has only now come up takes no answer yet.
    for _ in 0..2 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        PASSED.fetch_add(5_000, Ordering::SeqCst);
    }
    settle(&mut runtime);
    let button = { runtime.elements().into_iter() }
        .find(|one| one.role == "button" && one.accessible_name.as_deref() == Some("Leave"));
    runtime.click(&button.expect("the answer").path);
    settle(&mut runtime);
    assert_eq!(page_of(&runtime), Some(Page::Home));
    assert!(runtime.find("setting-diff-layout").is_some());
}

/// The key of Back does nothing to the page under a dialog.
#[test]
fn back_leaves_the_page_under_a_dialog() {
    let mut runtime = scene("settings-providers");
    runtime.click("add-provider");
    settle(&mut runtime);
    runtime.key(command('['));
    settle(&mut runtime);
    assert!(main_of(&runtime).adding_provider().is_some());
    assert_eq!(page_of(&runtime), Some(Page::Providers));
}

fn has_keyboard(runtime: &Runtime<App>) -> String {
    let shown = runtime.elements();
    let held = shown.iter().find(|one| one.focused && !one.exiting);
    held.map_or_else(String::new, |one| one.path.clone())
}

#[test]
fn the_message_field_has_the_keyboard_after_the_settings() {
    for size in [(1200.0, 800.0), (1720.0, 900.0)] {
        for way in ["escape", "the cross", "escape from a page"] {
            let mut runtime = crate::scene_in("tools", size, || scenes::NOW);
            runtime.click("open-settings");
            settle(&mut runtime);
            assert!(has_keyboard(&runtime).ends_with("/settings"));
            if way == "escape from a page" {
                runtime.click("nav-threads");
                settle(&mut runtime);
            }
            if way == "the cross" {
                runtime.click("close-settings");
                settle(&mut runtime);
            }
            // From a page of a narrow window the first leads to the list.
            for _ in 0..2 {
                if page_of(&runtime).is_some() {
                    runtime.key(KeyEvent::from(Key::Escape));
                    settle(&mut runtime);
                }
            }
            assert!(page_of(&runtime).is_none(), "{way}");
            let held = has_keyboard(&runtime);
            assert!(held.contains("/composer/"), "{way} at {size:?}: {held}");
        }
    }
}

/// The list of the projects is wider than the list of the threads, and the settings lie beside that.
#[test]
fn the_list_of_projects_lies_over_the_settings() {
    let mut runtime = scene("several");
    runtime.click("open-settings");
    settle(&mut runtime);
    runtime.click("project-list");
    settle(&mut runtime);
    let shown = runtime.elements();
    let at = |key: &str| {
        let one = shown.iter().find(|one| one.path.ends_with(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [left, ..] = at("/settings");
    let [x, y, wide, high] = at("/scope:p1");
    let end = x + wide - 2.0;
    assert!(end > left, "{end} is beside the settings at {left}");
    runtime.pointer_down(end, y + high / 2.0);
    runtime.pointer_up(end, y + high / 2.0);
    settle(&mut runtime);
    assert!(page_of(&runtime).is_some());
    assert!(
        !main_of(&runtime).scoped_projects().is_empty(),
        "the press reached it"
    );
}
