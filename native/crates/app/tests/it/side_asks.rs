//! What asks in a side chat is what asks in the thread: the same choices, the field for an answer of
//! one's own, the button that goes on. And who answers with the keyboard keeps it in the side chat.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Action;

use crate::forks::side_faults::{asked, badge, hear, item, open_aside, request, waits};
use crate::window::{actions, main_of};
use crate::{enter_text, scene, scene_in, settle};

const ASIDE: &str = "thread-aside";
const FIELD: &str = "side-field-thread-aside";

fn found(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| !one.exiting && one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

/// With time before it, so that it is not the second of two presses.
fn stroke(runtime: &mut Runtime<App>, key: Key) {
    runtime.frame(1.0);
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn goes_to(runtime: &mut Runtime<App>, key: &'static str) {
    runtime.update(move |_, tx| tx.focus(key, true));
    settle(runtime);
    assert_eq!(held(runtime).as_deref(), Some(key));
}

fn typed(runtime: &Runtime<App>) -> String {
    let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
    chat.field.text.clone()
}

fn index(runtime: &Runtime<App>) -> usize {
    let asked = main_of(runtime).side_asked(ASIDE);
    asked.expect("a question").1.index
}

fn two() -> Value {
    asked(&[("station", ["Fog", "Tides"]), ("time", ["Day", "Night"])])
}

fn asking(items: &[Value], requests: &Value) -> Runtime<App> {
    let mut runtime = scene("tools");
    open_aside(&mut runtime);
    hear(&mut runtime, items, requests);
    runtime
}

/// What is in the element of this key, by what each is, without the words.
fn made_of(runtime: &Runtime<App>, key: &str) -> Vec<(String, [f32; 2])> {
    let one = found(runtime, key);
    let inside = format!("{}/", one.path);
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.starts_with(&inside) && one.text.is_none())
        .filter(|one| one.rect[2] <= 16.0)
        .map(|one| (one.role.to_string(), [one.rect[2], one.rect[3]]))
        .collect()
}

#[test]
fn a_choice_has_the_same_mark_and_says_its_key_as_in_the_thread() {
    let thread = scene("question");
    let mut side = asking(&[two()], &waits());
    goes_to(&mut side, "side-choice:0");
    let marks = made_of(&thread, "choice:0");
    assert!(!marks.is_empty(), "a choice of the thread has a ring");
    assert_eq!(made_of(&side, "side-choice:0"), marks);
    assert_eq!(badge(&side, "side-choice:1").as_deref(), Some("2"));
    let high = |runtime: &Runtime<App>, key: &str| found(runtime, key).rect[3];
    assert_eq!(high(&side, "side-answer"), high(&thread, "answer"));
}

#[test]
fn the_question_is_as_wide_as_the_field_and_the_field_is_its_answer() {
    for wide in [1_280.0, 400.0] {
        let mut runtime = scene_in("tools", (wide, 800.0), || talia_native::scenes::NOW);
        open_aside(&mut runtime);
        hear(&mut runtime, &[two()], &waits());
        let card = found(&runtime, "side-question").rect;
        let field = found(&runtime, FIELD);
        let box_ = { runtime.elements().into_iter() }
            .filter(|one| field.path.starts_with(&format!("{}/", one.path)))
            .filter(|one| {
                let key = one.key.as_deref().unwrap_or_default();
                key.starts_with("side-composer:")
            })
            .map(|one| one.rect)
            .next()
            .expect("the field's box");
        assert!((card[0] - box_[0]).abs() < 0.5, "{wide}: {card:?} {box_:?}");
        assert!((card[2] - box_[2]).abs() < 0.5, "{wide}: {card:?} {box_:?}");
        assert!(card[1] + card[3] <= box_[1], "{wide}: {card:?} {box_:?}");
        assert_eq!(field.accessible_name.as_deref(), Some("Your answer"));
        // What goes on stands in the field's box.
        for key in ["side-answer", "side-attach"] {
            let one = found(&runtime, key).rect;
            assert!(
                one[0] >= box_[0] && one[0] + one[2] <= box_[0] + box_[2],
                "{wide}: {key}"
            );
            assert!(
                one[1] >= box_[1] && one[1] + one[3] <= box_[1] + box_[3],
                "{wide}: {key}"
            );
        }
    }
}

#[test]
fn who_answers_with_the_keyboard_keeps_it_in_the_side_chat() {
    let mut runtime = asking(&[two()], &waits());
    goes_to(&mut runtime, FIELD);
    enter_text(&mut runtime, "Rain");
    goes_to(&mut runtime, "side-answer");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(index(&runtime), 1);
    assert_eq!(held(&runtime).as_deref(), Some("side-answer"));
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));

    // The way back is gone at the first question, and the keyboard is at its choices.
    goes_to(&mut runtime, "side-previous");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(index(&runtime), 0);
    assert_eq!(held(&runtime).as_deref(), Some("side-choice:0"));

    // A digit chooses here, not in the thread.
    stroke(&mut runtime, Key::Text("2".to_owned()));
    let answer = main_of(&runtime).side_asked(ASIDE).expect("a question").3;
    assert_eq!(answer.selected, ["Tides"]);
}

/// The last answer, or the approval, is gone: what is typed next is the side chat's.
#[test]
fn after_the_answer_the_keyboard_is_in_the_side_chats_field() {
    let one = asked(&[("station", ["Fog", "Tides"])]);
    let run = json!({"requestId": "may", "requestKind": "command", "prompt": "make"});
    let run = item("may", "approval_request", run);
    let pending = json!([request("may", "command", "pending")]);
    for (items, requests, button) in [(one, waits(), "side-answer"), (run, pending, "approve")] {
        let mut runtime = asking(&[items], &requests);
        if button == "side-answer" {
            goes_to(&mut runtime, FIELD);
            enter_text(&mut runtime, "Rain");
        }
        goes_to(&mut runtime, button);
        stroke(&mut runtime, Key::Enter);
        let sent = |runtime: &Runtime<App>| {
            let sent = actions(runtime).iter().filter(|one| {
                matches!(
                    one,
                    Action::Answer { .. } | Action::Decide { .. } | Action::Send { .. }
                )
            });
            sent.count()
        };
        assert_eq!(sent(&runtime), 1, "{button}");
        hear(&mut runtime, &[], &json!([]));
        assert_eq!(held(&runtime).as_deref(), Some(FIELD), "{button}");
        // The second of two presses sends nothing.
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!(sent(&runtime), 1, "{button}");
        enter_text(&mut runtime, "And then?");
        assert_eq!(typed(&runtime), "And then?", "{button}");
    }
}

/// Somebody who is elsewhere by then stays there.
#[test]
fn an_answer_takes_no_keyboard_from_the_thread() {
    let mut runtime = asking(&[asked(&[("station", ["Fog", "Tides"])])], &waits());
    runtime.click("message");
    settle(&mut runtime);
    let caret = held(&runtime);
    runtime.frame(1.0);
    runtime.click("side-choice:0");
    settle(&mut runtime);
    runtime.frame(1.0);
    runtime.click("side-answer");
    settle(&mut runtime);
    hear(&mut runtime, &[], &json!([]));
    assert_eq!(held(&runtime), caret);
}

#[test]
fn the_two_answers_of_an_approval_are_equally_wide() {
    let run = json!({"requestId": "may", "requestKind": "command", "prompt": "make"});
    let pending = json!([request("may", "command", "pending")]);
    let runtime = asking(&[item("may", "approval_request", run)], &pending);
    let wide = |key| found(&runtime, key).rect[2];
    assert!((wide("decline") - wide("approve")).abs() < 0.5);
    let card = { runtime.elements().into_iter() }
        .find(|one| one.path.ends_with("/approval"))
        .expect("the card");
    assert!(wide("decline") > card.rect[2] / 3.0);
}
