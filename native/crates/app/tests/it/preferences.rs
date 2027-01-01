//! The general, chat, thread and diff settings, for whom they hold, and finding one.

use rune::{Env, Key, KeyEvent, Mods, QuitReason, Runtime, TextEdit};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::issues::IssueViews;
use talia_native::app::places::Step;
use talia_native::app::settings::Page;
use talia_native::app::upkeep::Field;
use talia_native::{SIZE, host_with, settings_scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::preferences::{Return, setting};
use talia_native_client::upkeep::background::Interval;
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::{Home, PROJECT, Server};

use crate::machines::{open, serve_two};
use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

#[test]
fn a_setting_is_found_and_its_row_marked() {
    let mut runtime = scene("settings-search");
    // Its own row is there, and changes it at once.
    assert!(!main_of(&runtime).changes.split);
    click(&mut runtime, "set-diff-layout-trigger");
    runtime.click("set-diff-layout-option-1");
    settle(&mut runtime);
    assert!(main_of(&runtime).changes.split);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Home));
    // A shortcut leads to its line.
    click(&mut runtime, "found-keybinding-diff.toggle");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Keybindings));
    assert_eq!(
        main_of(&runtime).marked_setting(),
        Some("keybinding-diff.toggle")
    );
    // The way back shows what was found again.
    runtime.click("settings-back");
    settle(&mut runtime);
    assert!(runtime.find("setting-diff-layout").is_some());
    click(&mut runtime, "found-page-diffs");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Diffs));
}

/// The rows this app draws of those the web app's list names, each under a scene that draws it: it
/// is found by its title, as itself or as a line that goes to it.
#[test]
fn every_row_drawn_here_is_found_and_gone_to() {
    let scenes: &[(&str, &[&str])] = &[
        (
            "settings-general",
            &[
                "navigation-entries",
                "sidebar-row-layout",
                "open-source-licenses",
                "welcome-page",
                "git-fetch-interval",
                "project-actions",
                "project-repositories",
                "automatic-pull",
            ],
        ),
        (
            "access-network",
            &[
                "network-access",
                "tailscale-https",
                "mcp-url",
                "connections-environment",
                "environment-icon",
                "preview-tunnel",
            ],
        ),
        (
            "connect-switch-on",
            &["talia-connect", "connect-device-approval"],
        ),
        (
            "spread-settings",
            &[
                "linked-environments",
                "load-balancing",
                "pull-request-routing",
            ],
        ),
        // Signed out and signed in.
        ("connect-settings", &["talia-connect-account"]),
        ("connect-account", &["talia-connect-account"]),
        ("phone-reached", &["phone-and-browser"]),
        ("settings-diagnostics", &["telemetry-export"]),
        ("source-control", &["source-control-host-github"]),
        (
            "settings-secrets",
            &["secret-providers", "secret-providers-add"],
        ),
        ("settings-providers", &["usage-providers"]),
        (
            "settings-devices",
            &[
                "device-sources",
                "device-hub",
                "agent-device-access",
                "device-platform-support",
            ],
        ),
        (
            "voice-device",
            &[
                "voice-transcription-destination",
                // Of a server's own engine, which nothing goes to here.
                "speech-models",
                "transcription-test",
                "dictation-shortcut-mode",
                "speech-language",
                "speech-dictionary",
                "speech-silence-filtering",
                "remove-filler-words",
                "speech-post-processing",
                "voice-microphone",
                "microphone-test",
            ],
        ),
        (
            "voice-cleanup",
            &["speech-post-processing-model", "speech-correction-word"],
        ),
        (
            "speech-models",
            &[
                "speech-models",
                "speech-hardware",
                "speech-streaming",
                "transcription-test",
            ],
        ),
        // Its "Advanced" is folded there.
        ("voice-settings", &["remove-filler-words"]),
        ("read-aloud-settings", &["read-aloud"]),
    ];
    // All that is wrong at once: each case stands for itself.
    let mut wrong = Vec::new();
    for (name, ids) in scenes {
        for id in *ids {
            if let Err(why) = found_and_gone_to(name, id) {
                wrong.push(format!("{name}: {id} {why}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn found_and_gone_to(name: &str, id: &str) -> Result<(), String> {
    let mut runtime = scene(name);
    // The page of the other machines is that of a server that links them.
    if name == "spread-settings" {
        runtime.update(|app, _| {
            if let Some(main) = app.main_mut() {
                let mut config = main.server_config().value().clone();
                config["environment"]["capabilities"]["peerLinks"] = json!(true);
                main.set_config(&config);
            }
        });
        settle(&mut runtime);
    }
    if name == "access-network" {
        runtime.update(|app, _| {
            let mut config = settings_scenes::config(46);
            config["environment"]["capabilities"]["previewTunnelSetting"] = json!(true);
            config["directEndpoints"] = json!([
                {"kind": "lan", "httpBaseUrl": "http://192.0.2.10:4773/"},
                {"kind": "tailnet", "httpBaseUrl": "https://box.example.ts.net/"},
            ]);
            if let Some(main) = app.main_mut() {
                main.set_config(&config);
            }
        });
        settle(&mut runtime);
    }
    // What a page asks for only when it is opened is not answered here a second time.
    let stood = runtime.find(&format!("setting-{id}")).is_some();
    let item = talia_native_client::preferences::item(id).ok_or("is not known")?;
    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Home));
    settle(&mut runtime);
    type_over(&mut runtime, "settings-search", &item.title);
    let found = format!("found-{id}");
    if runtime.find(&format!("setting-{id}")).is_some() {
        return Ok(());
    }
    if runtime.find(&found).is_none() {
        return Err("is not found".to_owned());
    }
    click(&mut runtime, &found);
    let page = talia_native::app::preferences::page_with(item);
    if main_of(&runtime).settings_page() != page {
        return Err("opens another page".to_owned());
    }
    let marked = main_of(&runtime).marked_setting().ok_or("marks nothing")?;
    let row = format!("setting-{marked}");
    match runtime.find(&row) {
        Some(_) => Ok(()),
        None if stood && marked == id => Ok(()),
        None => Err(format!("has no {row}")),
    }
}

/// What the tester typed and was told "No settings found".
#[test]
fn the_search_answers_for_sharing_and_about() {
    for (typed, id) in [
        ("Network access", "network-access"),
        ("Preview tunnel", "preview-tunnel"),
        ("approval for new devices", "connect-device-approval"),
        ("Talia Connect", "connect-device-approval"),
        ("Talia Connect", "talia-connect"),
        ("Talia Connect", "talia-connect-account"),
        ("sign in", "talia-connect-account"),
        ("Sign out", "talia-connect-account"),
        ("account", "talia-connect-account"),
        ("phone", "phone-and-browser"),
        ("iphone", "phone-and-browser"),
        ("qr code", "phone-and-browser"),
        ("home screen", "phone-and-browser"),
        ("pairing", "connections-environment"),
        ("Licenses", "open-source-licenses"),
        ("talia command", "talia-command"),
        ("command line", "talia-command"),
    ] {
        let found = talia_native_client::preferences::search(typed);
        assert!(found.iter().any(|item| item.id == id), "{typed}");
    }
}

#[test]
fn the_search_is_typed_walked_and_emptied_with_the_keyboard() {
    let mut runtime = scene("settings-home");
    runtime.click("settings-search");
    for letter in "diff".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    // The first line is the name of the page the best is on.
    runtime.key(KeyEvent::from(Key::Down));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Diffs));

    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).preferences.search.text, "diff");
    runtime.click("settings-search");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(main_of(&runtime).preferences.search.text.is_empty());
    assert!(main_of(&runtime).settings_page().is_some());
}

#[test]
fn a_setting_of_this_device_changes_and_goes_back() {
    let mut runtime = scene("settings-chat");
    assert!(runtime.find("reset-skills-in-slash-menu").is_none());
    click(&mut runtime, "set-skills-in-slash-menu");
    settle(&mut runtime);
    assert!(!main_of(&runtime).device().on("showSkillsInSlashMenu"));
    click(&mut runtime, "reset-skills-in-slash-menu");
    settle(&mut runtime);
    assert!(main_of(&runtime).device().on("showSkillsInSlashMenu"));
}

#[test]
fn without_its_working_section_the_sidebar_lists_what_runs() {
    let mut runtime = scene("settings-general");
    assert!(runtime.find("Working").is_some());
    let before = main_of(&runtime).listed_order().len();
    click(&mut runtime, "set-working-shelf");
    assert!(runtime.find("Working").is_none());
    // The folded ones are in the list now.
    assert!(main_of(&runtime).listed_order().len() > before);
}

#[test]
fn the_diff_settings_are_what_the_panel_starts_with() {
    let mut runtime = scene("settings-diffs");
    assert!(!main_of(&runtime).changes.split);
    click(&mut runtime, "set-diff-layout-trigger");
    settle(&mut runtime);
    runtime.click("set-diff-layout-option-1");
    settle(&mut runtime);
    assert!(main_of(&runtime).changes.split);
    assert!(!main_of(&runtime).changes.spaces);
    click(&mut runtime, "set-hide-whitespace-changes");
    settle(&mut runtime);
    assert!(main_of(&runtime).changes.spaces);
}

/// The last change asked of the server: its number and its patch.
fn asked(runtime: &Runtime<App>) -> (u64, Value) {
    let last = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Call { number, call } => Some((*number, call)),
        _ => None,
    });
    let (number, call) = last.expect("a change was asked for");
    assert_eq!(call.method, "server.updateSettings");
    (number, call.payload["patch"].clone())
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

/// All that is written in the element with `key`.
fn said(runtime: &Runtime<App>, key: &str) -> String {
    let elements = runtime.elements();
    let row = elements.iter().find(|one| one.key.as_deref() == Some(key));
    let path = &row.unwrap_or_else(|| panic!("no {key}")).path;
    let within = elements
        .iter()
        .filter(|one| one.path.starts_with(path.as_str()));
    let words: Vec<&str> = within.filter_map(|one| one.text.as_deref()).collect();
    words.join(" ")
}

fn field(runtime: &Runtime<App>, id: &str) -> String {
    let field = main_of(runtime).setting_field(id).expect("a field");
    field.text.clone()
}

/// Brings the row with `key` into sight, as far down the page as it is.
fn show(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_center(key.to_owned()));
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    show(runtime, key);
    runtime.click(key);
    settle(runtime);
}

fn type_over(runtime: &mut Runtime<App>, key: &str, words: &str) {
    click(runtime, key);
    let all = Mods {
        cmd: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Text("a".to_owned()),
        mods: all,
    });
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn a_project_has_its_own_setting_and_takes_over_again() {
    let mut runtime = scene("settings-threads-project");
    assert!(said(&runtime, "setting-default-permissions").contains("Set for this project"));
    assert!(said(&runtime, "setting-new-threads").contains("Same as all projects"));
    // What a project cannot have of its own is not offered.
    assert!(runtime.find("shared-fallbackModelSelection").is_some());
    assert!(runtime.find("fallback-model-trigger").is_none());

    runtime.click("reset-access");
    settle(&mut runtime);
    assert_eq!(
        asked(&runtime).1,
        json!({"projectSettingsOverrides": {"p1": null}})
    );

    click(&mut runtime, "set-response-streaming-trigger");
    runtime.click("set-response-streaming-option-0");
    settle(&mut runtime);
    // The permissions, taken back and not answered yet, do not come back with it.
    assert_eq!(
        asked(&runtime).1,
        json!({"projectSettingsOverrides": {"p1": {"responseStreamingMode": "turn"}}})
    );
}

#[test]
fn a_second_change_of_a_project_does_not_undo_the_first_on_its_way() {
    let mut runtime = scene("settings-threads-project");
    click(&mut runtime, "set-response-streaming-trigger");
    runtime.click("set-response-streaming-option-0");
    settle(&mut runtime);
    let (first, _) = asked(&runtime);
    click(&mut runtime, "set-auto-settle-merged-threads");
    let (second, patch) = asked(&runtime);
    assert_eq!(
        patch,
        json!({"projectSettingsOverrides": {"p1": {"defaultRuntimeMode": "auto",
            "responseStreamingMode": "turn", "sidebarAutoSettleOnMerge": false}}})
    );
    // Shown as sent: the next press is its opposite.
    click(&mut runtime, "set-auto-settle-merged-threads");
    let (third, patch) = asked(&runtime);
    assert_eq!(
        patch["projectSettingsOverrides"]["p1"]["sidebarAutoSettleOnMerge"],
        true
    );
    let refused = |text: &str| Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: text.to_owned(),
    };
    for number in [first, second] {
        answer(&mut runtime, number, Err(refused("Not saved.")));
    }
    // The last one is still on its way and still shown.
    assert!(said(&runtime, "setting-response-streaming").contains("Set for this project"));
    answer(&mut runtime, third, Err(refused("Not saved either.")));
    assert!(said(&runtime, "setting-response-streaming").contains("Same as all projects"));
    assert_eq!(said(&runtime, "settings-problem"), "Not saved either.");
}

#[test]
fn what_was_typed_is_sent_when_the_page_goes_without_a_click() {
    let mut runtime = scene("settings-threads");
    type_over(&mut runtime, "set-days-before-auto-settle", "30");
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    assert_eq!(asked(&runtime).1, json!({"sidebarAutoSettleAfterDays": 30}));
}

#[test]
fn all_projects_are_chosen_again_with_the_picker() {
    let mut runtime = scene("settings-threads-project");
    runtime.click("settings-scope-trigger");
    settle(&mut runtime);
    runtime.click("settings-scope-option-");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_scope(), None);
    assert!(said(&runtime, "setting-default-permissions").contains("1 project override"));
    // Which one, what it has, and back to one for all.
    click(&mut runtime, "overriders-defaultRuntimeMode");
    assert!(said(&runtime, "setting-default-permissions").contains("Overridden by"));
    click(&mut runtime, "reset-overriders-defaultRuntimeMode");
    assert_eq!(
        asked(&runtime).1,
        json!({"projectSettingsOverrides": {"p1": null}})
    );
    assert!(runtime.find("fallback-model-trigger").is_some());
}

#[test]
fn a_typed_setting_is_sent_dropped_or_taken_back_when_refused() {
    let mut runtime = scene("settings-threads");
    let before = actions(&runtime).len();
    type_over(&mut runtime, "set-days-before-auto-settle", "30");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    // Escape drops what was typed and leaves the page open.
    assert_eq!(field(&runtime, "days-before-auto-settle"), "7");
    assert!(main_of(&runtime).settings_page().is_some());
    type_over(&mut runtime, "set-days-before-auto-settle", "400");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    // No such number of days.
    assert_eq!(field(&runtime, "days-before-auto-settle"), "7");
    assert_eq!(actions(&runtime).len(), before);

    type_over(&mut runtime, "set-days-before-auto-settle", "30");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let (number, patch) = asked(&runtime);
    assert_eq!(patch, json!({"sidebarAutoSettleAfterDays": 30}));
    let refusal = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "This device may not change settings.".to_owned(),
    };
    answer(&mut runtime, number, Err(refusal));
    assert_eq!(field(&runtime, "days-before-auto-settle"), "7");
    assert_eq!(
        said(&runtime, "settings-problem"),
        "This device may not change settings."
    );
}

#[test]
fn escape_in_a_text_setting_saves_it_and_goes_back_to_the_list() {
    let mut runtime = scene("settings-threads");
    type_over(&mut runtime, "set-thread-title-instructions", "Short");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Home));
    assert_eq!(
        asked(&runtime).1,
        json!({"threadTitleInstructions": "Short"})
    );
}

#[test]
fn auto_settle_off_takes_its_days_away() {
    let mut runtime = scene("settings-threads");
    click(&mut runtime, "set-auto-settle-inactive-threads");
    let (number, patch) = asked(&runtime);
    assert_eq!(patch, json!({"sidebarAutoSettleAfterDays": null}));
    let settings = json!({"sidebarAutoSettleAfterDays": null});
    answer(&mut runtime, number, Ok(settings));
    assert!(runtime.find("setting-days-before-auto-settle").is_none());
    assert!(
        runtime
            .find("setting-keep-threads-with-pull-requests")
            .is_none()
    );
}

#[test]
fn a_real_server_gets_a_follow_up_as_the_setting_says() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("home");
    let host = host_with(Store::in_home(&folder), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("open-settings");
    until(&mut runtime, "the settings", |runtime| {
        runtime.find("nav-chat").is_some()
    });
    runtime.click("nav-chat");
    until(&mut runtime, "the chat settings", |runtime| {
        runtime.find("set-follow-up-behavior-trigger").is_some()
    });
    runtime.click("set-follow-up-behavior-trigger");
    until(&mut runtime, "the list", |runtime| {
        runtime.find("set-follow-up-behavior-option-0").is_some()
    });
    runtime.click("set-follow-up-behavior-option-0");
    runtime.click("close-settings");

    runtime.click("message");
    enter(&mut runtime, "wait for me");
    until(&mut runtime, "a running turn", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.is_running() && main.works_since().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "after that");
    until(&mut runtime, "the queued message", |runtime| {
        let thread = runtime.state.main().and_then(|main| main.thread());
        thread.is_some_and(|thread| thread.queued.iter().any(|one| one.text == "after that"))
    });
    // And it holds at the next start.
    assert_eq!(
        Store::in_home(&folder).device().value("followUpBehavior"),
        "queue"
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

fn settings_of(runtime: &Runtime<App>) -> Value {
    let main = runtime.state.main();
    main.map_or(Value::Null, |main| main.server_config().settings().clone())
}

#[test]
fn a_real_server_keeps_a_projects_setting_and_a_typed_one() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the project and the settings", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            !main.view.shell.projects.is_empty() && main.server_config().loaded()
        })
    });
    runtime.click("open-settings");
    until(&mut runtime, "the settings", |runtime| {
        runtime.find("nav-threads").is_some()
    });
    runtime.click("nav-threads");
    until(&mut runtime, "the threads settings", |runtime| {
        runtime.find("set-days-before-auto-settle").is_some()
    });

    type_over(&mut runtime, "set-days-before-auto-settle", "30");
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the days", |runtime| {
        settings_of(runtime)["sidebarAutoSettleAfterDays"] == 30
    });

    click(&mut runtime, "settings-scope-trigger");
    runtime.click(&format!("settings-scope-option-{PROJECT}"));
    settle(&mut runtime);
    type_over(&mut runtime, "set-days-before-auto-settle", "3");
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the project's days", |runtime| {
        let own = &settings_of(runtime)["projectSettingsOverrides"][PROJECT];
        own["sidebarAutoSettleAfterDays"] == 3
    });
    assert_eq!(settings_of(&runtime)["sidebarAutoSettleAfterDays"], 30);

    click(&mut runtime, "reset-days-before-auto-settle");
    until(&mut runtime, "the project taking over again", |runtime| {
        settings_of(runtime)["projectSettingsOverrides"][PROJECT].is_null()
    });
    assert_eq!(field(&runtime, "days-before-auto-settle"), "30");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A server with a project, and a way in for the app.
async fn served(home: &Home) -> (Server, String) {
    let server = Server::start(home, 0).await;
    let session = server.pair().await;
    server.create_project(home, &session).await;
    let link = server.new_pairing_url(&session).await;
    (server, link)
}

fn open_days(runtime: &mut Runtime<App>) {
    until(runtime, "the project and the settings", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            !main.view.shell.projects.is_empty() && main.server_config().loaded()
        })
    });
    runtime.click("open-settings");
    until(runtime, "the settings", |runtime| {
        runtime.find("nav-threads").is_some()
    });
    runtime.click("nav-threads");
    until(runtime, "the threads settings", |runtime| {
        runtime.find("set-days-before-auto-settle").is_some()
    });
}

/// Types the days of a server's threads and leaves the field as it is.
fn type_days(runtime: &mut Runtime<App>, days: &str) {
    type_over(runtime, "set-days-before-auto-settle", days);
    assert_ne!(settings_of(runtime)["sidebarAutoSettleAfterDays"], 30);
}

#[test]
fn what_is_typed_before_a_quit_is_at_the_server_at_the_next_start() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(served(&home));
    let folder = home.path().join("home");
    let host = host_with(Store::in_home(&folder), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    open_days(&mut runtime);
    type_days(&mut runtime, "30");
    runtime.request_quit(QuitReason::User);
    drop(runtime);

    let host = host_with(Store::in_home(&folder), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    until(&mut runtime, "the days", |runtime| {
        settings_of(runtime)["sidebarAutoSettleAfterDays"] == 30
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn what_is_typed_for_one_server_is_sent_to_it_when_another_is_shown() {
    type_with_two_servers(true);
}

#[test]
fn what_is_typed_for_all_servers_is_sent_to_both() {
    type_with_two_servers(false);
}

/// Types days on the page of the second of two servers, picked there or for all, and shows the
/// first.
fn type_with_two_servers(picked: bool) {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second) = (Home::new(), Home::new());
    let (one, one_link) = tokio.block_on(served(&first));
    let (two, two_link) = tokio.block_on(served(&second));
    let store = Store::in_home(&first.path().join("home"));
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &one_link);
    until(&mut runtime, "the first server", |runtime| {
        runtime.state.main().is_some()
    });
    let earlier = runtime.state.machines.current.clone().expect("shown");
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &two_link);
    until(&mut runtime, "the second server", |runtime| {
        let current = runtime.state.machines.current.as_ref();
        runtime.state.main().is_some() && current.is_some_and(|id| *id != earlier)
    });
    let later = runtime.state.machines.current.clone().expect("shown");

    open_days(&mut runtime);
    if picked {
        runtime.update(|app, _| app.open_settings_of(&later, Page::Threads));
        settle(&mut runtime);
    }
    until(&mut runtime, "the first server's settings", |runtime| {
        let parked = runtime.state.machines.parked(&earlier);
        parked.is_some_and(|main| {
            matches!(main.view.connection, Connection::Connected { .. })
                && main.server_config().loaded()
        })
    });
    type_days(&mut runtime, "30");
    runtime.update(|app, tx| app.switch_machine(&earlier, tx));
    until(&mut runtime, "the days, where they were typed", |runtime| {
        let parked = runtime.state.machines.parked(&later);
        parked
            .is_some_and(|main| main.server_config().settings()["sidebarAutoSettleAfterDays"] == 30)
    });
    until(&mut runtime, "the other one's settings", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
    });
    if picked {
        assert_ne!(settings_of(&runtime)["sidebarAutoSettleAfterDays"], 30);
    } else {
        until(&mut runtime, "the days at the other too", |runtime| {
            settings_of(runtime)["sidebarAutoSettleAfterDays"] == 30
        });
    }
    drop(runtime);
    tokio.block_on(one.kill());
    tokio.block_on(two.kill());
}

#[test]
fn the_switches_of_the_server_are_on_their_pages() {
    let mut runtime = scene("settings-chat");
    for (page, id, patch) in [
        (
            Page::Labs,
            "workflows-beta",
            json!({"workflowsEnabled": true}),
        ),
        (
            Page::Labs,
            "background-compaction-beta",
            json!({"backgroundCompactionEnabled": true}),
        ),
        (
            Page::Browser,
            "agent-browser-access",
            json!({"enableAgentBrowserAccess": false}),
        ),
    ] {
        runtime.update(|app, _| app.main_mut().expect("main").open_settings(page));
        settle(&mut runtime);
        // Labs warns once.
        if runtime.find("labs-accept").is_some() {
            click(&mut runtime, "labs-accept");
        }
        click(&mut runtime, &format!("set-{id}"));
        assert_eq!(asked(&runtime).1, patch, "{id}");
    }
}

/// The web app has one store of client settings and one of each list's saved views, for every
/// environment.
#[test]
fn what_is_chosen_on_this_device_holds_on_every_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (one, links) = serve_two(&tokio, &first);
    let (two, others) = serve_two(&tokio, &second);
    let store = Store::in_home(&own.path().join("home"));

    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime).is_some()
    });
    let a = shown(&runtime);
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &others[0]);
    until(&mut runtime, "the second server", |runtime| {
        runtime.state.main().is_some() && shown(runtime) != a && open(runtime).is_some()
    });
    let b = shown(&runtime);
    let switch = |runtime: &mut Runtime<App>, to: &str| {
        runtime.update(|app, tx| app.switch_machine(to, tx));
        settle(runtime);
        assert_eq!(shown(runtime), to);
    };
    let choose = |runtime: &mut Runtime<App>, key: &str, value: &str| {
        let one = setting(key).expect("a setting");
        let value = serde_json::json!(value);
        runtime.update(|app, _| app.set_setting(one, value));
        settle(runtime);
    };

    // Chosen on the first: in force on the second at once, also before it is shown again.
    switch(&mut runtime, &a);
    choose(&mut runtime, "sendShortcut", "mod-enter");
    let parked = runtime.state.machines.parked(&b).expect("kept open");
    assert_eq!(parked.device().value("sendShortcut"), "mod-enter");
    keep_view(&mut runtime, "Mine");
    switch(&mut runtime, &b);
    assert_eq!(main_of(&runtime).return_does(false, false), Return::Line);
    assert_eq!(view_names(&runtime), ["Mine"]);

    // Kept after the second keeps something else.
    choose(&mut runtime, "followUpBehavior", "queue");
    keep_view(&mut runtime, "Theirs");
    assert_eq!(store.device().value("sendShortcut"), "mod-enter");
    switch(&mut runtime, &a);
    assert_eq!(
        main_of(&runtime).device().value("followUpBehavior"),
        "queue"
    );
    assert_eq!(view_names(&runtime), ["Mine", "Theirs"]);

    // Put aside while the window hid the list, and shown again by itself in a wide one.
    runtime.set_viewport(talia_native::LEAST_SIZE, 1.0);
    settle(&mut runtime);
    switch(&mut runtime, &b);
    assert!(main_of(&runtime).sidebar_hidden);
    runtime.set_viewport(SIZE, 1.0);
    settle(&mut runtime);
    crate::machines::forget(&mut runtime, &b);
    assert_eq!(shown(&runtime), a);
    assert!(!main_of(&runtime).sidebar_hidden);

    // And there after a restart.
    drop(runtime);
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    until(&mut runtime, "a server again", |runtime| {
        runtime.state.main().is_some()
    });
    let device = main_of(&runtime).device();
    assert_eq!(device.value("sendShortcut"), "mod-enter");
    assert_eq!(device.value("followUpBehavior"), "queue");
    assert_eq!(view_names(&runtime), ["Mine", "Theirs"]);
    drop(runtime);
    tokio.block_on(one.kill());
    tokio.block_on(two.kill());
}

fn shown(runtime: &Runtime<App>) -> String {
    let current = runtime.state.machines.current.clone();
    current.unwrap_or_default()
}

fn keep_view(runtime: &mut Runtime<App>, name: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.name_view::<IssueViews>(false);
        main.issues.views.name = TextEdit::new(name);
        main.save_view::<IssueViews>(1);
    });
    settle(runtime);
}

fn view_names(runtime: &Runtime<App>) -> Vec<String> {
    let views = main_of(runtime).issues.views.list().iter();
    views.map(|view| view.name.clone()).collect()
}

#[test]
fn the_providers_advanced_rows_change_what_the_session_may() {
    let mut runtime = scene("settings-providers");
    let health = |patch: &Value| {
        patch["backgroundActivity"]["overrides"]["providerHealthRefreshInterval"].clone()
    };
    let interval = |runtime: &Runtime<App>| {
        let health = Field::Interval(Interval::ProviderHealth);
        main_of(runtime).upkeep_field(health).text.to_string()
    };
    let calls = |runtime: &Runtime<App>| {
        let calls = { actions(runtime).iter() }.filter(|one| matches!(one, Action::Call { .. }));
        calls.count()
    };
    // Nothing is offered before the server has said what this session may do.
    let before = calls(&runtime);
    click(&mut runtime, "provider-auto-update");
    click(&mut runtime, "Increase-1");
    assert_eq!(calls(&runtime), before);
    for key in ["Decrease-1", "interval-1", "Increase-1"] {
        crate::dimmed_once(&runtime, key);
    }
    runtime.update(|app, _| talia_native::usage_scenes::session(app.main_mut().expect("main")));
    settle(&mut runtime);

    click(&mut runtime, "provider-auto-update");
    assert_eq!(asked(&runtime).1, json!({"autoUpdateProviders": true}));
    assert_eq!(interval(&runtime), "300");
    assert!(
        runtime
            .find("reset-provider-health-check-interval")
            .is_none()
    );
    click(&mut runtime, "Increase-1");
    assert_eq!(health(&asked(&runtime).1), 330_000);
    type_over(&mut runtime, "interval-1", "90");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(health(&asked(&runtime).1), 90_000);

    click(&mut runtime, "reset-provider-health-check-interval");
    let patch = asked(&runtime).1;
    assert_eq!(patch["backgroundActivity"]["baseProfile"], "balanced");
    assert!(health(&patch).is_null());
    assert_eq!(interval(&runtime), "300");

    // Typed and left without a click: sent.
    type_over(&mut runtime, "interval-1", "60");
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    assert_eq!(health(&asked(&runtime).1), 60_000);
}

/// The snooze choices of the last change.
fn times(runtime: &Runtime<App>) -> Value {
    asked(runtime).1["snoozePresets"].clone()
}

#[test]
fn the_snooze_choices_are_edited_a_row_at_a_time() {
    let mut runtime = scene("settings-threads");
    let after = |minutes: i64| json!({"kind": "after", "minutes": minutes});
    let at = |day: &str, time: &str| json!({"kind": "at", "day": day, "time": time});
    // What the menu says now stands in one line, as in the web app.
    let menu = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("snooze-menu"))
        .and_then(|one| one.text)
        .expect("the line about the menu");
    assert!(
        menu.starts_with("Menu now: ") && menu.contains("\u{a0}· "),
        "{menu}"
    );
    // The list as the server has it says nothing, so there is nothing to take back.
    assert!(runtime.find("reset-snooze-options").is_none());

    click(&mut runtime, "snooze-add");
    assert_eq!(times(&runtime).as_array().map(Vec::len), Some(6));
    assert!(runtime.find("reset-snooze-options").is_some());
    // The row that was added is a length of half an hour; its count is stepped and typed.
    click(&mut runtime, "snooze-more-6");
    assert_eq!(times(&runtime)[5], after(31));
    type_over(&mut runtime, "snooze-amount-6", "45");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(times(&runtime)[5], after(45));
    // Another day keeps the row's place, and a time that is none goes back.
    click(&mut runtime, "snooze-when-6-trigger");
    runtime.click("snooze-when-6-option-2");
    settle(&mut runtime);
    assert_eq!(times(&runtime)[5], at("tomorrow", "09:00"));
    type_over(&mut runtime, "snooze-time-6", "7:30");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(times(&runtime)[5], at("tomorrow", "07:30"));
    type_over(&mut runtime, "snooze-time-6", "77");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(
        main_of(&runtime)
            .snooze_rows(talia_native::scenes::NOW)
            .len(),
        6
    );
    assert_eq!(times(&runtime)[5], at("tomorrow", "07:30"));

    click(&mut runtime, "snooze-remove-6");
    assert_eq!(times(&runtime).as_array().map(Vec::len), Some(5));
    // Refused: the rows are what the server has.
    let (number, _) = asked(&runtime);
    click(&mut runtime, "snooze-remove-1");
    let (second, _) = asked(&runtime);
    assert!(second > number);
    let refused = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: "No.".to_owned(),
    };
    answer(&mut runtime, second, Err(refused));
    assert_eq!(
        main_of(&runtime)
            .snooze_rows(talia_native::scenes::NOW)
            .len(),
        5
    );
    assert!(runtime.find("snooze-option-1").is_none(), "a new row");
}

#[test]
fn with_host_folders_a_clone_goes_under_the_host_and_owner() {
    let mut runtime = scene("settings-threads");
    let now = talia_native::scenes::NOW;
    let destination = |runtime: &mut Runtime<App>, host_folders: bool| {
        let main = runtime.state.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["ghqCloneLayout"] = host_folders.into();
        main.set_config(&config);
        main.open_add_project();
        main.choose_source(Step::Address);
        let adding = main.places.adding.as_mut().expect("the dialog");
        adding
            .input
            .replace_text("git@github.com:owner/repo.git".to_owned());
        main.submit_project(now);
        let adding = main.places.adding.as_ref().expect("the dialog");
        adding.input.text.to_string()
    };
    assert_eq!(destination(&mut runtime, false), "~/repo");
    assert_eq!(destination(&mut runtime, true), "~/github.com/owner/repo");
}
