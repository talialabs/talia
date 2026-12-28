//! The About page: the `talia` command of the terminal and the list of licences.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::about::Computer;
use talia_native::app::settings::Page;

use crate::window::{actions, toasted};
use crate::{enter, enter_text, scene, settle};
use talia_native_client::{Action, Event};

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().iter().any(|one| {
        [&one.label, &one.text]
            .iter()
            .any(|said| said.as_deref().is_some_and(|said| said.contains(words)))
    })
}

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    runtime
        .elements()
        .iter()
        .any(|one| one.key.as_deref() == Some(key))
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// The About page of an app on a computer of `home`, whose program is in a package there.
#[cfg(unix)]
fn about(home: &std::path::Path) -> Runtime<App> {
    let program = home.join(".local/share/talia-app/talia");
    std::fs::create_dir_all(program.parent().expect("a folder")).expect("made");
    std::fs::write(&program, "talia").expect("written");
    let computer = Computer {
        home: home.to_owned(),
        program,
        path: Some("/usr/bin".to_owned()),
        shell: Some("/bin/zsh".to_owned()),
    };
    let mut runtime = scene("update-about");
    runtime.update(|app, _| app.about.computer = Some(computer));
    settle(&mut runtime);
    runtime
}

#[cfg(unix)]
#[test]
fn the_command_is_installed_is_still_there_after_a_restart_and_is_removed() {
    let home = tempfile::tempdir().expect("a home");
    let link = home.path().join(".local/bin/talia");
    let mut runtime = about(home.path());
    assert!(says(
        &runtime,
        "Run talia's CLI as `talia` from any terminal."
    ));
    assert!(says(&runtime, &link.display().to_string()), "which file");
    assert!(!has(&runtime, "command-path-line"));
    press(&mut runtime, "command-press");
    let program = home.path().join(".local/share/talia-app/talia");
    assert_eq!(std::fs::read_link(&link).expect("a link"), program);
    assert!(says(&runtime, "Installed at "), "{:?}", toasted(&runtime));
    assert!(says(&runtime, "Remove"));
    // Its folder is not on the PATH of this app: the line that adds it is there to copy.
    let line = r#"printf '\n%s\n' 'export PATH="$PATH:$HOME/.local/bin"' >> "#;
    assert!(says(&runtime, line));
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "command-path-copy");
    let copied = board.text().expect("the line was copied");
    assert!(copied.starts_with(line), "{:?}", *copied);
    assert!(says(&runtime, "Copied"));

    drop(runtime);
    let mut runtime = about(home.path());
    assert!(says(&runtime, "Installed at "));
    press(&mut runtime, "command-press");
    assert!(link.symlink_metadata().is_err());
    assert!(program.is_file());
    assert!(says(&runtime, "Run talia's CLI as `talia`"));
}

#[cfg(unix)]
#[test]
fn another_programs_talia_is_left_alone() {
    let home = tempfile::tempdir().expect("a home");
    let link = home.path().join(".local/bin/talia");
    std::fs::create_dir_all(link.parent().expect("a folder")).expect("made");
    std::fs::write(&link, "not ours").expect("written");
    let mut runtime = about(home.path());
    assert!(says(&runtime, "is something else's"));
    press(&mut runtime, "command-press");
    assert_eq!(std::fs::read_to_string(&link).expect("still"), "not ours");
}

#[cfg(unix)]
#[test]
fn the_palette_leads_to_the_command() {
    let home = tempfile::tempdir().expect("a home");
    let mut runtime = about(home.path());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.close_settings();
    });
    settle(&mut runtime);
    assert!(!has(&runtime, "command-press"));
    crate::palette::chord(&mut runtime);
    enter_text(&mut runtime, "talia command");
    assert!(says(&runtime, "Install the talia command in your terminal"));
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    assert!(has(&runtime, "command-press"));
    let link = home.path().join(".local/bin/talia");
    assert!(link.symlink_metadata().is_err(), "nothing is made unasked");
}

#[cfg(unix)]
#[test]
fn the_settings_search_lists_the_command_only_where_there_is_a_program() {
    let home = tempfile::tempdir().expect("a home");
    for (mut runtime, listed) in [(about(home.path()), true), (scene("update-about"), false)] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a screen");
            main.open_settings(Page::Home);
        });
        settle(&mut runtime);
        press(&mut runtime, "settings-search");
        enter_text(&mut runtime, "talia command");
        assert_eq!(has(&runtime, "found-talia-command"), listed);
    }
}

/// No home was said, as in every other test and in a picture: there is no row.
#[test]
fn without_a_program_there_is_no_row_and_the_legal_section_is_there() {
    let runtime = scene("update-about");
    assert!(!has(&runtime, "command-press"));
    assert!(has(&runtime, "view-licenses"));
}

#[test]
fn the_licences_are_listed_searched_opened_and_left() {
    let mut runtime = scene("update-about");
    press(&mut runtime, "view-licenses");
    assert!(has(&runtime, "licenses-search"));
    assert!(says(&runtime, "T3 Code, MIT"));
    press(&mut runtime, "licenses-search");
    enter(&mut runtime, "T3 code");
    settle(&mut runtime);
    assert!(says(&runtime, "T3 Code, MIT"));
    assert!(!says(&runtime, "tokio "));
    press(&mut runtime, "license-T3 Code ");
    assert!(says(&runtime, "Permission is hereby granted"));
    press(&mut runtime, "license-source");
    press(&mut runtime, "licenses-back");
    assert!(has(&runtime, "view-licenses"));
    press(&mut runtime, "view-licenses");
    assert!(says(&runtime, "tokio "), "the search is emptied");
}

/// "Welcome page" opens the first start again, from its agents, and it can be left.
#[test]
fn the_welcome_is_opened_again_and_left() {
    let mut runtime = scene("update-about");
    press(&mut runtime, "about-welcome");
    assert!(has(&runtime, "welcome-page"));
    assert!(says(&runtime, "Welcome to talia"));
    assert!(
        has(&runtime, "agents"),
        "the whole of it, not the import alone"
    );
    press(&mut runtime, "Back");
    assert!(!has(&runtime, "welcome-page"));

    let mut runtime = scene("update-about");
    press(&mut runtime, "about-welcome");
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    assert!(!has(&runtime, "welcome-page"));
}

/// The welcome's "Browse" opens the wizard that adds a provider, at the ACP Registry, over the
/// welcome: Escape closes the wizard alone.
#[test]
fn the_welcome_opens_the_acp_registry() {
    let mut runtime = scene("welcome");
    press(&mut runtime, "more");
    press(&mut runtime, "browse-registry");
    assert!(has(&runtime, "add-provider-dialog"));
    assert!(says(&runtime, "Or choose from ACP Registry"));
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    assert!(!has(&runtime, "add-provider-dialog"));
    assert!(has(&runtime, "welcome-page"));

    // A session that may not manage providers is offered nothing.
    let main = runtime.state.main_mut().expect("the screen");
    main.may_manage(Some(false));
    settle(&mut runtime);
    press(&mut runtime, "browse-registry");
    assert!(!has(&runtime, "add-provider-dialog"));
}

/// The server answers the last call of `method`.
fn answered(runtime: &mut Runtime<App>, method: &str, body: Value) {
    let found = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some(*number),
            _ => None,
        });
    let number = found.unwrap_or_else(|| panic!("no {method}"));
    let main = runtime.state.main_mut().expect("the screen");
    main.heard(Event::Answered {
        number,
        answer: Ok(body),
    });
    settle(runtime);
}

/// An agent of the registry is added in the open wizard, up to the server's answer.
fn add_goose(runtime: &mut Runtime<App>) {
    let agent = json!({"id": "goose", "name": "Goose", "version": "1.2.0", "description": "",
        "distribution": "binary", "website": null, "repository": null, "icon": null});
    answered(
        runtime,
        "server.searchAcpRegistry",
        json!({ "agents": [agent] }),
    );
    press(runtime, "registry-add-goose");
    answered(
        runtime,
        "server.prepareAcpRegistryAgent",
        json!({"agentId": "goose", "version": "1.2.0", "distribution": "binary",
            "prepared": true}),
    );
    press(runtime, "add-instance");
    answered(runtime, "server.updateSettings", json!({}));
}

/// The server lists the added agent, which is not signed in.
fn list_goose(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the screen");
    let mut config = main.server_config().value().clone();
    let added = json!({"instanceId": "acpRegistry_goose", "driver": "acpRegistry",
        "displayName": "Goose", "enabled": true, "installed": true, "status": "ready",
        "auth": {"status": "unauthenticated"}, "setup": {"canAuthenticate": true},
        "models": []});
    let all = config["providers"].as_array_mut().expect("providers");
    all.push(added);
    main.set_config(&config);
    settle(runtime);
}

/// The wizard of the welcome goes on to the sign-in there, and offers nothing that the welcome
/// cannot draw.
#[test]
fn an_agent_of_the_registry_added_from_the_welcome_goes_on_to_its_sign_in() {
    let mut runtime = scene("welcome");
    press(&mut runtime, "more");
    press(&mut runtime, "browse-registry");
    assert!(!has(&runtime, "add-chatgpt-account"));
    add_goose(&mut runtime);
    list_goose(&mut runtime);
    assert!(says(&runtime, "Sign in to Goose"));
}

#[test]
fn the_sign_in_of_an_added_agent_waits_for_the_one_that_is_open() {
    let mut runtime = scene("welcome");
    press(&mut runtime, "more");
    press(&mut runtime, "browse-registry");
    add_goose(&mut runtime);
    let main = runtime.state.main_mut().expect("the screen");
    main.open_sign_in("codex", false);
    list_goose(&mut runtime);
    assert!(says(&runtime, "Sign in to Codex"));
    assert!(!says(&runtime, "Sign in to Goose"));
    let main = runtime.state.main_mut().expect("the screen");
    main.close_sign_in();
    settle(&mut runtime);
    assert!(says(&runtime, "Sign in to Goose"));
}

#[test]
fn an_import_that_ends_leaves_the_wizard_of_the_settings_open() {
    let mut runtime = scene("welcome");
    let main = runtime.state.main_mut().expect("the screen");
    main.open_settings(Page::Providers);
    settle(&mut runtime);
    press(&mut runtime, "add-provider");
    runtime.update(|app, _| app.start_welcome());
    settle(&mut runtime);
    assert!(has(&runtime, "add-provider-dialog"));
}

#[test]
fn closing_the_settings_over_the_welcome_opens_no_sign_in_on_it() {
    let mut runtime = scene("welcome");
    let main = runtime.state.main_mut().expect("the screen");
    main.open_settings(Page::Providers);
    settle(&mut runtime);
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-more");
    add_goose(&mut runtime);
    let main = runtime.state.main_mut().expect("the screen");
    main.close_settings();
    list_goose(&mut runtime);
    assert!(!says(&runtime, "Sign in to Goose"));
}
