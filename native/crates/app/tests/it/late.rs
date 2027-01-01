//! What an opened step says when the rest of it does not come: why, with a way to try again.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event, Refusal};

use crate::forks::side_faults::{ASIDE, hear, item, side_scene};
use crate::window::actions;
use crate::{scene, scene_in, settle};

const THOUGHT: &str = "Couldn't load the rest of this thought: The database is locked";
const OUTPUT: &str = "Couldn't load output: The database is locked";
const AWAY: &str = "Not connected. The rest of this thought loads when the connection is back.";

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
    let mut runtime = scene("late-failed");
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

#[test]
fn what_is_tried_again_still_says_why_and_is_not_asked_for_twice() {
    let mut runtime = scene("late-again");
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

#[test]
fn in_a_side_chat_retry_asks_again_and_so_does_the_next_connection() {
    let locked = || {
        Err(Refusal {
            tag: "OrchestrationGetTurnItemError".to_owned(),
            text: "The database is locked".to_owned(),
        })
    };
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
    connection(&mut runtime, waiting);
    assert!(with_words(&runtime, AWAY).is_some());
    assert_eq!(asked(&runtime).len(), 2);
    connection(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(asked(&runtime).len(), 3);
    let whole = json!({"item": item("aside-thought", "reasoning",
        json!({"text": "First the boats, then the nets.", "status": "completed"}))});
    let number = asked(&runtime)[2];
    answer(&mut runtime, number, Ok(whole));
    assert!(with_words(&runtime, "then the nets.").is_some());
    assert!(with_words(&runtime, "Couldn't load").is_none());
}
