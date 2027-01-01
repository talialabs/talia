//! Settings, Secrets: the secret providers of the environment. The page and its dialogs on made-up
//! data, and a provider saved through the real server and used by it.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server as Wire};
use talia_native::scenes;
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Call, Event, Refusal, Store};
use talia_native_testing::{Home, Server, ask};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn write(runtime: &mut Runtime<App>, key: &str, words: &str) {
    click(runtime, key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Every word on the screen, and every label.
fn said(runtime: &Runtime<App>) -> String {
    let words = (runtime.elements().into_iter()).flat_map(|element| {
        [element.text, element.accessible_name]
            .into_iter()
            .flatten()
    });
    words.collect::<Vec<_>>().join("\n")
}

fn there(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

/// The changes of the settings that were sent, in order.
fn sent(runtime: &Runtime<App>) -> Vec<(u64, Call)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "server.updateSettings" => {
                Some((*number, call.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The server answers the newest of them.
fn answer(runtime: &mut Runtime<App>, answer: Result<Value, &str>) {
    let number = sent(runtime).last().expect("a call").0;
    let answer = answer.map_err(|text| Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: text.to_owned(),
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn settings_now(runtime: &Runtime<App>) -> Value {
    main_of(runtime).server_config().settings().clone()
}

#[test]
fn a_provider_is_listed_with_its_account_hidden_until_it_is_pressed() {
    let mut runtime = scene("settings-secrets");
    for key in ["work", "personal", "cellar"] {
        assert!(there(&runtime, &format!("secret-provider-{key}")), "{key}");
    }
    let words = said(&runtime);
    assert!(
        words.contains("Unsupported provider (keeper_of_keys)"),
        "{words}"
    );
    assert!(!words.contains("example-team"), "{words}");
    // A provider of an unknown kind can only be taken out.
    assert!(!there(&runtime, "secret-edit-cellar"));
    assert!(there(&runtime, "secret-remove-cellar"));

    click(&mut runtime, "secret-account-work");
    assert!(said(&runtime).contains("example-team.1password.example"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    main.open_settings(Page::Secrets);
    main.may_change_secrets(Some(true));
    settle(&mut runtime);
    assert!(!said(&runtime).contains("example-team"), "hidden again");
}

#[test]
fn a_new_provider_is_refused_until_it_is_whole_and_then_sent_once() {
    let mut runtime = scene("settings-secrets");
    click(&mut runtime, "secret-add");
    click(&mut runtime, "secret-save");
    let words = said(&runtime);
    assert!(words.contains("Enter a name."), "{words}");
    assert!(words.contains("Enter the 1Password account."), "{words}");
    write(&mut runtime, "secret-name", "Work");
    write(&mut runtime, "secret-account", "harbour");
    assert!(said(&runtime).contains("A secret provider with this name exists."));
    click(&mut runtime, "secret-save");
    assert!(sent(&runtime).is_empty());

    write(&mut runtime, "secret-name", " archive");
    click(&mut runtime, "secret-save");
    click(&mut runtime, "secret-save");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    assert_eq!(
        call.payload,
        json!({"patch": {"secretProviders": {"work-archive": {
            "kind": "one_password", "label": "Work archive", "config": {"account": "harbour"},
        }}}})
    );

    answer(&mut runtime, Err("Not now."));
    assert!(said(&runtime).contains("Not now."));
    assert!(there(&runtime, "secret-name"), "the dialog stays");
    click(&mut runtime, "secret-save");
    assert_eq!(sent(&runtime).len(), 2);
    let mut settings = settings_now(&runtime);
    settings["secretProviders"]["work-archive"] =
        call.payload["patch"]["secretProviders"]["work-archive"].clone();
    answer(&mut runtime, Ok(settings));
    assert!(!there(&runtime, "secret-name"), "the dialog closed");
    assert!(there(&runtime, "secret-provider-work-archive"));
}

#[test]
fn a_renamed_provider_keeps_its_id() {
    let mut runtime = scene("settings-secrets");
    click(&mut runtime, "secret-edit-work");
    assert!(said(&runtime).contains("Edit Work"));
    write(&mut runtime, "secret-name", " and more");
    click(&mut runtime, "secret-save");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    let saved = &call.payload["patch"]["secretProviders"]["work"];
    assert_eq!(saved["label"], "Work and more");
    assert_eq!(saved["config"]["account"], "example-team.1password.example");
    // A refusal that comes after the dialog was closed is said by the page.
    click(&mut runtime, "secret-cancel");
    answer(&mut runtime, Err("The vault is shut."));
    assert!(said(&runtime).contains("The vault is shut."));
}

#[test]
fn removing_says_what_still_reads_from_it_and_asks_first() {
    let mut runtime = scene("settings-secrets");
    click(&mut runtime, "secret-remove-work");
    let words = said(&runtime);
    assert!(words.contains("Remove Work?"), "{words}");
    assert!(words.contains("Codex, charts · CHART_KEY"), "{words}");
    assert!(words.contains("Voice · OpenAI"), "{words}");
    click(&mut runtime, "secret-remove-no");
    assert!(!there(&runtime, "secret-remove-yes"));
    assert!(sent(&runtime).is_empty());

    click(&mut runtime, "secret-remove-personal");
    assert!(said(&runtime).contains("Nothing reads from Personal."));
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "secret-remove-yes");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    assert_eq!(
        call.payload,
        json!({"patch": {"secretProviders": {"personal": null}}})
    );
    assert!(!there(&runtime, "secret-remove-yes"));
}

#[test]
fn a_session_that_may_not_change_providers_is_offered_nothing() {
    let mut runtime = scene("settings-secrets");
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_change_secrets(Some(false));
    main.open_secret_provider(None);
    main.ask_remove_secret_provider("work");
    settle(&mut runtime);
    assert!(there(&runtime, "secret-provider-work"));
    for key in [
        "secret-add",
        "secret-edit-work",
        "secret-remove-work",
        "secret-name",
    ] {
        assert!(!there(&runtime, key), "{key}");
    }
    assert!(main_of(&runtime).secret_removal().is_none());
    // The search finds "Add secret provider" for this session too, and has a place to lead to.
    assert!(there(&runtime, "setting-secret-providers-add"));
}

#[test]
fn a_server_without_secret_providers_neither_lists_the_page_nor_finds_it() {
    let mut runtime = scene("settings-secrets");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Home);
    settle(&mut runtime);
    // The list of pages scrolls.
    runtime.update(|_, tx| tx.scroll_into_view("nav-secrets"));
    settle(&mut runtime);
    assert!(there(&runtime, "nav-secrets"));
    write(&mut runtime, "settings-search", "1password");
    assert!(there(&runtime, "found-secret-providers"));
    click(&mut runtime, "found-secret-providers");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Secrets));
    assert!(there(&runtime, "setting-secret-providers"));

    let mut config = main_of(&runtime).server_config().value().clone();
    config["featureFlags"] = json!({});
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Home);
    main.set_config(&config);
    main.clear_search();
    settle(&mut runtime);
    assert!(!there(&runtime, "nav-secrets"));
    write(&mut runtime, "settings-search", "1password");
    assert!(!there(&runtime, "found-secret-providers"));
    assert!(main_of(&runtime).found_settings().is_empty());
}

// ---- another machine's page ----

fn far(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.scripted_aside("env-far").expect("Far")
}

/// The changes of the settings that Far was asked for.
fn far_sent(runtime: &mut Runtime<App>) -> Vec<(u64, Call)> {
    let Wire::Scripted(actions) = &far(runtime).server else {
        panic!("a scripted server");
    };
    (actions.iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "server.updateSettings" => {
                Some((*number, call.clone()))
            }
            _ => None,
        })
        .collect()
}

/// This machine has the keyboard and no providers, Far has some and is not on the window; its
/// page is open.
fn about_far() -> Runtime<App> {
    let mut runtime = scene("settings-secrets");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_settings();
        app.put_aside_scripted("env-far");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "settings-secrets-none")
            .expect("the scene");
        fill(app);
        app.name_scripted("env-here");
        app.main_mut().expect("the main screen").close_settings();
    });
    settle(&mut runtime);
    runtime.update(|app, _| app.open_settings_of("env-far", Page::Secrets));
    settle(&mut runtime);
    far(&mut runtime).may_change_secrets(Some(true));
    settle(&mut runtime);
    runtime
}

/// What is half written for Far is asked about before anything takes the window.
#[test]
fn what_is_written_for_another_machine_is_not_left_unasked() {
    let mut runtime = about_far();
    click(&mut runtime, "secret-add");
    write(&mut runtime, "secret-name", "Vault");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_told("t2");
    });
    settle(&mut runtime);
    let words = said(&runtime);
    assert!(
        words.contains("Leave Settings to open a thread?"),
        "{words}"
    );
    assert!(there(&runtime, "secret-name"), "the dialog stands");
}

/// What is pressed there changes Far alone.
#[test]
fn the_page_of_a_machine_that_is_not_on_the_window_changes_that_one_alone() {
    let mut runtime = about_far();
    let here = actions(&runtime).len();
    assert!(there(&runtime, "secret-provider-work"), "Far's providers");

    click(&mut runtime, "secret-remove-work");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "secret-remove-yes");
    let (_, removal) = far_sent(&mut runtime).pop().expect("Far was asked");
    assert_eq!(
        removal.payload["patch"]["secretProviders"],
        json!({"work": null})
    );

    click(&mut runtime, "secret-add");
    write(&mut runtime, "secret-name", "Vault");
    write(&mut runtime, "secret-account", "example.1password.com");
    click(&mut runtime, "secret-save");
    let (number, saved) = far_sent(&mut runtime).pop().expect("Far was asked");
    assert_eq!(
        saved.payload["patch"]["secretProviders"]["vault"]["config"]["account"],
        "example.1password.com"
    );
    let settings = far(&mut runtime).server_config().settings().clone();
    let answer = Ok(settings);
    far(&mut runtime).heard(Event::Answered { number, answer });
    settle(&mut runtime);
    assert!(!there(&runtime, "secret-name"), "the dialog is done");

    // Settings lie over this server's thread, so the window stops following what the thread alone
    // had it follow (the card's automations), as for this server's own settings.
    let asked: Vec<&Action> = (actions(&runtime)[here..].iter())
        .filter(|one| !matches!(one, Action::Unfollow { .. }))
        .collect();
    assert!(asked.is_empty(), "this server is asked nothing: {asked:?}");
    assert!(main_of(&runtime).secret_providers().is_empty());
    assert_eq!(main_of(&runtime).settings_about(), Some("env-far"));

    click(&mut runtime, "close-settings");
    assert_eq!(main_of(&runtime).settings_page(), None);
    assert_eq!(far(&mut runtime).settings_page(), None, "let go there too");
}

// ---- the real server ----

/// The value the stand-in `op` holds. Nothing the server answers may carry it.
pub(crate) const VALUE: &str = "made-up-secret-quince";

/// Puts a stand-in for 1Password's command line (the one `talia-secrets` records upstream with) on
/// the server's `PATH`, holding one secret.
pub(crate) fn stand_in_vault(home: &Home) {
    let store = home.path().join("op-store");
    std::fs::create_dir_all(store.join("secrets")).expect("a folder");
    std::fs::write(store.join("secrets/op:__walk_item_field"), VALUE).expect("a secret");
    let stand_in = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../crates/talia-secrets/tests/upstream/op"
    );
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    let op = bin.join("op");
    let script = format!(
        "#!/bin/sh\nFAKE_OP='{}' exec '{stand_in}' \"$@\"\n",
        store.display()
    );
    std::fs::write(&op, script).expect("the script");
    let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&op, run).expect("a program");
}

#[test]
fn a_provider_saved_here_is_read_from_by_the_server_and_no_secret_comes_back() {
    let home = Home::new().feature_flags("secret_providers");
    stand_in_vault(&home);
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.server_config().loaded())
    });

    click(&mut runtime, "open-settings");
    runtime.update(|_, tx| tx.scroll_into_view("nav-secrets"));
    settle(&mut runtime);
    click(&mut runtime, "nav-secrets");
    until(&mut runtime, "leave to change", |runtime| {
        there(runtime, "secret-add")
    });
    click(&mut runtime, "secret-add");
    write(&mut runtime, "secret-name", "Vault");
    write(&mut runtime, "secret-account", "example.1password.com");
    click(&mut runtime, "secret-save");
    until(&mut runtime, "the new row", |runtime| {
        there(runtime, "secret-provider-vault") && !there(runtime, "secret-name")
    });

    let source = json!({"provider": "vault", "reference": "op://walk/item/field"});
    let check = json!({"source": source});
    let checked = tokio.block_on(ask(&session, "server.checkSecretSource", &check));
    assert_eq!(checked, json!({"_tag": "Resolved"}));

    // A variable that reads from it: the app is told where from, never what.
    let patch = json!({"patch": {"providerInstances": {"claude_work": {
        "driver": "claudeAgent", "displayName": "Claude, work", "enabled": true,
        "environment": [{"name": "ACCOUNT", "value": "", "sensitive": true, "secret": source}],
        "config": {},
    }}}});
    let answered = tokio.block_on(ask(&session, "server.updateSettings", &patch));
    assert!(!answered.to_string().contains(VALUE));
    until(&mut runtime, "the variable", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.secret_uses("vault").is_empty())
    });
    assert_eq!(
        main_of(&runtime).secret_uses("vault"),
        ["Claude, work · ACCOUNT"]
    );
    let config = main_of(&runtime).server_config().value().to_string();
    assert!(!config.contains(VALUE));
    for file in ["base/userdata/settings.json", "server.log"] {
        let text = std::fs::read_to_string(home.path().join(file)).unwrap_or_default();
        assert!(!text.contains(VALUE), "{file} holds the secret");
    }

    click(&mut runtime, "secret-remove-vault");
    assert!(said(&runtime).contains("Claude, work · ACCOUNT"));
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "secret-remove-yes");
    until(&mut runtime, "the row going", |runtime| {
        !there(runtime, "secret-provider-vault")
    });
    assert!(main_of(&runtime).secret_uses("vault").is_empty());
    drop(runtime);
    tokio.block_on(server.kill());
}
