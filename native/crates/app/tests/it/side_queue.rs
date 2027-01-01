//! What waits in a side chat stands over its field as it does over the thread's, with the same
//! buttons and keys, and none of them touches what waits in the thread beside it.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::app::workflows::Scope;
use talia_native::scenes::NOW;
use talia_native::workflows_scenes;
use talia_native_client::{Action, Refusal};

use crate::forks::side_faults::{asked, hear_snapshot, open_aside, waits};
use crate::window::{actions, main_of, stops_of};
use crate::{enter_text, many, scene, scene_in, settle};

const ASIDE: &str = "thread-aside";
const SIDE: Option<&str> = Some(ASIDE);
const FIELD: &str = "side-field-thread-aside";

/// What the server says of a side chat that works, with these messages behind its turn.
fn waiting(queued: &[(&str, &str)], items: &[Value], requests: &Value) -> Value {
    let mut runs =
        vec![json!({"id": "run", "status": "running", "startedAt": "2026-12-21T10:00:00.000Z"})];
    let mut messages = Vec::new();
    for (at, (run, text)) in queued.iter().enumerate() {
        let message = format!("m-{run}");
        runs.push(
            json!({"id": run, "status": "queued", "ordinal": at + 2, "queuePosition": at + 1,
                "userMessageId": message, "requestedAt": "2026-12-21T10:00:01.000Z"}),
        );
        messages.push(json!({"id": message, "role": "user", "text": text, "attachments": []}));
    }
    let rows = items.iter().map(|item| {
        json!({"position": 0, "visibility": "local", "sourceThreadId": ASIDE,
            "sourceItemId": item["id"], "item": item})
    });
    let rows: Vec<Value> = rows.collect();
    json!({"kind": "snapshot", "snapshotSequence": 100, "projection": {
        "runs": runs, "messages": messages, "turnItems": items, "visibleTurnItems": rows,
        "runtimeRequests": requests,
    }})
}

fn hears(runtime: &mut Runtime<App>, queued: &[(&str, &str)]) {
    hear_snapshot(runtime, ASIDE, waiting(queued, &[], &json!([])));
}

const TWO: [(&str, &str); 2] = [("s2", "Read the log."), ("s3", "Check the lamp.")];

/// A thread with four messages behind its turn, and beside it a side chat with two.
fn both() -> Runtime<App> {
    let mut runtime = scene("queue");
    open_aside(&mut runtime);
    hears(&mut runtime, &TWO);
    runtime
}

fn focus(runtime: &mut Runtime<App>, key: &'static str) {
    runtime.update(move |_, tx| tx.focus(key, true));
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    // Not the second of two presses.
    runtime.frame(1.0);
    runtime.click(key);
    settle(runtime);
}

fn stroke(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.frame(1.0);
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn send_first() -> (Key, Mods) {
    let mods = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };
    (Key::Enter, mods)
}

fn edit_last() -> (Key, Mods) {
    let mods = Mods {
        alt: true,
        ..Mods::default()
    };
    (Key::Up, mods)
}

fn typed(runtime: &Runtime<App>) -> String {
    let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
    chat.field.text.clone()
}

fn editing(runtime: &Runtime<App>) -> [Option<String>; 2] {
    let main = main_of(runtime);
    [SIDE, None].map(|side| main.editing_queued_of(side).map(str::to_owned))
}

/// What was done with queued messages: the thread, the message, and what.
fn done(runtime: &Runtime<App>) -> Vec<(String, String, String)> {
    let all = actions(runtime).iter().filter_map(|action| match action {
        Action::Queued { thread, run, into } => {
            let what = into.as_ref().map_or("remove", |_| "send");
            Some((thread.clone(), run.clone(), what.to_owned()))
        }
        Action::Call { call, .. } => {
            let kind = call.payload["type"].as_str()?.strip_prefix("queued-run.")?;
            let of = |name: &str| call.payload[name].as_str().unwrap_or_default().to_owned();
            Some((of("threadId"), of("runId"), kind.to_owned()))
        }
        _ => None,
    });
    all.collect()
}

fn one(run: &str, what: &str) -> Vec<(String, String, String)> {
    vec![(ASIDE.to_owned(), run.to_owned(), what.to_owned())]
}

/// Where `key` is, in the row `row` if one is named.
fn place(runtime: &Runtime<App>, row: &str, key: &str) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.key.as_deref() == Some(key) && one.path.contains(row));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

#[test]
fn what_waits_in_a_side_chat_is_drawn_as_in_the_thread() {
    let runtime = both();
    for button in [
        "move-up",
        "move-down",
        "send-queued",
        "edit-queued",
        "remove-queued",
    ] {
        let of = |run: &str| {
            let all = runtime.elements().into_iter();
            let row = format!("/{run}/");
            let mut all = all.filter(|one| one.path.contains(&row));
            let found = all.find(|one| one.key.as_deref() == Some(button));
            found.unwrap_or_else(|| panic!("no {button} of {run}"))
        };
        let (side, thread) = (of("s2"), of("r2"));
        assert_eq!(side.label, thread.label, "{button}");
        assert_eq!(side.rect[3], thread.rect[3], "{button}");
    }
    let says = |words: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.text.as_deref() == Some(words))
    };
    assert!(says("Read the log.") && says("Check the lamp."));
}

#[test]
fn each_button_acts_on_the_side_chats_own_queue() {
    for (button, run, what) in [
        ("s2/queue-buttons/send-queued", "s2", "send"),
        ("s3/queue-buttons/send-queued", "s3", "send"),
        ("s3/queue-buttons/remove-queued", "s3", "remove"),
        ("s3/queue-buttons/moves/move-up", "s3", "reorder"),
    ] {
        let mut runtime = both();
        press(&mut runtime, button);
        assert_eq!(done(&runtime), one(run, what), "{button}");
    }
}

#[test]
fn the_key_sends_the_first_message_of_the_queue_where_the_keyboard_is() {
    let mut runtime = both();
    focus(&mut runtime, FIELD);
    let (key, mods) = send_first();
    stroke(&mut runtime, key.clone(), mods);
    assert_eq!(done(&runtime), one("s2", "send"));

    // And from the thread's field it is the thread's.
    let mut runtime = both();
    press(&mut runtime, "message");
    assert_eq!(main_of(&runtime).side_has_keyboard(), None);
    stroke(&mut runtime, key.clone(), mods);
    let done = done(&runtime);
    assert!(done.len() == 1 && done[0].0 != ASIDE, "{done:?}");

    // A side chat where nothing waits sends nothing of the thread's.
    let mut runtime = both();
    hears(&mut runtime, &[]);
    focus(&mut runtime, FIELD);
    stroke(&mut runtime, key, mods);
    assert_eq!(self::done(&runtime), []);
}

/// Beside a workflow's run, where the page is not the thread's.
#[test]
fn the_keys_are_for_the_queue_of_a_thread_beside_a_run() {
    const NOTES: &str = "thread-notes";
    let beside = || {
        let mut runtime = scene_in("queue", (1_900.0, 900.0), || NOW);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.set_config(&workflows_scenes::config());
            main.open_page(Page::Workflows);
        });
        settle(&mut runtime);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let shell = Arc::make_mut(&mut view.shell);
            let mut row = (**shell.threads.first().expect("a row")).clone();
            row.id = NOTES.to_owned();
            shell.threads.push(Arc::new(row));
            main.show_at_once(view);
            main.set_workflows(&[workflows_scenes::list()]);
            main.set_workflows_scope(Scope::NeedsYou);
            main.set_workflow_detail(&workflows_scenes::release_with_links());
            main.show_workflows_detail(true);
        });
        settle(&mut runtime);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let links = main.workflow_links(None).in_app;
            let thread = links.into_iter().find(|one| one.thread() == Some(NOTES));
            let thread = thread.cloned().expect("a thread of the run");
            main.toggle_workflow_beside(thread);
        });
        settle(&mut runtime);
        hear_snapshot(&mut runtime, NOTES, waiting(&TWO, &[], &json!([])));
        press(&mut runtime, "side-field-thread-notes");
        assert_eq!(main_of(&runtime).side_has_keyboard(), Some(NOTES));
        runtime
    };
    let words = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(NOTES).expect("the thread");
        chat.field.text.clone()
    };
    // The first message that waits goes, and not the words in the field.
    let mut runtime = beside();
    enter_text(&mut runtime, "mine");
    let (key, mods) = send_first();
    stroke(&mut runtime, key, mods);
    let sent = ("s2".to_owned(), "send".to_owned());
    let all: Vec<_> = done(&runtime)
        .into_iter()
        .map(|one| (one.1, one.2))
        .collect();
    assert_eq!(all, [sent]);
    assert_eq!(words(&runtime), "mine");

    let mut runtime = beside();
    let (key, mods) = edit_last();
    stroke(&mut runtime, key, mods);
    let edited = main_of(&runtime).editing_queued_of(Some(NOTES));
    assert_eq!(edited, Some("s3"));
    assert_eq!(words(&runtime), "Check the lamp.");
}

/// While the first message is edited the key does not send it, here and in the thread, and the edit
/// goes on.
#[test]
fn the_key_leaves_the_message_that_is_edited() {
    for (edit, at) in [
        ("s2/queue-buttons/edit-queued", 0),
        ("r2/queue-buttons/edit-queued", 1),
    ] {
        let mut runtime = both();
        press(&mut runtime, edit);
        enter_text(&mut runtime, " Twice.");
        let (key, mods) = send_first();
        stroke(&mut runtime, key, mods);
        assert_eq!(done(&runtime), [], "{edit}");
        assert!(editing(&runtime)[at].is_some(), "{edit}");
    }
}

/// While a message is edited the key is the caret's in the thread too, also while it is held.
#[test]
fn the_key_does_not_begin_an_edit_anew_in_the_thread() {
    let mut runtime = both();
    press(&mut runtime, "message");
    let (key, mods) = edit_last();
    stroke(&mut runtime, key.clone(), mods);
    let edited = editing(&runtime);
    assert!(edited[1].is_some());
    // Two lines, so that the caret has somewhere to go.
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    stroke(&mut runtime, Key::Enter, shift);
    enter_text(&mut runtime, "Now.");
    let written = main_of(&runtime).draft.text.clone();
    assert!(written.ends_with("\nNow."), "{written}");
    let end = main_of(&runtime).draft.range();
    let held = PhysicalInput::Key {
        key: PhysicalKeyCode::ArrowUp,
        mods,
        pressed: true,
        repeat: true,
        text: None,
        consumed_mods: Mods::default(),
    };
    runtime.physical_key_input(
        held,
        KeyEvent {
            key: key.clone(),
            mods,
        },
        None,
    );
    settle(&mut runtime);
    assert_ne!(main_of(&runtime).draft.range(), end, "the caret moved");
    stroke(&mut runtime, key, mods);
    assert_eq!(editing(&runtime), edited);
    assert_eq!(main_of(&runtime).draft.text, written);
}

#[test]
fn the_key_edits_the_last_message_and_return_saves_it() {
    let mut runtime = both();
    focus(&mut runtime, FIELD);
    let (key, mods) = edit_last();
    stroke(&mut runtime, key.clone(), mods);
    assert_eq!(editing(&runtime), [Some("s3".to_owned()), None]);
    assert_eq!(typed(&runtime), "Check the lamp.");
    enter_text(&mut runtime, " Now.");
    // While it is edited the same key is the caret's, and nothing of the edit is lost.
    stroke(&mut runtime, key, mods);
    assert_eq!(editing(&runtime)[0].as_deref(), Some("s3"));
    assert_eq!(typed(&runtime), "Check the lamp. Now.");

    stroke(&mut runtime, Key::Enter, Mods::default());
    assert_eq!(done(&runtime), one("s3", "edit"));
    let (number, call) = { actions(&runtime).iter() }
        .find_map(|action| match action {
            Action::Call { number, call } if call.payload["type"] == "queued-run.edit" => {
                Some((*number, call.clone()))
            }
            _ => None,
        })
        .expect("the edit");
    assert_eq!(call.payload["text"], "Check the lamp. Now.");
    let sent = { actions(&runtime).iter() }.any(|action| matches!(action, Action::Send { .. }));
    assert!(!sent, "no message of its own");
    many::answer(&mut runtime, number, Ok(json!({"sequence": 101})));
    assert_eq!(editing(&runtime), [None, None]);
    assert_eq!(typed(&runtime), "");
}

/// What the server refuses is still in the field, and can be saved again.
#[test]
fn an_edit_that_is_refused_stays() {
    let mut runtime = both();
    press(&mut runtime, "s2/queue-buttons/edit-queued");
    enter_text(&mut runtime, " Twice.");
    for times in 1..=2 {
        stroke(&mut runtime, Key::Enter, Mods::default());
        let numbers: Vec<u64> = { actions(&runtime).iter() }
            .filter_map(|action| match action {
                Action::Call { number, call } if call.payload["type"] == "queued-run.edit" => {
                    Some(*number)
                }
                _ => None,
            })
            .collect();
        assert_eq!(numbers.len(), times);
        let refusal = Refusal {
            tag: "OrchestrationV2DispatchCommandError".to_owned(),
            text: "No.".to_owned(),
        };
        let last = numbers[times - 1];
        many::answer(&mut runtime, last, Err(refusal));
        assert_eq!(editing(&runtime)[0].as_deref(), Some("s2"));
        assert_eq!(typed(&runtime), "Read the log. Twice.");
    }
}

/// With words in the field the key is the caret's, as in the thread.
#[test]
fn the_key_edits_nothing_while_the_caret_is_behind_words() {
    let mut runtime = both();
    focus(&mut runtime, FIELD);
    enter_text(&mut runtime, "mine");
    let (key, mods) = edit_last();
    stroke(&mut runtime, key, mods);
    assert_eq!(editing(&runtime), [None, None]);
    assert_eq!(typed(&runtime), "mine");
}

#[test]
fn the_chats_own_words_are_back_after_the_edit_and_escape_ends_neither() {
    let mut runtime = both();
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    focus(&mut runtime, FIELD);
    enter_text(&mut runtime, "mine");
    press(&mut runtime, "s2/queue-buttons/edit-queued");
    assert_eq!(typed(&runtime), "Read the log.");
    // The keyboard is in the field. Emptied, it still is no empty field, and Escape stops no turn.
    for _ in 0.."Read the log.".len() {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    settle(&mut runtime);
    assert_eq!(typed(&runtime), "");
    for _ in 0..2 {
        stroke(&mut runtime, Key::Escape, Mods::default());
    }
    enter_text(&mut runtime, "ab");
    assert_eq!(typed(&runtime), "ab");
    assert_eq!(editing(&runtime), [Some("s2".to_owned()), None]);
    assert_eq!(stops_of(&runtime, ASIDE).len(), 0);
    assert_eq!(stops_of(&runtime, &thread).len(), 0);

    press(&mut runtime, "cancel-edit");
    assert_eq!(editing(&runtime), [None, None]);
    assert_eq!(typed(&runtime), "mine");
    assert_eq!(done(&runtime), []);
}

/// It started, or was taken away elsewhere: what was written anew is in the field.
#[test]
fn an_edit_is_not_lost_when_its_message_goes() {
    let mut runtime = both();
    press(&mut runtime, "s2/queue-buttons/edit-queued");
    enter_text(&mut runtime, " Twice.");
    hears(&mut runtime, &TWO[1..]);
    assert_eq!(editing(&runtime), [None, None]);
    assert_eq!(typed(&runtime), "Read the log. Twice.");

    // With words of its own the chat has those back.
    let mut runtime = both();
    focus(&mut runtime, FIELD);
    enter_text(&mut runtime, "mine");
    press(&mut runtime, "s2/queue-buttons/edit-queued");
    hears(&mut runtime, &TWO[1..]);
    assert_eq!(typed(&runtime), "mine");
}

/// A question takes the field, and the edit has it again afterwards.
#[test]
fn a_question_that_comes_while_a_message_is_edited_takes_nothing_away() {
    let mut runtime = both();
    focus(&mut runtime, FIELD);
    enter_text(&mut runtime, "mine");
    press(&mut runtime, "s2/queue-buttons/edit-queued");
    enter_text(&mut runtime, " Twice.");
    let question = [asked(&[("station", ["Fog", "Tides"])])];
    hear_snapshot(&mut runtime, ASIDE, waiting(&TWO, &question, &waits()));
    assert_eq!(typed(&runtime), "");
    // No other edit begins under it.
    press(&mut runtime, "s3/queue-buttons/edit-queued");
    assert_eq!(editing(&runtime)[0].as_deref(), Some("s2"));
    hears(&mut runtime, &TWO);
    assert_eq!(typed(&runtime), "Read the log. Twice.");
    press(&mut runtime, "cancel-edit");
    assert_eq!(typed(&runtime), "mine");
}

/// As the settings say, and with the other key the other way.
#[test]
fn a_message_is_queued_or_sent_into_the_turn_as_in_the_thread() {
    // "Follow-up behavior", "Send shortcut", with ⌘ or not, and what it does: none is a new line.
    for (follow_up, shortcut, cmd, queue) in [
        ("steer", "enter", false, Some(false)),
        ("steer", "enter", true, Some(true)),
        ("queue", "enter", false, Some(true)),
        ("queue", "enter", true, Some(false)),
        ("steer", "mod-enter", false, None),
        ("steer", "mod-enter", true, Some(false)),
        ("queue", "mod-enter", false, None),
        ("queue", "mod-enter", true, Some(true)),
        // Of one line it is as with "enter".
        ("queue", "mod-enter-multiline", false, Some(true)),
        ("queue", "mod-enter-multiline", true, Some(false)),
    ] {
        let case = format!("{follow_up}, {shortcut}, {cmd}");
        let mut runtime = both();
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.keep_preference("followUpBehavior", json!(follow_up));
            main.keep_preference("sendShortcut", json!(shortcut));
        });
        focus(&mut runtime, FIELD);
        enter_text(&mut runtime, "And the horn.");
        let mods = Mods {
            cmd,
            ..Mods::default()
        };
        stroke(&mut runtime, Key::Enter, mods);
        let sent: Vec<_> = { actions(&runtime).iter() }
            .filter_map(|action| match action {
                Action::Send { thread, message } => Some((thread.as_str(), message.queue)),
                _ => None,
            })
            .collect();
        let Some(queue) = queue else {
            assert_eq!(sent, [], "{case}");
            assert_eq!(typed(&runtime), "And the horn.\n", "{case}");
            continue;
        };
        assert_eq!(sent, [(ASIDE, queue)], "{case}");
        assert_eq!(typed(&runtime), "", "{case}");
        // It stands in the queue at once, behind the others.
        let mut all = runtime.elements().into_iter();
        let label = "Queued message 3 of 3, sending";
        let listed = all.any(|one| one.label.as_deref() == Some(label));
        assert_eq!(listed, queue, "{case}");
    }
}

#[test]
fn the_field_stays_where_it_is_when_a_message_comes_or_goes() {
    let mut runtime = both();
    let with = place(&runtime, "", FIELD);
    hears(&mut runtime, &[]);
    assert_eq!(place(&runtime, "", FIELD), with);
    hears(&mut runtime, &TWO);
    assert_eq!(place(&runtime, "", FIELD), with);
}

/// "Show all" of one queue opens no other.
#[test]
fn each_queue_is_opened_by_itself() {
    let mut runtime = both();
    let four = [("s2", "a"), ("s3", "b"), ("s4", "c"), ("s5", "d")];
    hears(&mut runtime, &four);
    assert!(runtime.find("s4").is_none() && runtime.find("r4").is_none());
    press(
        &mut runtime,
        "side-pane-thread-aside/queue/queue-more-row/queue-more",
    );
    assert!(runtime.find("s4").is_some() && runtime.find("r4").is_none());
}

/// The last message of a long queue is folded away, until the key edits it.
#[test]
fn the_key_shows_the_message_that_it_edits() {
    let mut runtime = both();
    let four = [("s2", "a"), ("s3", "b"), ("s4", "c"), ("s5", "d")];
    hears(&mut runtime, &four);
    assert!(runtime.find("s5").is_none());
    focus(&mut runtime, FIELD);
    let (key, mods) = edit_last();
    stroke(&mut runtime, key, mods);
    assert_eq!(editing(&runtime), [Some("s5".to_owned()), None]);
    assert!(runtime.find("s5").is_some() && runtime.find("r5").is_none());
    press(&mut runtime, "cancel-edit");
    assert_eq!(editing(&runtime), [None, None]);
}

/// At 400 points the buttons stand under the words, and all of them are in the window.
#[test]
fn every_button_is_in_a_narrow_window() {
    let runtime = scene_in("queue-side", (400.0, 800.0), || NOW);
    for button in ["move-up", "send-queued", "edit-queued", "remove-queued"] {
        let [x, y, wide, high] = place(&runtime, "/r2/", button);
        assert!(x >= 0.0 && x + wide <= 400.0, "{button}: {x} {wide}");
        assert!(y >= 0.0 && y + high <= 800.0, "{button}: {y} {high}");
    }
}
