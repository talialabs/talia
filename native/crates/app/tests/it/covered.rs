//! What lies over the thread stays in the person's hands when the server says something.

use rune::Runtime;
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Screen, Server};
use talia_native::sign_in_scenes;

use crate::window::main_of;
use crate::{enter_text, scene, settle};

/// Draws the news, and holds that the button is where the runtime had it. A control that moves to
/// another place in its tree is a new one to it, and a press on the way to it is lost.
fn stays_under_the_press(runtime: &mut Runtime<App>, key: &str, news: impl FnOnce(&mut Main)) {
    let path = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| one.key.as_deref() == Some(key));
        found.expect("the button").path
    };
    let before = path(runtime);
    runtime.update(|app, _| news(app.main_mut().expect("the main screen")));
    settle(runtime);
    assert_eq!(path(runtime), before);
}

#[test]
fn a_dialog_stays_when_another_appears_before_it() {
    let mut runtime = scene("scheduled-delete");
    stays_under_the_press(&mut runtime, "task-delete-no", |main| {
        main.ask_sign_out("claudeAgent");
    });
}

#[test]
fn a_problem_said_in_a_sign_in_moves_no_button() {
    let mut runtime = scene("sign-in");
    stays_under_the_press(&mut runtime, "sign-in-close", |main| {
        let mut failed = sign_in_scenes::state("failed");
        failed["message"] = "The link ran out.".into();
        main.signing(&failed);
    });
    assert!(main_of(&runtime).sign_in_problem().is_some());
}

#[test]
fn a_problem_said_in_a_task_moves_no_button() {
    let mut runtime = scene("scheduled-edit");
    stays_under_the_press(&mut runtime, "task-form-cancel", |main| {
        main.set_scheduled(&serde_json::json!({"tasks": [], "timeZone": "Etc/UTC"}));
    });
}

#[test]
fn the_first_thread_does_not_take_the_keyboard_from_what_lies_over_it() {
    let mut runtime = scene("tools");
    let view = main_of(&runtime).view.clone();
    runtime.update(|app, _| {
        let mut fresh = Main::new(Server::Scripted(Vec::new()));
        fresh.open_settings(Page::General);
        app.screen = Screen::Main(Box::new(fresh));
    });
    settle(&mut runtime);
    runtime.update(|app, tx| app.main_mut().expect("the main screen").show(view, tx));
    settle(&mut runtime);
    assert!(main_of(&runtime).thread_id().is_some(), "a thread opened");
    // Without a space or Return: "Back to app" has the keyboard, and they press it.
    enter_text(&mut runtime, "typed");
    assert!(main_of(&runtime).settings_page().is_some(), "still open");
    assert_eq!(&*main_of(&runtime).draft.text, "");
}
