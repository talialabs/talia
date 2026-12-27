//! A second press of a key after one that answered an approval: nothing else is approved, declined,
//! skipped or answered, in the thread and in a side chat, whatever else waits there.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::forks::side_faults::{asked, hear, item, open_aside, request};
use crate::requests::{change, resolve};
use crate::window::{actions, main_of};
use crate::{scene, settle};

/// What was answered, by request.
pub(crate) fn sent(runtime: &Runtime<App>) -> Vec<String> {
    let sent = actions(runtime).iter().filter_map(|one| match one {
        Action::Decide { request, .. } => Some(format!("decided {request}")),
        Action::Dismiss { .. } => Some("skipped".to_owned()),
        Action::Answer { .. } => Some("answered".to_owned()),
        Action::Send { .. } => Some("sent".to_owned()),
        _ => None,
    });
    sent.collect()
}

fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).map(|one| one.path)
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// The approve buttons in the order of Tab.
fn approves(runtime: &Runtime<App>) -> Vec<String> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.key.as_deref() == Some("approve") && !one.exiting)
        .map(|one| one.path)
        .collect()
}

pub(crate) fn tab_to(runtime: &mut Runtime<App>, path: &str) {
    for _ in 0..200 {
        if held(runtime).as_deref() == Some(path) {
            return;
        }
        press(runtime, Key::Tab);
    }
    panic!("Tab does not reach {path}");
}

/// The thread's approval, and `more` below it.
pub(crate) fn beside(more: impl FnOnce(&Item) -> Item) -> Runtime<App> {
    let mut runtime = crate::scene_timed("approval", crate::goes_on);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let mut items: Vec<Arc<Item>> = thread.items.to_vec();
        let first = { items.iter() }
            .find(|one| matches!(&one.kind, Kind::Approval(approval) if approval.waiting.pending))
            .expect("an approval");
        items.push(Arc::new(more(first)));
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    runtime
}

pub(crate) fn another(first: &Item) -> Item {
    let mut other = first.clone();
    other.id = "second".to_owned();
    if let Kind::Approval(approval) = &mut other.kind {
        approval.request = "second".to_owned();
    }
    other
}

/// The question of its own scene.
fn question(_: &Item) -> Item {
    let runtime = scene("question");
    let thread = main_of(&runtime).view.thread.as_deref().expect("a thread");
    let mut items = thread.items.iter();
    let asks = items.find(|one| matches!(one.kind, Kind::Question(_)));
    (**asks.expect("a question")).clone()
}

pub(crate) fn aside(items: &[Value], requests: &Value) -> Runtime<App> {
    let mut runtime = scene("tools");
    open_aside(&mut runtime);
    hear(&mut runtime, items, requests);
    runtime
}

pub(crate) fn may(id: &str) -> Value {
    item(
        id,
        "approval_request",
        json!({"requestId": id, "requestKind": "command", "prompt": "make"}),
    )
}

/// Space on the approve button number `at`, then again at once and once more later.
fn twice(runtime: &mut Runtime<App>, at: usize, between: impl Fn(&mut Runtime<App>)) {
    let button = approves(runtime)[at].clone();
    tab_to(runtime, &button);
    assert!(sent(runtime).is_empty(), "{:?}", sent(runtime));
    press(runtime, Key::Text(" ".to_owned()));
    assert_eq!(sent(runtime).len(), 1, "the first press answers");
    press(runtime, Key::Text(" ".to_owned()));
    between(runtime);
    for key in [Key::Text(" ".to_owned()), Key::Enter] {
        crate::later(3.0);
        runtime.frame(3.0);
        settle(runtime);
        press(runtime, key);
    }
}

#[test]
fn a_second_press_approves_no_other_command() {
    for gone in [false, true] {
        let mut runtime = beside(another);
        // One is shown at a time.
        assert_eq!(approves(&runtime).len(), 1);
        twice(&mut runtime, 0, |runtime| {
            // The server has the answer, and the next one comes after a moment.
            if gone {
                change(runtime, "delete", resolve);
            }
        });
        let sent = sent(&runtime);
        assert_eq!(sent, ["decided delete"], "gone {gone}");
        assert_eq!(approves(&runtime).len(), 1, "the next one is there");
    }
}

#[test]
fn a_second_press_approves_no_other_command_of_a_side_chat() {
    let pending = json!([
        request("one", "command", "pending"),
        request("two", "command", "pending")
    ]);
    for at in [0, 1] {
        let mut runtime = aside(&[may("one"), may("two")], &pending);
        assert_eq!(approves(&runtime).len(), 2);
        twice(&mut runtime, at, |_| ());
        let sent = sent(&runtime);
        assert_eq!(sent.len(), 1, "card {at}: {sent:?}");
    }
}

#[test]
fn a_second_press_after_an_approval_leaves_a_question_alone() {
    let mut runtime = beside(question);
    twice(&mut runtime, 0, |_| ());
    assert_eq!(sent(&runtime).len(), 1, "{:?}", sent(&runtime));

    let pending = json!([
        request("one", "command", "pending"),
        request("ask", "user_input", "pending")
    ]);
    let which = asked(&[("station", ["Fog", "Tides"])]);
    let mut runtime = aside(&[may("one"), which], &pending);
    twice(&mut runtime, 0, |_| ());
    assert_eq!(sent(&runtime).len(), 1, "{:?}", sent(&runtime));
}

/// The keyboard is on the only approval's Approve when the card goes, answered here or on another
/// device: it is then on no button, and the presses that were on their way do nothing.
#[test]
fn the_last_card_hands_the_keyboard_to_no_button() {
    let mut wrong = Vec::new();
    for side in [false, true] {
        for here in [true, false] {
            let mut runtime = match side {
                true => aside(
                    &[may("one")],
                    &json!([request("one", "command", "pending")]),
                ),
                false => scene("approval"),
            };
            let button = approves(&runtime)[0].clone();
            tab_to(&mut runtime, &button);
            if here {
                press(&mut runtime, Key::Text(" ".to_owned()));
            }
            match side {
                true => hear(&mut runtime, &[], &json!([])),
                false => change(&mut runtime, "delete", resolve),
            }
            assert!(approves(&runtime).is_empty());
            let case = format!("side {side}, answered here {here}");
            let mut all = runtime.elements().into_iter();
            if let Some(on) = all.find(|one| one.focused && one.role != "textbox") {
                wrong.push(format!(
                    "{case}: the keyboard is on {} {}",
                    on.role, on.path
                ));
            }
            let before = actions(&runtime).len();
            press(&mut runtime, Key::Text(" ".to_owned()));
            press(&mut runtime, Key::Enter);
            if actions(&runtime).len() != before {
                let more = &actions(&runtime)[before..];
                wrong.push(format!("{case}: {more:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Who wants to approve both can: Tab goes to the next one, once it has come.
#[test]
fn both_are_approved_when_both_are_chosen() {
    let mut runtime = beside(another);
    for id in ["delete", "second"] {
        runtime.frame(1.0);
        let button = approves(&runtime)[0].clone();
        tab_to(&mut runtime, &button);
        press(&mut runtime, Key::Text(" ".to_owned()));
        change(&mut runtime, id, resolve);
        crate::later(1.3);
        runtime.frame(1.3);
        settle(&mut runtime);
    }
    assert_eq!(sent(&runtime).len(), 2, "{:?}", sent(&runtime));
}
