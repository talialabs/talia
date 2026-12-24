//! Open rows, approvals and questions, with a list in place of a server.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native_client::requests::Decision;
use talia_native_client::thread::{Item, Kind, ThreadView};
use talia_native_client::{Action, Event};

use crate::window::{actions, main_of};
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
