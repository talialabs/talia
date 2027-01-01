//! One table of the keys that answer: every such key, on an approval and on a question that wait,
//! by what is open and by where the keyboard is. Each case says what is sent. After it the key is
//! held and nothing more is sent, and nothing is ever sent to another thread.
//!
//! Escape that answers nothing stops the turn of the thread that has the keyboard, once, unless
//! something open or a text field takes it: an approval or a question that waits changes nothing
//! about that, as in the web app (`thread.stop`).
//!
//! Return and Escape on none of the buttons are switched off as the app comes
//! (`App::bare_keys_approve`); the table has both ways.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use talia_native::app::App;
use talia_native::composer::FIELD;
use talia_native::{SIZE, find_view, scenes};
use talia_native_client::Action;
use talia_native_client::thread::ThreadView;

use crate::answer_covered::{over, wait_here};
use crate::dictation::records_elsewhere;
use crate::panes::{both, main_mut, press as press_in};
use crate::threads::{choose, right_click};
use crate::window::{actions, main_of};
use crate::{beside, scene, scene_in, settle};

/// The four keys, in the order of the table.
const KEYS: [PhysicalKeyCode; 4] = [
    PhysicalKeyCode::Digit1,
    PhysicalKeyCode::Enter,
    PhysicalKeyCode::Space,
    PhysicalKeyCode::Escape,
];

pub(crate) fn stroke(runtime: &mut Runtime<App>, code: PhysicalKeyCode, repeat: bool) {
    send(runtime, code, repeat);
    settle(runtime);
}

/// The key alone: no time passes.
pub(crate) fn send(runtime: &mut Runtime<App>, code: PhysicalKeyCode, repeat: bool) {
    let key = match code {
        PhysicalKeyCode::Digit1 => Key::Text("1".into()),
        PhysicalKeyCode::Digit3 => Key::Text("3".into()),
        PhysicalKeyCode::Space => Key::Text(" ".into()),
        PhysicalKeyCode::Enter => Key::Enter,
        _ => Key::Escape,
    };
    let input = PhysicalInput::Key {
        key: code,
        mods: Mods::default(),
        pressed: true,
        repeat,
        text: None,
        consumed_mods: Mods::default(),
    };
    runtime.physical_key_input(input, KeyEvent::from(key), None);
}

fn blur(runtime: &mut Runtime<App>) {
    runtime.update(|_, tx| tx.blur());
    settle(runtime);
}

/// All that a key could have done to what waits, in words: what was sent and to which thread, and
/// what is picked of the question.
pub(crate) fn done(runtime: &Runtime<App>) -> Vec<String> {
    let sent = actions(runtime).iter().filter_map(|one| match one {
        Action::Decide {
            thread, decision, ..
        } => Some(format!("{decision:?} {thread}")),
        Action::Answer { thread, .. } => Some(format!("Answer {thread}")),
        Action::Dismiss { thread, .. } => Some(format!("Dismiss {thread}")),
        Action::Send { thread, .. } => Some(format!("Send {thread}")),
        Action::Call { call, .. } if call.payload["type"] == "thread.stop" => {
            let thread = call.payload["threadId"].as_str().expect("a thread");
            Some(format!("Stop {thread}"))
        }
        _ => None,
    });
    let picked = beside::talk(runtime, |main| {
        let answer = { main.ask()? }.index.to_string() + &main.answer()?.selected.join(",");
        Some(format!("Pick {answer}"))
    });
    sent.chain(picked).collect()
}

/// What is open, or where the keyboard is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    /// Nothing has the keyboard.
    Nowhere,
    /// Approve, or the first choice of the question.
    Button,
    /// Decline.
    Other,
    /// The message field, with a message half written.
    Message,
    /// The message field, with nothing in it.
    Empty,
    /// The search of the sidebar.
    Search,
    Menu,
    /// The labels of a pull request, to choose from.
    List,
    Dialog,
    /// The details card over a narrow window.
    Details,
    /// The card of a link under the pointer.
    Hover,
    /// The other of two panes, which nothing asks in.
    Pane,
    /// The conversation is scrolled away from its end.
    Above,
    /// It has only just come.
    Fresh,
    /// A dialog was closed by a key 250 ms ago.
    Closed,
    /// A recording for another thread runs.
    Recording,
}

/// The scene `asks` with what waits in it, and the window as `at` has it.
fn begin(asks: &'static str, at: At) -> Runtime<App> {
    let there = |name: &str, size: (f32, f32)| {
        let mut runtime = scene_in(name, size, || scenes::NOW);
        wait_here(&mut runtime, asks);
        runtime
    };
    let mut runtime = match at {
        At::Details => scene_in(asks, (900.0, SIZE.1), || scenes::NOW),
        At::Hover => there("issue-hover", SIZE),
        At::Pane => there("beside-streaming", SIZE),
        At::List => crate::answer_covered::by_labels(asks),
        _ => scene(asks),
    };
    if at != At::Fresh {
        runtime.frame(1.0);
    }
    match at {
        At::Nowhere | At::Fresh => blur(&mut runtime),
        At::Button | At::Other => {
            let key = match (asks, at) {
                ("question", At::Button) => "choice:0",
                ("question", _) => "choice:1",
                (_, At::Button) => "approve",
                _ => "decline",
            };
            runtime.update(move |_, tx| tx.focus(key, true));
            settle(&mut runtime);
            let mut all = runtime.elements().into_iter();
            assert!(all.any(|one| one.focused && one.key.as_deref() == Some(key)));
        }
        At::Message | At::Empty => {
            if at == At::Message {
                main_mut(&mut runtime).draft.insert("go");
            }
            runtime.click(FIELD);
            settle(&mut runtime);
        }
        At::Search => {
            runtime.click(find_view::FIELD);
            settle(&mut runtime);
        }
        At::Menu => {
            main_mut(&mut runtime).open_menu(talia_native::field::Menu::Model);
            settle(&mut runtime);
            blur(&mut runtime);
        }
        At::List => {
            runtime.click("pull-labels");
            settle(&mut runtime);
        }
        At::Dialog | At::Closed => {
            right_click(&mut runtime, "t3");
            choose(&mut runtime, "Delete…");
            assert!(over(&runtime), "the dialog is open");
            if at == At::Closed {
                // Counted in frames: `settle` would let more time pass.
                send(&mut runtime, PhysicalKeyCode::Escape, false);
                for _ in 0..5 {
                    runtime.update(|_, tx| tx.blur());
                    runtime.frame(0.05);
                }
                assert!(!over(&runtime), "the dialog is closed");
            }
        }
        At::Details => {
            main_mut(&mut runtime).toggle_card();
            settle(&mut runtime);
            blur(&mut runtime);
            assert!(over(&runtime), "the card is open");
        }
        At::Hover => {
            blur(&mut runtime);
            assert!(runtime.find("issue-card-card").is_some(), "the card is up");
        }
        At::Pane => {
            let (_, other) = both(&runtime);
            press_in(&mut runtime, other, FIELD);
            blur(&mut runtime);
            assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
        }
        At::Above => {
            scroll_away(&mut runtime);
            blur(&mut runtime);
        }
        At::Recording => {
            records_elsewhere(&mut runtime);
            runtime.frame(1.0);
            blur(&mut runtime);
        }
    }
    runtime
}

/// Sixty messages stand above what waits, and the first of them is in view.
fn scroll_away(runtime: &mut Runtime<App>) {
    let main = main_mut(runtime);
    let mut view = main.view.clone();
    let thread = view.thread.as_deref().cloned().expect("a thread");
    let more = (0..60).map(|n| {
        let mut one = (*thread.items[0]).clone();
        one.id = format!("said-{n}");
        Arc::new(one)
    });
    let items: Vec<_> = more.chain(thread.items.iter().cloned()).collect();
    view.thread = Some(Arc::new(ThreadView {
        items: items.into(),
        ..thread
    }));
    main.show_at_once(view);
    settle(runtime);
    for _ in 0..3 {
        runtime.wheel(SIZE.0 / 2.0, SIZE.1 / 2.0, 100_000.0);
        settle(runtime);
    }
    runtime.frame(1.0);
}

/// What each key of [`KEYS`] adds, and every case in which it is something else.
fn differs(asks: &'static str, on: bool, table: &[(At, [&str; 4])]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (at, expected) in table {
        for (code, expected) in KEYS.into_iter().zip(expected) {
            let mut runtime = begin(asks, *at);
            runtime.state.bare_keys_approve = on;
            let before = done(&runtime);
            stroke(&mut runtime, code, false);
            let after = done(&runtime);
            let added = |now: &[String]| -> String {
                let new = now.iter().filter(|one| !before.contains(one));
                new.cloned().collect::<Vec<_>>().join(" + ")
            };
            let case = format!("{asks}, on: {on}, {at:?}, {code:?}");
            println!("ANSWER {case}: {:?}", added(&after));
            if added(&after) != *expected {
                wrong.push(format!("{case}: {:?}, not {expected:?}", added(&after)));
            }
            for _ in 0..3 {
                stroke(&mut runtime, code, true);
            }
            runtime.frame(1.0);
            stroke(&mut runtime, code, true);
            if done(&runtime) != after {
                wrong.push(format!("{case}, held: {:?}", added(&done(&runtime))));
            }
            // Pressed once more it does not answer a second time, nor in another thread, and it does
            // not stop the turn twice.
            stroke(&mut runtime, code, false);
            let all = done(&runtime);
            if all.iter().filter(|one| one.starts_with("Stop")).count() > 1 {
                wrong.push(format!("{case}, stopped twice: {all:?}"));
            }
            let answers = ["Accept", "Decline", "Answer", "Dismiss"];
            let sent = all
                .iter()
                .filter(|one| answers.iter().any(|word| one.starts_with(word)));
            let sent: Vec<_> = sent.collect();
            if sent.len() > 1 || sent.iter().any(|one| !one.ends_with(" t1")) {
                wrong.push(format!("{case}, twice: {sent:?}"));
            }
        }
    }
    wrong
}

const NONE: [&str; 4] = [""; 4];
/// No key answers, and Escape is the turn's.
const STOPS: [&str; 4] = ["", "", "", "Stop t1"];

/// The rows that are the same with and without the bare keys.
const APPROVAL: &[(At, [&str; 4])] = &[
    (At::Button, ["", "Accept t1", "Accept t1", "Stop t1"]),
    (At::Other, ["", "Decline t1", "Decline t1", "Stop t1"]),
    (At::Search, NONE),
    (At::Menu, NONE),
    (At::List, NONE),
    (At::Dialog, NONE),
    (At::Details, NONE),
    (At::Hover, NONE),
    (At::Pane, ["", "", "", "Stop t3"]),
];

#[test]
fn an_approval_is_answered_by_its_buttons_alone() {
    let mut wrong = differs("approval", false, APPROVAL);
    let bare = [
        (At::Nowhere, STOPS),
        (At::Above, STOPS),
        (At::Fresh, STOPS),
        (At::Closed, STOPS),
        // Escape drops the recording.
        (At::Recording, NONE),
    ];
    wrong.extend(differs("approval", false, &bare));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn an_approval_is_answered_by_bare_keys_where_they_are_switched_on() {
    let mut wrong = differs("approval", true, APPROVAL);
    let bare = [
        (At::Nowhere, ["", "Accept t1", "", "Decline t1"]),
        // The pill keeps it in sight.
        (At::Above, ["", "Accept t1", "", "Decline t1"]),
        // Too early to be meant for it, so the key does nothing at all.
        (At::Fresh, NONE),
        (At::Closed, NONE),
        // Escape drops the recording first.
        (At::Recording, ["", "Accept t1", "", ""]),
    ];
    wrong.extend(differs("approval", true, &bare));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_question_is_answered_by_its_digits_and_its_choices() {
    const FIRST: [&str; 4] = ["Pick 0200 m", "", "", ""];
    const FIRST_OR_STOP: [&str; 4] = ["Pick 0200 m", "", "", "Stop t1"];
    let table = [
        (At::Nowhere, FIRST_OR_STOP),
        (
            At::Button,
            ["Pick 0200 m", "Pick 0200 m", "Pick 0200 m", "Stop t1"],
        ),
        (
            At::Other,
            ["Pick 0200 m", "Pick 0500 m", "Pick 0500 m", "Stop t1"],
        ),
        (At::Search, NONE),
        (At::Menu, NONE),
        (At::List, NONE),
        (At::Dialog, NONE),
        (At::Details, NONE),
        (At::Hover, FIRST),
        (At::Pane, ["", "", "", "Stop t3"]),
        (At::Fresh, STOPS),
        (At::Closed, FIRST_OR_STOP),
        (At::Recording, FIRST),
    ];
    let mut wrong = differs("question", false, &table);
    wrong.extend(differs("question", true, &table));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// In the message field the keys are the field's. With an approval waiting Return declines it with
/// what is written, as in the web app; a question has a field of its own, and the message is sent.
#[test]
fn in_the_message_field_return_alone_answers_with_what_is_written() {
    for on in [false, true] {
        let mut wrong = differs("approval", on, &[(At::Message, ["", "Decline t1", "", ""])]);
        let question = [(At::Message, ["", "Send t1", "", ""])];
        wrong.extend(differs("question", on, &question));
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

/// In an empty message field Escape stops the turn, but not while a question waits
/// (`composerShortcutEmpty`).
#[test]
fn escape_in_an_empty_message_field_stops_no_turn_that_asks_a_question() {
    for (asks, expected) in [("approval", "Stop t1"), ("question", "")] {
        let mut runtime = begin(asks, At::Empty);
        // How far a question is stands there from the start.
        let mut all = done(&runtime);
        stroke(&mut runtime, PhysicalKeyCode::Escape, false);
        if !expected.is_empty() {
            all.insert(0, expected.to_owned());
        }
        assert_eq!(done(&runtime), all, "{asks}");
    }
}
