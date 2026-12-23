//! The general, chat, thread and diff settings, for whom they hold, and finding one.

use rune::{Env, Key, KeyEvent};
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, scene, settle};

#[test]
fn a_setting_is_found_and_its_row_marked() {
    let mut runtime = scene("settings-search");
    assert!(runtime.find("found-diff-layout").is_some());
    // What this app does not have is not found.
    assert!(runtime.find("found-proactive-panels").is_none());
    runtime.click("found-diff-layout");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Diffs));
    assert_eq!(main_of(&runtime).marked_setting(), Some("diff-layout"));
    assert!(runtime.find("setting-diff-layout").is_some());
}

#[test]
fn the_search_is_typed_walked_and_emptied_with_the_keyboard() {
    let mut runtime = scene("settings-chat");
    runtime.click("settings-search");
    for letter in "diff".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Down));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Diffs));
    let second = talia_native_client::preferences::search("diff")[1];
    assert_eq!(main_of(&runtime).marked_setting(), Some(&*second.id));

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
    runtime.click("set-skills-in-slash-menu");
    settle(&mut runtime);
    assert!(!main_of(&runtime).device().on("showSkillsInSlashMenu"));
    runtime.click("reset-skills-in-slash-menu");
    settle(&mut runtime);
    assert!(main_of(&runtime).device().on("showSkillsInSlashMenu"));
}

#[test]
fn the_diff_settings_are_what_the_panel_starts_with() {
    let mut runtime = scene("settings-diffs");
    assert!(!main_of(&runtime).changes.split);
    runtime.click("set-diff-layout-trigger");
    settle(&mut runtime);
    runtime.click("set-diff-layout-option-1");
    settle(&mut runtime);
    assert!(main_of(&runtime).changes.split);
    assert!(!main_of(&runtime).changes.spaces);
    runtime.click("set-hide-whitespace-changes");
    settle(&mut runtime);
    assert!(main_of(&runtime).changes.spaces);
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
