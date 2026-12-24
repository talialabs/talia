//! A second press after one that answered: it does nothing to the question that comes next, skips
//! none, sends no draft and answers no other approval. What it was meant for has gone.

use std::cell::Cell;
use std::sync::Arc;

use rune::{Key, KeyEvent, PhysicalKeyCode, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::composer::FIELD;
use talia_native::{SIZE, scenes};
use talia_native_client::Action;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::answer_covered::{aside, wait_here};
use crate::answer_keys::{done, scroll_away, send, stroke};
use crate::forks::side_faults::{ASIDE, asked as asked_aside, hear, waits};
use crate::panes::main_mut;
use crate::requests::{change, resolve};
use crate::window::{actions, main_of};
use crate::{scene, scene_in, settle};

/// The keys that press a button.
const PRESSES: [PhysicalKeyCode; 2] = [PhysicalKeyCode::Enter, PhysicalKeyCode::Space];

/// The scene's two questions as ones of one choice each, which can be dismissed.
fn asked() -> Runtime<App> {
    let mut runtime = scene("question");
    change(&mut runtime, "limit", |kind| {
        if let Kind::Question(asked) = kind {
            asked.message = true;
            asked.questions[1].multi_select = None;
        }
    });
    runtime.frame(1.0);
    runtime
}

fn hold(runtime: &mut Runtime<App>, key: &'static str) {
    runtime.update(move |_, tx| tx.focus(key, true));
    settle(runtime);
    assert_eq!(held(runtime).as_deref(), Some(key));
}

/// What has the keyboard.
fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

/// A key, and then `after` seconds in frames; a double click's second press comes well before.
fn press(runtime: &mut Runtime<App>, code: PhysicalKeyCode, after: f64) {
    send(runtime, code, false);
    for _ in 0..4 {
        runtime.frame(after / 4.0);
    }
}

/// The 200 ms after a choice are over.
fn go_on(runtime: &mut Runtime<App>) {
    main_mut(runtime).advance();
    runtime.update(|_, _| ());
    runtime.frame(0.01);
}

/// The server says that what waits is answered.
fn is_answered(runtime: &mut Runtime<App>, id: &'static str) {
    with_items(runtime, |items| {
        let one = items.iter_mut().find(|one| one.id == id);
        resolve(&mut Arc::make_mut(one.expect("the item")).kind);
    });
}

fn with_items(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Vec<Arc<Item>>)) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("a screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let mut items = thread.items.to_vec();
        change(&mut items);
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show(view, tx);
    });
    for _ in 0..3 {
        runtime.frame(0.02);
    }
}

fn index(runtime: &Runtime<App>) -> usize {
    main_of(runtime).ask().expect("a question").index
}

/// The approval that waits in the scene "approval".
fn approval(runtime: &Runtime<App>) -> Arc<Item> {
    let thread = main_of(runtime).thread().expect("a thread");
    let waits = |one: &&Arc<Item>| matches!(&one.kind, Kind::Approval(one) if one.waiting.pending);
    Arc::clone(thread.items.iter().find(waits).expect("an approval"))
}

#[test]
fn next_pressed_twice_skips_nothing() {
    for code in PRESSES {
        for gap in [0.0, 0.2, 2.0] {
            let mut runtime = asked();
            main_mut(&mut runtime).draft.insert("go");
            settle(&mut runtime);
            hold(&mut runtime, "answer");
            press(&mut runtime, code, gap);
            assert_eq!(index(&runtime), 1);
            // Next is off until the second question has an answer: nothing has the keyboard.
            assert_eq!(held(&runtime), None, "{code:?} {gap}");
            press(&mut runtime, code, 1.0);
            assert_eq!(done(&runtime), ["Pick 1"], "{code:?} {gap}");
        }
    }
}

/// To choose nothing is an answer to the second question here, and its button stays on.
#[test]
fn next_pressed_twice_sends_no_answer_nobody_read() {
    for code in PRESSES {
        for gap in [0.0, 0.2] {
            let mut runtime = scene("question");
            runtime.frame(1.0);
            main_mut(&mut runtime).draft.insert("go");
            settle(&mut runtime);
            hold(&mut runtime, "answer");
            press(&mut runtime, code, gap);
            press(&mut runtime, code, 1.0);
            assert_eq!(done(&runtime), ["Pick 1"], "{code:?} {gap}");
            // The button of the first question had the keyboard, and that one has gone.
            assert_eq!(held(&runtime), None, "{code:?} {gap}");
            press(&mut runtime, code, 1.0);
            assert_eq!(done(&runtime), ["Pick 1"], "{code:?} {gap}");
            hold(&mut runtime, "answer");
            press(&mut runtime, code, 1.0);
            assert_eq!(done(&runtime), ["Answer t1", "Pick 1"], "{code:?} {gap}");
        }
    }
}

#[test]
fn a_choice_pressed_twice_answers_only_the_question_it_was_read_for() {
    for code in [
        PhysicalKeyCode::Enter,
        PhysicalKeyCode::Space,
        PhysicalKeyCode::Digit1,
    ] {
        let digit = code == PhysicalKeyCode::Digit1;
        let mut runtime = asked();
        if digit {
            runtime.update(|_, tx| tx.blur());
            settle(&mut runtime);
        } else {
            hold(&mut runtime, "choice:1");
        }
        press(&mut runtime, code, 0.2);
        go_on(&mut runtime);
        assert_eq!(index(&runtime), 1);
        // The keyboard goes along to the first choice, as in the web app.
        let along = (!digit).then_some("choice:0");
        assert_eq!(held(&runtime).as_deref(), along, "{code:?}");
        press(&mut runtime, code, 0.1);
        press(&mut runtime, code, 1.0);
        assert_eq!(done(&runtime), ["Pick 1"], "{code:?}");
        press(&mut runtime, code, 0.1);
        let picked = done(&runtime);
        assert!(picked[0].len() > "Pick 1".len(), "{code:?}: {picked:?}");
    }
}

/// Who presses the same key again and again has read the first question alone, however long that
/// goes on. After a rest a press is for the one that is there now.
#[test]
fn a_choice_pressed_again_and_again_answers_one_question() {
    let mut wrong = Vec::new();
    for code in [
        PhysicalKeyCode::Digit1,
        PhysicalKeyCode::Enter,
        PhysicalKeyCode::Space,
    ] {
        for gap in [0.15, 0.25, 0.4] {
            let mut runtime = asked();
            if code == PhysicalKeyCode::Digit1 {
                runtime.update(|_, tx| tx.blur());
                settle(&mut runtime);
            } else {
                hold(&mut runtime, "choice:1");
            }
            press(&mut runtime, code, 0.2);
            go_on(&mut runtime);
            assert_eq!(index(&runtime), 1);
            for _ in 0..8 {
                press(&mut runtime, code, gap);
            }
            let after = done(&runtime);
            if after != ["Pick 1"] {
                wrong.push(format!("{code:?}, every {gap} s: {after:?}"));
                continue;
            }
            runtime.frame(0.6);
            press(&mut runtime, code, 0.1);
            assert_ne!(done(&runtime), ["Pick 1"], "{code:?}, {gap}: after a rest");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The digit of "Let me write an answer" waits as those of the choices do: the field would take the
/// next ones as the answer's words.
#[test]
fn a_choice_pressed_again_and_again_opens_no_field_of_the_next_question() {
    for gap in [0.15, 0.25, 0.4] {
        let mut runtime = asked();
        runtime.update(|_, tx| tx.blur());
        settle(&mut runtime);
        // The first question has three choices, the next one has two and its own answer at 3.
        change(&mut runtime, "limit", |kind| {
            if let Kind::Question(asked) = kind {
                let mut third = asked.questions[0].options[0].clone();
                third.label = "800 m".into();
                asked.questions[0].options.push(third);
                assert_eq!(asked.questions[1].options.len(), 2);
            }
        });
        runtime.frame(1.0);
        press(&mut runtime, PhysicalKeyCode::Digit3, 0.2);
        go_on(&mut runtime);
        assert_eq!(index(&runtime), 1);
        for _ in 0..6 {
            press(&mut runtime, PhysicalKeyCode::Digit3, gap);
        }
        assert_eq!(held(&runtime), None, "every {gap} s");
        assert_eq!(main_of(&runtime).draft_words(), "", "every {gap} s");
        runtime.frame(0.6);
        press(&mut runtime, PhysicalKeyCode::Digit3, 0.1);
        assert!(held(&runtime).is_some(), "every {gap} s: after a rest");
    }
}

/// The message that was being written comes back into the field when the question goes.
fn drafted() -> Runtime<App> {
    let mut runtime = scene("question");
    change(&mut runtime, "limit", resolve);
    runtime.click(FIELD);
    main_mut(&mut runtime).draft.insert("half a message");
    settle(&mut runtime);
    change(&mut runtime, "limit", |kind| {
        if let Kind::Question(asked) = kind {
            asked.waiting.pending = true;
            asked.message = true;
            asked.questions.truncate(1);
        }
    });
    assert_eq!(&*main_of(&runtime).draft.text, "");
    runtime.frame(1.0);
    runtime
}

fn sent(runtime: &Runtime<App>) -> usize {
    let all = actions(runtime).iter();
    all.filter(|one| matches!(one, Action::Send { .. })).count()
}

#[test]
fn an_answer_pressed_twice_sends_no_draft() {
    for from in ["answer", "choice:0", FIELD] {
        for gap in [0.0, 0.2, 2.0] {
            let mut runtime = drafted();
            if from == FIELD {
                runtime.click(FIELD);
                main_mut(&mut runtime).draft.insert("800 m");
                settle(&mut runtime);
            } else {
                if from == "answer" {
                    main_mut(&mut runtime).draft.insert("800 m");
                    settle(&mut runtime);
                }
                hold(&mut runtime, from);
            }
            press(&mut runtime, PhysicalKeyCode::Enter, 0.2);
            if from == "choice:0" {
                go_on(&mut runtime);
            }
            let case = format!("{from} {gap}");
            assert_eq!(done(&runtime)[0], "Answer t1", "{case}");
            is_answered(&mut runtime, "limit");
            assert_eq!(&*main_of(&runtime).draft.text, "half a message", "{case}");
            if from != FIELD {
                assert_eq!(held(&runtime), None, "{case}");
            }
            runtime.frame(gap);
            press(&mut runtime, PhysicalKeyCode::Enter, 1.0);
            // With the caret in the field all along, a Return of its own sends, as in the web app.
            let own = usize::from(from == FIELD && gap > 1.0);
            assert_eq!(sent(&runtime), own, "{case}");
        }
    }
}

/// A letter as the person types it.
fn write(runtime: &mut Runtime<App>, letter: &str) {
    runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    runtime.frame(0.01);
}

/// A Return after words were typed since the question went is no second press.
#[test]
fn words_typed_since_the_question_went_are_sent_at_once() {
    for typed in [false, true] {
        let mut runtime = drafted();
        runtime.click(FIELD);
        is_answered(&mut runtime, "limit");
        assert_eq!(&*main_of(&runtime).draft.text, "half a message");
        if typed {
            write(&mut runtime, "!");
        }
        press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
        assert_eq!(sent(&runtime), usize::from(typed), "typed: {typed}");
    }
}

/// Somebody else answers while an answer is being written here: it comes under the message, and a
/// Return in the middle of its words sends neither.
#[test]
fn half_an_answer_that_comes_into_the_message_is_not_sent_by_the_next_return() {
    for typed in [false, true] {
        let mut runtime = drafted();
        runtime.click(FIELD);
        for letter in ["8", "0"] {
            write(&mut runtime, letter);
        }
        is_answered(&mut runtime, "limit");
        assert_eq!(main_of(&runtime).draft_words(), "half a message\n\n80");
        if typed {
            write(&mut runtime, "0");
        }
        press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
        assert_eq!(sent(&runtime), 0, "typed: {typed}");
        runtime.frame(1.0);
        press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
        assert_eq!(sent(&runtime), 1, "typed: {typed}: after a rest");
    }
}

/// The same in a side chat.
#[test]
fn half_an_answer_in_a_side_chat_is_not_sent_by_the_next_return() {
    let mut runtime = aside(false);
    let question = [asked_aside(&[("colour", ["Red", "Blue"])])];
    hear(&mut runtime, &question, &waits());
    assert!(main_of(&runtime).side_asked(ASIDE).is_some());
    runtime.frame(1.0);
    runtime.click(&format!("side-field-{ASIDE}"));
    for letter in ["g", "r"] {
        write(&mut runtime, letter);
    }
    hear(&mut runtime, &[], &json!([]));
    let chat = main_of(&runtime).side_chat(ASIDE).expect("the side chat");
    assert_eq!(&*chat.field.text, "gr");
    write(&mut runtime, "e");
    press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
    assert_eq!(sent(&runtime), 0);
    runtime.frame(1.0);
    press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
    assert_eq!(sent(&runtime), 1, "after a rest");
}

/// The caret alone writes nothing: the Return may still be the one for the question.
#[test]
fn a_caret_that_moved_since_the_question_went_sends_no_draft() {
    let mut runtime = drafted();
    runtime.click(FIELD);
    is_answered(&mut runtime, "limit");
    runtime.key(KeyEvent::from(Key::Left));
    runtime.frame(0.01);
    press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
    assert_eq!(sent(&runtime), 0);
}

#[test]
fn words_typed_since_the_approval_went_are_sent_at_once() {
    for typed in [false, true] {
        let mut runtime = scene("approval");
        let id: &'static str = approval(&runtime).id.clone().leak();
        main_mut(&mut runtime).draft.insert("half a message");
        runtime.frame(1.0);
        hold(&mut runtime, "approve");
        press(&mut runtime, PhysicalKeyCode::Enter, 1.0);
        is_answered(&mut runtime, id);
        assert!(held(&runtime).is_some(), "the field has the keyboard");
        if typed {
            write(&mut runtime, "!");
        }
        press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
        assert_eq!(sent(&runtime), usize::from(typed), "typed: {typed}");
    }
}

#[test]
fn words_typed_in_a_side_chat_since_its_question_went_are_sent_at_once() {
    for typed in [false, true] {
        let mut runtime = aside(false);
        hear(&mut runtime, &[], &json!([]));
        let field = format!("side-field-{ASIDE}");
        runtime.click(&field);
        for letter in ["h", "a"] {
            write(&mut runtime, letter);
        }
        let question = [asked_aside(&[("colour", ["Red", "Blue"])])];
        hear(&mut runtime, &question, &waits());
        assert!(main_of(&runtime).side_asked(ASIDE).is_some());
        runtime.frame(1.0);
        runtime.click(&field);
        hear(&mut runtime, &[], &json!([]));
        let chat = main_of(&runtime).side_chat(ASIDE).expect("the side chat");
        assert_eq!(&*chat.field.text, "ha");
        if typed {
            write(&mut runtime, "!");
        }
        press(&mut runtime, PhysicalKeyCode::Enter, 0.1);
        assert_eq!(sent(&runtime), usize::from(typed), "typed: {typed}");
    }
}

/// A question that somebody else answers while the keyboard is on its choices.
#[test]
fn a_question_that_goes_leaves_the_keyboard_to_nothing() {
    let mut runtime = drafted();
    hold(&mut runtime, "choice:0");
    is_answered(&mut runtime, "limit");
    assert_eq!(held(&runtime), None);
    runtime.frame(2.0);
    press(&mut runtime, PhysicalKeyCode::Enter, 1.0);
    assert_eq!(sent(&runtime), 0);
}

#[test]
fn approve_pressed_twice_answers_once_and_sends_no_draft() {
    for (button, code) in [
        ("approve", PhysicalKeyCode::Enter),
        ("approve", PhysicalKeyCode::Space),
        ("decline", PhysicalKeyCode::Enter),
    ] {
        let mut runtime = scene("approval");
        let id: &'static str = approval(&runtime).id.clone().leak();
        main_mut(&mut runtime).draft.insert("half a message");
        runtime.frame(1.0);
        hold(&mut runtime, button);
        press(&mut runtime, code, 0.2);
        assert_eq!(held(&runtime), None, "{button}");
        press(&mut runtime, code, 1.0);
        assert_eq!(done(&runtime).len(), 1, "{:?}", done(&runtime));
        // The message field has the keyboard once the answer is there, as in the web app.
        is_answered(&mut runtime, id);
        settle(&mut runtime);
        let caret = held(&runtime);
        assert!(caret.is_some(), "the field has the keyboard");
        if code == PhysicalKeyCode::Enter {
            press(&mut runtime, code, 1.0);
            assert_eq!(sent(&runtime), 0, "{button}");
        }
    }
}

#[test]
fn approve_pressed_twice_leaves_the_next_approval_alone() {
    let mut runtime = scene("approval");
    let mut other = (*approval(&runtime)).clone();
    other.id = "other".to_owned();
    if let Kind::Approval(one) = &mut other.kind {
        one.request = "other".to_owned();
    }
    let id: &'static str = approval(&runtime).id.clone().leak();
    with_items(&mut runtime, |items| items.push(Arc::new(other)));
    settle(&mut runtime);
    runtime.frame(1.0);
    runtime.update(|_, tx| tx.focus("approve", true));
    settle(&mut runtime);
    press(&mut runtime, PhysicalKeyCode::Enter, 0.2);
    press(&mut runtime, PhysicalKeyCode::Enter, 1.0);
    is_answered(&mut runtime, id);
    press(&mut runtime, PhysicalKeyCode::Enter, 1.0);
    assert_eq!(done(&runtime).len(), 1, "{:?}", done(&runtime));
}

#[test]
fn a_side_chat_s_approval_leaves_the_thread_s_field_alone() {
    let mut runtime = aside(false);
    runtime.frame(1.0);
    hold(&mut runtime, "approve");
    press(&mut runtime, PhysicalKeyCode::Enter, 1.0);
    assert_eq!(done(&runtime), ["Accept thread-aside"]);
    with_items(&mut runtime, |_| ());
    settle(&mut runtime);
    assert_eq!(held(&runtime), None);
}

#[test]
fn an_approval_out_of_sight_is_not_answered_by_the_button_that_has_the_keyboard() {
    for code in PRESSES {
        let mut runtime = scene("approval");
        runtime.frame(1.0);
        hold(&mut runtime, "approve");
        scroll_away(&mut runtime);
        stroke(&mut runtime, code, false);
        assert!(done(&runtime).is_empty(), "{:?}", done(&runtime));
    }
}

#[test]
fn a_button_with_the_keyboard_answers_under_a_card_of_the_pointer() {
    for code in PRESSES {
        let mut runtime = scene_in("issue-hover", SIZE, || scenes::NOW);
        wait_here(&mut runtime, "approval");
        runtime.frame(1.0);
        hold(&mut runtime, "approve");
        assert!(runtime.find("issue-card-card").is_some(), "the card is up");
        stroke(&mut runtime, code, false);
        assert_eq!(done(&runtime).len(), 1);
    }
}

thread_local! {
    /// How long after the scene's noon it is.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

#[test]
fn an_answer_of_one_s_own_takes_the_place_of_a_choice() {
    for own in [None, Some("own"), Some("3")] {
        let mut runtime = scene_in("question", SIZE, || scenes::NOW + LATER.get());
        runtime.frame(1.0);
        runtime.update(|_, tx| tx.blur());
        runtime.frame(0.01);
        runtime.click("choice:0");
        match own {
            Some("own") => runtime.click("own"),
            Some(digit) => {
                let options = &main_of(&runtime).question().expect("one").questions[0].options;
                assert_eq!((options.len() + 1).to_string(), digit);
                runtime.key(KeyEvent::from(Key::Text(digit.to_owned())));
            }
            None => {}
        }
        // A digit is taken in the frame after it, once nothing is seen to cover the choices.
        runtime.frame(0.01);
        LATER.set(LATER.get() + 300);
        settle(&mut runtime);
        // Alone the choice goes on by itself.
        assert_eq!(index(&runtime), usize::from(own.is_none()), "{own:?}");
    }
}
