//! A second press of a key after one that went on to the next question: nothing is skipped and no
//! answer is sent, in the thread and in a side chat, whatever takes the first question on.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::forks::side_faults::{asked, hear, open_aside, waits};
use crate::window::{actions, main_of};
use crate::{scene, settle, stands};

const ASIDE: &str = "thread-aside";

/// How the first question is left.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Leaves {
    /// A key on Next.
    Next(&'static str),
    /// The pointer on Next.
    Click,
    /// A digit while Next has the keyboard: the choice goes on by itself.
    Digit,
}

/// Two questions that can be dismissed. Of the second, `many` can be chosen: to choose nothing is
/// an answer then, and its button is on from the start.
fn two(side: bool, many: bool) -> Runtime<App> {
    if side {
        let mut runtime = scene("tools");
        open_aside(&mut runtime);
        let mut both = asked(&[("station", ["Fog", "Tides"]), ("time", ["Day", "Night"])]);
        both["responseMode"] = json!("message");
        both["questions"][1]["multiSelect"] = json!(many);
        hear(&mut runtime, &[both], &waits());
        return runtime;
    }
    let mut runtime = scene("question");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let mut items: Vec<Arc<Item>> = thread.items.to_vec();
        for item in &mut items {
            if let Kind::Question(asked) = &mut Arc::make_mut(item).kind {
                asked.message = true;
                if let Some(second) = asked.questions.get_mut(1) {
                    second.multi_select = many.then_some(true);
                }
            }
        }
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    stands(&mut runtime);
    runtime
}

fn index(runtime: &Runtime<App>, side: bool) -> usize {
    let main = main_of(runtime);
    match side {
        true => main.side_asked(ASIDE).expect("a question").1.index,
        false => main.ask().expect("a question").index,
    }
}

/// What was sent to the agent.
fn sent(runtime: &Runtime<App>) -> Vec<String> {
    let sent = actions(runtime).iter().filter_map(|one| match one {
        Action::Dismiss { thread, .. } => Some(format!("skipped {thread}")),
        Action::Answer { thread, .. } => Some(format!("answered {thread}")),
        Action::Send { thread, .. } => Some(format!("sent {thread}")),
        _ => None,
    });
    sent.collect()
}

fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    let key = match key {
        "Return" => Key::Enter,
        text => Key::Text(text.to_owned()),
    };
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn advance(runtime: &mut Runtime<App>, side: bool) {
    let main = runtime.state.main_mut().expect("the main screen");
    match side {
        true => main.side_advance(ASIDE),
        false => main.advance(),
    }
    runtime.update(|_, _| ());
    settle(runtime);
}

#[test]
fn a_second_press_loses_no_answer_and_sends_none() {
    let mut wrong = Vec::new();
    let ways = [
        Leaves::Next(" "),
        Leaves::Next("Return"),
        Leaves::Click,
        Leaves::Digit,
    ];
    for side in [false, true] {
        for many in [false, true] {
            for way in ways {
                for (second, later) in [(" ", 0.0), (" ", 3.0), ("Return", 0.0)] {
                    let mut runtime = two(side, many);
                    let (choice, next) = match side {
                        true => ("side-choice:0", "side-answer"),
                        false => ("choice:0", "answer"),
                    };
                    runtime.click(choice);
                    settle(&mut runtime);
                    runtime.update(move |_, tx| tx.focus(next, true));
                    settle(&mut runtime);
                    assert_eq!(held(&runtime).as_deref(), Some(next));
                    match way {
                        Leaves::Next(key) => press(&mut runtime, key),
                        Leaves::Click => runtime.click(next),
                        Leaves::Digit => {
                            press(&mut runtime, "2");
                            advance(&mut runtime, side);
                        }
                    }
                    settle(&mut runtime);
                    let case = format!("side {side}, many {many}, {way:?}, {second:?} {later}");
                    if index(&runtime, side) == 0 {
                        // This key does not press the button.
                        assert_eq!(way, Leaves::Next("Return"), "{case}");
                        continue;
                    }
                    let to = held(&runtime);
                    runtime.frame(later);
                    press(&mut runtime, second);
                    if !sent(&runtime).is_empty() {
                        wrong.push(format!("{case}: from {to:?}, {:?}", sent(&runtime)));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The questions are answered with the keyboard all the same.
#[test]
fn the_next_question_is_answered_after_tab() {
    for many in [false, true] {
        let mut runtime = two(false, many);
        runtime.click("choice:0");
        settle(&mut runtime);
        runtime.update(|_, tx| tx.focus("answer", true));
        settle(&mut runtime);
        press(&mut runtime, " ");
        press(&mut runtime, "1");
        for _ in 0..80 {
            if held(&runtime).as_deref() == Some("answer") {
                break;
            }
            runtime.key(KeyEvent::from(Key::Tab));
            settle(&mut runtime);
        }
        assert_eq!(held(&runtime).as_deref(), Some("answer"), "many {many}");
        press(&mut runtime, " ");
        assert_eq!(sent(&runtime), ["answered t1"], "many {many}");
        press(&mut runtime, " ");
        press(&mut runtime, "Return");
        assert_eq!(
            sent(&runtime),
            ["answered t1"],
            "many {many}, pressed again"
        );
    }
}

/// Who wants to skip can: with the pointer, and with the keyboard on that button.
#[test]
fn skip_still_skips() {
    for (side, skip, says) in [
        (false, "dismiss", "skipped t1"),
        (true, "side-skip", "skipped thread-aside"),
    ] {
        for by_key in [false, true] {
            let mut runtime = two(side, false);
            match by_key {
                false => runtime.click(skip),
                true => {
                    runtime.frame(1.0);
                    runtime.update(move |_, tx| tx.focus(skip, true));
                    settle(&mut runtime);
                    press(&mut runtime, " ");
                }
            }
            settle(&mut runtime);
            assert_eq!(sent(&runtime), [says], "by key {by_key}");
        }
    }
}
