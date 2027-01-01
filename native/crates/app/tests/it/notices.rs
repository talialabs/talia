//! Messages over the window wherever the user is.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use rune::{ElementInfo, Env, Key, KeyEvent, Runtime, clipboard};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::notices::Notice;
use talia_native::app::settings::Page;
use talia_native::issues_scenes;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Action;
use talia_native_client::News;
use talia_native_client::Refusal;
use talia_native_client::Store;
use talia_native_client::alerts::Facts;
use talia_native_client::client::Event;
use talia_native_client::send::Outgoing;
use talia_native_client::shell::ThreadState;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::time::Millis;
use talia_native_client::wire::Thread;

use crate::commits;
use crate::window::{actions, toast, toasted};
use crate::{FRAME, settle};

thread_local! {
    /// What the app's clock says; each test has its own thread.
    static NOW: Cell<Millis> = const { Cell::new(scenes::NOW) };
}

fn clock() -> Millis {
    NOW.get()
}

/// The thread of a scene, with a clock that the test turns.
fn window() -> Runtime<App> {
    NOW.set(scenes::NOW);
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), clock);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "tools")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

/// Time goes by, and the window looks at its clock as when woken.
fn pass(runtime: &mut Runtime<App>, millis: Millis) {
    NOW.set(NOW.get() + millis);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    settle(runtime);
}

fn say(runtime: &mut Runtime<App>, notice: Notice) -> u64 {
    let id = runtime.state.main_mut().expect("a window").notify(notice);
    pass(runtime, 0);
    id
}

fn keyed(runtime: &Runtime<App>, path: &str) -> Option<ElementInfo> {
    let end = format!("/{path}");
    { runtime.elements().into_iter() }.find(|element| element.path.ends_with(&end))
}

fn keyed_by(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

fn labels(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|element| {
            element.path.contains("/notices/")
                && element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("notice-"))
        })
        .filter_map(|element| element.label)
        .collect()
}

#[test]
fn an_error_while_settings_is_open_is_seen_and_copied() {
    let mut runtime = window();
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    runtime
        .state
        .main_mut()
        .expect("a window")
        .open_settings(Page::Appearance);
    pass(&mut runtime, 0);
    say(
        &mut runtime,
        Notice::error("Failed to remove project").text("The project has threads."),
    );
    let card = keyed(&runtime, "notice-1").expect("the message");
    assert_eq!(card.role, "alert");
    runtime.click("notice-1/content/copy");
    pass(&mut runtime, 0);
    assert_eq!(&*board.text().expect("copied"), "The project has threads.");
    let copy = keyed(&runtime, "notice-1/content/copy").expect("the button");
    assert_eq!(copy.label.as_deref(), Some("Copied error"));
    runtime.click("notice-1/close");
    pass(&mut runtime, 0);
    assert!(keyed(&runtime, "notice-1").is_none());
    // Settings is still there: the press did not count as one beside its dialog.
    assert!(keyed(&runtime, "settings").is_some());
}

/// What a dialog asks can be read whole. What stood there before it is not lost meanwhile, and what
/// came of the dialog itself is seen and can be pressed.
#[test]
fn a_dialog_puts_the_messages_before_it_aside_and_not_those_that_come_while_it_is_open() {
    let mut runtime = window();
    say(&mut runtime, Notice::success("Saved"));
    let clone = say(&mut runtime, Notice::loading("Cloning…"));
    pass(&mut runtime, 4_000);
    assert_eq!(labels(&runtime), ["Cloning…"]);
    let main = runtime.state.main_mut().expect("a window");
    main.open_snooze_form("t1", NOW.get());
    pass(&mut runtime, 0);
    assert!(keyed_by(&runtime, "snooze-dialog").role == "dialog");
    assert!(labels(&runtime).is_empty(), "{:?}", labels(&runtime));
    pass(&mut runtime, 60_000);

    // That it goes on is no news. What came of it is.
    let main = runtime.state.main_mut().expect("a window");
    main.replace_notice(clone, Notice::loading("Cloning… 40%"));
    pass(&mut runtime, 0);
    assert!(labels(&runtime).is_empty());
    let error = say(&mut runtime, Notice::error("Failed to snooze thread"));
    assert_eq!(labels(&runtime), ["Failed to snooze thread"]);
    runtime.click(&format!("notice-{error}/close"));
    pass(&mut runtime, 0);
    assert!(labels(&runtime).is_empty());
    keyed_by(&runtime, "snooze-dialog");
    // No time runs for a message that comes to where the pointer rests.
    runtime.pointer_move(5.0, 800.0);
    let main = runtime.state.main_mut().expect("a window");
    main.replace_notice(clone, Notice::success("Cloned"));
    pass(&mut runtime, 0);
    assert_eq!(labels(&runtime), ["Cloned"]);
    pass(&mut runtime, 5_000);
    assert!(labels(&runtime).is_empty());

    runtime.key(KeyEvent::from(Key::Escape));
    pass(&mut runtime, 0);
    // The second that was left of its five.
    assert_eq!(labels(&runtime), ["Saved"]);
    pass(&mut runtime, 999);
    assert_eq!(labels(&runtime), ["Saved"]);
    pass(&mut runtime, 1);
    assert!(labels(&runtime).is_empty());
}

#[test]
fn a_dialog_over_a_dialog_puts_aside_what_came_over_the_first() {
    NOW.set(scenes::NOW);
    let mut runtime = crate::scene_in("shortcut-sheet", SIZE, clock);
    say(&mut runtime, Notice::error("Failed to rename thread"));
    assert_eq!(labels(&runtime), ["Failed to rename thread"]);
    let main = runtime.state.main_mut().expect("a window");
    main.open_snooze_form("t1", NOW.get());
    pass(&mut runtime, 0);
    assert!(labels(&runtime).is_empty());
    say(&mut runtime, Notice::error("Failed to snooze thread"));
    assert_eq!(labels(&runtime), ["Failed to snooze thread"]);
    let main = runtime.state.main_mut().expect("a window");
    main.close_snooze_form();
    pass(&mut runtime, 0);
    keyed_by(&runtime, "shortcut-sheet");
    assert!(keyed(&runtime, "notice-1").is_some() && keyed(&runtime, "notice-2").is_some());
}

/// As the next question of SSH does: as many are open as before, and it can be read whole too.
#[test]
fn a_dialog_in_the_place_of_another_puts_aside_what_came_over_that_one() {
    NOW.set(scenes::NOW);
    let mut runtime = crate::scene_in("shortcut-sheet", SIZE, clock);
    say(&mut runtime, Notice::error("Failed to rename thread"));
    assert_eq!(labels(&runtime), ["Failed to rename thread"]);
    let main = runtime.state.main_mut().expect("a window");
    main.close_shortcut_sheet();
    main.open_snooze_form("t1", NOW.get());
    pass(&mut runtime, 0);
    keyed_by(&runtime, "snooze-dialog");
    assert!(labels(&runtime).is_empty());
    let main = runtime.state.main_mut().expect("a window");
    main.close_snooze_form();
    pass(&mut runtime, 0);
    assert_eq!(labels(&runtime), ["Failed to rename thread"]);
}

#[test]
fn a_message_goes_after_five_seconds_but_not_under_the_pointer() {
    let mut runtime = window();
    say(&mut runtime, Notice::success("Saved"));
    pass(&mut runtime, 4_000);
    assert!(keyed(&runtime, "notice-1").is_some());
    let rect = keyed(&runtime, "notice-1").expect("there").rect;
    runtime.pointer_move(rect[0] + 20.0, rect[1] + rect[3] / 2.0);
    pass(&mut runtime, 0);
    pass(&mut runtime, 60_000);
    assert!(keyed(&runtime, "notice-1").is_some());
    runtime.pointer_move(5.0, 800.0);
    pass(&mut runtime, 0);
    pass(&mut runtime, 999);
    assert!(keyed(&runtime, "notice-1").is_some());
    pass(&mut runtime, 1);
    assert!(keyed(&runtime, "notice-1").is_none());
}

/// "Review submitted" stands at the edge for its five seconds, over the header of the page: a
/// press there is the message's, and once it is closed the button takes it.
#[test]
fn a_message_over_the_header_of_a_pull_request_takes_the_press_until_it_is_closed() {
    NOW.set(scenes::NOW);
    let mut runtime = crate::scene_in("pull-description", (1100.0, SIZE.1), clock);
    let button = keyed_by(&runtime, "pull-more-actions").rect;
    let (x, y) = (button[0] + button[2] / 2.0, button[1] + button[3] / 2.0);
    let main = runtime.state.main_mut().expect("a window");
    main.notify(Notice::success("Review submitted").text("#7"));
    settle(&mut runtime);
    let [left, top, wide, high] = keyed_by(&runtime, "notice-1").rect;
    assert!(
        (left..left + wide).contains(&x) && (top..top + high).contains(&y),
        "the button {button:?}, the message {left} {top} {wide} {high}"
    );
    let press = |runtime: &mut Runtime<App>| {
        runtime.pointer_move(x, y);
        settle(runtime);
        runtime.pointer_down(x, y);
        runtime.frame(FRAME);
        runtime.pointer_up(x, y);
        settle(runtime);
    };
    press(&mut runtime);
    assert!(runtime.find("pull-open-host").is_none(), "pressed through");
    runtime.click("notice-1/close");
    settle(&mut runtime);
    // Its place is still its own for the second press of a double one.
    press(&mut runtime);
    assert!(runtime.find("pull-open-host").is_none(), "pressed through");
    pass(&mut runtime, 250);
    press(&mut runtime);
    assert!(
        runtime.find("pull-open-host").is_some(),
        "the menu is shown"
    );
}

#[test]
fn only_three_are_drawn_and_they_spread_out_under_the_pointer() {
    let mut runtime = window();
    for title in ["one", "two", "three", "four"] {
        say(&mut runtime, Notice::loading(title));
    }
    assert_eq!(labels(&runtime), ["four"]);
    assert!(keyed(&runtime, "notice-1").is_none());
    let front = keyed(&runtime, "notice-4").expect("the newest").rect;
    let behind = keyed(&runtime, "notice-3").expect("peeks out").rect;
    assert!(
        behind[1] > front[1] && behind[2] < front[2],
        "{behind:?} {front:?}"
    );
    runtime.pointer_move(front[0] + 20.0, front[1] + front[3] / 2.0);
    pass(&mut runtime, 0);
    assert_eq!(labels(&runtime), ["four", "three", "two"]);
    let second = keyed(&runtime, "notice-3").expect("spread out").rect;
    assert!(second[1] >= front[1] + front[3], "{second:?} {front:?}");
    // The oldest comes forward when one goes.
    runtime.click("notice-4/close");
    pass(&mut runtime, 0);
    assert_eq!(labels(&runtime), ["three", "two", "one"]);
}

#[test]
fn a_button_does_its_work_once_and_a_message_is_replaced_in_place() {
    let mut runtime = window();
    let pressed = Rc::new(Cell::new(0));
    let count = Rc::clone(&pressed);
    let id = say(
        &mut runtime,
        Notice::success("Thread archived").action("Undo", move |_| count.set(count.get() + 1)),
    );
    runtime.click("notice-1/content/words/actions/action");
    pass(&mut runtime, 0);
    assert_eq!(pressed.get(), 1);
    assert!(keyed(&runtime, "notice-1").is_none());
    assert_eq!(id, 1);
    let id = say(&mut runtime, Notice::loading("Cloning…"));
    pass(&mut runtime, 60_000);
    assert_eq!(labels(&runtime), ["Cloning…"]);
    runtime
        .state
        .main_mut()
        .expect("a window")
        .replace_notice(id, Notice::success("Cloned"));
    pass(&mut runtime, 0);
    assert_eq!(labels(&runtime), ["Cloned"]);
    pass(&mut runtime, 5_000);
    assert!(labels(&runtime).is_empty());
}

#[test]
fn a_message_of_a_thread_is_only_there_with_the_thread_and_keeps_its_time() {
    let mut runtime = window();
    let thread = runtime
        .state
        .main()
        .and_then(|main| main.thread_id().map(str::to_owned))
        .expect("a thread");
    say(
        &mut runtime,
        Notice::info("Of this thread").in_thread(thread),
    );
    say(&mut runtime, Notice::loading("Of the app"));
    assert!(keyed(&runtime, "notice-1").is_some());
    runtime
        .state
        .main_mut()
        .expect("a window")
        .open_settings(Page::Appearance);
    pass(&mut runtime, 0);
    pass(&mut runtime, 60_000);
    assert!(keyed(&runtime, "notice-1").is_none());
    assert_eq!(labels(&runtime), ["Of the app"]);
    runtime.state.main_mut().expect("a window").close_settings();
    pass(&mut runtime, 0);
    assert!(keyed(&runtime, "notice-1").is_some());
    pass(&mut runtime, 5_000);
    assert!(keyed(&runtime, "notice-1").is_none());
}

/// Takes the keyboard to the messages, as the key that goes around the window's areas does.
fn focus(runtime: &mut Runtime<App>) -> bool {
    let mut went = false;
    runtime.update(|app, tx| {
        went = app.main_mut().expect("a window").focus_notices(tx);
    });
    pass(runtime, 0);
    went
}

#[test]
fn a_message_waits_while_the_keyboard_is_on_it_and_escape_closes_it() {
    let mut runtime = window();
    assert!(!focus(&mut runtime));
    say(&mut runtime, Notice::success("one"));
    say(&mut runtime, Notice::success("two"));
    assert!(focus(&mut runtime));
    // All of them are spread out, as under the pointer.
    assert_eq!(labels(&runtime), ["two", "one"]);
    pass(&mut runtime, 60_000);
    assert_eq!(labels(&runtime), ["two", "one"]);
    runtime.key(KeyEvent::from(Key::Escape));
    pass(&mut runtime, 0);
    assert_eq!(labels(&runtime), ["one"]);
    // As in the web app, the keyboard goes on to the next one, which waits for it.
    pass(&mut runtime, 60_000);
    assert_eq!(labels(&runtime), ["one"]);
    runtime.key(KeyEvent::from(Key::Escape));
    pass(&mut runtime, 0);
    assert!(labels(&runtime).is_empty());
    // Nothing has the keyboard, so the time of the next one runs.
    say(&mut runtime, Notice::success("three"));
    pass(&mut runtime, 5_000);
    assert!(labels(&runtime).is_empty());
}

/// The server says this of a thread from now on.
fn says(runtime: &mut Runtime<App>, id: &str, state: ThreadState, mut facts: Value) {
    facts["id"] = id.into();
    let thread: Thread = serde_json::from_value(facts).expect("a thread");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = (shell.threads.iter_mut())
            .find(|row| row.id == thread.id)
            .expect("the thread");
        let row = Arc::make_mut(row);
        row.facts = Facts::of(&thread);
        row.state = state;
        main.show_at_once(view);
    });
    pass(runtime, 0);
}

fn running(run: &str) -> Value {
    json!({"status": "running", "latestRunId": run, "activityRunStatus": "running"})
}

fn completed(run: &str) -> Value {
    json!({"status": "completed", "latestRunId": run, "activityRunStatus": null})
}

fn heard(runtime: &mut Runtime<App>) -> Vec<String> {
    let said = runtime.take_announcements();
    said.into_iter().map(|(words, _)| words).collect()
}

#[test]
fn a_screen_reader_is_told_how_the_turns_go_and_the_window_is_named_after_the_thread() {
    let mut runtime = window();
    let main = runtime.state.main().expect("a window");
    let open = main.thread_id().expect("a thread").to_owned();
    let row = main.view.shell.thread(&open).expect("its row");
    let title = format!("{} / {}", row.project, row.title);
    let other = (main.view.shell.threads.iter())
        .find(|row| row.id != open && row.facts.run().0.is_none())
        .map(|row| (row.id.clone(), row.title.clone()))
        .expect("another thread");
    assert_eq!(runtime.window_title(), Some(title.as_str()));
    heard(&mut runtime);

    says(&mut runtime, &other.0, ThreadState::Working, running("r2"));
    says(&mut runtime, &open, ThreadState::Idle, completed("r8"));
    heard(&mut runtime);
    says(&mut runtime, &open, ThreadState::Working, running("r9"));
    assert_eq!(heard(&mut runtime), ["Working"]);
    says(&mut runtime, &open, ThreadState::Idle, completed("r9"));
    assert_eq!(heard(&mut runtime), ["Done"]);
    says(
        &mut runtime,
        &other.0,
        ThreadState::Completed,
        completed("r2"),
    );
    assert_eq!(heard(&mut runtime), [format!("Done: {}", other.1)]);

    runtime
        .state
        .main_mut()
        .expect("a window")
        .open_settings(Page::Appearance);
    pass(&mut runtime, 0);
    assert_eq!(runtime.window_title(), Some("talia"));
}

/// The server refuses to take what was written for `t1`.
fn not_sent(runtime: &mut Runtime<App>, reason: &str) {
    let reason = reason.to_owned();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("a window");
        main.heard(Event::NotSent {
            thread: "t1".into(),
            message: Outgoing::default(),
            reason,
            maybe_arrived: false,
        });
    });
    pass(runtime, 0);
}

#[test]
fn what_the_message_field_says_is_a_message_behind_settings_and_nowhere_twice() {
    let mut runtime = window();
    not_sent(&mut runtime, "Not connected.");
    assert!(labels(&runtime).is_empty(), "the field says it");
    runtime
        .state
        .main_mut()
        .expect("a window")
        .open_settings(Page::Appearance);
    pass(&mut runtime, 0);
    not_sent(&mut runtime, "The server is full.");
    assert_eq!(labels(&runtime), ["Not sent. The server is full."]);
    runtime.state.main_mut().expect("a window").close_settings();
    pass(&mut runtime, 0);
    assert!(labels(&runtime).is_empty());
    let main = runtime.state.main().expect("a window");
    assert_eq!(
        main.notice.as_deref(),
        Some("Not sent. The server is full.")
    );
}

/// The calls a scene's window has asked for.
fn dispatched(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.payload["type"].is_string() => {
                (call.payload["type"] != "thread.visit").then(|| (*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Does `action` to `thread` and has the server take it.
fn done(runtime: &mut Runtime<App>, thread: &str, action: RowAction) {
    runtime
        .state
        .main_mut()
        .expect("a window")
        .row_action(thread, action);
    pass(runtime, 0);
    taken(runtime);
}

/// The server takes the newest command.
fn taken(runtime: &mut Runtime<App>) {
    let number = dispatched(runtime).last().expect("a command").0;
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("a window");
        main.heard(Event::Answered {
            number,
            answer: Ok(json!({})),
        });
    });
    pass(runtime, 0);
}

fn types(runtime: &Runtime<App>) -> Vec<String> {
    { dispatched(runtime).into_iter() }
        .map(|(_, payload)| payload["type"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn settling_is_undone_from_the_sidebars_foot_for_five_seconds() {
    let mut runtime = window();
    let offer = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }
            .find(|element| element.key.as_deref() == Some("undo-notice"))
            .and_then(|element| element.label)
    };
    done(&mut runtime, "t4", RowAction::Settle);
    assert_eq!(offer(&runtime).as_deref(), Some("Settled 1 thread, Undo"));
    done(&mut runtime, "t3", RowAction::Settle);
    assert_eq!(offer(&runtime).as_deref(), Some("Settled 2 threads, Undo"));
    let before = types(&runtime).len();
    runtime.click("undo-last");
    pass(&mut runtime, 0);
    assert_eq!(offer(&runtime), None);
    assert_eq!(
        types(&runtime)[before..],
        ["thread.unsettle", "thread.unsettle"]
    );

    done(&mut runtime, "t4", RowAction::Settle);
    pass(&mut runtime, 4_999);
    assert!(offer(&runtime).is_some());
    pass(&mut runtime, 1);
    assert_eq!(offer(&runtime), None);

    // What is done to the thread afterwards ends the offer of what was done before.
    done(&mut runtime, "t4", RowAction::Settle);
    done(&mut runtime, "t4", RowAction::Unsettle);
    assert_eq!(offer(&runtime), None);
}

/// A page's foot has other buttons before the offer, and a press on it is not to be lost for that.
#[test]
fn the_undo_at_the_sidebars_foot_is_the_same_button_on_a_page() {
    let mut runtime = window();
    done(&mut runtime, "t4", RowAction::Settle);
    let place = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }
            .find(|element| element.key.as_deref() == Some("undo-last"))
            .map(|element| element.path)
    };
    let before = place(&runtime);
    assert!(before.is_some());
    assert!(runtime.find("page-back").is_none());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a window");
        main.open_page(talia_native::app::pages::Page::Issues);
    });
    pass(&mut runtime, 0);
    assert!(runtime.find("page-back").is_some(), "the foot of a page");
    assert_eq!(place(&runtime), before);
}

/// Beside "Undo" the word of what was done stands whole or not at all.
#[test]
fn no_word_is_cut_beside_undo_at_the_sidebars_foot() {
    let mut runtime = window();
    done(&mut runtime, "t4", RowAction::Settle);
    // The sidebar at its widest, then at its smallest.
    for (width, shown) in [(352.0, true), (208.0, false)] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a window");
            main.resize_list(width, SIZE.0);
        });
        pass(&mut runtime, 0);
        let elements = runtime.elements();
        let of = |key: &str| {
            let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
            found.unwrap_or_else(|| panic!("no {key}"))
        };
        let (word, undo) = (of("undo-summary"), of("undo-last"));
        assert!(!word.text_cut, "{width}: {:?}", word.rect);
        // Seen whole, or cut away whole.
        let [.., seen_width, seen_height] = word.visible;
        if shown {
            assert_eq!(word.visible, word.rect, "{width}");
        } else {
            assert!(
                seen_width * seen_height == 0.0,
                "{width}: {:?}",
                word.visible
            );
        }
        assert_eq!(undo.visible, undo.rect, "{width}");
    }
}

#[test]
fn undoing_the_archiving_of_the_open_thread_opens_it_again() {
    let mut runtime = window();
    done(&mut runtime, "t1", RowAction::Archive);
    let open = runtime.state.main().expect("a window").thread_id();
    assert_ne!(open, Some("t1"));
    runtime.click("undo-last");
    pass(&mut runtime, 0);
    assert_eq!(types(&runtime).last().expect("sent"), "thread.unarchive");
    taken(&mut runtime);
    let open = runtime.state.main().expect("a window").thread_id();
    assert_eq!(open, Some("t1"));
}

/// The calls of a method that were asked for.
fn calls(runtime: &Runtime<App>, method: &str) -> usize {
    { actions(runtime).iter() }
        .filter(|action| matches!(action, Action::Call { call, .. } if call.method == method))
        .count()
}

#[test]
fn a_clone_is_told_over_the_window_and_answered_there() {
    let mut runtime = window();
    let main = runtime.state.main().expect("a window");
    let project = main.thread_row().expect("open").project_id.clone();
    let hear = |runtime: &mut Runtime<App>, phase: &str, why: Option<&str>| {
        let list = json!([{"projectId": project, "destinationPath": "/home/keeper/code/lighthouse",
            "repository": {"nameWithOwner": "keeper/lighthouse"}, "phase": phase,
            "stage": "receiving", "percent": 42, "detail": null, "error": why, "startedAt": 1}]);
        let main = runtime.state.main_mut().expect("a window");
        main.cloned(&[list]);
        pass(runtime, 0);
    };
    let press = |runtime: &mut Runtime<App>, button: &str| {
        runtime.click(&format!("actions/{button}"));
        pass(runtime, 0);
    };

    hear(&mut runtime, "running", None);
    let said = toasted(&runtime).expect("a message").0;
    assert_eq!(said, "Cloning keeper/lighthouse");
    press(&mut runtime, "action");
    assert_eq!(calls(&runtime, "projectClone.cancel"), 1);

    hear(&mut runtime, "failed", Some("no network"));
    let failed = toast("Failed to clone keeper/lighthouse", "no network");
    assert_eq!(toasted(&runtime), failed);
    press(&mut runtime, "action");
    assert_eq!(calls(&runtime, "projectClone.retry"), 1);
    press(&mut runtime, "other");
    assert!(runtime.find("project-question").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    pass(&mut runtime, 0);

    hear(&mut runtime, "done", None);
    let done = toast("Cloned keeper/lighthouse", "/home/keeper/code/lighthouse");
    assert_eq!(toasted(&runtime), done);
    press(&mut runtime, "action");
    let main = runtime.state.main().expect("a window");
    let draft = main.new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, project);
    assert!(labels(&runtime).is_empty());
}

/// Where the word "Undo" has no room its icon stands for it, and where that has none, nothing.
#[test]
fn undo_is_an_icon_where_its_word_has_no_room() {
    let mut runtime = window();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a window");
        main.set_config(&json!({"settings": {"workflowsEnabled": true}}));
    });
    done(&mut runtime, "t4", RowAction::Settle);
    // The width of the sidebar, then whether the word and the icon are seen.
    for (width, word, sign) in [
        (352.0, true, false),
        (228.0, false, true),
        (208.0, false, false),
    ] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a window");
            main.resize_list(width, SIZE.0);
        });
        pass(&mut runtime, 0);
        let elements = runtime.elements();
        for (key, seen) in [("undo-word", word), ("undo-icon", sign)] {
            let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
            let one = found.unwrap_or_else(|| panic!("no {key}"));
            let [.., seen_width, seen_height] = one.visible;
            if seen {
                assert_eq!(one.visible, one.rect, "{width} {key}");
            } else {
                // Edges fall between pixels, and the drawn arrow stands a pixel inside its box.
                assert!(
                    seen_width < 1.0 || seen_height == 0.0,
                    "{width} {key}: {:?}",
                    one.visible
                );
            }
        }
    }
}

/// Time goes by, and the window hears it as from a timer: nobody pressed. It is not at rest yet.
fn by_itself(runtime: &mut Runtime<App>, millis: Millis) {
    NOW.set(NOW.get() + millis);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
}

fn after(runtime: &mut Runtime<App>, count: usize) {
    for _ in 0..count {
        runtime.frame(FRAME);
    }
}

fn message(runtime: &Runtime<App>, id: u64) -> Option<ElementInfo> {
    let key = format!("notice-{id}");
    { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(&key))
}

/// A message that a server or a timer brings comes from the window's edge, and goes back to it when
/// its time is over; what it says while it goes takes no press.
#[test]
fn a_message_slides_in_and_out_though_nobody_pressed() {
    let mut runtime = window();
    { runtime.state.main_mut().expect("a window") }.notify(Notice::info("The branch was deleted"));
    by_itself(&mut runtime, 0);
    after(&mut runtime, 1);
    let of = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }.find(|one| {
            one.key
                .as_deref()
                .is_some_and(|key| key.starts_with("notice-"))
        })
    };
    let edge = of(&runtime).expect("the message").rect;
    assert!(edge[0] + edge[2] > SIZE.0 + 100.0, "{edge:?}");
    // It is seen whole from the start.
    let seen = of(&runtime).expect("the message").opacity;
    assert!(seen > 0.99, "{seen}");
    after(&mut runtime, 5);
    let half = of(&runtime).expect("the message").rect;
    after(&mut runtime, 30);
    let rest = of(&runtime).expect("the message").rect;
    assert!(rest[0] + 10.0 < half[0] && half[0] < edge[0], "{half:?}");
    assert!(rest[0] + rest[2] < SIZE.0, "{rest:?}");
    settle(&mut runtime);

    by_itself(&mut runtime, 60_000);
    after(&mut runtime, 3);
    let leaves = of(&runtime).expect("the message that leaves");
    assert!(leaves.exiting, "{leaves:?}");
    // Also the last one goes out over the edge.
    assert!(leaves.rect[0] > rest[0] + 60.0, "{leaves:?}");
    assert!(leaves.opacity > 0.05 && leaves.opacity < 0.99, "{leaves:?}");
    settle(&mut runtime);
    assert!(of(&runtime).is_none());
}

#[test]
fn with_reduced_motion_a_message_does_not_slide() {
    let mut runtime = window();
    runtime.set_system_reduced_motion(true);
    runtime.frame(FRAME);
    let id = { runtime.state.main_mut().expect("a window") }.notify(Notice::info("Here"));
    by_itself(&mut runtime, 0);
    after(&mut runtime, 1);
    let at = message(&runtime, id).expect("the message").rect;
    settle(&mut runtime);
    assert_eq!(message(&runtime, id).expect("the message").rect, at);
}

/// A message that comes does not carry what stands beside it.
#[test]
fn what_is_written_stands_still_while_a_message_comes() {
    let mut runtime = window();
    let field = |runtime: &Runtime<App>| keyed_by(runtime, "message").rect;
    let stood = field(&runtime);
    { runtime.state.main_mut().expect("a window") }.notify(Notice::info("Here"));
    by_itself(&mut runtime, 0);
    for _ in 0..20 {
        runtime.frame(FRAME);
        assert_eq!(field(&runtime), stood);
    }
    settle(&mut runtime);
}

#[test]
fn the_offer_to_undo_fades_when_its_time_is_over() {
    let mut runtime = window();
    done(&mut runtime, "t4", RowAction::Settle);
    let offer = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some("undo-notice"))
    };
    let stood = offer(&runtime).expect("the offer").rect;
    by_itself(&mut runtime, 5_000);
    after(&mut runtime, 2);
    let goes = offer(&runtime).expect("the offer that fades");
    assert!(goes.exiting && goes.rect == stood, "{goes:?}");
    assert!(goes.opacity > 0.05 && goes.opacity < 0.95, "{goes:?}");
    // It takes no press any more.
    let before = types(&runtime).len();
    let (x, y) = (stood[0] + stood[2] - 10.0, stood[1] + stood[3] / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(types(&runtime).len(), before);
    assert!(offer(&runtime).is_none());
}

/// What T3 Code leaves on screen until it is closed (`timeout: 0`): a failed commit or push
/// (`GitActionsControl.tsx`, "Action failed").
#[test]
fn a_failed_commit_is_said_until_it_is_closed() {
    NOW.set(scenes::NOW);
    let mut runtime = crate::scene_timed("commit", clock);
    commits::click(&mut runtime, "commit-message");
    runtime.key(KeyEvent::from(Key::Text("Horn".to_owned())));
    settle(&mut runtime);
    commits::click(&mut runtime, "commit-submit");
    let (number, _) = commits::started(&runtime);
    let refusal = Refusal {
        tag: "GitCommandError".to_owned(),
        text: r#"{"detail":"A hook said no."}"#.to_owned(),
    };
    commits::hear(&mut runtime, number, News::Ended(Some(refusal)));
    pass(&mut runtime, 0);
    pass(&mut runtime, 3_600_000);
    assert_eq!(toasted(&runtime), toast("Commit failed", "A hook said no."));
    runtime.click("notice-1/close");
    pass(&mut runtime, 0);
    assert_eq!(toasted(&runtime), None);
}

/// "Pull failed" stays too; "Git initialization failed" has the usual five seconds.
#[test]
fn a_failed_pull_is_said_until_it_is_closed_and_a_failed_init_goes() {
    let no = |tag: &str| Refusal {
        tag: tag.to_owned(),
        text: r#"{"detail":"No route."}"#.to_owned(),
    };
    NOW.set(scenes::NOW);
    let mut runtime = crate::scene_timed("git", clock);
    let mut behind = commits::on_main(false, 0);
    behind["remote"]["behindCount"] = json!(2);
    commits::status(&mut runtime, behind);
    let main = runtime.state.main_mut().expect("a window");
    main.pull_in("/work/lighthouse");
    issues_scenes::answer(main, "vcs.pull", Err(no("GitCommandError")));
    pass(&mut runtime, 0);
    pass(&mut runtime, 3_600_000);
    let said = toasted(&runtime).expect("still said");
    assert_eq!(said.0, "Pull failed");
    // It is its thread's: it does not lie over the settings, and the thread has it again.
    let main = runtime.state.main_mut().expect("a window");
    main.open_settings(Page::Appearance);
    pass(&mut runtime, 0);
    assert!(keyed(&runtime, "notice-1").is_none());
    runtime.state.main_mut().expect("a window").close_settings();
    pass(&mut runtime, 0);
    assert!(keyed(&runtime, "notice-1").is_some());

    NOW.set(scenes::NOW);
    let mut runtime = crate::scene_timed("git", clock);
    runtime.update(|app, _| {
        let config = json!({"scratchWorkspaceRoot": "/home/keeper/scratch", "settings": {}});
        app.main_mut().expect("a window").set_config(&config);
    });
    commits::status(
        &mut runtime,
        json!({"_tag": "localUpdated", "local": {"isRepo": false}}),
    );
    commits::click(&mut runtime, "git-init");
    let main = runtime.state.main_mut().expect("a window");
    issues_scenes::answer(main, "vcs.init", Err(no("VcsProcessExitError")));
    pass(&mut runtime, 0);
    pass(&mut runtime, 4_999);
    let said = toasted(&runtime).expect("five seconds");
    assert_eq!(said.0, "Git initialization failed");
    pass(&mut runtime, 1);
    assert_eq!(toasted(&runtime), None);
}

/// What git did for a key is said over the window for ten seconds, as there
/// (`GIT_ACTION_SUCCESS_VISIBLE_MS`), also when it offers nothing further.
#[test]
fn what_git_did_for_a_key_is_said_for_ten_seconds() {
    NOW.set(scenes::NOW);
    let mut runtime = crate::scene_timed("git", clock);
    commits::status(&mut runtime, commits::on_main(true, 0));
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("a window");
        main.run_command("git.commitPush", 0, tx);
    });
    settle(&mut runtime);
    commits::click(&mut runtime, "question-continue");
    let (number, _) = commits::started(&runtime);
    let done = json!({"kind": "action_finished", "result": {
        "commit": {"status": "created"}, "branch": {"status": "skipped_not_requested"},
        "pr": {"status": "skipped_not_requested"}, "toast": {"title": "Pushed abc1234"}}});
    commits::hear(&mut runtime, number, News::Values(vec![done]));
    commits::hear(&mut runtime, number, News::Ended(None));
    pass(&mut runtime, 0);
    pass(&mut runtime, 9_999);
    let said = toasted(&runtime).expect("ten seconds");
    assert_eq!(said.0, "Pushed abc1234");
    pass(&mut runtime, 1);
    assert_eq!(toasted(&runtime), None);
}
