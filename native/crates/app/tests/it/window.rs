//! What the views show and what their handlers do, with a list in place of a server.

use std::sync::Arc;

use rune::Runtime;
use talia_native::app::{App, Main, Server};
use talia_native::scenes::NOW;
use talia_native_client::timeline::Row;
use talia_native_client::{Action, Event, Refusal};

use crate::double_press::wait;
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
    assert_eq!(stops_of(&runtime, "t1").len(), 1);
    runtime.click("message");
    runtime.key(rune::KeyEvent::from(rune::Key::Text("a".to_owned())));
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    assert!(runtime.find("send").is_some() && runtime.find("stop").is_none());
}

/// The numbers of the `thread.stop` commands that were sent for a thread.
pub(crate) fn stops_of(runtime: &Runtime<App>, thread: &str) -> Vec<u64> {
    let stops = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call }
            if call.payload["type"] == "thread.stop" && call.payload["threadId"] == thread =>
        {
            Some(*number)
        }
        _ => None,
    });
    stops.collect()
}

#[test]
fn a_stop_that_is_under_way_is_not_sent_again() {
    let mut runtime = scene("streaming");
    let name = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let mut all = elements.iter();
        all.find(|one| one.key.as_deref() == Some("stop"))
            .and_then(|stop| stop.label.clone())
    };
    runtime.click("stop");
    settle(&mut runtime);
    assert_eq!(name(&runtime).as_deref(), Some("Stopping"));
    runtime.click("stop");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").stop(NOW + 9_999);
    });
    assert_eq!(stops_of(&runtime, "t1").len(), 1);

    // Refused: it can be pressed again, and the person is told why.
    let number = stops_of(&runtime, "t1")[0];
    runtime.update(move |app, _| {
        let refusal = Refusal {
            tag: String::new(),
            text: "The server is restarting.".into(),
        };
        let answer = Err(refusal);
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert_eq!(name(&runtime).as_deref(), Some("Stop"));
    let said = main_of(&runtime).notice.as_deref();
    assert_eq!(said, Some("The server is restarting."));
    // Two presses in quick succession are one.
    wait(&mut runtime, 0.8);
    runtime.click("stop");
    settle(&mut runtime);
    assert_eq!(stops_of(&runtime, "t1").len(), 2);

    // Nothing was said about it for ten seconds: it can be pressed again.
    assert!(main_of(&runtime).turn_stopping(NOW + 9_999));
    assert!(!main_of(&runtime).turn_stopping(NOW + 10_000));

    // The turn ends, and the next one has its own Stop.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let mut next = thread.runs[0].clone();
        next.id = "r2".into();
        thread.runs = vec![next].into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(name(&runtime).as_deref(), Some("Stop"));
    wait(&mut runtime, 0.8);
    runtime.click("stop");
    assert_eq!(stops_of(&runtime, "t1").len(), 3);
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
            .toggle("turn-fold:r1")
    });
    let closed = versions(&runtime);
    assert_eq!(closed.len(), 3, "{closed:?}");
    runtime.click("turn-fold:r1/fold");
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

/// The size of the button, and the colour of its icon.
fn copy_answer(runtime: &Runtime<App>) -> ([f32; 4], Option<rune::Color>) {
    let elements = runtime.elements();
    let one = { elements.iter() }.find(|one| one.key.as_deref() == Some("copy-answer"));
    let one = one.expect("the button");
    let inside = { elements.iter() }.filter(|other| other.path.starts_with(&one.path));
    let ink = { inside }.find_map(|other| other.text_color);
    (one.rect, ink)
}

/// The same to the eye: at the end of its way a colour differs in the last digit.
#[track_caller]
fn alike(is: Option<rune::Color>, should: rune::Color) {
    let is = is.expect("a colour");
    let near = |one: f32, other: f32| (one - other).abs() < 0.001;
    let same = near(is.r, should.r) && near(is.g, should.g) && near(is.b, should.b);
    assert!(same && near(is.a, should.a), "{is:?} for {should:?}");
}

#[test]
fn a_button_under_a_message_is_the_shared_one_and_its_icon_lights_up() {
    let mut runtime = scene("tools");
    let (muted, words) = {
        let look = runtime.state.look(false);
        (look.muted, look.text)
    };
    let ([x, y, wide, high], ink) = copy_answer(&runtime);
    assert_eq!((wide, high), (24.0, 24.0));
    alike(ink, muted);
    runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
    settle(&mut runtime);
    alike(copy_answer(&runtime).1, words);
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

/// The action that was started last; its terminal is opened after it.
fn last_run(runtime: &Runtime<App>) -> Option<&Action> {
    let mut all = actions(runtime).iter().rev();
    all.find(|one| matches!(one, Action::Run(_)))
}

#[test]
fn an_action_of_the_project_runs_and_its_output_goes_away_on_request() {
    let mut runtime = scene("actions");
    runtime.click("run-action");
    settle(&mut runtime);
    let last = last_run(&runtime);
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
    let last = last_run(&runtime);
    assert!(
        matches!(last, Some(Action::Run(script)) if script.command == "cargo clippy"),
        "{last:?}"
    );
    runtime.click("close-run");
    settle(&mut runtime);
    assert!(matches!(actions(&runtime).last(), Some(Action::CloseRun)));
}

/// The path of the picture of an answer or a step that is the `at`th in the window. Its key has
/// what it shows and where in it, so no test can write it down.
pub(crate) fn image(runtime: &Runtime<App>, at: usize) -> String {
    let all = runtime.elements().into_iter();
    let mut images = all.filter(|one| {
        let key = one.key.as_deref();
        key.is_some_and(|key| key.starts_with("image-"))
    });
    let image = images.nth(at);
    image.unwrap_or_else(|| panic!("no image {at}")).path
}

/// Closes the messages at the edge, as a person does whose button is under one, and lets the time
/// pass in which their place still takes a press.
pub(crate) fn close_messages(runtime: &mut Runtime<App>, pass: fn(&mut Runtime<App>, i64)) {
    for _ in 0..5 {
        let cross = { runtime.elements().into_iter() }.find(|one| {
            one.key.as_deref() == Some("close")
                && !one.exiting
                && one.path.starts_with("#0/notices/")
        });
        let Some(cross) = cross else { return };
        runtime.click(&cross.path);
        pass(runtime, 400);
    }
    panic!("the messages stay");
}
