//! One press on a button that answers, when that button has only just come to where the pointer
//! rests (row 476): it answers nothing. Who moves the pointer onto the button, or finds it where it
//! has stood, is heard at once.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::thread::{Kind, ThreadView};

use crate::double_press::{has, middle, only_approvals, places, press, wait};
use crate::forks::side_faults::{ASIDE, asked, hear, request, waits};
use crate::no_second_approve::{another, aside, beside, may, sent};
use crate::window::main_of;
use crate::{scene, scene_in, settle};

type Make = fn() -> Runtime<App>;
type Change = fn(&mut Runtime<App>);

/// What is there before, what moves the buttons, the buttons, and which of those with the same
/// name.
type Way = (&'static str, Make, Change, &'static [&'static str]);

const APPROVALS: &[&str] = &["approve", "decline"];

/// The next card's button comes to just where the one of the answered card was.
const ABOVE: &str = "the approval above is answered";

/// Changes the open thread's items.
fn items(
    runtime: &mut Runtime<App>,
    change: impl Fn(&mut Vec<Arc<talia_native_client::thread::Item>>),
) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let mut items = thread.items.to_vec();
        change(&mut items);
        let items = items.into();
        view.thread = Some(Arc::new(ThreadView { items, ..thread }));
        main.show_at_once(view);
    });
}

/// The scene `name` without what waits in it.
fn without(name: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    items(&mut runtime, |items| {
        items.retain(|one| match &one.kind {
            Kind::Approval(approval) => !approval.waiting.pending,
            Kind::Question(question) => !question.waiting.pending,
            _ => true,
        });
    });
    settle(&mut runtime);
    runtime
}

/// And what waits in the scene `name` comes.
fn comes(runtime: &mut Runtime<App>, name: &str) {
    let whole = scene(name);
    let all = main_of(&whole).view.thread.as_deref().expect("a thread");
    items(runtime, |items| *items = all.items.to_vec());
}

/// The composer's or the card's list goes without a press.
fn escape(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Escape));
}

/// In a low window the conversation fills it, so what opens in the message field lifts the card.
fn low() -> Runtime<App> {
    scene_in("approval", (1360.0, 430.0), || scenes::NOW)
}

fn listed(mut runtime: Runtime<App>, list: &str) -> Runtime<App> {
    runtime.click(list);
    settle(&mut runtime);
    runtime
}

fn side(name: &str) -> Runtime<App> {
    let mut runtime = aside(&[], &json!([]));
    assert!(runtime.find(name).is_none());
    settle(&mut runtime);
    runtime
}

const WAYS: &[Way] = &[
    (
        "an approval comes",
        || without("approval"),
        |runtime| comes(runtime, "approval"),
        &["approve", "decline", "session"],
    ),
    (
        "a question comes",
        || without("question"),
        |runtime| comes(runtime, "question"),
        &["choice:0", "choice:1"],
    ),
    (
        "the list of More goes",
        || listed(scene("approval"), "more"),
        escape,
        APPROVALS,
    ),
    (
        "the composer's list goes",
        || listed(low(), "effort"),
        escape,
        APPROVALS,
    ),
    (
        "the composer's list comes",
        low,
        |runtime| {
            runtime.update(|app, _| {
                let main = app.main_mut().expect("a screen");
                main.open_menu(talia_native::field::Menu::Options);
            });
        },
        APPROVALS,
    ),
    (
        "a message comes",
        low,
        |runtime| {
            items(runtime, |items| {
                let words = items.iter().find(|one| one.id == "first-words");
                let mut words = (**words.expect("the first words")).clone();
                words.id = "more-words".to_owned();
                items.push(Arc::new(words));
            });
        },
        APPROVALS,
    ),
    (
        ABOVE,
        || {
            let mut runtime = beside(another);
            only_approvals(&mut runtime, "");
            settle(&mut runtime);
            runtime
        },
        |runtime| only_approvals(runtime, "delete"),
        APPROVALS,
    ),
    (
        "an approval comes in a side chat",
        || side("approve"),
        |runtime| {
            hear(
                runtime,
                &[may("one")],
                &json!([request("one", "command", "pending")]),
            );
        },
        APPROVALS,
    ),
    (
        "a question comes in a side chat",
        || side("side-choice:0"),
        |runtime| {
            hear(
                runtime,
                &[asked(&[("station", ["Fog", "Tides"])])],
                &waits(),
            );
        },
        &["side-choice:0", "side-choice:1"],
    ),
];

/// All that a press on one of the buttons changes.
fn said(runtime: &Runtime<App>) -> String {
    let main = main_of(runtime);
    let ask = main.ask().map(|ask| (ask.index, ask.responding));
    let chosen = main.answer().map(|answer| answer.selected);
    let aside = main.side_asked(ASIDE);
    let aside = aside.map(|(_, ask, _, answer)| (ask.index, ask.responding, answer.selected));
    let always = runtime.find("always-on").is_some();
    format!("{ask:?} {chosen:?} {aside:?} {always} {:?}", sent(runtime))
}

/// The scene with the pointer at rest where `button` will be, and that place.
fn rests(way: &Way, button: &str) -> (Runtime<App>, [f32; 2]) {
    let (name, make, change, _) = way;
    let mut runtime = make();
    change(&mut runtime);
    settle(&mut runtime);
    let place = places(&runtime, button).first().copied();
    let at = middle(place.unwrap_or_else(|| panic!("{name}: no {button}")));
    let mut runtime = make();
    runtime.pointer_move(at[0], at[1]);
    settle(&mut runtime);
    (runtime, at)
}

fn under(runtime: &Runtime<App>, button: &str, at: [f32; 2]) -> bool {
    places(runtime, button).iter().any(|rect| has(*rect, at))
}

/// Whether the very button that is there afterwards is under the pointer before.
fn stands(name: &str, runtime: &Runtime<App>, button: &str, at: [f32; 2]) -> bool {
    name != ABOVE && under(runtime, button, at)
}

#[test]
fn a_press_on_a_button_that_has_just_come_to_a_resting_pointer_answers_nothing() {
    let mut wrong = Vec::new();
    for way in WAYS {
        let (name, _, change, buttons) = way;
        let mut hits = 0;
        for button in *buttons {
            for pause in [0.05, 0.15, 0.25, 0.35, 0.4] {
                let (mut runtime, at) = rests(way, button);
                if stands(name, &runtime, button, at) {
                    continue;
                }
                change(&mut runtime);
                wait(&mut runtime, pause);
                hits += usize::from(under(&runtime, button, at));
                let before = said(&runtime);
                press(&mut runtime, at);
                settle(&mut runtime);
                let after = said(&runtime);
                if before != after {
                    wrong.push(format!("{name}, {button}, {pause} s: {before} -> {after}"));
                }
            }
        }
        println!("{name}: {hits} presses on the button");
        assert!(hits > 0, "{name}: the button comes under the pointer");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Once it has stood for a moment, the same press counts, though the pointer has not moved.
#[test]
fn a_press_a_moment_later_answers() {
    for way in WAYS {
        let (name, _, change, buttons) = way;
        for button in *buttons {
            let (mut runtime, at) = rests(way, button);
            // It was there before: the first press counts.
            if stands(name, &runtime, button, at) {
                continue;
            }
            change(&mut runtime);
            // One that is too early, a rest, and one that counts.
            wait(&mut runtime, 0.3);
            press(&mut runtime, at);
            wait(&mut runtime, 0.8);
            let before = said(&runtime);
            press(&mut runtime, at);
            settle(&mut runtime);
            assert_ne!(said(&runtime), before, "{name}, {button}");
        }
    }
}

/// Who moves onto the button means it, however new it is.
#[test]
fn a_press_after_a_move_onto_a_new_button_answers_at_once() {
    for way in WAYS {
        let (name, _, change, buttons) = way;
        for button in *buttons {
            let (mut runtime, at) = rests(way, button);
            runtime.pointer_move(at[0], at[1] - 60.0);
            change(&mut runtime);
            // It is there: a card that glides is hit where it is by then.
            wait(&mut runtime, 0.3);
            if !under(&runtime, button, at) {
                continue;
            }
            let before = said(&runtime);
            press(&mut runtime, at);
            settle(&mut runtime);
            assert_ne!(said(&runtime), before, "{name}, {button}");
        }
    }
}

/// The first press on a card that has stood there, with a pointer that has rested on the button.
#[test]
fn a_quick_click_on_a_card_that_stands_counts() {
    for button in ["approve", "decline", "session"] {
        for rest in [false, true] {
            let mut runtime = scene("approval");
            let at = middle(places(&runtime, button)[0]);
            if rest {
                runtime.pointer_move(at[0], at[1]);
                wait(&mut runtime, 0.1);
            }
            let before = said(&runtime);
            press(&mut runtime, at);
            assert_ne!(said(&runtime), before, "{button}, {rest}");
        }
    }
    // Several choices one after the other, as fast as the hand goes.
    let mut runtime = scene("question");
    for choice in ["choice:0", "choice:1"] {
        let at = middle(places(&runtime, choice)[0]);
        let before = said(&runtime);
        press(&mut runtime, at);
        assert_ne!(said(&runtime), before, "{choice}");
    }
}
