//! What lies over the thread stays in the person's hands when the server says something.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Screen, Server};
use talia_native::sign_in_scenes;

use crate::window::main_of;
use crate::{enter, scene, settle};

/// Presses in the very frame that brings the news, as a person's press that is on its way does.
fn press_with_news(runtime: &mut Runtime<App>, key: &str, news: impl FnOnce(&mut Main)) {
    runtime.update(|app, _| news(app.main_mut().expect("the main screen")));
    runtime.click(key);
    settle(runtime);
}

#[test]
fn a_dialog_takes_a_press_while_another_appears_before_it() {
    let mut runtime = scene("scheduled-delete");
    press_with_news(&mut runtime, "task-delete-no", |main| {
        main.ask_sign_out("claudeAgent");
    });
    assert!(main_of(&runtime).deleting_task().is_none());
}

#[test]
fn a_problem_above_the_buttons_of_a_sign_in_takes_no_press() {
    let mut runtime = scene("sign-in");
    press_with_news(&mut runtime, "sign-in-close", |main| {
        let mut failed = sign_in_scenes::state("failed");
        failed["message"] = "The link ran out.".into();
        main.signing(&failed);
    });
    assert!(main_of(&runtime).sign_in_dialog().is_none());
}

#[test]
fn a_problem_above_the_buttons_of_a_task_takes_no_press() {
    let mut runtime = scene("scheduled-edit");
    press_with_news(&mut runtime, "task-form-cancel", |main| {
        let mut shell = (*main.view.shell).clone();
        shell.projects.clear();
        main.view.shell = shell.into();
    });
    assert!(main_of(&runtime).task_editor().is_none());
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
    enter(&mut runtime, "typed at the settings");
    runtime.key(KeyEvent::from(Key::Text("x".into())));
    settle(&mut runtime);
    assert_eq!(&*main_of(&runtime).draft.text, "");
}
