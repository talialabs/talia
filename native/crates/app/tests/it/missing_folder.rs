//! A thread whose folder is gone: the banner, its "Check again", and what is held back meanwhile.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ThreadRow;
use talia_native_client::{Action, Event, Refusal, View};

use crate::window::{actions, main_of, toast, toasted};
use crate::{enter_text, scene, settle};

const FOLDER: &str = "/home/keeper/code/lighthouse";

/// What the server is asked for by this name, with the numbers to answer under.
fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn looks(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    asked(runtime, "filesystem.getMetadata")
}

/// What changes something on the server: a message, also a queued one, or a command.
fn commands(runtime: &Runtime<App>) -> usize {
    { actions(runtime).iter() }
        .filter(|action| match action {
            Action::Call { call, .. } => call.method == "orchestration.dispatchCommand",
            Action::Send { .. } | Action::Queued { .. } => true,
            _ => false,
        })
        .count()
}

/// Answers the last look at the folder.
fn answer(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let (number, _) = looks(runtime).pop().expect("a look");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn entry(kind: Value) -> Result<Value, Refusal> {
    Ok(json!({ "entries": [kind] }))
}

/// The server tells the screen anew, with what `change` makes of the open thread's row.
fn told(runtime: &mut Runtime<App>, change: impl Fn(&mut View, &mut ThreadRow) + 'static) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        let row = shell.threads.iter_mut().find(|row| row.id == "t1");
        change(&mut view, Arc::make_mut(row.expect("the thread")));
        view.shell = Arc::new(shell);
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The open thread's latest run did not find its folder.
fn gone(row: &mut ThreadRow) {
    row.cwd = FOLDER.to_owned();
    row.error = Some(format!(
        "This thread's workspace folder no longer exists or is not a directory: {FOLDER}"
    ));
}

fn is_said(runtime: &Runtime<App>) -> bool {
    runtime.find("missing-folder").is_some()
}

fn press_return(runtime: &mut Runtime<App>) {
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

#[test]
fn check_again_asks_for_the_folder_and_the_thread_goes_on_once_it_is_back() {
    let mut runtime = scene("folder-missing");
    assert!(is_said(&runtime));
    assert_eq!(looks(&runtime).len(), 1, "asked once by itself");
    assert_eq!(looks(&runtime)[0].1, json!({ "paths": [FOLDER] }));
    assert!(runtime.find("retry").is_none(), "no Retry that fails again");

    runtime.click("check-folder");
    settle(&mut runtime);
    // While it is asked, once.
    runtime.click("check-folder");
    settle(&mut runtime);
    assert_eq!(looks(&runtime).len(), 2);
    answer(&mut runtime, entry(Value::Null));
    assert!(is_said(&runtime));

    // A file of that name is no folder either.
    runtime.click("check-folder");
    settle(&mut runtime);
    answer(&mut runtime, entry(json!({ "kind": "file" })));
    assert!(is_said(&runtime));

    runtime.click("check-folder");
    settle(&mut runtime);
    answer(&mut runtime, entry(json!({ "kind": "directory" })));
    assert!(!is_said(&runtime));
    assert!(
        runtime.find("retry").is_some(),
        "the run can be tried again"
    );
    assert_eq!(looks(&runtime).len(), 4);
}

/// The button is off while it is asked, and has the keyboard all the same: after an answer and after
/// one that is no answer Return asks again.
#[test]
fn check_again_keeps_the_keyboard_while_it_is_asked_and_afterwards() {
    let mut runtime = scene("folder-missing");
    runtime.update(|_, tx| tx.focus("check-folder", true));
    settle(&mut runtime);
    let held = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let held = all.find(|one| one.focused).expect("what has the keyboard");
        assert_eq!(held.key.as_deref(), Some("check-folder"));
        (held.busy, held.disabled)
    };
    let enter = |runtime: &mut Runtime<App>| {
        runtime.key(KeyEvent::from(Key::Enter));
        settle(runtime);
        looks(runtime).len()
    };
    for asked in [2, 3] {
        assert_eq!(held(&runtime), (false, false));
        assert_eq!(enter(&mut runtime), asked);
        assert_eq!(held(&runtime), (true, true));
        assert_eq!(enter(&mut runtime), asked, "once while it is asked");
        answer(&mut runtime, entry(Value::Null));
    }
    assert_eq!(held(&runtime), (false, false));
}

#[test]
fn nothing_is_sent_into_a_folder_that_is_gone_and_the_words_stay() {
    let mut runtime = scene("folder-missing");
    runtime.click("message");
    enter_text(&mut runtime, "Light the lamp");
    let before = commands(&runtime);
    press_return(&mut runtime);
    runtime.click("send");
    settle(&mut runtime);
    assert_eq!(commands(&runtime), before);
    assert_eq!(main_of(&runtime).draft.text, "Light the lamp");
    assert!(main_of(&runtime).compact_unavailable().is_some());

    // Nor by a retry that something else than the button asks for.
    runtime.update(|app, _| app.main_mut().expect("the screen").retry_failed());
    settle(&mut runtime);
    assert_eq!(commands(&runtime), before);

    runtime.click("check-folder");
    settle(&mut runtime);
    answer(&mut runtime, entry(json!({ "kind": "directory" })));
    press_return(&mut runtime);
    assert!(commands(&runtime) > before);
    assert_eq!(main_of(&runtime).draft.text, "");
}

#[test]
fn a_waiting_message_and_a_stopped_run_wait_for_the_folder_too() {
    let mut runtime = scene("queue");
    assert!(runtime.find("send-queued").is_some());
    told(&mut runtime, |_, row| gone(row));
    assert!(is_said(&runtime));
    assert!(runtime.find("send-queued").is_none());
    assert!(runtime.find("remove-queued").is_some());

    let mut runtime = scene("resume");
    assert!(runtime.find("resume").is_some());
    told(&mut runtime, |_, row| gone(row));
    assert!(runtime.find("resume").is_none());
    let before = commands(&runtime);
    press_return(&mut runtime);
    assert_eq!(commands(&runtime), before);
}

#[test]
fn a_look_that_fails_holds_nothing_back_until_the_next_connection() {
    let mut runtime = scene("folder-missing");
    runtime.click("check-folder");
    settle(&mut runtime);
    let refused = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "This connection may not read files.".to_owned(),
    };
    answer(&mut runtime, Err(refused));
    assert!(!is_said(&runtime));

    let before = looks(&runtime).len();
    told(&mut runtime, |view, _| {
        view.connection = Connection::Connecting { failures: 1 };
    });
    assert_eq!(looks(&runtime).len(), before);
    told(&mut runtime, |view, _| {
        view.connection = Connection::Connected { failures: 0 };
    });
    assert_eq!(looks(&runtime).len(), before + 1);
    answer(&mut runtime, entry(Value::Null));
    assert!(is_said(&runtime));
}

#[test]
fn every_failure_is_asked_about_anew_and_one_about_another_folder_is_not() {
    let mut runtime = scene("folder-missing");
    runtime.click("check-folder");
    settle(&mut runtime);
    answer(&mut runtime, entry(json!({ "kind": "directory" })));
    let before = looks(&runtime).len();
    // Told again of the same failure: nothing new to ask.
    told(&mut runtime, |_, row| gone(row));
    assert_eq!(looks(&runtime).len(), before);
    // The next run did not find it either.
    told(&mut runtime, |_, row| {
        row.run.requested = Some(row.run.requested.unwrap_or_default() + 1_000);
    });
    assert_eq!(looks(&runtime).len(), before + 1);
    assert!(is_said(&runtime));

    // The thread works somewhere else now.
    told(&mut runtime, |_, row| {
        row.cwd = "/home/keeper/new".to_owned()
    });
    assert!(!is_said(&runtime));
    assert_eq!(looks(&runtime).len(), before + 1);
}

const MOVE: &str = "threads.moveWorkspace";

fn labelled(runtime: &Runtime<App>, words: &str) -> bool {
    { runtime.elements().into_iter() }.any(|one| one.label.as_deref() == Some(words))
}

/// Answers the last request to move the thread.
fn moved(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let (number, _) = asked(runtime, MOVE).pop().expect("a move");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

#[test]
fn another_folder_is_chosen_for_the_project_or_for_a_thread_of_its_own() {
    for (worktree, dialog, kind, done) in [
        (
            false,
            "Change project folder",
            "project-directory",
            "Project folder updated",
        ),
        (
            true,
            "Choose folder",
            "directory",
            "Thread workspace updated",
        ),
    ] {
        let mut runtime = scene("folder-missing");
        told(&mut runtime, move |_, row| row.worktree = worktree);
        runtime.click("choose-folder");
        settle(&mut runtime);
        assert!(labelled(&runtime, dialog), "{dialog}");
        let listed = asked(&runtime, "filesystem.browse").pop();
        assert_eq!(listed.expect("a listing").1, json!({"partialPath": "~/"}));
        enter_text(&mut runtime, "code/tower");
        runtime.key(KeyEvent::from(Key::Enter));
        // Once, however often it is pressed.
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        let sent = asked(&runtime, MOVE);
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].1,
            json!({"threadId": "t1", "target": {"type": kind, "path": "~/code/tower"}})
        );
        // The dialog stays with a refusal, and the words that were typed with it.
        let refused = Refusal {
            tag: "OrchestrationDispatchCommandError".to_owned(),
            text: "That folder does not exist.".to_owned(),
        };
        moved(&mut runtime, Err(refused));
        assert!(runtime.find("add-error").is_some());
        runtime.click("add-submit");
        settle(&mut runtime);
        moved(&mut runtime, Ok(json!({})));
        assert!(runtime.find("add-dialog").is_none());
        assert_eq!(toasted(&runtime), toast(done, ""));
    }
}

#[test]
fn a_thread_goes_on_without_its_project_once_that_is_confirmed() {
    let mut runtime = scene("folder-missing");
    runtime.click("leave-project");
    settle(&mut runtime);
    assert!(labelled(&runtime, "Continue without project"));
    assert!(runtime.find("move-list").is_none(), "nothing to choose");
    assert!(asked(&runtime, MOVE).is_empty());
    runtime.click("move-confirm");
    settle(&mut runtime);
    let sent = asked(&runtime, MOVE);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1,
        json!({"threadId": "t1", "target": {"type": "scratch"}})
    );
    moved(&mut runtime, Ok(json!({})));
    assert!(runtime.find("move-dialog").is_none());
}

#[test]
fn a_thread_that_cannot_be_moved_only_checks_again() {
    let mut runtime = scene("folder-missing");
    assert!(runtime.find("choose-folder").is_some());
    // A side chat stays in the project of its thread, but can have another folder.
    told(&mut runtime, |_, row| row.menu.movable = false);
    assert!(runtime.find("choose-folder").is_some());
    assert!(runtime.find("leave-project").is_none());
    told(&mut runtime, |_, row| {
        row.menu.movable = false;
        row.menu.refolds = false;
    });
    assert!(runtime.find("check-folder").is_some());
    assert!(runtime.find("choose-folder").is_none());
    assert!(runtime.find("leave-project").is_none());
}

#[test]
fn a_session_that_may_only_read_is_offered_no_other_folder() {
    let mut runtime = scene("folder-missing");
    crate::starts::permits(&mut runtime, &["orchestration:read"]);
    assert!(runtime.find("check-folder").is_some());
    assert!(runtime.find("choose-folder").is_none());
    assert!(runtime.find("leave-project").is_none());
}

#[test]
fn a_folder_marked_before_the_settings_arrive_stays_marked() {
    let mut runtime = scene("folder-missing");
    runtime.click("choose-folder");
    settle(&mut runtime);
    let told = |runtime: &mut Runtime<App>, method: &str, said: Value| {
        let (number, _) = asked(runtime, method).pop().expect("a question");
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the screen");
            let answer = Ok(said.clone());
            main.heard(Event::Answered { number, answer });
        });
        settle(runtime);
    };
    let entries = json!([{"name": "code", "fullPath": "/home/keeper/code"}]);
    let listed = json!({"parentPath": "/home/keeper/", "entries": entries});
    told(&mut runtime, "filesystem.browse", listed);
    runtime.key(KeyEvent::from(Key::Down));
    settle(&mut runtime);
    told(&mut runtime, "server.getConfig", json!({"settings": {}}));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(asked(&runtime, MOVE).is_empty(), "home is not taken");
    let into = asked(&runtime, "filesystem.browse").pop();
    assert_eq!(
        into.expect("a listing").1,
        json!({"partialPath": "~/code/"})
    );
}

#[test]
fn a_thread_that_cannot_be_read_says_that_its_folder_is_gone_too() {
    let mut runtime = scene("folder-missing");
    told(&mut runtime, |view, _| {
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        thread.loaded = false;
        thread.items = Arc::default();
        thread.problem = Some("This thread cannot be read.".to_owned());
        view.thread = Some(Arc::new(thread));
    });
    assert!(runtime.find("hint").is_some());
    assert!(runtime.find("check-folder").is_some());
}
