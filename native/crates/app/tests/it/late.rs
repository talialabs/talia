//! What an opened step says when the rest of it does not come: why, with a way to try again.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::connection::State as Connection;
use talia_native_client::output::Detail;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::forks::side_faults::{ASIDE, hear, item, side_scene};
use crate::window::actions;
use crate::{scene, scene_in, settle};

const THOUGHT: &str = "Couldn't load the rest of this thought: The database is locked";
const OUTPUT: &str = "Couldn't load output: The database is locked";
const AWAY: &str = "Not connected. The rest of this thought loads when the connection is back.";

/// A window in which all of the thread is seen, which stands at its end.
fn tall(name: &str) -> Runtime<App> {
    scene_in(name, (1360.0, 2000.0), || scenes::NOW)
}

fn with_words(runtime: &Runtime<App>, words: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.text.as_deref().is_some_and(|text| text.contains(words)))
}

fn labelled(runtime: &Runtime<App>, label: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.label.as_deref() == Some(label))
}

fn opened(runtime: &Runtime<App>) -> Vec<String> {
    let opened = actions(runtime).iter().filter_map(|action| match action {
        Action::Details { item, open: true } => Some(item.clone()),
        _ => None,
    });
    opened.collect()
}

#[test]
fn a_thought_and_an_output_that_do_not_come_say_why_and_are_tried_again() {
    let mut runtime = tall("late-failed");
    for (words, label, step) in [
        (THOUGHT, "Retry loading the rest of this thought", "thought"),
        (OUTPUT, "Retry loading output", "run-tests"),
    ] {
        assert!(with_words(&runtime, words).is_some(), "{words}");
        let before = opened(&runtime).len();
        let retry = labelled(&runtime, label).expect(label);
        runtime.click(&retry.path);
        settle(&mut runtime);
        assert_eq!(opened(&runtime)[before..], [step.to_owned()]);

        runtime.focus_by_role("button", label);
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!(opened(&runtime)[before..], [step, step].map(str::to_owned));
    }
}

/// The answer comes when it comes: the thought that was pressed stays where it is under the eyes.
#[test]
fn the_line_that_says_why_does_not_move_what_was_opened() {
    let mut runtime = scene("late-failed");
    let give = |runtime: &mut Runtime<App>, detail: Detail| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.details = Arc::new([("thought".to_owned(), Arc::new(detail))].into());
            main.show_at_once(view);
        });
        settle(runtime);
    };
    give(&mut runtime, Detail::loading());
    assert!(with_words(&runtime, THOUGHT).is_none());
    // The thread stands at its end, with the thought over the window.
    runtime.wheel(270.0, 300.0, 600.0);
    settle(&mut runtime);
    let [x, y, ..] = labelled(&runtime, "Thought").expect("the thought").rect;
    // Closed and opened. Not with `click`, which takes the thread back to its end first.
    for _ in 0..2 {
        runtime.pointer_move(x + 20.0, y + 12.0);
        runtime.pointer_down(x + 20.0, y + 12.0);
        runtime.pointer_up(x + 20.0, y + 12.0);
        settle(&mut runtime);
    }
    let before = labelled(&runtime, "Thought").expect("the thought").rect[1];
    assert!((44.0..700.0).contains(&before), "it is seen: {before}");
    give(
        &mut runtime,
        Detail::failed("The database is locked".to_owned()),
    );
    assert!(with_words(&runtime, THOUGHT).is_some());
    let after = labelled(&runtime, "Thought").expect("the thought").rect[1];
    assert!((before - after).abs() < 1.0, "{before} {after}");
}

#[test]
fn what_is_tried_again_still_says_why_and_is_not_asked_for_twice() {
    let mut runtime = tall("late-again");
    assert!(with_words(&runtime, THOUGHT).is_some());
    let before = opened(&runtime).len();
    let label = "Loading the rest of this thought again";
    let retry = labelled(&runtime, label).expect(label);
    runtime.click(&retry.path);
    settle(&mut runtime);
    assert_eq!(opened(&runtime).len(), before);
}

#[test]
fn without_a_connection_it_says_that_it_comes_by_itself() {
    let runtime = scene("late-away");
    assert!(with_words(&runtime, AWAY).is_some());
    assert!(with_words(&runtime, "The output loads when the connection is back.").is_some());
    assert!(with_words(&runtime, "Couldn't load").is_none());
    assert!(labelled(&runtime, "Retry loading the rest of this thought").is_none());
}

/// It may be one that no connection helps.
#[test]
fn what_had_failed_keeps_its_reason_without_a_connection() {
    let runtime = scene("late-failed-away");
    let again = "by another program. It is tried again when the connection is back.";
    for words in [THOUGHT, OUTPUT] {
        let line = with_words(&runtime, words).and_then(|one| one.text);
        assert!(line.expect(words).ends_with(again));
    }
    assert!(labelled(&runtime, "Retry loading the rest of this thought").is_none());
}

#[test]
fn it_is_read_whole_in_a_window_400_wide() {
    for (name, words) in [("late-failed", THOUGHT), ("late-away", AWAY)] {
        let runtime = scene_in(name, (400.0, 900.0), || scenes::NOW);
        let found = with_words(&runtime, words).expect(name);
        let [x, _, width, _] = found.rect;
        assert!(x >= 0.0 && x + width <= 400.0, "{name}: {:?}", found.rect);
    }
    let runtime = scene_in("late-failed", (400.0, 900.0), || scenes::NOW);
    let retry = labelled(&runtime, "Retry loading the rest of this thought").expect("Retry");
    assert!(retry.rect[0] + retry.rect[2] <= 400.0, "{:?}", retry.rect);
}

fn asked(runtime: &Runtime<App>) -> Vec<u64> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.getTurnItem" => {
            assert_eq!(call.payload["threadId"], ASIDE);
            assert_eq!(call.payload["itemId"], "aside-thought");
            Some(*number)
        }
        _ => None,
    });
    asked.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn connection(runtime: &mut Runtime<App>, connection: Connection) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The name of what has the keyboard.
fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.label)
}

/// A side chat with a thought of which the server sent the beginning, opened.
fn opened_aside() -> Runtime<App> {
    let mut runtime = side_scene("tools");
    connection(&mut runtime, Connection::Connected { failures: 0 });
    let more = json!({"text": "First the boats…", "textOmitted": true, "streaming": false,
        "status": "completed"});
    hear(
        &mut runtime,
        &[item("aside-thought", "reasoning", more)],
        &json!([]),
    );
    for key in ["group:aside-thought", "aside-thought"] {
        runtime.update(|app, _| app.main_mut().expect("the main screen").toggle(key));
        settle(&mut runtime);
    }
    assert_eq!(asked(&runtime).len(), 1);
    runtime
}

/// After the computer slept the client tells of the new connection first, and then that it gave up
/// what was asked before.
#[test]
fn what_was_lost_before_this_connection_is_asked_for_once_more() {
    let lost = || {
        Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The server did not confirm it in time.".to_owned(),
        })
    };
    let mut runtime = opened_aside();
    let number = asked(&runtime)[0];
    answer(&mut runtime, number, lost());
    assert_eq!(asked(&runtime).len(), 2);
    assert!(with_words(&runtime, "Couldn't load").is_none());
    let number = asked(&runtime)[1];
    answer(&mut runtime, number, lost());
    assert_eq!(asked(&runtime).len(), 2, "once");
    assert!(with_words(&runtime, "did not confirm it in time.").is_some());
}

#[test]
fn in_a_side_chat_retry_asks_again_and_so_does_the_next_connection() {
    let locked = || {
        Err(Refusal {
            tag: "OrchestrationV2GetThreadProjectionError".to_owned(),
            text: "The database is locked".to_owned(),
        })
    };
    let mut runtime = opened_aside();
    assert!(with_words(&runtime, "Couldn't load").is_none());
    let number = asked(&runtime)[0];
    answer(&mut runtime, number, locked());
    assert!(with_words(&runtime, THOUGHT).is_some());
    assert_eq!(asked(&runtime).len(), 1, "not by itself");

    let retry = labelled(&runtime, "Retry loading the rest of this thought").expect("Retry");
    runtime.click(&retry.path);
    settle(&mut runtime);
    assert_eq!(asked(&runtime).len(), 2);
    assert!(with_words(&runtime, THOUGHT).is_some(), "until the answer");
    let number = asked(&runtime)[1];
    answer(&mut runtime, number, locked());

    let reason = "The server cannot be reached".into();
    let waiting = Connection::Waiting {
        failures: 2,
        reason,
    };
    runtime.focus_by_role("button", "Retry loading the rest of this thought");
    settle(&mut runtime);
    connection(&mut runtime, waiting);
    let away = "database is locked. It is tried again when the connection is back.";
    assert!(with_words(&runtime, away).is_some());
    // The button went, and the keyboard is on the line of the thought.
    assert_eq!(held(&runtime).as_deref(), Some("Thought"));
    assert_eq!(asked(&runtime).len(), 2);
    connection(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(asked(&runtime).len(), 3);
    let whole = json!({"item": item("aside-thought", "reasoning",
        json!({"text": "First the boats, then the nets.", "status": "completed"}))});
    let number = asked(&runtime)[2];
    runtime.focus_by_role("button", "Loading the rest of this thought again");
    settle(&mut runtime);
    answer(&mut runtime, number, Ok(whole));
    assert_eq!(held(&runtime).as_deref(), Some("Thought"));
    assert!(with_words(&runtime, "then the nets.").is_some());
    assert!(with_words(&runtime, "Couldn't load").is_none());
}
