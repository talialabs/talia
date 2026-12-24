//! Open rows, approvals and questions, with a list in place of a server.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native_client::requests::Decision;
use talia_native_client::thread::{Item, Kind, ThreadView};
use talia_native_client::{Action, Event};

use crate::forks::side_faults::{ASIDE, alt, badge, hear, item, side_scene};
use crate::panes::{both, press};
use crate::window::{actions, main_of, stops_of};
use crate::{enter, scene, settle};

fn last(runtime: &Runtime<App>) -> &Action {
    actions(runtime).last().expect("an action")
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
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
fn the_switch_makes_an_approval_count_for_the_session() {
    let mut runtime = scene("approval");
    // It is seen: a check in place of the shield.
    assert!(runtime.find("always-on").is_none());
    click(&mut runtime, "session");
    assert!(runtime.find("always-on").is_some());
    // And heard.
    let mut nodes = runtime.accessibility_tree().nodes.into_iter();
    let node = nodes.find(|(_, node)| format!("{:?}", node.toggled()) == "Some(True)");
    assert!(
        node.is_some_and(|(_, node)| node.label().is_some_and(|label| label.contains("lways")))
    );
    click(&mut runtime, "approve");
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
        assert!(runtime.find("delete/approval").is_some());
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
    assert!(runtime.find("delete/approval").is_some());
    change(&mut runtime, "delete", resolve);
    assert!(runtime.find("delete/approval").is_none());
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
    // The next digit after the choices writes one's own.
    runtime.key(KeyEvent::from(Key::Text("3".to_owned())));
    settle(&mut runtime);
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
    // In the field a digit alone is typed into the answer.
    click(&mut runtime, "message");
    assert_ne!(badge(&runtime, "choice:1").as_deref(), Some("2"));
    press_badge(&mut runtime, "choice:1");
    assert_eq!(selected(&runtime), ["500 m"]);
    assert_eq!(main_of(&runtime).draft.text, "");

    // Out of the field the digit is enough, and the choice says so at once.
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    assert_eq!(badge(&runtime, "choice:0").as_deref(), Some("1"));
    press_badge(&mut runtime, "choice:0");
    assert_eq!(selected(&runtime), ["200 m"]);

    // The one for words of one's own goes into the field, and the others follow.
    press_badge(&mut runtime, "own");
    assert_ne!(badge(&runtime, "choice:1").as_deref(), Some("2"));
    press_badge(&mut runtime, "choice:1");
    assert_eq!(selected(&runtime), ["500 m"]);
    assert_eq!(main_of(&runtime).draft.text, "");
}

#[test]
fn the_field_is_the_own_answer_and_the_message_comes_back() {
    let mut runtime = scene("question");
    // A message was being written before the question came.
    change(&mut runtime, "limit", resolve);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("Also".to_owned())));
    settle(&mut runtime);
    change(&mut runtime, "limit", |kind| {
        if let Kind::Question(asked) = kind {
            asked.waiting.pending = true;
        }
    });
    assert_eq!(&*main_of(&runtime).draft.text, "");
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("800 m".to_owned())));
    settle(&mut runtime);
    // Another thread and back: both are where they were.
    click(&mut runtime, "t4/card");
    assert_eq!(&*main_of(&runtime).draft.text, "");
    click(&mut runtime, "t1/card");
    change(&mut runtime, "limit", |_| {});
    assert_eq!(&*main_of(&runtime).draft.text, "800 m");
    // Answered somewhere else: what was typed goes under the message.
    change(&mut runtime, "limit", resolve);
    assert_eq!(&*main_of(&runtime).draft.text, "Also\n\n800 m");
    assert!(runtime.find("question").is_none());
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

/// The key of what has the keyboard; a field's is the one around its input.
fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    let path = all.find(|one| one.focused)?.path;
    let mut steps = path
        .rsplit('/')
        .filter(|step| !matches!(*step, "input" | "scroll"));
    steps.next().map(ToOwned::to_owned)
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
fn escape_folds_the_other_options_and_the_turn_goes_on() {
    // With the keyboard nowhere, in the message field, on "More" and on a choice behind it.
    for at in ["", "message", "more", "option:cancel"] {
        let mut runtime = scene("approval");
        click(&mut runtime, "more");
        assert!(unfolded(&runtime), "{at}");
        match at {
            "" => runtime.update(|_, tx| tx.blur()),
            "message" => runtime.click(at),
            _ => runtime.update(move |_, tx| tx.focus(at, true)),
        }
        settle(&mut runtime);
        assert_eq!(held(&runtime).unwrap_or_default(), at);
        escape(&mut runtime);
        assert!(!unfolded(&runtime), "{at}: folded");
        assert_eq!(stopped(&runtime), 0, "{at}: the turn goes on");
        assert!(!answered(&runtime), "{at}");
        // The keyboard stays, and goes from a choice back to the button.
        let left = if at == "option:cancel" { "more" } else { at };
        assert_eq!(held(&runtime).unwrap_or_default(), left);
        // With nothing open Escape stops the turn, as before.
        escape(&mut runtime);
        assert_eq!(stopped(&runtime), 1, "{at}");
    }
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
fn escape_closes_a_menu_over_the_window_before_the_options() {
    let mut runtime = scene("approval");
    click(&mut runtime, "more");
    let before = runtime.elements().len();
    click(&mut runtime, "model");
    assert!(runtime.elements().len() > before, "the list is open");
    escape(&mut runtime);
    assert!(unfolded(&runtime), "the list closes first");
    escape(&mut runtime);
    assert!(!unfolded(&runtime));
    assert_eq!(stopped(&runtime), 0);
}

/// Of two approvals the keyboard goes back to the button of its own card.
#[test]
fn escape_gives_the_keyboard_back_to_the_card_it_was_on() {
    let mut runtime = scene("approval");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = Arc::make_mut(view.thread.as_mut().expect("a thread"));
        let mut items = thread.items.to_vec();
        let mut other = (**items.last().expect("the approval")).clone();
        "other".clone_into(&mut other.id);
        if let Kind::Approval(one) = &mut other.kind {
            "other".clone_into(&mut one.request);
        }
        items.push(Arc::new(other));
        thread.items = items.into();
        main.show_at_once(view);
        main.card("other", |card| card.more = true);
    });
    settle(&mut runtime);
    runtime.update(|_, tx| tx.focus("option:cancel", true));
    settle(&mut runtime);
    assert_eq!(held(&runtime).as_deref(), Some("option:cancel"));
    escape(&mut runtime);
    let mut all = runtime.elements().into_iter();
    let at = all.find(|one| one.focused).expect("a button").path;
    assert!(at.contains("more:other"), "{at}");
    assert_eq!(stopped(&runtime), 0);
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
    escape(&mut runtime);
    assert_eq!(stopped(&runtime), 1, "one of the two turns");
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
