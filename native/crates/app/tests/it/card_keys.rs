//! Keys on the cards that wait: the caret stays in the answer when the pointer goes from one
//! question to another, and Left and Right go through the buttons of an approval.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;

use crate::forks::side_faults::{asked, hear, open_aside, waits};
use crate::window::{actions, main_of};
use crate::{enter_text, scene, settle};

const ASIDE: &str = "thread-aside";

/// The place of what has the keyboard.
fn holds(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).map(|one| one.path)
}

/// The key of the button with the keyboard.
fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    // Not the second press of a double click.
    runtime.frame(1.0);
    runtime.click(key);
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.key(KeyEvent {
        mods,
        ..KeyEvent::from(key)
    });
    settle(runtime);
}

/// Which question is shown, and what is written in the field.
fn shown(runtime: &Runtime<App>, side: bool) -> (usize, String) {
    let main = main_of(runtime);
    if side {
        let (_, ask, _, answer) = main.side_asked(ASIDE).expect("a question");
        return (ask.index, answer.custom.clone());
    }
    let ask = main.ask().expect("a question");
    (ask.index, main.draft.text.to_string())
}

#[test]
fn the_caret_stays_in_the_answer_from_question_to_question() {
    for side in [false, true] {
        let (mut runtime, field, previous, next) = if side {
            let mut runtime = scene("tools");
            open_aside(&mut runtime);
            let both = asked(&[("station", ["Fog", "Tides"]), ("time", ["Day", "Night"])]);
            hear(&mut runtime, &[both], &waits());
            (
                runtime,
                "side-field-thread-aside",
                "side-previous",
                "side-answer",
            )
        } else {
            (scene("question"), "message", "previous", "answer")
        };
        click(&mut runtime, field);
        let caret = holds(&runtime);
        assert!(caret.is_some(), "side {side}");
        enter_text(&mut runtime, "Rain");
        assert_eq!(shown(&runtime, side), (0, "Rain".to_owned()), "side {side}");

        click(&mut runtime, next);
        assert_eq!(shown(&runtime, side).0, 1, "side {side}");
        assert_eq!(holds(&runtime), caret, "side {side}, after Next");
        enter_text(&mut runtime, "Dawn");
        assert_eq!(shown(&runtime, side).1, "Dawn", "side {side}");

        click(&mut runtime, previous);
        assert_eq!(shown(&runtime, side), (0, "Rain".to_owned()), "side {side}");
        assert_eq!(holds(&runtime), caret, "side {side}, after Previous");
        enter_text(&mut runtime, "y");
        assert_eq!(shown(&runtime, side).1, "Rainy", "side {side}");
        // Return goes on, as from the field at first.
        runtime.frame(1.0);
        press(&mut runtime, Key::Enter, Mods::NONE);
        assert_eq!(shown(&runtime, side), (1, "Dawn".to_owned()), "side {side}");
    }
}

#[test]
fn left_and_right_go_through_the_buttons_of_an_approval() {
    let mut runtime = scene("approval");
    let before = actions(&runtime).len();
    let around = ["session", "more", "decline", "approve"];
    for (key, step) in [(Key::Right, 1), (Key::Left, 3)] {
        runtime.update(|_, tx| tx.focus("session", true));
        settle(&mut runtime);
        for turn in 1..=5 {
            press(&mut runtime, key.clone(), Mods::NONE);
            let to = around[turn * step % 4];
            assert_eq!(held(&runtime).as_deref(), Some(to), "{key:?}, {turn}");
        }
    }
    // With another key held it is not this.
    let ctrl = Mods {
        ctrl: true,
        ..Mods::NONE
    };
    let shift = Mods {
        shift: true,
        ..Mods::NONE
    };
    for mods in [ctrl, shift] {
        runtime.update(|_, tx| tx.focus("decline", true));
        settle(&mut runtime);
        press(&mut runtime, Key::Right, mods);
        assert_eq!(held(&runtime).as_deref(), Some("decline"), "{mods:?}");
    }
    // They only move.
    assert_eq!(actions(&runtime).len(), before);
}

/// The message field keeps its arrows, and what is in no card of an approval is left alone.
#[test]
fn arrows_elsewhere_do_not_go_to_an_approval() {
    let mut runtime = scene("approval");
    click(&mut runtime, "message");
    let caret = holds(&runtime);
    press(&mut runtime, Key::Right, Mods::NONE);
    assert_eq!(holds(&runtime), caret);
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    press(&mut runtime, Key::Right, Mods::NONE);
    assert_eq!(holds(&runtime), None);
}
