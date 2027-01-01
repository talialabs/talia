//! Open rows, approvals and questions, with a list in place of a server.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::requests::{self, Decision};
use talia_native_client::thread::{Item, Kind, ThreadView};
use talia_native_client::{Action, Event};

use crate::forks::side_faults::{ASIDE, alt, badge, hear, item, side_scene};
use crate::panes::{both, press};
use crate::window::{actions, main_of, stops_of};
use crate::{enter, scene, settle, stands};

/// The field of an answer of one's own.
pub(crate) const ANSWER: &str = "pill-answer";

/// Opens the question that waits closed because a message was being typed.
pub(crate) fn open_question(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.main_mut().expect("the main screen").show_waiting());
    settle(runtime);
}

fn last(runtime: &Runtime<App>) -> &Action {
    actions(runtime).last().expect("an action")
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    stands(runtime);
    runtime.click(key);
    settle(runtime);
}

/// The server says something else about one item of the thread.
pub(crate) fn change(runtime: &mut Runtime<App>, item: &str, change: impl Fn(&mut Kind)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().expect("a thread").clone();
        let items: Vec<Arc<Item>> = thread
            .items
            .iter()
            .map(|one| {
                let mut one = Arc::clone(one);
                if one.id == item {
                    change(&mut Arc::make_mut(&mut one).kind);
                }
                one
            })
            .collect();
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show_at_once(view);
    });
    settle(runtime);
}

pub(crate) fn resolve(kind: &mut Kind) {
    match kind {
        Kind::Approval(approval) => {
            approval.waiting.pending = false;
            approval.waiting.decision = Some(Decision::Decline);
        }
        Kind::Question(asked) => {
            asked.waiting.pending = false;
            asked.given = vec![("Which?".to_owned(), "200 m".to_owned())];
        }
        _ => panic!("nothing waits in this item"),
    }
}

#[test]
fn an_open_command_asks_for_its_output_until_it_is_closed() {
    let mut runtime = scene("output");
    let head = "failed/work";
    click(&mut runtime, head);
    assert!(
        matches!(last(&runtime), Action::Details { item, open: false } if item == "failed"),
        "{:?}",
        last(&runtime)
    );
    assert!(runtime.find("failed/output").is_none());
    click(&mut runtime, head);
    assert!(
        matches!(last(&runtime), Action::Details { item, open: true } if item == "failed"),
        "{:?}",
        last(&runtime)
    );
    assert!(runtime.find("failed/output").is_some());
}

#[test]
fn a_long_command_shows_more_on_request() {
    let mut runtime = scene("output");
    // The list stays where it is, so what comes after moves down.
    let below = |runtime: &Runtime<App>| runtime.find("call/work").expect("the row").1;
    let (before, asked) = (below(&runtime), actions(&runtime).len());
    click(&mut runtime, "more-command");
    assert!(below(&runtime) > before);
    // Nothing of it is a request to the server.
    assert_eq!(actions(&runtime).len(), asked);
}

#[test]
fn an_approval_is_answered_once() {
    let mut runtime = scene("approval");
    click(&mut runtime, "approve");
    assert!(
        matches!(last(&runtime), Action::Decide { request, decision: Decision::Accept, feedback: None, .. } if request == "delete"),
        "{:?}",
        last(&runtime)
    );
    let sent = actions(&runtime).len();
    // Under way: the buttons do nothing.
    click(&mut runtime, "approve");
    click(&mut runtime, "decline");
    assert_eq!(actions(&runtime).len(), sent);
}

#[test]
fn the_menu_lets_an_approval_count_for_the_session() {
    let mut runtime = scene("approval");
    click(&mut runtime, "more");
    click(&mut runtime, "option:acceptForSession");
    assert!(
        matches!(
            last(&runtime),
            Action::Decide {
                decision: Decision::AcceptForSession,
                ..
            }
        ),
        "{:?}",
        last(&runtime)
    );
}

#[test]
fn the_other_options_are_behind_more() {
    let mut runtime = scene("approval");
    assert!(runtime.find("option:cancel").is_none());
    click(&mut runtime, "more");
    click(&mut runtime, "option:cancel");
    assert!(matches!(
        last(&runtime),
        Action::Decide {
            decision: Decision::Cancel,
            ..
        }
    ));
}

fn answered(runtime: &Runtime<App>) -> bool {
    actions(runtime)
        .iter()
        .any(|action| matches!(action, Action::Decide { .. }))
}

#[test]
fn no_key_answers_an_approval() {
    let mut runtime = scene("approval");
    runtime.key(KeyEvent::from(Key::Enter));
    runtime.repeat_key(KeyEvent::from(Key::Enter));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!answered(&runtime), "{:?}", actions(&runtime));
    assert!(runtime.find("approval").is_some());
}

#[test]
fn a_held_return_in_the_field_sends_nothing() {
    let mut runtime = scene("approval");
    runtime.click("message");
    for letter in "Move them away instead".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    // Plain, and with ⌘ on a Mac or Ctrl elsewhere, which sends whatever the setting says.
    let mac = cfg!(target_os = "macos");
    let held = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        ..Mods::default()
    };
    for mods in [Mods::default(), held] {
        runtime.repeat_key(KeyEvent {
            key: Key::Enter,
            mods,
        });
        settle(&mut runtime);
    }
    assert!(!answered(&runtime), "{:?}", actions(&runtime));
    assert_eq!(&*main_of(&runtime).draft.text, "Move them away instead");
}

#[test]
fn a_message_while_an_approval_waits_declines_it_with_the_text() {
    let mut runtime = scene("approval");
    runtime.click("message");
    enter(&mut runtime, "Move them away instead");
    settle(&mut runtime);
    assert!(
        matches!(last(&runtime), Action::Decide { decision: Decision::Decline, feedback: Some(text), .. } if text == "Move them away instead"),
        "{:?}",
        last(&runtime)
    );
    assert_eq!(&*main_of(&runtime).draft.text, "");
    // A refusal that does not arrive gives the text back.
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .heard(Event::NotAnswered {
                thread: "t1".into(),
                request: "delete".into(),
                feedback: Some("Move them away instead".into()),
                reason: "Not connected.".into(),
                maybe_arrived: false,
            });
    });
    settle(&mut runtime);
    assert_eq!(&*main_of(&runtime).draft.text, "Move them away instead");
    click(&mut runtime, "approve");
    assert!(matches!(last(&runtime), Action::Decide { .. }));
}

#[test]
fn an_approval_that_did_not_arrive_waits_to_be_given_again() {
    let decisions = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|action| matches!(action, Action::Decide { .. }))
            .count()
    };
    for reason in [
        "The connection broke before the server answered.",
        "Not connected.",
    ] {
        let mut runtime = scene("approval");
        click(&mut runtime, "approve");
        assert_eq!(decisions(&runtime), 1);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::NotAnswered {
                thread: "t1".into(),
                request: "delete".into(),
                feedback: None,
                reason: reason.into(),
                maybe_arrived: false,
            });
            let view = main.view.clone();
            main.show_at_once(view);
        });
        settle(&mut runtime);
        // It stands there with why, and nothing goes by itself.
        assert!(runtime.find("approval").is_some());
        assert_eq!(decisions(&runtime), 1);
        // Whoever reads that presses later than a double press (row 459).
        runtime.frame(1.0);
        click(&mut runtime, "approve");
        assert_eq!(decisions(&runtime), 2);
    }
}

#[test]
fn an_approval_answered_elsewhere_becomes_a_line() {
    let mut runtime = scene("approval");
    assert!(runtime.find("approval").is_some());
    change(&mut runtime, "delete", resolve);
    assert!(runtime.find("approval").is_none());
    assert!(runtime.find("approve").is_none());
    assert!(main_of(&runtime).approvals().next().is_none());
}

#[test]
fn the_diff_of_a_change_is_asked_for_and_put_away() {
    let mut runtime = scene("approval-change");
    let asked: Vec<&Action> = actions(&runtime)
        .iter()
        .filter(|action| matches!(action, Action::Details { open: true, .. }))
        .collect();
    assert_eq!(asked.len(), 2, "{asked:?}");
    click(&mut runtime, "review");
    assert!(matches!(
        last(&runtime),
        Action::Details { open: false, .. }
    ));
    assert!(runtime.find("diff").is_none());
}

#[test]
fn questions_are_chosen_from_one_after_the_other() {
    let mut runtime = scene("question");
    click(&mut runtime, "choice:0");
    click(&mut runtime, "answer");
    // The second question takes several.
    click(&mut runtime, "choice:0");
    click(&mut runtime, "choice:1");
    click(&mut runtime, "previous");
    click(&mut runtime, "answer");
    click(&mut runtime, "answer");
    let Action::Answer {
        request, answers, ..
    } = last(&runtime)
    else {
        panic!("{:?}", last(&runtime));
    };
    assert_eq!(request, "which");
    assert_eq!(
        serde_json::to_string(answers).expect("json"),
        r#"{"limit":"200 m","stations":["Fog","Tides"]}"#
    );
}

#[test]
fn digits_choose_while_nothing_has_the_keyboard() {
    let mut runtime = scene("question");
    // Not right after another key.
    runtime.frame(1.0);
    runtime.key(KeyEvent::from(Key::Text("2".to_owned())));
    settle(&mut runtime);
    let chosen = main_of(&runtime).answer().expect("an answer");
    assert_eq!(chosen.selected, ["500 m"]);
    // One's own has a field.
    click(&mut runtime, ANSWER);
    enter(&mut runtime, "1 km");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).ask().expect("a question").index, 1);
}

/// Presses what the choice says, and nothing else.
fn press_badge(runtime: &mut Runtime<App>, choice: &str) {
    let said = badge(runtime, choice).expect("a badge");
    // Not right after another key.
    runtime.frame(1.0);
    let held = if cfg!(target_os = "macos") {
        "⌥"
    } else {
        "Alt+"
    };
    match said.strip_prefix(held) {
        Some(digit) => alt(runtime, digit),
        None => {
            runtime.key(KeyEvent::from(Key::Text(said)));
            settle(runtime);
        }
    }
}

#[test]
fn a_choice_says_what_to_press_for_it_in_the_field_and_out_of_it() {
    let selected = |runtime: &Runtime<App>| main_of(runtime).answer().expect("an answer").selected;
    let mut runtime = scene("question");
    // In the answer's field a digit alone is typed into it.
    click(&mut runtime, ANSWER);
    assert_ne!(badge(&runtime, "choice:1").as_deref(), Some("2"));
    press_badge(&mut runtime, "choice:1");
    assert_eq!(selected(&runtime), ["500 m"]);
    assert_eq!(main_of(&runtime).answer_field.text, "");

    // Out of the field the digit is enough, and the choice says so at once.
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    assert_eq!(badge(&runtime, "choice:0").as_deref(), Some("1"));
    press_badge(&mut runtime, "choice:0");
    assert_eq!(selected(&runtime), ["200 m"]);

    // In the message field it is a letter of the message.
    click(&mut runtime, "message");
    assert_eq!(badge(&runtime, "choice:1"), None);
    runtime.key(KeyEvent::from(Key::Text("2".to_owned())));
    settle(&mut runtime);
    assert_eq!(selected(&runtime), ["200 m"]);
    assert_eq!(main_of(&runtime).draft.text, "2");
}

#[test]
fn the_answer_has_a_field_and_the_message_keeps_its_own() {
    let mut runtime = scene("question");
    let words = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        [&main.draft, &main.answer_field].map(|field| field.text.to_string())
    };
    click(&mut runtime, "message");
    runtime.key(KeyEvent::from(Key::Text("Also".to_owned())));
    click(&mut runtime, ANSWER);
    runtime.key(KeyEvent::from(Key::Text("800 m".to_owned())));
    settle(&mut runtime);
    assert_eq!(words(&runtime), ["Also", "800 m"]);
    // Another thread and back: both are where they were.
    click(&mut runtime, "t4/card");
    assert_eq!(words(&runtime), ["", ""]);
    click(&mut runtime, "t1/card");
    change(&mut runtime, "limit", |_| {});
    assert_eq!(words(&runtime), ["Also", "800 m"]);
    // Answered somewhere else: what was typed goes under the message.
    change(&mut runtime, "limit", resolve);
    assert_eq!(words(&runtime), ["Also\n\n800 m", ""]);
    assert!(runtime.find("question").is_none());
}

/// The line in the conversation leads to the pill also where that stands open already: the
/// keyboard goes there, and never on a button that answers.
#[test]
fn the_line_of_what_waits_brings_the_keyboard_to_the_pill() {
    for (name, line, lands) in [
        ("question", "question-waits", ANSWER),
        ("approval", "approval-waits", "pill-line"),
    ] {
        let mut runtime = scene(name);
        open_question(&mut runtime);
        let before = actions(&runtime).len();
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.answer_field.insert("800 m");
        });
        settle(&mut runtime);
        click(&mut runtime, line);
        let on = { runtime.elements().into_iter() }.find(|one| one.focused);
        let on = on.map(|one| one.path).unwrap_or_default();
        assert!(on.contains(lands), "{name}: the keyboard is on {on:?}");
        // The second of two quick presses is not one on the answer that stands there.
        let at = |runtime: &Runtime<App>| {
            { main_of(runtime).ask() }.map(|ask| (ask.index, ask.responding))
        };
        let step = at(&runtime);
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!(at(&runtime), step, "{name}");
        assert_eq!(
            actions(&runtime).len(),
            before,
            "{name}: nothing is answered"
        );
    }
}

/// Return in the answer's field does what the "Send shortcut" says, as in the message field.
#[test]
fn return_in_the_answer_follows_the_send_shortcut() {
    let command = Mods {
        cmd: true,
        ..Mods::default()
    };
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    for (setting, words, mods, goes_on) in [
        ("enter", "800 m", Mods::default(), true),
        ("enter", "800 m", shift, false),
        ("mod-enter", "800 m", Mods::default(), false),
        ("mod-enter", "800 m", command, true),
        ("mod-enter-multiline", "800 m", Mods::default(), true),
        ("mod-enter-multiline", "800\nm", Mods::default(), false),
        ("mod-enter-multiline", "800\nm", command, true),
    ] {
        let mut runtime = scene("question");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.keep_preference("sendShortcut", json!(setting));
        });
        click(&mut runtime, ANSWER);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.answer_field.insert(words);
        });
        settle(&mut runtime);
        runtime.frame(1.0);
        let at = |runtime: &Runtime<App>| {
            let ask = main_of(runtime)
                .ask()
                .map(|ask| (ask.index, ask.responding));
            ask.expect("a question")
        };
        let before = at(&runtime);
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods,
        });
        settle(&mut runtime);
        let case = format!("{setting}, {words:?}, {mods:?}");
        assert_eq!(at(&runtime) != before, goes_on, "{case}");
        if !goes_on {
            let text = main_of(&runtime).answer_field.text.to_string();
            assert_eq!(text, format!("{words}\n"), "{case}");
        }
    }
}

#[test]
fn a_question_can_be_dismissed_when_it_also_takes_a_later_answer() {
    let mut runtime = scene("question");
    assert!(runtime.find("skip").is_none());
    change(&mut runtime, "limit", |kind| {
        if let Kind::Question(asked) = kind {
            asked.message = true;
        }
    });
    click(&mut runtime, "dismiss");
    assert!(
        matches!(last(&runtime), Action::Dismiss { request, .. } if request == "which"),
        "{:?}",
        last(&runtime)
    );
}

/// Whether the choices of "More" are there.
fn unfolded(runtime: &Runtime<App>) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| !one.exiting && one.key.as_deref() == Some("option:cancel"))
}

/// Every stop that was sent, whatever thread it is for.
fn stopped(runtime: &Runtime<App>) -> usize {
    ["t1", "t3", ASIDE]
        .iter()
        .map(|thread| stops_of(runtime, thread).len())
        .sum()
}

fn escape(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Escape));
    settle(runtime);
}

#[test]
fn escape_closes_the_other_options_and_the_turn_goes_on() {
    let mut runtime = scene("approval");
    click(&mut runtime, "more");
    assert!(unfolded(&runtime));
    escape(&mut runtime);
    assert!(!unfolded(&runtime));
    assert_eq!(stopped(&runtime), 0, "the turn goes on");
    assert!(!answered(&runtime));
    // With nothing open Escape stops the turn, as before.
    escape(&mut runtime);
    assert_eq!(stopped(&runtime), 1);
}

/// The web app's menu is gone as soon as one of its options is chosen.
#[test]
fn escape_stops_the_turn_once_an_option_was_chosen() {
    let mut runtime = scene("approval");
    click(&mut runtime, "more");
    click(&mut runtime, "option:cancel");
    assert!(answered(&runtime));
    escape(&mut runtime);
    assert_eq!(stopped(&runtime), 1);
}

#[test]
fn escape_folds_the_options_of_a_side_chat_s_approval() {
    let mut runtime = side_scene("streaming");
    let more = json!({"requestId": "may", "requestKind": "command", "prompt": "make"});
    let may = item("may", "approval_request", more);
    let pending = json!([{"id": "may", "kind": "command", "status": "pending",
        "responseCapability": {"type": "live"}, "createdAt": "2026-12-21T10:00:00.000Z"}]);
    hear(&mut runtime, &[may], &pending);
    click(&mut runtime, "more");
    assert!(unfolded(&runtime));
    escape(&mut runtime);
    assert!(!unfolded(&runtime));
    assert_eq!(stopped(&runtime), 0);
    // The side chat has the keyboard: the turn of the thread beside it is not meant.
    escape(&mut runtime);
    assert_eq!(stops_of(&runtime, ASIDE).len(), 1, "its own turn");
    assert_eq!(stopped(&runtime), 1, "the thread's goes on");
}

#[test]
fn escape_folds_the_options_in_the_second_pane() {
    let mut runtime = scene("beside-approval");
    let (_, right) = both(&runtime);
    press(&mut runtime, right, "more");
    assert!(unfolded(&runtime));
    escape(&mut runtime);
    assert!(!unfolded(&runtime));
    assert_eq!(stopped(&runtime), 0);
    escape(&mut runtime);
    assert_eq!(stops_of(&runtime, "t3").len(), 1);
}

/// The answer is on its way while one looks at what else waits, and comes back to it.
#[test]
fn an_answer_on_its_way_is_not_sent_again_after_a_look_at_another_request() {
    let mut runtime = scene("question");
    let approval: Arc<Item> = {
        let other = scene("approval");
        let thread = main_of(&other).thread().expect("a thread");
        let waits =
            |item: &&Arc<Item>| matches!(&item.kind, Kind::Approval(one) if one.waiting.pending);
        Arc::clone(thread.items.iter().find(waits).expect("an approval"))
    };
    let sent = |runtime: &Runtime<App>| {
        let sent = actions(runtime).iter();
        sent.filter(|one| matches!(one, Action::Answer { .. }))
            .count()
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        while sent_none(main) {
            let value = {
                let (_, _, question) = main.asks().expect("a question");
                requests::value_of(&question.options[0]).to_owned()
            };
            main.pick(&value, scenes::NOW);
            main.advance();
        }
        let mut view = main.view.clone();
        let mut thread = view.thread.as_deref().expect("a thread").clone();
        thread.items = { thread.items.iter().cloned() }.chain([approval]).collect();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(sent(&runtime), 1);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.turn_ask(false);
        assert!(main.ask().is_none(), "the approval is shown");
        main.turn_ask(false);
        assert!(main.ask().is_some_and(|ask| ask.responding));
        main.advance();
    });
    settle(&mut runtime);
    assert_eq!(sent(&runtime), 1);
}

fn sent_none(main: &talia_native::app::Main) -> bool {
    main.ask().is_some_and(|ask| !ask.responding)
}

/// As any step of the work: when it was asked for is there under the pointer.
#[test]
fn an_answered_approval_has_its_time() {
    let mut runtime = scene("approval");
    // They are folded into one line.
    click(&mut runtime, "group:listed");
    let elements = runtime.elements().into_iter();
    let texts: Vec<String> = elements.filter_map(|one| one.text).collect();
    let timed = |command: &str| {
        let pairs = texts.windows(2);
        { pairs.filter(|pair| pair[0] == command) }.any(|pair| pair[1].contains(':'))
    };
    assert!(timed("ls data/tides-*"), "{texts:?}");
    assert!(timed("cp -r data /tmp/backup"), "{texts:?}");
}
