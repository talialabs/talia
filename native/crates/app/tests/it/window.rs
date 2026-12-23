//! What the views show and what their handlers do, with a list in place of a server.

use rune::Runtime;
use talia_native::app::{App, Main, Server};
use talia_native_client::Action;
use talia_native_client::timeline::Row;

use crate::{FRAME, enter, scene, settle};

pub(crate) fn main_of(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

/// The title and the text of the newest message over the window.
pub(crate) fn toasted(runtime: &Runtime<App>) -> Option<(String, String)> {
    let newest = main_of(runtime).notices_said().into_iter().next();
    newest.map(|(_, title, text)| (title, text.unwrap_or_default()))
}

/// What [`toasted`] answers for a message of this title and text.
pub(crate) fn toast(title: &str, text: &str) -> Option<(String, String)> {
    Some((title.to_owned(), text.to_owned()))
}

pub(crate) fn actions(runtime: &Runtime<App>) -> &[Action] {
    match &main_of(runtime).server {
        Server::Scripted(actions) => actions,
        Server::Live(_) => panic!("a scene has no server"),
    }
}

#[test]
fn a_window_at_rest_draws_nothing() {
    for name in [
        "tools",
        "dark",
        "stopped",
        "long",
        "offline",
        "pairing",
        "output",
        "approval",
        "approval-change",
        "question",
    ] {
        let mut runtime = scene(name);
        for _ in 0..120 {
            assert!(!runtime.frame(FRAME), "{name}");
        }
    }
}

#[test]
fn a_long_thread_builds_only_the_rows_in_sight() {
    let runtime = scene("very-long");
    let rows = main_of(&runtime).rows.len();
    assert!(rows > 10_000, "{rows}");
    let built = runtime.elements().len();
    assert!(built < 2_000, "{built} elements");
    // It opens at its end.
    assert!(runtime.find("answer-4999").is_some());
    assert!(runtime.find("ask-0").is_none());
}

#[test]
fn return_sends_and_empties_the_field() {
    let mut runtime = scene("tools");
    runtime.click("message");
    enter(&mut runtime, "Thank you");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Send { thread, message }) if thread == "t1" && message.text == "Thank you"),
        "{last:?}"
    );
    assert_eq!(&*main_of(&runtime).draft.text, "");
    // The field still has the keyboard.
    enter(&mut runtime, "And the lamp?");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Send { message, .. }) if message.text == "And the lamp?"),
        "{last:?}"
    );
}

#[test]
fn the_button_stops_a_running_turn_until_there_is_something_to_send() {
    let mut runtime = scene("streaming");
    runtime.click("stop");
    runtime.frame(FRAME);
    assert!(matches!(actions(&runtime).last(), Some(Action::Stop { thread }) if thread == "t1"));
    runtime.click("message");
    runtime.key(rune::KeyEvent::from(rune::Key::Text("a".to_owned())));
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    assert!(runtime.find("send").is_some() && runtime.find("stop").is_none());
}

#[test]
fn a_draft_stays_with_its_thread() {
    let mut runtime = scene("offline");
    let draft = main_of(&runtime).draft.text.to_string();
    runtime.click("t4/card");
    runtime.frame(FRAME);
    assert!(matches!(actions(&runtime).last(), Some(Action::Open(Some(id))) if id == "t4"));
    assert_eq!(&*main_of(&runtime).draft.text, "");
    runtime.click("t1/card");
    runtime.frame(FRAME);
    assert_eq!(&*main_of(&runtime).draft.text, draft);
}

#[test]
fn a_fold_opens_and_leaves_the_other_rows_as_they_are() {
    let mut runtime = scene("tools");
    let versions = |runtime: &Runtime<App>| -> Vec<(String, u64)> {
        { main_of(runtime).rows.iter() }
            .map(|entry| (entry.row.key().to_owned(), entry.version))
            .collect()
    };
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .toggle("fold:first-words")
    });
    let closed = versions(&runtime);
    assert_eq!(closed.len(), 3, "{closed:?}");
    runtime.click("fold:first-words/fold");
    settle(&mut runtime);
    let open = versions(&runtime);
    assert!(open.len() > 8, "{open:?}");
    assert_eq!(open.first(), closed.first());
    assert_eq!(open.last(), closed.last());
    let is_open =
        |entry: &talia_native::app::Entry| matches!(entry.row, Row::Fold { open, .. } if open);
    assert!(main_of(&runtime).rows.iter().any(is_open));
}

#[test]
fn the_answer_of_a_finished_turn_has_a_button_to_copy_it() {
    let runtime = scene("tools");
    assert!(runtime.find("copy-answer").is_some());
    assert!(scene("streaming").find("copy-answer").is_none());
}

#[test]
fn a_new_project_action_is_written_and_saved() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&serde_json::json!({"settings": {}}));
    });
    settle(&mut runtime);
    runtime.click("add-first-action");
    settle(&mut runtime);
    for letter in "Test".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.click("action-command");
    for letter in "cargo test".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.click("save-action");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    let Some(Action::Call { call, .. }) = last else {
        panic!("{last:?}");
    };
    assert_eq!(call.method, "server.updateSettings");
    let payload = &call.payload;
    let entry = &payload["patch"]["projectSettingsOverrides"]["p1"];
    let scripts = &entry["defaultProjectScripts"];
    assert_eq!(scripts.as_array().map(Vec::len), Some(1));
    assert_eq!(scripts[0]["name"], "Test");
    assert_eq!(scripts[0]["command"], "cargo test");
    // The form stays until the server has taken it.
    assert!(runtime.find("action-form").is_some());
}

#[test]
fn an_action_of_the_project_runs_and_its_output_goes_away_on_request() {
    let mut runtime = scene("actions");
    runtime.click("run-action");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Run(script)) if script.command == "cargo test"
            && script.cwd == "/work/lighthouse"),
        "{last:?}"
    );
    // The others are behind the chevron.
    runtime.click("actions");
    settle(&mut runtime);
    runtime.click("run-action-1");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Run(script)) if script.command == "cargo clippy"),
        "{last:?}"
    );
    runtime.click("close-run");
    settle(&mut runtime);
    assert!(matches!(actions(&runtime).last(), Some(Action::CloseRun)));
}
