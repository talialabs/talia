//! Terminals, projects, files and the menus of the message field.

use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, PATIENCE, Server};

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// The requests of `method`, oldest first.
fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

/// The server answers the newest search with `paths`; a path that ends in `/` is a folder.
fn found(runtime: &mut Runtime<App>, paths: &[&str]) {
    let number = asked(runtime, "projects.searchEntries")
        .last()
        .expect("a search")
        .0;
    let entries = paths.iter().map(|path| {
        let kind = if path.ends_with('/') {
            "directory"
        } else {
            "file"
        };
        json!({"path": path.trim_end_matches('/'), "kind": kind})
    });
    let answer = Ok(json!({"entries": entries.collect::<Vec<_>>()}));
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

fn writing(runtime: &mut Runtime<App>, text: &str) {
    runtime.click("message");
    type_in(runtime, text);
}

fn draft(runtime: &Runtime<App>) -> &str {
    &main_of(runtime).draft.text
}

#[test]
fn an_at_sign_searches_the_folder_and_return_writes_the_chosen_file() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "Look at @sig");
    let (_, first) = asked(&runtime, "projects.searchEntries")[0].clone();
    assert_eq!(first["cwd"], "/work/lighthouse");
    // One search at a time: the words typed meanwhile are asked for when this one is answered.
    assert_eq!(asked(&runtime, "projects.searchEntries").len(), 1);
    assert!(runtime.find("suggestions-empty").is_some());
    found(&mut runtime, &["src/other.rs"]);
    found(&mut runtime, &["src/signal.rs", "src/signal/"]);
    let searches = asked(&runtime, "projects.searchEntries");
    assert_eq!(searches.last().expect("a search").1["query"], "sig");
    assert!(runtime.find("suggestion:path:src/signal.rs").is_some());
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "Look at [signal](src/signal) ");
    assert!(runtime.find("suggestions").is_none());
}

#[test]
fn a_press_on_a_row_writes_it_and_the_field_keeps_the_keyboard() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "@sig");
    found(&mut runtime, &[]);
    found(&mut runtime, &["src/signal.rs"]);
    runtime.click("suggestion:path:src/signal.rs");
    settle(&mut runtime);
    type_in(&mut runtime, "too");
    assert_eq!(draft(&runtime), "[signal.rs](src/signal.rs) too");
}

#[test]
fn escape_closes_the_list_until_another_one_is_begun() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "/");
    assert!(runtime.find("suggestion:command:review").is_some());
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("suggestions").is_none());
    type_in(&mut runtime, "rev");
    assert!(runtime.find("suggestions").is_none());
    for _ in 0..4 {
        press(&mut runtime, Key::Backspace);
    }
    type_in(&mut runtime, "/");
    assert!(runtime.find("suggestions").is_some());
}

#[test]
fn a_slash_writes_a_command_and_the_next_return_sends_it() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "/rev");
    press(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "/review ");
    type_in(&mut runtime, "12");
    press(&mut runtime, Key::Enter);
    let sent = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Send { message, .. } => Some(message.text.clone()),
            _ => None,
        });
    assert_eq!(sent.as_deref(), Some("/review 12"));
}

#[test]
fn slash_model_opens_the_model_list_instead() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "/model");
    press(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "");
    assert_eq!(
        main_of(&runtime).menu(),
        Some(talia_native::field::Menu::Model)
    );
}

#[test]
fn a_dollar_sign_lists_the_skills_and_the_folder_is_scanned_once() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "Use $tide");
    let scans = asked(&runtime, "server.refreshProviders");
    assert_eq!(scans.len(), 1);
    assert_eq!(scans[0].1["cwd"], "/work/lighthouse");
    press(&mut runtime, Key::Tab);
    assert_eq!(draft(&runtime), "Use $tide-tables ");
}

/// Draws as a screen would until `done`. The server needs real time for its part.
fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "{what} did not happen");
        runtime.frame(crate::FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_real_server_finds_the_file_that_is_named() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let folder = home.path().join("project/src");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(folder.join("lamp.rs"), "").expect("a file");
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(crate::FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    writing(&mut runtime, "@lamp");
    until(&mut runtime, "a found file", |runtime| {
        runtime.find("suggestion:path:src/lamp.rs").is_some()
    });
    press(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "[lamp.rs](src/lamp.rs) ");
    drop(runtime);
    tokio.block_on(server.kill());
}
