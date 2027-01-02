//! What asks in a side chat is what asks in the thread: the same choices, the field for an answer of
//! one's own, the button that goes on. Who answers with the keyboard keeps it in the side chat. And
//! with something asked in both, an answer goes to the thread whose question or approval it is.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::workflows::Scope;
use talia_native::workflows_scenes;
use talia_native_client::Action;

use crate::escape::run_a_turn;
use crate::forks::side_faults::{asked, badge, hear, item, open_aside, request, waits};
use crate::line_cut::connects;
use crate::panes::both;
use crate::window::{actions, main_of, stops_of};
use crate::{beside, enter_text, scene, scene_in, settle};

const ASIDE: &str = "thread-aside";
const FIELD: &str = "side-field-thread-aside";

fn found(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| !one.exiting && one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

/// What has the keyboard. In a field that is the editor inside it: the field is named.
fn held(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    let held = all.find(|one| one.focused)?;
    match held.key.as_deref() {
        Some("input") => {
            let mut above = held.path.rsplit('/');
            let field =
                above.find(|part| !["input", "scroll"].contains(part) && !part.starts_with('#'));
            field.map(str::to_owned)
        }
        _ => held.key,
    }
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

/// What is chosen of the side chat's question.
fn chosen(runtime: &Runtime<App>) -> Vec<String> {
    let asked = main_of(runtime).side_asked(ASIDE);
    asked.expect("a question").3.selected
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
        let named = { runtime.elements().into_iter() }
            .filter(|one| one.path.starts_with(&field.path))
            .any(|one| one.accessible_name.as_deref() == Some("Your answer"));
        assert!(named, "{wide}: the field says what it is for");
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
    // As in the thread the next question has a button of its own: a second press sends nothing.
    assert_eq!(held(&runtime), None);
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
    for key in ["side-choice:0", "side-answer", "message"] {
        runtime.frame(1.0);
        runtime.click(key);
        settle(&mut runtime);
    }
    assert_eq!(answered(&runtime).len(), 1);
    hear(&mut runtime, &[], &json!([]));
    assert_eq!(held(&runtime).as_deref(), Some("message"));
}

/// Who pressed a choice in the side chat means it with the next key as well.
#[test]
fn a_press_in_the_side_chat_makes_the_digits_its_own() {
    let mut runtime = beside_a_question(&[two()], &waits());
    runtime.click("message");
    settle(&mut runtime);
    runtime.frame(1.0);
    runtime.click("side-choice:0");
    settle(&mut runtime);
    stroke(&mut runtime, Key::Text("2".to_owned()));
    assert_eq!(chosen(&runtime), ["Tides"]);
    untouched(&runtime, "after a press");
    assert_eq!(badge(&runtime, "choice:1"), None);
}

/// Plain words take no keyboard: the pane as a whole has it then, and the keys are the side chat's.
#[test]
fn a_press_on_the_words_of_a_side_chat_makes_its_keys_its_own() {
    let mut runtime = beside_a_question(&[two()], &waits());
    runtime.click("message");
    settle(&mut runtime);
    runtime.frame(1.0);
    runtime.click("side-question-text");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
    assert_eq!(badge(&runtime, "side-choice:1").as_deref(), Some("2"));
    stroke(&mut runtime, Key::Text("2".to_owned()));
    assert_eq!(chosen(&runtime), ["Tides"]);
    untouched(&runtime, "a digit");
    stroke(&mut runtime, Key::Text("x".to_owned()));
    assert_eq!(typed(&runtime), "x");
    untouched(&runtime, "a letter");
}

/// Two questions of a subagent of the agent's own program, which takes no messages.
fn without_a_field() -> Runtime<App> {
    let mut runtime = scene("tools");
    open_aside(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = std::sync::Arc::make_mut(&mut view.shell);
        let row = shell.threads.iter_mut().find(|row| row.id == ASIDE);
        let row = std::sync::Arc::make_mut(row.expect("its line"));
        row.runs_under.clone_from(&row.kin.parent);
        (row.kin.agent, row.kin.side_chat) = (true, false);
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let mut both = two();
    both["questions"][1]["multiSelect"] = json!(true);
    hear(&mut runtime, &[both], &waits());
    assert!(runtime.find(FIELD).is_none());
    runtime
}

/// The row of the question in the side chat's conversation. The thread's own may have one, too.
fn press_its_row(runtime: &mut Runtime<App>) {
    let mut all = runtime.elements().into_iter();
    let row = all.find(|one| one.path.contains(ASIDE) && one.path.ends_with("/question-waits"));
    let [x, y, wide, high] = row.expect("the row").rect;
    let (x, y) = (x + wide / 2.0, y + high / 2.0);
    runtime.frame(1.0);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

/// "Question waiting" leads to the answer: here to the side chat's own, and never to that of the thread
/// beside it, which asks as well.
#[test]
fn the_row_of_a_question_in_a_side_chat_leads_to_its_field() {
    let alone = asking(&[two()], &waits());
    for mut runtime in [alone, beside_a_question(&[two()], &waits())] {
        runtime.click("message");
        settle(&mut runtime);
        press_its_row(&mut runtime);
        assert_eq!(held(&runtime).as_deref(), Some(FIELD));
        assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
        enter_text(&mut runtime, "Rain");
        assert_eq!(typed(&runtime), "Rain");

        // As a tab the chat has the keyboard in its field from the start, and the row leads there, too.
        runtime.frame(1.0);
        runtime.click("to-tab");
        settle(&mut runtime);
        assert_eq!(held(&runtime).as_deref(), Some(FIELD));
        for elsewhere in [false, true] {
            if elsewhere {
                runtime.update(|_, tx| tx.blur());
                settle(&mut runtime);
                assert_eq!(held(&runtime), None);
            }
            press_its_row(&mut runtime);
            assert_eq!(held(&runtime).as_deref(), Some(FIELD), "{elsewhere}");
        }
        enter_text(&mut runtime, "y");
        assert_eq!(typed(&runtime), "Rainy");
    }
}

/// One that takes no messages is asked in the pill of the thread it runs under, where there is a field.
#[test]
fn the_row_of_a_question_in_a_pane_without_a_field_leads_somewhere() {
    let mut runtime = without_a_field();
    runtime.click("message");
    settle(&mut runtime);
    press_its_row(&mut runtime);
    let at = held(&runtime);
    let places = ["pill-answer", "side-choice:0"];
    assert!(
        at.as_deref().is_some_and(|at| places.contains(&at)),
        "{at:?}"
    );
}

/// What stands in the field elsewhere is on the card.
#[test]
fn a_question_of_a_pane_without_a_field_is_answered_on_its_card() {
    let mut runtime = without_a_field();
    let mut press = |key: &str| {
        runtime.frame(1.0);
        runtime.click(key);
        settle(&mut runtime);
        index(&runtime)
    };
    assert_eq!(press("side-choice:0"), 0);
    assert_eq!(press("side-answer"), 1);
    assert_eq!(press("side-previous"), 0);
    assert_eq!(press("side-answer"), 1);
    for key in ["side-choice:0", "side-choice:1", "side-answer"] {
        press(key);
    }
    let here = (ASIDE.to_owned(), "ask".to_owned());
    assert_eq!(answered(&runtime), [here]);
}

/// Nor are letters typed there for the message of the thread beside it.
#[test]
fn a_letter_in_a_pane_without_a_field_goes_nowhere() {
    let mut runtime = without_a_field();
    runtime.frame(1.0);
    runtime.click("side-question-text");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
    let before = held(&runtime);
    for letter in ["x", " "] {
        stroke(&mut runtime, Key::Text(letter.to_owned()));
        let written = beside::talk(&runtime, |main| main.draft.text.clone());
        assert_eq!(written, "", "after {letter:?}");
        assert_eq!(held(&runtime), before, "after {letter:?}");
    }
}

/// Its own Stop is over it, and it has no list of models: no key is for the thread beside it instead.
#[test]
fn the_keys_of_a_message_do_nothing_in_a_pane_without_a_field() {
    let mut runtime = without_a_field();
    assert!(run_a_turn(&mut runtime));
    runtime.frame(1.0);
    runtime.click("side-question-text");
    settle(&mut runtime);
    stroke(&mut runtime, Key::Escape);
    let mac = cfg!(target_os = "macos");
    let mods = rune::Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        shift: true,
        ..rune::Mods::default()
    };
    let key = Key::Command('m');
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).menu(), None);
    assert_eq!(beside::talk(&runtime, |main| main.menu()), None);
    for thread in ["t1", ASIDE] {
        assert!(stops_of(&runtime, thread).is_empty(), "{thread}");
    }
}

/// The page with the runs shows a thread beside one of them: it has the keys only in the pane with
/// that page.
#[test]
fn a_thread_beside_a_run_takes_no_keys_of_another_pane() {
    let mut runtime = scene_in("beside-question", (1_900.0, 900.0), crate::goes_on);
    let (left, right) = both(&runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.focus_pane(left);
        main.set_config(&workflows_scenes::config());
        main.open_page(Page::Workflows);
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_workflows(&[workflows_scenes::list()]);
        main.set_workflows_scope(Scope::NeedsYou);
        main.set_workflow_detail(&workflows_scenes::release_with_links());
        main.show_workflows_detail(true);
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let links = main.workflow_links(None).in_app;
        let thread = links.into_iter().find(|one| one.thread().is_some());
        let thread = thread.cloned().expect("a thread of the run");
        main.toggle_workflow_beside(thread);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).workflow_beside().is_some());
    let goes_into = |runtime: &mut Runtime<App>, pane| {
        runtime.update(move |app, tx| {
            app.main_mut().expect("the main screen").focus_pane(pane);
            tx.blur();
        });
        runtime.frame(1.0);
        settle(runtime);
    };
    goes_into(&mut runtime, left);
    let run = main_of(&runtime).side_has_keyboard().map(str::to_owned);
    assert_eq!(run.as_deref(), Some("thread-notes"));
    stroke(&mut runtime, Key::Text("2".to_owned()));
    goes_into(&mut runtime, right);
    untouched(&runtime, "on the page");
    assert_eq!(main_of(&runtime).side_has_keyboard(), None);
    stroke(&mut runtime, Key::Text("2".to_owned()));
    assert_ne!(of_thread(&runtime), (0, Vec::new()), "the thread's");

    // And a real side chat, beside the same page.
    open_aside(&mut runtime);
    hear(&mut runtime, &[two()], &waits());
    runtime.frame(1.0);
    runtime.click("side-choice:0");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
    stroke(&mut runtime, Key::Text("2".to_owned()));
    assert_eq!(chosen(&runtime), ["Tides"]);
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

/// What was answered: the thread and its request.
fn answered(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let sent = actions(runtime).iter().filter_map(|one| match one {
        Action::Answer {
            thread, request, ..
        }
        | Action::Decide {
            thread, request, ..
        }
        | Action::Dismiss { thread, request } => Some((thread.clone(), request.clone())),
        _ => None,
    });
    sent.collect()
}

fn may() -> (Value, Value) {
    let run = json!({"requestId": "may", "requestKind": "command", "prompt": "make"});
    let pending = json!([request("may", "command", "pending")]);
    (item("may", "approval_request", run), pending)
}

/// An approval waits in the open thread, and another one, or none, in its side chat.
fn both_ask_to(items: &[Value], requests: &Value) -> Runtime<App> {
    let mut runtime = scene("approval");
    open_aside(&mut runtime);
    hear(&mut runtime, items, requests);
    runtime.frame(1.0);
    settle(&mut runtime);
    runtime
}

/// Where the button of this key is, in the side chat or beside it.
fn place(runtime: &Runtime<App>, key: &str, side: bool) -> String {
    let inside = format!("/side-pane-{ASIDE}/");
    let mut all = runtime.elements().into_iter();
    all.find(|one| {
        let here = one.path.contains(&inside) == side;
        !one.exiting && here && one.key.as_deref() == Some(key)
    })
    .unwrap_or_else(|| panic!("no {key}, side {side}"))
    .path
}

#[test]
fn with_two_approvals_each_button_decides_its_own() {
    let open = main_of(&scene("approval")).thread_id().map(str::to_owned);
    let open = open.expect("a thread");
    let (run, pending) = may();
    for button in ["approve", "decline"] {
        for side in [true, false] {
            for by_key in [true, false] {
                let mut runtime = both_ask_to(std::slice::from_ref(&run), &pending);
                let path = place(&runtime, button, side);
                match by_key {
                    true => {
                        crate::no_second_approve::tab_to(&mut runtime, &path);
                        stroke(&mut runtime, Key::Enter);
                    }
                    false => {
                        runtime.click(&path);
                        settle(&mut runtime);
                    }
                }
                let of = match side {
                    true => (ASIDE.to_owned(), "may".to_owned()),
                    false => (open.clone(), "delete".to_owned()),
                };
                let case = format!("{button}, side {side}, key {by_key}");
                assert_eq!(answered(&runtime), [of], "{case}");
            }
        }
    }
}

/// A side chat has what was said before it, also an approval that the thread still waits for. That
/// one is the thread's.
#[test]
fn an_approval_that_a_side_chat_only_inherited_is_decided_in_its_thread() {
    let run = json!({"requestId": "delete", "requestKind": "command", "prompt": "make"});
    let mut runtime = both_ask_to(&[item("old", "approval_request", run)], &json!([]));
    let open = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let path = place(&runtime, "approve", false);
    runtime.click(&path);
    settle(&mut runtime);
    assert_eq!(answered(&runtime), [(open, "delete".to_owned())]);
}

/// Return and Escape approve and decline without a button, where the settings say so: that is the
/// open thread's approval, and never while the keyboard is in the side chat. Nor does Escape stop
/// the turn of that thread, wherever in the side chat the keyboard is, or nowhere after a press there.
#[test]
fn bare_keys_in_a_side_chat_decide_nothing_in_the_thread() {
    let (run, pending) = may();
    for key in [Key::Enter, Key::Escape] {
        let mut runtime = both_ask_to(std::slice::from_ref(&run), &pending);
        runtime.state.bare_keys_approve = true;
        // The box with the command takes the keyboard to be scrolled.
        let path = place(&runtime, "approval-words-box", true);
        crate::no_second_approve::tab_to(&mut runtime, &path);
        assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
        stroke(&mut runtime, key.clone());
        assert!(answered(&runtime).is_empty(), "{key:?}");
    }
    for bare in [true, false] {
        for at in [Some("approval-words-box"), Some("approve"), None] {
            let mut runtime = both_ask_to(std::slice::from_ref(&run), &pending);
            runtime.state.bare_keys_approve = bare;
            let open = beside::talk(&runtime, |main| {
                assert!(main.is_running());
                main.thread_id().expect("a thread").to_owned()
            });
            let path = place(&runtime, at.unwrap_or("approve"), true);
            crate::no_second_approve::tab_to(&mut runtime, &path);
            if at.is_none() {
                runtime.update(|_, tx| tx.blur());
                settle(&mut runtime);
            }
            assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
            stroke(&mut runtime, Key::Escape);
            assert!(stops_of(&runtime, &open).is_empty(), "{at:?}, {bare}");
            assert!(answered(&runtime).is_empty(), "{at:?}, {bare}");
        }
    }
}

#[test]
fn a_digit_answers_the_question_where_the_keyboard_is() {
    let picked = |runtime: &Runtime<App>| (of_thread(runtime).1, chosen(runtime));
    let mut runtime = beside_a_question(&[two()], &waits());
    goes_to(&mut runtime, "side-choice:0");
    stroke(&mut runtime, Key::Text("2".to_owned()));
    let (thread, side) = picked(&runtime);
    assert_eq!((thread.len(), side), (0, vec!["Tides".to_owned()]));

    // With Tab, as the pill has to have opened before its choices take the keyboard.
    let mut runtime = beside_a_question(&[two()], &waits());
    let path = place(&runtime, "choice:0", false);
    crate::no_second_approve::tab_to(&mut runtime, &path);
    stroke(&mut runtime, Key::Text("2".to_owned()));
    let (thread, side) = picked(&runtime);
    assert_eq!((thread.len(), side.len()), (1, 0));
}

/// The tab is closed after the answer and before the server has taken it: the keyboard is not
/// taken to a side chat that is opened again later.
#[test]
fn a_side_chat_that_was_closed_meanwhile_takes_no_keyboard() {
    let (run, pending) = may();
    let mut runtime = asking(&[run], &pending);
    goes_to(&mut runtime, "approve");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(held(&runtime).as_deref(), Some("approve"), "until it goes");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::Diff);
    });
    settle(&mut runtime);
    hear(&mut runtime, &[], &json!([]));
    assert_ne!(held(&runtime).as_deref(), Some(FIELD));
}

/// A question in the thread, and this in its side chat, with a clock that goes on.
fn beside_a_question(items: &[Value], requests: &Value) -> Runtime<App> {
    let mut runtime = crate::scene_timed("question", crate::goes_on);
    open_aside(&mut runtime);
    hear(&mut runtime, items, requests);
    runtime.frame(1.0);
    settle(&mut runtime);
    runtime
}

/// What is chosen of the thread's question, and where one is in it.
fn of_thread(runtime: &Runtime<App>) -> (usize, Vec<String>) {
    let main = main_of(runtime);
    let asked = main.with_pane(main.talk_pane(), |main| {
        Some((main.ask()?.index, main.answer()?.selected))
    });
    asked.flatten().expect("the thread's question")
}

fn untouched(runtime: &Runtime<App>, case: &str) {
    assert_eq!(of_thread(runtime), (0, Vec::new()), "{case}");
    let others = answered(runtime).into_iter();
    let others: Vec<_> = others.filter(|(thread, _)| thread != ASIDE).collect();
    assert!(others.is_empty(), "{case}: {others:?}");
    let message = beside::talk(runtime, |main| main.draft.text.clone());
    assert_eq!(message, "", "{case}: in the thread's message");
}

/// The last choice goes by itself after a moment, and its card is switched off. Another digit then
/// is for nobody, and after a refusal it is the side chat's again.
#[test]
fn a_digit_while_the_answer_is_on_its_way_is_not_the_threads() {
    let one = asked(&[("station", ["Fog", "Tides"])]);
    let mut runtime = beside_a_question(&[one], &waits());
    goes_to(&mut runtime, "side-choice:0");
    stroke(&mut runtime, Key::Text("2".to_owned()));
    crate::double_press::wait(&mut runtime, 0.5);
    settle(&mut runtime);
    let here = (ASIDE.to_owned(), "ask".to_owned());
    assert_eq!(answered(&runtime), std::slice::from_ref(&here));
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
    assert!(held(&runtime).is_some_and(|key| key.starts_with("side-choice:")));
    stroke(&mut runtime, Key::Text("2".to_owned()));
    assert_eq!(answered(&runtime).len(), 1);
    untouched(&runtime, "on its way");

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(talia_native_client::Event::NotAnswered {
            thread: ASIDE.to_owned(),
            request: "ask".to_owned(),
            feedback: None,
            reason: "The server said no.".to_owned(),
            maybe_arrived: false,
        });
    });
    settle(&mut runtime);
    stroke(&mut runtime, Key::Text("1".to_owned()));
    crate::double_press::wait(&mut runtime, 0.5);
    settle(&mut runtime);
    assert_eq!(answered(&runtime), [here.clone(), here]);
    untouched(&runtime, "refused");
}

/// Answered on another device, or withdrawn: what is typed next is the side chat's too.
#[test]
fn a_card_that_goes_by_itself_leaves_the_keyboard_in_the_side_chat() {
    let question = (two(), waits(), "side-choice:1");
    let (run, pending) = may();
    for (item, requests, button) in [question, (run, pending, "approve")] {
        let mut runtime = beside_a_question(&[item], &requests);
        goes_to(&mut runtime, button);
        hear(&mut runtime, &[], &json!([]));
        assert_eq!(held(&runtime).as_deref(), Some(FIELD), "{button}");
        // Return that was under way sends nothing.
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        stroke(&mut runtime, Key::Text("2".to_owned()));
        untouched(&runtime, button);
        assert_eq!(typed(&runtime), "2", "{button}");
        assert!(answered(&runtime).is_empty(), "{button}");
    }
}

/// With the keyboard nowhere a key is for the side chat that had it last, until the person goes to
/// the thread.
#[test]
fn a_key_is_for_the_side_chat_until_the_person_goes_elsewhere() {
    let mut runtime = beside_a_question(&[], &json!([]));
    goes_to(&mut runtime, FIELD);
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    assert_eq!(held(&runtime), None);
    for key in ["2", "x"] {
        stroke(&mut runtime, Key::Text(key.to_owned()));
    }
    untouched(&runtime, "the side chat's");
    assert_eq!(typed(&runtime), "2x");

    goes_to(&mut runtime, "message");
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).side_has_keyboard(), None);
    stroke(&mut runtime, Key::Text("2".to_owned()));
    assert_ne!(of_thread(&runtime), (0, Vec::new()), "the thread's");
    assert_eq!(typed(&runtime), "2x");
}

/// Who has gone on to the next approval stays there when the one before goes.
#[test]
fn the_keyboard_is_not_taken_from_the_next_approval() {
    let run = |id: &str| {
        let what = json!({"requestId": id, "requestKind": "command", "prompt": "make"});
        item(id, "approval_request", what)
    };
    let waiting = |id: &str| request(id, "command", "pending");
    let both = json!([waiting("may"), waiting("can")]);
    let mut runtime = asking(&[run("may"), run("can")], &both);
    let approves: Vec<String> = { runtime.elements().into_iter() }
        .filter(|one| !one.exiting && one.key.as_deref() == Some("approve"))
        .map(|one| one.path)
        .collect();
    assert_eq!(approves.len(), 2, "{approves:?}");
    runtime.frame(1.0);
    crate::no_second_approve::tab_to(&mut runtime, &approves[0]);
    stroke(&mut runtime, Key::Enter);
    let first = answered(&runtime);
    assert_eq!(first.len(), 1);
    crate::no_second_approve::tab_to(&mut runtime, &approves[1]);
    let (gone, left) = match first[0].1.as_str() {
        "may" => ("may", "can"),
        _ => ("can", "may"),
    };
    assert_ne!(gone, left);
    hear(&mut runtime, &[run(left)], &json!([waiting(left)]));
    assert_eq!(held(&runtime).as_deref(), Some("approve"));
    assert_eq!(answered(&runtime), first);
}

/// The card of a side chat is a row that is drawn anew only when something of it changes.
#[test]
fn an_approval_of_a_side_chat_is_greyed_while_the_line_is_cut() {
    let (run, pending) = may();
    let mut runtime = asking(&[run], &pending);
    let line = |runtime: &mut Runtime<App>, is: bool| {
        runtime.update(|app, _| connects(app.main_mut().expect("paired"), is));
        settle(runtime);
    };
    let before = found(&runtime, "approve").rect;
    assert!(!found(&runtime, "approve").disabled);
    line(&mut runtime, false);
    assert!(found(&runtime, "approve").disabled && found(&runtime, "decline").disabled);
    assert_eq!(found(&runtime, "approve").rect, before);
    runtime.click("approve");
    settle(&mut runtime);
    assert!(answered(&runtime).is_empty());
    line(&mut runtime, true);
    assert!(!found(&runtime, "approve").disabled);
    // Right after the other press it would be the second of a double click.
    runtime.frame(1.0);
    runtime.click("approve");
    settle(&mut runtime);
    assert_eq!(answered(&runtime), [(ASIDE.to_owned(), "may".to_owned())]);
}

/// What is written instead of allowing declines. While the line is cut it stays in its field.
#[test]
fn words_in_a_side_chat_decline_nothing_while_the_line_is_cut() {
    let (run, pending) = may();
    let mut runtime = asking(&[run], &pending);
    runtime.click(FIELD);
    settle(&mut runtime);
    stroke(&mut runtime, Key::Text("No".to_owned()));
    let line = |runtime: &mut Runtime<App>, is: bool| {
        runtime.update(|app, _| connects(app.main_mut().expect("paired"), is));
        settle(runtime);
    };
    line(&mut runtime, false);
    let before = found(&runtime, "approve").rect;
    stroke(&mut runtime, Key::Enter);
    assert!(answered(&runtime).is_empty());
    assert_eq!(typed(&runtime), "No");
    assert_eq!(found(&runtime, "approve").rect, before);
    let said = crate::window::toasted(&runtime).map(|(title, _)| title);
    assert!(said.is_some_and(|said| said.starts_with("Reconnecting")));
    line(&mut runtime, true);
    stroke(&mut runtime, Key::Enter);
    assert_eq!(answered(&runtime), [(ASIDE.to_owned(), "may".to_owned())]);
    assert_eq!(typed(&runtime), "");
}

/// The only question of a side chat: a choice would send it.
#[test]
fn a_question_of_a_side_chat_waits_for_the_line() {
    let mut runtime = asking(&[asked(&[("way", ["Tides", "Stars"])])], &waits());
    let line = |runtime: &mut Runtime<App>, is: bool| {
        runtime.update(|app, _| connects(app.main_mut().expect("paired"), is));
        settle(runtime);
    };
    assert!(!found(&runtime, "side-choice:0").disabled);
    line(&mut runtime, false);
    assert!(found(&runtime, "side-choice:0").disabled);
    runtime.click("side-choice:0");
    settle(&mut runtime);
    runtime.frame(1.0);
    settle(&mut runtime);
    assert!(answered(&runtime).is_empty() && chosen(&runtime).is_empty());
    line(&mut runtime, true);
    assert!(!found(&runtime, "side-choice:0").disabled);
}

/// A wider answer from the menu: the keyboard was over the window as it was chosen.
#[test]
fn after_an_answer_of_the_menu_the_keyboard_is_in_the_side_chats_field() {
    let (run, pending) = may();
    let mut runtime = beside_a_question(&[run], &pending);
    goes_to(&mut runtime, "more");
    for key in [Key::Enter, Key::Down, Key::Enter] {
        stroke(&mut runtime, key);
    }
    let here = (ASIDE.to_owned(), "may".to_owned());
    assert_eq!(answered(&runtime), [here]);
    hear(&mut runtime, &[], &json!([]));
    assert_eq!(held(&runtime).as_deref(), Some(FIELD));
    stroke(&mut runtime, Key::Text("2".to_owned()));
    untouched(&runtime, "after the menu");
}

/// The press was for an approval that has gone: it is not sent to the open thread.
#[test]
fn an_approval_that_waits_nowhere_is_not_decided() {
    let mut runtime = scene("approval");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.decide("gone", talia_native_client::requests::Decision::Accept);
    });
    settle(&mut runtime);
    assert!(answered(&runtime).is_empty());
}

#[test]
fn what_is_written_while_the_answer_is_on_its_way_is_not_lost() {
    let one = asked(&[("station", ["Fog", "Tides"])]);
    let mut runtime = asking(&[one], &waits());
    goes_to(&mut runtime, FIELD);
    enter_text(&mut runtime, "Rain");
    goes_to(&mut runtime, "side-answer");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(answered(&runtime).len(), 1);
    goes_to(&mut runtime, FIELD);
    enter_text(&mut runtime, " And then?");
    hear(&mut runtime, &[], &json!([]));
    assert_eq!(typed(&runtime), "And then?");
}

/// In a pane that is too narrow for both words one stands over the other, whole.
#[test]
fn the_words_of_both_answers_are_whole_in_a_narrow_pane() {
    let (run, pending) = may();
    for wide in [1_280.0, 900.0, 400.0] {
        let mut runtime = scene_in("tools", (wide, 860.0), || talia_native::scenes::NOW);
        open_aside(&mut runtime);
        hear(&mut runtime, std::slice::from_ref(&run), &pending);
        for key in ["decline", "approve"] {
            let button = found(&runtime, key).rect;
            assert!(button[2] >= 80.0, "{wide}: {key} {button:?}");
        }
    }
}
