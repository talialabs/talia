//! Where a side chat can go wrong: a second click, the digits, its cards, its tab and a delete.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::{SIZE, host_with};
use talia_native_client::attached::File;
use talia_native_client::requests::Decision;
use talia_native_client::timeline::Row;
use talia_native_client::{Action, Event, NOT_REACHED, News, Refusal, Store};
use talia_native_testing::{Home, Server, call};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, beside, enter, scene, settle, stands};

pub(crate) const ASIDE: &str = "thread-aside";

/// A scene with a side chat of its thread in the panel, which the test then says what is in.
pub(crate) fn side_scene(name: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    open_aside(&mut runtime);
    runtime
}

/// Gives the open thread a side chat and shows it in the panel.
pub(crate) fn open_aside(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let parent = main.thread_id().expect("a thread").to_owned();
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let mut row = (**shell.thread(&parent).expect("its row")).clone();
        row.id = ASIDE.to_owned();
        row.title = "An aside".to_owned();
        row.kin.side_chat = true;
        row.kin.parent = Some(parent);
        shell.threads.push(Arc::new(row));
        main.show_at_once(view);
        main.open_side_chat(ASIDE);
    });
    settle(runtime);
}

fn snapshot_of(items: &[Value], requests: &Value) -> Value {
    let rows: Vec<Value> = (items.iter())
        .map(|item| {
            json!({"position": 0, "visibility": "local", "sourceThreadId": ASIDE,
                "sourceItemId": item["id"], "item": item})
        })
        .collect();
    json!({"kind": "snapshot", "snapshotSequence": 100, "projection": {
        "runs": [{"id": "run", "status": "running", "startedAt": "2026-12-21T10:00:00.000Z"}],
        "turnItems": items, "visibleTurnItems": rows, "runtimeRequests": requests,
    }})
}

/// The server says what is in the side chat.
pub(crate) fn hear(runtime: &mut Runtime<App>, items: &[Value], requests: &Value) {
    hear_of(runtime, ASIDE, items, requests);
}

/// [`hear`], for another side chat.
pub(crate) fn hear_of(runtime: &mut Runtime<App>, chat: &str, items: &[Value], requests: &Value) {
    hear_snapshot(runtime, chat, snapshot_of(items, requests));
}

/// The server says all of a side chat.
pub(crate) fn hear_snapshot(runtime: &mut Runtime<App>, chat: &str, snapshot: Value) {
    let number = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow } if follow.payload["threadId"] == chat => {
                Some(*number)
            }
            _ => None,
        });
    let number = number.expect("the side chat is followed");
    heard(
        runtime,
        Event::Streamed {
            number,
            news: News::Values(vec![snapshot]),
        },
    );
}

fn heard(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("the main screen").heard(event));
    settle(runtime);
}

/// The list and the thread are said again, as with any change.
fn said_again(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_at_once(main.view.clone());
    });
    settle(runtime);
}

pub(crate) fn item(id: &str, kind: &str, more: Value) -> Value {
    let mut item = json!({"id": id, "type": kind, "runId": "run", "nodeId": "node",
        "ordinal": 1, "status": "running"});
    for (key, value) in more.as_object().expect("an object") {
        item[key] = value.clone();
    }
    item
}

pub(crate) fn request(id: &str, kind: &str, status: &str) -> Value {
    json!({"id": id, "kind": kind, "status": status, "responseCapability": {"type": "live"},
        "createdAt": "2026-12-21T10:00:00.000Z"})
}

/// A question of the side chat, with one part for each pair of choices.
pub(crate) fn asked(parts: &[(&str, [&str; 2])]) -> Value {
    let questions: Vec<Value> = (parts.iter())
        .map(|(id, choices)| {
            let options =
                choices.map(|label| json!({"label": label, "description": "As it says."}));
            json!({"id": id, "header": "H", "question": format!("Which {id}?"),
                "multiSelect": false, "options": options})
        })
        .collect();
    item(
        "q",
        "user_input_request",
        json!({"requestId": "ask", "questions": questions}),
    )
}

pub(crate) fn waits() -> Value {
    json!([request("ask", "user_input", "pending")])
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.text.is_some_and(|text| text.contains(words)))
}

/// The choice has a badge with this digit.
/// What a choice says is to be pressed for it.
pub(crate) fn badge(runtime: &Runtime<App>, choice: &str) -> Option<String> {
    let inside = format!("/{choice}/badge/");
    let mut elements = runtime.elements().into_iter();
    elements.find_map(|one| one.text.filter(|_| one.path.contains(&inside)))
}

pub(crate) fn alt(runtime: &mut Runtime<App>, digit: &str) {
    runtime.key(KeyEvent {
        key: Key::Text(digit.to_owned()),
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    settle(runtime);
}

fn field(runtime: &Runtime<App>) -> String {
    let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
    chat.field.text.clone()
}

pub(crate) fn side_choice(runtime: &Runtime<App>) -> Vec<String> {
    let asked = main_of(runtime).side_asked(ASIDE).expect("a question");
    asked.3.selected
}

fn part(runtime: &Runtime<App>) -> usize {
    main_of(runtime)
        .side_asked(ASIDE)
        .expect("a question")
        .1
        .index
}

fn answers(runtime: &Runtime<App>) -> Vec<String> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Answer { answers, .. } => Some(serde_json::to_string(answers).expect("json")),
        _ => None,
    });
    sent.collect()
}

#[test]
fn a_second_click_answers_nothing_nobody_read() {
    let mut runtime = side_scene("tools");
    let two = asked(&[("station", ["Fog", "Tides"]), ("time", ["Day", "Night"])]);
    hear(&mut runtime, &[two], &waits());
    runtime.click("side-choice:0");
    runtime.frame(FRAME);
    press(&mut runtime, "side-choice:0");
    assert_eq!(part(&runtime), 0);
    assert!(answers(&runtime).is_empty());

    // The set is answered one part after the other.
    press(&mut runtime, "side-answer");
    assert_eq!(part(&runtime), 1);
    press(&mut runtime, "side-choice:1");
    press(&mut runtime, "side-answer");
    assert_eq!(answers(&runtime), [r#"{"station":"Fog","time":"Night"}"#]);
}

/// As in the web app, "Next" and "Submit answers" are off until something is chosen.
#[test]
fn the_button_of_a_question_waits_for_an_answer() {
    let mut runtime = side_scene("tools");
    let two = asked(&[("station", ["Fog", "Tides"]), ("time", ["Day", "Night"])]);
    hear(&mut runtime, &[two], &waits());
    let off = |runtime: &Runtime<App>| {
        let mut shown = runtime.elements().into_iter();
        let button = shown.find(|one| one.key.as_deref() == Some("side-answer"));
        button.expect("the button").disabled
    };
    for (at, choice) in ["side-choice:0", "side-choice:1"].into_iter().enumerate() {
        assert_eq!(part(&runtime), at);
        assert!(off(&runtime), "question {at}");
        press(&mut runtime, choice);
        assert!(!off(&runtime), "question {at}, chosen");
        press(&mut runtime, "side-answer");
    }
    assert_eq!(answers(&runtime).len(), 1);
}

#[test]
fn a_digit_belongs_to_the_question_with_the_keyboard() {
    // The thread asks, and so does its side chat.
    let mut runtime = side_scene("question");
    hear(
        &mut runtime,
        &[asked(&[("colour", ["Red", "Blue"])])],
        &waits(),
    );
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    // The keyboard is in its field, where the digit alone is typed.
    let first = if cfg!(target_os = "macos") {
        "⌥1"
    } else {
        "Alt+1"
    };
    assert_eq!(badge(&runtime, "side-choice:0").as_deref(), Some(first));
    assert_eq!(badge(&runtime, "choice:0"), None);
    runtime.frame(1.0);
    alt(&mut runtime, "2");
    assert_eq!(side_choice(&runtime), ["Blue"]);
    let main = |runtime: &Runtime<App>| {
        beside::talk(runtime, |main| main.answer().expect("an answer").selected)
    };
    assert!(main(&runtime).is_empty());

    press(&mut runtime, "pill-answer");
    assert_eq!(badge(&runtime, "choice:0").as_deref(), Some(first));
    assert_eq!(badge(&runtime, "side-choice:0"), None);
    alt(&mut runtime, "1");
    assert_eq!(main(&runtime).len(), 1);
    assert_eq!(side_choice(&runtime), ["Blue"]);

    // A real keyboard: Option types another sign there, and the key says which digit it is.
    let first = main(&runtime);
    option_key(&mut runtime, PhysicalKeyCode::Digit2, "™");
    assert_ne!(main(&runtime), first);
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    option_key(&mut runtime, PhysicalKeyCode::Digit1, "¡");
    assert_eq!(side_choice(&runtime), ["Red"]);
    assert_eq!(field(&runtime), "");
}

fn option_key(runtime: &mut Runtime<App>, key: PhysicalKeyCode, typed: &str) {
    let mods = Mods {
        alt: true,
        ..Mods::default()
    };
    let press = PhysicalInput::Key {
        key,
        mods,
        pressed: true,
        repeat: false,
        text: Some(typed.to_owned()),
        consumed_mods: Mods::default(),
    };
    let event = KeyEvent {
        key: Key::Text(typed.to_owned()),
        mods,
    };
    runtime.physical_key_input(press, event, None);
    settle(runtime);
}

#[test]
fn a_half_typed_answer_stays_when_its_question_is_withdrawn() {
    let mut runtime = side_scene("tools");
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    enter_words(&mut runtime, "keep this");
    let one = asked(&[("colour", ["Red", "Blue"])]);
    hear(&mut runtime, std::slice::from_ref(&one), &waits());
    assert_eq!(field(&runtime), "");
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    enter_words(&mut runtime, "half");
    let gone = json!([request("ask", "user_input", "cancelled")]);
    hear(&mut runtime, &[one], &gone);
    assert!(main_of(&runtime).side_asked(ASIDE).is_none());
    assert_eq!(field(&runtime), "keep this\n\nhalf");
}

/// Typed and not sent.
fn enter_words(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn a_side_chat_keeps_the_card_of_its_approval() {
    let mut runtime = side_scene("tools");
    let may = item(
        "may",
        "approval_request",
        json!({"requestId": "may", "requestKind": "command", "prompt": "make"}),
    );
    let pending = json!([request("may", "command", "pending")]);
    hear(&mut runtime, &[may], &pending);
    let decided = |runtime: &Runtime<App>| {
        let decides = actions(runtime).iter();
        decides
            .filter(|action| matches!(action, Action::Decide { thread, .. } if thread == ASIDE))
            .count()
    };
    press(&mut runtime, "approve");
    assert_eq!(decided(&runtime), 1);
    // On its way: the buttons stay off, whatever else changes.
    said_again(&mut runtime);
    runtime.click("approve");
    settle(&mut runtime);
    assert_eq!(decided(&runtime), 1);

    let refused = |reason: &str, maybe_arrived| Event::NotAnswered {
        thread: ASIDE.to_owned(),
        request: "may".to_owned(),
        feedback: None,
        reason: reason.to_owned(),
        maybe_arrived,
    };
    heard(&mut runtime, refused("The server said no.", false));
    said_again(&mut runtime);
    assert!(says(&runtime, "The server said no."));

    // Whoever reads that presses later than a double press (row 459).
    runtime.frame(1.0);
    press(&mut runtime, "approve");
    assert_eq!(decided(&runtime), 2);
    heard(&mut runtime, refused("The connection broke.", true));
    said_again(&mut runtime);
    assert!(says(&runtime, "The connection broke."));
}

#[test]
fn a_file_dropped_while_the_side_chat_asks_goes_into_the_answer() {
    let mut runtime = side_scene("tools");
    let one = asked(&[("station", ["Fog", "Tides"])]);
    hear(&mut runtime, &[one], &waits());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.add_to_side_message(ASIDE, "src/lamp.rs");
    });
    let chat = main_of(&runtime).side_chat(ASIDE).expect("the side chat");
    let words = talia_native::app::quotes::written(&chat.field);
    assert_eq!(words, "[lamp.rs](src/lamp.rs) ");
}

/// The thread above the side chat is told that it asks, and what: its pill could ask the same.
fn asks_below(runtime: &mut Runtime<App>, items: &[Value], requests: &Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let parent = main.view.shell.thread(ASIDE).expect("its row");
        let parent = parent.kin.parent.clone().expect("a thread above");
        let under = std::collections::HashMap::from([(parent, vec![ASIDE.to_owned()])]);
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        shell.approving = Arc::new(under.clone());
        shell.questioning = Arc::new(under);
        main.show_at_once(view);
    });
    settle(runtime);
    // The newest stream is the pill's, the one before it the panel's.
    hear(runtime, items, requests);
    let all = actions(runtime).iter().filter_map(|action| match action {
        Action::Follow { number, follow } if follow.payload["threadId"] == ASIDE => Some(*number),
        _ => None,
    });
    let first = all.min().expect("the panel's");
    let snapshot = snapshot_of(items, requests);
    heard(
        runtime,
        Event::Streamed {
            number: first,
            news: News::Values(vec![snapshot]),
        },
    );
}

/// What the pills of the panes ask.
fn in_pills(runtime: &mut Runtime<App>) -> Vec<String> {
    let main = runtime.state.main_mut().expect("the main screen");
    let panes = main.panes().into_iter();
    panes
        .filter_map(|pane| main.in_pane(pane, |main| main.pill_ask()).flatten())
        .map(|shown| shown.waits.request)
        .collect()
}

#[test]
fn what_a_side_chat_in_the_panel_asks_is_not_in_the_pill_too() {
    let may = item(
        "may",
        "approval_request",
        json!({"requestId": "may", "requestKind": "command", "prompt": "make"}),
    );
    let question = asked(&[("colour", ["Red", "Blue"])]);
    let pending = json!([request("may", "command", "pending")]);
    for (one, waiting, id) in [(may, pending, "may"), (question, waits(), "ask")] {
        let mut runtime = side_scene("tools");
        asks_below(&mut runtime, &[one], &waiting);
        assert_eq!(in_pills(&mut runtime), Vec::<String>::new(), "{id}");
        // Another tab lies over it: the pill asks.
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_surface(Surface::Diff);
        });
        settle(&mut runtime);
        assert_eq!(in_pills(&mut runtime), [id]);
    }
}

#[test]
fn an_approval_is_decided_once_in_whichever_pane() {
    let mut runtime = side_scene("tools");
    let may = item(
        "may",
        "approval_request",
        json!({"requestId": "may", "requestKind": "command", "prompt": "make"}),
    );
    let pending = json!([request("may", "command", "pending")]);
    asks_below(&mut runtime, &[may], &pending);
    let main = runtime.state.main_mut().expect("the main screen");
    let panes = main.panes();
    assert!(panes.len() > 1);
    for pane in panes {
        main.in_pane(pane, |main| main.decide("may", Decision::Accept));
    }
    let decides = actions(&runtime).iter();
    let decides = decides.filter(|action| matches!(action, Action::Decide { .. }));
    assert_eq!(decides.count(), 1);
}

fn decides(runtime: &Runtime<App>) -> usize {
    let decides = actions(runtime).iter();
    let decides = decides.filter(|action| matches!(action, Action::Decide { .. }));
    decides.count()
}

/// Another tab lies over the side chat: what it asks is in the pill.
fn put_away(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::Diff);
    });
    settle(runtime);
}

/// Approved in the panel, which closes before the server has said anything: the pill shows the
/// same request, and takes no second decision until the first is said not to have arrived.
#[test]
fn an_approval_decided_in_a_panel_that_closed_is_not_decided_again_in_the_pill() {
    let may = item(
        "may",
        "approval_request",
        json!({"requestId": "may", "requestKind": "command", "prompt": "make"}),
    );
    let mut runtime = side_scene("tools");
    asks_below(
        &mut runtime,
        &[may],
        &json!([request("may", "command", "pending")]),
    );
    press(&mut runtime, "approve");
    assert_eq!(decides(&runtime), 1);

    put_away(&mut runtime);
    assert_eq!(in_pills(&mut runtime), ["may"]);
    let presses = |runtime: &mut Runtime<App>, key: &str| {
        stands(runtime);
        press(runtime, key);
    };
    for key in ["decline", "approve"] {
        presses(&mut runtime, key);
    }
    assert_eq!(decides(&runtime), 1, "it was decided");

    heard(
        &mut runtime,
        Event::NotAnswered {
            thread: ASIDE.to_owned(),
            request: "may".to_owned(),
            feedback: None,
            reason: "The server said no.".to_owned(),
            maybe_arrived: false,
        },
    );
    assert!(says(&runtime, "The server said no."));
    presses(&mut runtime, "decline");
    assert_eq!(decides(&runtime), 2, "the first did not arrive");
}

/// The question of a thread under this one stands in the pill with the name of who asks and the
/// way there, and its answer goes to that thread.
#[test]
fn a_question_from_below_says_whose_it_is_and_is_answered_there() {
    let mut runtime = side_scene("tools");
    let question = asked(&[("colour", ["Red", "Blue"])]);
    asks_below(&mut runtime, &[question], &waits());
    put_away(&mut runtime);
    assert_eq!(in_pills(&mut runtime), ["ask"]);
    let labels: Vec<String> = { runtime.elements().into_iter() }
        .filter_map(|one| one.label)
        .collect();
    for label in ["Question from An aside", "Open question: An aside"] {
        assert!(labels.iter().any(|one| one == label), "{label}: {labels:?}");
    }
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        // The panel is a pane of its own, with the keyboard.
        let talk = main.talk_pane();
        let answered = main.in_pane(talk, |main| {
            main.pick("Blue", 0);
            main.advance();
        });
        answered.expect("the conversation");
    });
    settle(&mut runtime);
    let sent: Vec<_> = { actions(&runtime).iter() }
        .filter_map(|action| match action {
            Action::Answer {
                thread, request, ..
            } => Some((thread.as_str(), request.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [(ASIDE, "ask")]);
}

/// The deletes that were asked for.
fn deletes(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.payload["type"] == "thread.delete" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

#[test]
fn a_tab_closed_on_unsent_words_keeps_its_side_chat() {
    let close = |runtime: &mut Runtime<App>| {
        let cross = beside::cross(runtime, &format!("side:{ASIDE}"));
        press(runtime, &cross);
    };
    let typed_in = format!("side-field-{ASIDE}");

    let mut runtime = side_scene("tools");
    press(&mut runtime, &typed_in);
    enter_words(&mut runtime, "not sent yet");
    close(&mut runtime);
    assert!(deletes(&runtime).is_empty());
    assert_eq!(field(&runtime), "not sent yet");

    // Sent, and the server does not show it yet.
    let mut runtime = side_scene("tools");
    press(&mut runtime, &typed_in);
    enter(&mut runtime, "on its way");
    settle(&mut runtime);
    close(&mut runtime);
    assert!(deletes(&runtime).is_empty());

    // Never touched: the server is left to say whether it was written to.
    let mut runtime = side_scene("tools");
    close(&mut runtime);
    let asked = deletes(&runtime);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1["onlyIfUnused"], true);
}

#[test]
fn a_session_that_may_only_read_keeps_an_unused_side_chat_with_its_closed_tab() {
    let mut runtime = side_scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let numbers = talia_native::usage_scenes::sessions_asked(main);
        assert!(
            !numbers.is_empty(),
            "the session is asked about with the chat"
        );
        for number in numbers {
            let session = json!({"authenticated": true, "scopes": ["orchestration:read"]});
            let file = Ok(File {
                bytes: session.to_string().into_bytes().into(),
                decoded: None,
            });
            main.heard(Event::Fetched { number, file });
        }
    });
    settle(&mut runtime);
    let cross = beside::cross(&runtime, &format!("side:{ASIDE}"));
    press(&mut runtime, &cross);
    assert!(deletes(&runtime).is_empty());
}

/// A side chat is never the open thread: what is said of its message is read in the thread beside it.
#[test]
fn a_side_message_that_was_not_sent_says_so_where_it_is_seen() {
    let typed_in = format!("side-field-{ASIDE}");
    for (maybe_arrived, said) in [
        (false, "Side chat: Not sent. The connection broke."),
        (
            true,
            "Side chat: It is not known whether the message was sent. The connection broke. Look \
             at the thread before you send it again.",
        ),
    ] {
        let mut runtime = side_scene("tools");
        press(&mut runtime, &typed_in);
        enter(&mut runtime, "on its way");
        settle(&mut runtime);
        let sent = actions(&runtime).iter().find_map(|action| match action {
            Action::Send { thread, message } if thread == ASIDE => Some(message.clone()),
            _ => None,
        });
        heard(
            &mut runtime,
            Event::NotSent {
                thread: ASIDE.to_owned(),
                message: sent.expect("the message"),
                reason: "The connection broke.".to_owned(),
                maybe_arrived,
            },
        );
        assert_eq!(field(&runtime), "on its way");
        assert_eq!(beside::notice(&runtime).as_deref(), Some(said));
    }
}

#[test]
fn a_side_message_that_arrived_leaves_its_words_aside_while_a_question_has_the_field() {
    let mut runtime = side_scene("tools");
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    enter(&mut runtime, "on its way");
    settle(&mut runtime);
    let sent = actions(&runtime).iter().find_map(|action| match action {
        Action::Send { thread, message } if thread == ASIDE => Some(message.clone()),
        _ => None,
    });
    let sent = sent.expect("the message");
    let question = asked(&[("colour", ["Red", "Blue"])]);
    hear(&mut runtime, std::slice::from_ref(&question), &waits());
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    enter_words(&mut runtime, "Green");
    heard(
        &mut runtime,
        Event::NotSent {
            thread: ASIDE.to_owned(),
            message: sent.clone(),
            reason: "The connection broke.".to_owned(),
            maybe_arrived: true,
        },
    );
    // Not in the answer.
    assert_eq!(field(&runtime), "Green");
    let message = item(
        "sent",
        "user_message",
        json!({"messageId": sent.id, "text": "on its way", "attachments": [],
            "createdBy": "user", "creationSource": "web", "status": "completed"}),
    );
    hear(&mut runtime, &[message.clone(), question], &waits());
    assert_eq!(field(&runtime), "Green");
    hear(&mut runtime, &[message], &json!([]));
    assert_eq!(field(&runtime), "Green");
}

#[test]
fn a_delete_is_shown_and_a_lost_one_is_not_called_failed() {
    let mut runtime = side_scene("tools");
    press(&mut runtime, "delete-side");
    // Its thread is not in the list, archived say: it can be deleted all the same.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let side = shell.threads.iter_mut().find(|row| row.id == ASIDE);
        Arc::make_mut(side.expect("its row")).kin.parent = Some("archived".to_owned());
        main.show_at_once(view);
    });
    settle(&mut runtime);
    press(&mut runtime, "delete-side-confirm");
    let asked = deletes(&runtime);
    assert_eq!(asked.len(), 1);
    assert!(says(&runtime, "Deleting side chat"));
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    enter(&mut runtime, "too late");
    settle(&mut runtime);
    assert!(
        !actions(&runtime)
            .iter()
            .any(|action| matches!(action, Action::Send { .. }))
    );
    assert_eq!(field(&runtime), "too late");

    heard(
        &mut runtime,
        Event::Answered {
            number: asked[0].0,
            answer: Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: "The connection broke.".to_owned(),
            }),
        },
    );
    assert_eq!(
        beside::notice(&runtime).as_deref(),
        Some("It is not known whether the side chat was deleted. The connection broke.")
    );
    assert!(!says(&runtime, "Deleting side chat"));
}

/// The app thinks a side chat unused while the server knows better: the delete that goes with the
/// tab says `onlyIfUnused`, so the server keeps it.
#[test]
fn a_written_side_chat_survives_its_closed_tab_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(
        &mut runtime,
        "the answer and the end of its turn",
        |runtime| runtime.find("fork-answer").is_some(),
    );

    let sides = |runtime: &Runtime<App>| {
        let lines = main_of(runtime).side_chats();
        lines
            .into_iter()
            .map(|line| line.thread)
            .collect::<Vec<_>>()
    };
    let make = |runtime: &mut Runtime<App>, count: usize| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.new_side_chat(String::new());
        });
        until(runtime, "the side chat", |runtime| {
            let shown = main_of(runtime).surface().map(|surface| surface.id());
            sides(runtime).len() == count
                && shown.is_some_and(|id| {
                    let thread = id.trim_start_matches("side:");
                    main_of(runtime).side_chat(thread).is_some()
                })
        });
        settle(runtime);
        let shown = main_of(runtime).surface().expect("a tab").id();
        shown.trim_start_matches("side:").to_owned()
    };
    let first = make(&mut runtime, 1);
    // Another is shown, so the first is read no more; then it is written to from elsewhere.
    make(&mut runtime, 2);
    let write = |id: &str| {
        json!({"type": "message.dispatch", "commandId": id, "createdBy": "user",
            "creationSource": "web", "threadId": first, "messageId": id, "text": "From elsewhere",
            "attachments": [], "deliveryIntent": "auto",
            "dispatchMode": {"type": "start_immediately"}})
    };
    let elsewhere = write("message-elsewhere");
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &elsewhere));
    let cross = beside::cross(&runtime, &format!("side:{first}"));
    runtime.click(&cross);
    // What is asked after the delete on the same socket is answered after it.
    make(&mut runtime, 3);
    // The server refuses a message to a thread that is gone.
    let after = write("message-after");
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &after));
    assert!(sides(&runtime).contains(&first));
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A side chat's message stands in the side chat at once, and nowhere else.
#[test]
fn a_message_sent_in_a_side_chat_stands_there_at_once() {
    let typed_in = format!("side-field-{ASIDE}");
    let mut runtime = side_scene("tools");
    press(&mut runtime, &typed_in);
    enter(&mut runtime, "on its way");
    settle(&mut runtime);
    let sent = actions(&runtime).iter().find_map(|action| match action {
        Action::Send { thread, message } if thread == ASIDE => Some(message.clone()),
        _ => None,
    });
    let sent = sent.expect("the message");
    let stands = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
        let theirs = main_of(runtime).rows.iter().map(|entry| &entry.row);
        let here =
            |row: &Row| matches!(row, Row::Item(item) if item.message.as_ref() == Some(&sent.id));
        assert!(!theirs.into_iter().any(here));
        chat.rows.iter().any(here)
    };
    assert!(stands(&runtime));
    heard(
        &mut runtime,
        Event::NotSent {
            thread: ASIDE.to_owned(),
            message: sent.clone(),
            reason: "The connection broke.".to_owned(),
            maybe_arrived: false,
        },
    );
    assert!(!stands(&runtime));
}
