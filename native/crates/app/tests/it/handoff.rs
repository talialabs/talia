//! "Continue on another machine": the question, the move and its notice, the linked machines,
//! and a move between two real servers.

use std::process::Command;
use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::usage_scenes::sessions_asked;
use talia_native::{SIZE, host_with};
use talia_native_client::attached::File;
use talia_native_client::client::Event;
use talia_native_client::handoff::{Handoff, Known};
use talia_native_client::thread::Kind;
use talia_native_client::{Action, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server, call};

use crate::palette::chord;
use crate::server::{has_answer, now, until};
use crate::threads::{choose, git, right_click, wait_out_a_double_click};
use crate::window::actions;
use crate::{FRAME, enter, scene, settle};

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value, bool)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone(), call.asks_again()))
        }
        _ => None,
    });
    sent.collect()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.accessible_name.is_some_and(|name| name.contains(words)))
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    crate::stands(runtime);
    runtime.click(key);
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

#[test]
fn a_move_names_what_was_asked_and_goes_out_once() {
    let mut runtime = scene("handoff");
    assert!(says(
        &runtime,
        "Branch horn/clock · 2 files with uncommitted changes"
    ));
    assert!(says(&runtime, "Buoy. Not answering right now."));
    let thread = runtime.state.main().and_then(|main| main.thread_id());
    let thread = thread.expect("an open thread").to_owned();
    let key = format!("handoff-move:{thread}:env-tower:p");
    press(&mut runtime, &key);
    assert!(runtime.find("handoff-dialog").is_none());
    let sent = calls(&runtime, "threadHandoff.start");
    let [(number, payload, again)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(
        *payload,
        json!({"threadId": thread, "environmentId": "env-tower", "projectId": "p"})
    );
    assert!(!again, "a move must not be sent again by itself");
    let refusal = Refusal {
        tag: String::new(),
        text: "Tower has no room.".into(),
    };
    answer(&mut runtime, *number, Err(refusal));
    let said = notices(&runtime);
    assert!(
        said.iter()
            .any(|one| one.contains("to Tower") && one.contains("Tower has no room.")),
        "{said:?}"
    );
}

fn notices(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("the main screen");
    let said = main.notices_said().into_iter();
    said.map(|(_, title, text)| format!("{title} {}", text.unwrap_or_default()))
        .collect()
}

const MOVE: &str = "Continue on another machine…";

fn open_thread(runtime: &Runtime<App>) -> String {
    let thread = runtime.state.main().and_then(|main| main.thread_id());
    thread.expect("an open thread").to_owned()
}

/// The newest request of this name.
fn newest(runtime: &Runtime<App>, method: &str) -> u64 {
    calls(runtime, method).last().expect("a request").0
}

fn machines(runtime: &mut Runtime<App>) {
    let number = newest(runtime, "threadHandoff.options");
    let options = json!({"options": [
        {"environmentId": "env-tower", "label": "Tower", "projectId": "p", "reason": null},
    ]});
    answer(runtime, number, Ok(options));
}

fn refused(tag: &str, text: &str) -> Result<Value, Refusal> {
    Err(Refusal {
        tag: tag.into(),
        text: text.into(),
    })
}

/// Sends the move of the open thread to Tower; the number of the request.
fn sent_move(runtime: &mut Runtime<App>) -> u64 {
    let thread = open_thread(runtime);
    press(runtime, &format!("handoff-move:{thread}:env-tower:p"));
    newest(runtime, "threadHandoff.start")
}

#[test]
fn a_move_with_no_answer_is_not_said_to_have_failed() {
    let mut runtime = scene("handoff");
    let number = sent_move(&mut runtime);
    assert!(says(&runtime, "Asking Tower…"));
    answer(
        &mut runtime,
        number,
        refused(NOT_REACHED, "The connection broke."),
    );
    let said = notices(&runtime);
    // Nothing shows that it arrived, so nothing is said to be checking.
    assert!(
        said.iter()
            .any(|one| one.contains("Look at the thread once connected")),
        "{said:?}"
    );
    assert!(
        !said.iter().any(|one| one.contains("keeps checking")),
        "{said:?}"
    );
    assert!(
        !said.iter().any(|one| one.contains("Could not move")),
        "{said:?}"
    );
}

/// News of the threads: the open one's move is now this.
fn row_says(runtime: &mut Runtime<App>, state: &str, id: &str) {
    let handoff = Handoff {
        state: state.to_owned(),
        handoff_id: id.to_owned(),
        label: "Tower".into(),
        last_error: (state == "failed").then(|| "Tower has no room.".to_owned()),
        ..Handoff::default()
    };
    let thread = open_thread(runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        for row in shell.threads.iter_mut().filter(|row| row.id == thread) {
            Arc::make_mut(row).handoff = Some(Arc::new(handoff.clone()));
        }
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn a_refusal_that_comes_before_the_failed_row_is_said_without_an_outcome() {
    let mut runtime = scene("handoff");
    let number = sent_move(&mut runtime);
    row_says(&mut runtime, "departing", "h2");
    answer(&mut runtime, number, refused("", "Tower has no room."));
    let said = notices(&runtime);
    assert!(
        said.iter()
            .any(|one| one.contains("ran into a problem") && one.contains("Tower has no room.")),
        "{said:?}"
    );
    assert!(
        !said.iter().any(|one| one.contains("Not known yet")),
        "{said:?}"
    );
    row_says(&mut runtime, "failed", "h2");
    assert!(says(&runtime, "Could not move to Tower"));
}

#[test]
fn not_knowing_ends_with_the_move_it_was_about() {
    let mut runtime = scene("handoff");
    let number = sent_move(&mut runtime);
    answer(
        &mut runtime,
        number,
        refused(NOT_REACHED, "The connection broke."),
    );
    row_says(&mut runtime, "departing", "h2");
    assert!(says(&runtime, "this machine keeps checking"));
    row_says(&mut runtime, "failed", "h2");
    row_says(&mut runtime, "departing", "h3");
    assert!(!says(&runtime, "this machine keeps checking"));
}

#[test]
fn keeping_a_thread_without_an_answer_does_not_say_it_is_being_checked() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    row_says(&mut runtime, "pending", "h1");
    press(&mut runtime, "handoff-keep:h1");
    let number = newest(&runtime, "threadHandoff.cancel");
    answer(
        &mut runtime,
        number,
        refused(NOT_REACHED, "The connection broke."),
    );
    let said = notices(&runtime);
    assert!(
        said.iter()
            .any(|one| one.contains("Look at the thread once connected")),
        "{said:?}"
    );
}

#[test]
fn a_try_again_that_is_refused_says_why() {
    let mut runtime = scene("handoff-failed");
    press(&mut runtime, "handoff-retry:h1");
    machines(&mut runtime);
    let number = newest(&runtime, "vcs.refreshStatus");
    answer(&mut runtime, number, Ok(json!({"refName": "main"})));
    let number = sent_move(&mut runtime);
    answer(
        &mut runtime,
        number,
        refused("", "Background subagents are still working."),
    );
    let said = notices(&runtime);
    assert!(
        said.iter().any(|one| one.contains("Background subagents")),
        "{said:?}"
    );
}

#[test]
fn a_move_waits_for_what_goes_along_and_its_line_keeps_its_place() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    let thread = open_thread(&runtime);
    runtime.update(move |app, _| app.main_mut().expect("the screen").ask_move(&thread));
    settle(&mut runtime);
    machines(&mut runtime);
    assert!(says(&runtime, "Reading the branch and changes…"));
    let thread = open_thread(&runtime);
    let key = format!("handoff-move:{thread}:env-tower:p");
    assert!(
        runtime.find(&key).is_none(),
        "Move before the files are known"
    );
    let number = newest(&runtime, "vcs.refreshStatus");
    answer(&mut runtime, number, refused("", "git is not there"));
    assert!(says(&runtime, "Could not read the branch and changes"));
    assert!(runtime.find(&key).is_some());
}

#[test]
fn a_project_picked_there_is_still_picked_after_going_over_other_machines() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    let thread = open_thread(&runtime);
    runtime.update(move |app, _| app.main_mut().expect("the screen").ask_move(&thread));
    settle(&mut runtime);
    let project = |id: &str| json!({"id": id, "title": id, "workspaceRoot": format!("/work/{id}")});
    let options = json!({"options": [
        {"environmentId": "env-tower", "label": "Tower", "projectId": null, "reason": null,
         "projectSelectionRequired": true, "projectChoices": [project("lamp"), project("horn")]},
        {"environmentId": "env-buoy", "label": "Buoy", "projectId": null,
         "reason": "Not answering right now."},
        {"environmentId": "env-reef", "label": "Reef", "projectId": "p", "reason": null},
    ]});
    let number = newest(&runtime, "threadHandoff.options");
    answer(&mut runtime, number, Ok(options));
    let number = newest(&runtime, "vcs.refreshStatus");
    answer(&mut runtime, number, Ok(json!({"refName": "main"})));
    press(&mut runtime, "handoff-machine:env-tower");
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the screen")
            .pick_project_there("horn");
    });
    settle(&mut runtime);
    let thread = open_thread(&runtime);
    let there = format!("handoff-move:{thread}:env-tower:horn");
    assert!(runtime.find(&there).is_some());

    runtime.update(|_, tx| tx.focus("handoff-machine:env-tower", true));
    settle(&mut runtime);
    for (key, found) in [
        // To the one that is away, where the choice stays as it is, and to the next.
        (Key::Down, &there),
        (Key::Down, &format!("handoff-move:{thread}:env-reef:p")),
        (Key::Up, &format!("handoff-move:{thread}:env-reef:p")),
        (Key::Up, &there),
    ] {
        runtime.key(KeyEvent::from(key.clone()));
        settle(&mut runtime);
        assert!(runtime.find(found).is_some(), "{key:?}: no {found}");
    }
}

#[test]
fn a_session_that_may_not_move_threads_is_not_offered_it() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    let session = json!({"authenticated": true, "scopes": ["orchestration:read"]});
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        for number in sessions_asked(main) {
            let file = Ok(File {
                bytes: session.to_string().into_bytes().into(),
                decoded: None,
            });
            main.heard(Event::Fetched { number, file });
        }
    });
    settle(&mut runtime);
    let thread = open_thread(&runtime);
    right_click(&mut runtime, &thread);
    assert!(!says(&runtime, "Continue on another machine…"));
}

#[test]
fn a_thread_from_a_limited_link_is_taken_over_once() {
    let mut runtime = scene("handoff-adopt");
    assert!(says(
        &runtime,
        "This thread was moved here over a limited link"
    ));
    let thread = open_thread(&runtime);
    let key = format!("handoff-adopt:{thread}");
    press(&mut runtime, &key);
    // Busy: a second press sends nothing.
    runtime.click(&key);
    settle(&mut runtime);
    let sent = calls(&runtime, "threadHandoff.adopt");
    let [(number, payload, again)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(*payload, json!({ "threadId": thread }));
    assert!(!again);
    answer(&mut runtime, *number, refused(NOT_REACHED, "Broke."));
    let said = notices(&runtime);
    assert!(
        said.iter()
            .any(|one| one.contains("No answer about making it a normal thread")),
        "{said:?}"
    );
}

#[test]
fn the_menu_of_a_row_is_in_the_web_apps_order_with_delete_in_red() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    let thread = open_thread(&runtime);
    right_click(&mut runtime, &thread);
    let shown = runtime.elements();
    let entries = shown.iter().filter(|one| one.role == "menuitem");
    let entries: Vec<&str> = entries
        .filter_map(|one| one.accessible_name.as_deref())
        .collect();
    let place = |words: &str| {
        let found = entries.iter().position(|one| *one == words);
        found.unwrap_or_else(|| panic!("no {words} in {entries:?}"))
    };
    let order = [
        "Rename…",
        "Continue on another machine…",
        "Copy other",
        "Archive",
        "Delete…",
    ];
    let places: Vec<usize> = order.into_iter().map(place).collect();
    assert!(places.is_sorted(), "{entries:?}");
    let ink = |words: &str| {
        let text = shown.iter().find(|one| one.text.as_deref() == Some(words));
        text.unwrap_or_else(|| panic!("no text {words}")).text_color
    };
    assert_ne!(ink("Delete…"), ink("Archive"));
}

#[test]
fn the_menu_of_a_row_opens_the_question() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    let thread = runtime.state.main().and_then(|main| main.thread_id());
    let thread = thread.expect("an open thread").to_owned();
    right_click(&mut runtime, &thread);
    assert!(says(&runtime, "Continue on another machine…"));
}

/// Goes down the open menu to the move and presses Enter.
fn key_to_the_move(runtime: &mut Runtime<App>) {
    let there = |runtime: &Runtime<App>| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.focused && one.accessible_name.as_deref() == Some(MOVE))
    };
    for _ in 0..30 {
        if there(runtime) {
            break;
        }
        runtime.key(KeyEvent::from(Key::Down));
        settle(runtime);
    }
    assert!(there(runtime), "no key leads to the move");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

#[test]
fn a_menu_gives_way_to_the_question_of_a_move_pressed_or_keyed() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    let thread = open_thread(&runtime);
    for way in ["row, pressed", "row, keyed", "title, keyed", "palette"] {
        match way {
            "row, pressed" => {
                right_click(&mut runtime, &thread);
                choose(&mut runtime, MOVE);
            }
            "row, keyed" => {
                right_click(&mut runtime, &thread);
                key_to_the_move(&mut runtime);
            }
            "title, keyed" => {
                wait_out_a_double_click(&mut runtime);
                press(&mut runtime, "tab");
                key_to_the_move(&mut runtime);
            }
            _ => {
                chord(&mut runtime);
                for letter in "Continue on another".chars() {
                    runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
                }
                settle(&mut runtime);
                runtime.key(KeyEvent::from(Key::Enter));
                settle(&mut runtime);
            }
        }
        let elements = runtime.elements();
        let left = elements.iter().filter(|one| one.role == "menuitem").count();
        assert_eq!(left, 0, "{way}: the menu stays over the question");
        let focused = elements.iter().find(|one| one.focused);
        let focused = focused.map(|one| one.path.as_str()).unwrap_or_default();
        assert!(
            focused.contains("handoff-dialog"),
            "{way}: the keyboard is at {focused:?}"
        );
        // One Escape is enough.
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(runtime.find("handoff-dialog").is_none(), "{way}");
    }
}

#[test]
fn a_thread_that_left_takes_no_message() {
    let mut runtime = scene("handoff-moved");
    assert!(says(&runtime, "This thread continues on Tower"));
    // The app is not paired with that machine: "Open on" reads it through this server.
    assert!(runtime.find("handoff-open:h1").is_some());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        assert!(main.handoff_closes_composer());
    });
    runtime.click("message");
    enter(&mut runtime, "Still there?");
    let mut elements = runtime.elements().into_iter();
    let send = elements.find(|one| one.accessible_name.as_deref() == Some("Send"));
    assert!(send.expect("a send button").disabled, "it looks usable");
}

#[test]
fn a_failed_move_is_said_and_dismissed() {
    let mut runtime = scene("handoff-failed");
    assert!(says(&runtime, "Could not move to Tower"));
    press(&mut runtime, "handoff-dismiss:h1");
    assert!(runtime.find("handoff-banner").is_none());
    let sent = calls(&runtime, "threadHandoff.cancel");
    assert_eq!(sent.len(), 1);
}

#[test]
fn the_linked_machines_are_listed_with_their_state() {
    let runtime = scene("linked-machines");
    assert!(says(&runtime, "Tower (Full access): Reachable"));
    assert!(says(&runtime, "Buoy (Read only): Not answering right now."));
}

fn typed(runtime: &mut Runtime<App>, key: &str, words: &str) {
    runtime.click(key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The list that the dialog asked for: nothing is linked.
fn none_linked(runtime: &mut Runtime<App>) {
    let number = newest(runtime, "peerLinks.list");
    answer(runtime, number, Ok(json!({"links": []})));
}

fn code_in_the_field(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    let form = main.handoff.link.form.as_ref();
    form.map_or_else(String::new, |form| form.code.text.to_string())
}

#[test]
fn a_code_is_for_one_address_and_stays_until_the_server_takes_it() {
    let mut runtime = scene("linked-machines");
    press(&mut runtime, "link-add");
    none_linked(&mut runtime);
    typed(&mut runtime, "link-address", "https://anchor.example.test");
    typed(&mut runtime, "link-code", "FIRST-CODE");
    typed(&mut runtime, "link-address", "x");
    assert_eq!(code_in_the_field(&runtime), "", "the address changed");
    typed(&mut runtime, "link-code", "SECOND-CODE");
    press(&mut runtime, "link-access-trigger");
    press(&mut runtime, "link-access-option-full-access");
    press(&mut runtime, "link-send");
    assert_eq!(code_in_the_field(&runtime), "SECOND-CODE");
    assert!(!says(&runtime, "SECOND-CODE"), "a code was drawn");
    let sent = calls(&runtime, "peerLinks.link");
    let [(number, payload, again)] = sent.as_slice() else {
        panic!("{} requests", sent.len());
    };
    assert_eq!(payload["pairingCode"], "SECOND-CODE");
    assert_eq!(payload["access"], "full-access");
    assert!(!again, "a code is used once");
    let written = format!("{:?}", actions(&runtime));
    assert!(!written.contains("SECOND-CODE"), "a code was written out");
    answer(&mut runtime, *number, refused(NOT_REACHED, "Broke."));
    let said = notices(&runtime);
    assert!(
        said.iter().any(
            |one| one.contains("No answer about linking https://anchor.example.testx")
                && one.contains("It may have been done.")
                && one.contains("may still be alive")
        ),
        "{said:?}"
    );
    // The dialog stays for another try, with the code: it is not known to have been used.
    assert!(runtime.find("link-dialog").is_some());
    assert_eq!(code_in_the_field(&runtime), "SECOND-CODE");
    press(&mut runtime, "link-send");
    let sent = calls(&runtime, "peerLinks.link");
    assert_eq!(sent.len(), 2);
    answer(&mut runtime, sent[1].0, Ok(json!({"label": "Anchor"})));
    assert!(runtime.find("link-dialog").is_none());
}

#[test]
fn a_machine_is_forgotten_only_after_the_question_was_read() {
    let mut runtime = scene("forget-machine-dark");
    runtime.click("link-forget-yes:env-tower");
    settle(&mut runtime);
    assert!(calls(&runtime, "peerLinks.unlink").is_empty(), "too soon");
    wait_out_a_double_click(&mut runtime);
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the screen");
        main.forget("env-buoy", tx.clock(), 0.0);
        assert!(main.handoff.link.question.is_some(), "another machine");
    });
    runtime.click("link-forget-yes:env-tower");
    settle(&mut runtime);
    let sent = calls(&runtime, "peerLinks.unlink");
    let [(number, payload, again)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(*payload, json!({"environmentId": "env-tower"}));
    assert!(!again);
    answer(
        &mut runtime,
        *number,
        Ok(json!({"removed": true, "endedThere": false})),
    );
    let said = notices(&runtime);
    assert!(
        said.iter().any(|one| one.contains("Tower did not answer")),
        "{said:?}"
    );
}

#[test]
fn a_code_does_not_follow_an_address_that_was_shortened_ahead_of_the_caret() {
    let mut runtime = scene("linked-machines");
    press(&mut runtime, "link-add");
    none_linked(&mut runtime);
    typed(&mut runtime, "link-address", "https://xbox.example.test");
    typed(&mut runtime, "link-code", "XBOX-CODE");
    runtime.click("link-address");
    runtime.key(KeyEvent::from(Key::Home));
    for _ in 0.."https://".len() {
        runtime.key(KeyEvent::from(Key::Right));
    }
    assert_eq!(
        code_in_the_field(&runtime),
        "XBOX-CODE",
        "only the caret moved"
    );
    runtime.key(KeyEvent::from(Key::Delete));
    settle(&mut runtime);
    assert_eq!(code_in_the_field(&runtime), "");
    press(&mut runtime, "link-send");
    assert!(calls(&runtime, "peerLinks.link").is_empty());
    // However the address became another, the code is not sent there.
    typed(&mut runtime, "link-code", "BOX-CODE");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        let form = main.handoff.link.form.as_mut().expect("the form");
        form.address.replace_text("https://elsewhere.example.test");
        main.send_link();
    });
    settle(&mut runtime);
    assert!(calls(&runtime, "peerLinks.link").is_empty());
    assert_eq!(code_in_the_field(&runtime), "");
}

#[test]
fn a_link_under_way_takes_no_typing_and_leaving_drops_the_code() {
    let mut runtime = scene("link-machine");
    let held = code_in_the_field(&runtime);
    assert!(!held.is_empty());
    press(&mut runtime, "link-send");
    typed(&mut runtime, "link-address", "x");
    typed(&mut runtime, "link-code", "x");
    let form = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the screen");
        let form = main.handoff.link.form.as_ref();
        form.map(|form| (form.address.text.to_string(), form.code.text.to_string()))
    };
    assert_eq!(
        form(&runtime),
        Some(("https://anchor.example.test".into(), held))
    );
    runtime.update(|app, _| app.main_mut().expect("the screen").close_settings());
    settle(&mut runtime);
    assert_eq!(form(&runtime), None);
}

#[test]
fn links_are_touched_only_by_a_session_known_to_be_allowed() {
    let mut runtime = scene("linked-machines");
    assert!(runtime.find("link-add").is_some());
    runtime.update(|app, _| {
        app.main_mut().expect("the screen").handoff.may_link = None;
    });
    settle(&mut runtime);
    assert!(runtime.find("link-add").is_none());
    assert!(runtime.find("link-forget:env-tower").is_none());
    let mut runtime = scene("handoff");
    let thread = open_thread(&runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.handoff.may_link = None;
        main.close_move_question();
        main.ask_move(&thread);
    });
    settle(&mut runtime);
    let number = newest(&runtime, "threadHandoff.options");
    answer(&mut runtime, number, Ok(json!({"options": []})));
    assert!(runtime.find("handoff-none").is_some());
    assert!(runtime.find("handoff-link").is_none());
}

#[test]
fn a_forget_with_no_answer_says_access_may_be_alive_until_put_away() {
    let mut runtime = scene("forget-machine-dark");
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the screen")
            .forget("env-tower", 1e9, 0.0);
    });
    settle(&mut runtime);
    let number = newest(&runtime, "peerLinks.unlink");
    answer(&mut runtime, number, refused(NOT_REACHED, "Broke."));
    for _ in 0..600 {
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    let said = notices(&runtime);
    assert!(
        said.iter().any(|one| one.contains("may still be alive")
            && one.contains("“T3 Code · Desk” in Tower's Sharing & access")),
        "{said:?}"
    );
}

#[test]
fn a_new_connection_asks_for_the_links_again() {
    let mut runtime = scene("linked-machines");
    let before = calls(&runtime, "peerLinks.list").len();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        let mut config = json!({"environment": {"capabilities": {"peerLinks": true}}});
        config["providers"] = Value::Null;
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "peerLinks.list").len(), before + 1);
}

/// A repository with one commit whose `origin` names the same project on both machines.
fn repository(home: &Home) {
    let folder = home.path().join("project");
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .args([
                "-c",
                "user.name=Keeper",
                "-c",
                "user.email=keeper@example.test",
            ])
            .args(arguments)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .output()
            .expect("git runs");
        assert!(done.status.success(), "{arguments:?}: {done:?}");
    };
    std::fs::write(folder.join("lamp.txt"), "off\n").expect("a file");
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["add", "."]);
    git(&["commit", "--quiet", "--message=Start"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/harbour/lighthouse.git",
    ]);
}

pub(crate) fn named(home: &Home, name: &str) {
    let path = home.path().join("base/userdata/settings.json");
    let kept = std::fs::read_to_string(&path).expect("the settings");
    let mut settings: Value = serde_json::from_str(&kept).expect("JSON");
    settings["environmentName"] = name.into();
    std::fs::write(path, settings.to_string()).expect("the settings");
}

fn paired(runtime: &mut Runtime<App>, link: &str) {
    runtime.click("link");
    enter(runtime, link);
    until(runtime, "pairing", |runtime| runtime.state.main().is_some());
}

#[test]
fn a_server_is_linked_and_forgotten_from_the_settings() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (here, there) = (Home::new(), Home::new());
    named(&here, "Desk");
    named(&there, "Tower");
    let (desk, code, to) = tokio.block_on(async {
        let from = Server::start(&here, 0).await;
        let to = Server::start(&there, 0).await;
        let mine = from.pair().await;
        let theirs = to.pair().await;
        let code = to.new_pairing_url(&theirs).await;
        let desk = from.new_pairing_url(&mine).await;
        ((from, desk), code, to)
    });
    let (_from, desk) = desk;
    let (_, code) = code.split_once("#token=").expect("a code");
    let store = Store::in_home(&here.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    paired(&mut runtime, &desk);
    until(&mut runtime, "the server's settings", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.links_offered())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.open_settings(Page::Links);
    });
    until(&mut runtime, "the list", |runtime| {
        runtime.find("link-add").is_some()
    });
    press(&mut runtime, "link-add");
    typed(&mut runtime, "link-address", &to.origin);
    until(&mut runtime, "the list for the dialog", |runtime| {
        runtime.find("link-code").is_some()
    });
    typed(&mut runtime, "link-code", code);
    press(&mut runtime, "link-send");
    until(&mut runtime, "the link", |runtime| {
        says(runtime, "Tower (Supervised): Reachable")
    });
    assert!(runtime.find("link-dialog").is_none());
    let main = runtime.state.main().expect("the screen");
    let Some(Ok(listed)) = &main.handoff.links else {
        panic!("no list");
    };
    let id = listed[0].environment_id.clone();
    press(&mut runtime, &format!("link-forget:{id}"));
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.forget(&id, 1e12, 0.0);
    });
    until(&mut runtime, "the link gone", |runtime| {
        runtime.find("link-none").is_some()
    });
}

fn on_the_open_thread(runtime: &Runtime<App>) -> Option<&Handoff> {
    runtime.state.main()?.open_handoff()
}

#[test]
fn a_thread_moves_to_a_linked_server_and_goes_on_there_with_its_changes() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (here, there) = (Home::new(), Home::new());
    for (home, name) in [(&here, "Desk"), (&there, "Tower")] {
        named(home, name);
        repository(home);
    }
    let (from, to, links) = tokio.block_on(async {
        let from = Server::start(&here, 0).await;
        let to = Server::start(&there, 0).await;
        let mine = from.pair().await;
        let theirs = to.pair().await;
        from.create_project(&here, &mine).await;
        to.create_project(&there, &theirs).await;
        from.create_thread(&mine, "one", "The lamp").await;
        let code = to.new_pairing_url(&theirs).await;
        let (_, code) = code.split_once("#token=").expect("a code");
        let link = json!({"url": to.origin, "pairingCode": code, "access": "full-access"});
        call(&mine, "peerLinks.link", &link).await;
        let links = [
            to.new_pairing_url(&theirs).await,
            from.new_pairing_url(&mine).await,
        ];
        (from, to, links)
    });
    let store = Store::in_home(&here.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let [tower, desk] = links;
    paired(&mut runtime, &tower);
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    paired(&mut runtime, &desk);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.links_offered())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer", |runtime| {
        has_answer(runtime, "You said: Is the lamp on?")
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });
    std::fs::write(here.path().join("project/lamp.txt"), "lit, not committed\n").expect("a file");

    runtime.update(|app, _| app.main_mut().expect("the screen").ask_move("one"));
    until(&mut runtime, "the other machine's answer", |runtime| {
        let main = runtime.state.main();
        let dialog = main.and_then(|main| main.handoff.dialog.as_ref());
        dialog.is_some_and(|dialog| dialog.ready(&Known::default()).is_some())
    });
    assert!(says(&runtime, "1 file with uncommitted changes"));
    let dialog = runtime
        .state
        .main()
        .and_then(|main| main.handoff.dialog.as_ref());
    let machine = dialog
        .and_then(|dialog| dialog.chosen())
        .expect("a machine");
    assert_eq!(machine.label, "Tower");
    let project = machine.project_id.clone().expect("the project there");
    let key = format!("handoff-move:one:{}:{project}", machine.environment_id);
    let desk = runtime
        .state
        .machines
        .current
        .clone()
        .expect("Desk is shown");
    press(&mut runtime, &key);
    // The app is connected to Tower, so it goes after the thread by itself.
    until(&mut runtime, "the move", |runtime| {
        if let Some(handoff) = on_the_open_thread(runtime) {
            assert_ne!(handoff.state, "failed", "{:?}", handoff.last_error);
            assert_eq!(notices(runtime), Vec::<String>::new());
        }
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id().is_some_and(|id| id != "one"))
            && has_answer(runtime, "You said: Is the lamp on?")
    });
    let moved = runtime.state.main().and_then(|main| main.thread_id());
    let moved = moved.expect("its id there").to_owned();
    // Switching back to the machine shows the copy that was left, and stays on it.
    runtime.update(|app, tx| app.switch_machine(&desk, tx));
    until(&mut runtime, "the copy left here", |runtime| {
        on_the_open_thread(runtime).is_some()
    });
    for _ in 0..3 {
        settle(&mut runtime);
    }
    let handoff = on_the_open_thread(&runtime).expect("the move").clone();
    assert_eq!(handoff.thread_id.as_ref(), Some(&moved));
    let open = format!("handoff-open:{}", handoff.handoff_id);
    assert!(runtime.find(&open).is_some(), "no {open}");
    // Chosen again, it takes one after it.
    runtime.update(|app, _| app.main_mut().expect("the screen").open_thread("one"));
    until(&mut runtime, "the thread over there", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id() == Some(moved.as_str()))
    });
    let folder = runtime.state.main().and_then(|main| main.thread_row());
    let folder = std::path::PathBuf::from(&folder.expect("its row").cwd);
    assert!(folder.starts_with(there.path()), "{folder:?}");
    let lamp = std::fs::read_to_string(folder.join("lamp.txt")).expect("the file came along");
    assert_eq!(lamp, "lit, not committed\n");
    runtime.click("message");
    enter(&mut runtime, "And now?");
    until(&mut runtime, "an answer over there", |runtime| {
        let thread = runtime.state.main().and_then(|main| main.thread());
        thread.is_some_and(|thread| {
            thread.items.iter().any(|item| {
                matches!(&item.kind, Kind::Assistant { text, .. } if text.contains("And now?"))
            })
        })
    });
    drop(runtime);
    tokio.block_on(async {
        from.kill().await;
        to.kill().await;
    });
}

/// A project with an ignored file, whose remote looks like a hosted one and is, to `there`,
/// a repository on this disk.
fn cloneable(home: &Home, there: &Home, below: &str) {
    let folder = home.path().join("project");
    let inside = folder.join(below);
    std::fs::create_dir_all(&inside).expect("the folder");
    let at = home.path().join("lighthouse.git").display().to_string();
    std::fs::write(folder.join(".gitignore"), ".env\n").expect("a file");
    std::fs::write(inside.join("lamp.txt"), "off\n").expect("a file");
    git(&folder, &["init", "--quiet", "--initial-branch=main"]);
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "--quiet", "--message=Start"]);
    git(&folder, &["clone", "--quiet", "--bare", ".", &at]);
    let url = "https://example.invalid/harbour/lighthouse.git";
    git(&folder, &["remote", "add", "origin", url]);
    let config = format!("[url \"file://{at}\"]\n\tinsteadOf = {url}\n");
    let own = there.path().join("home");
    std::fs::create_dir_all(&own).expect("its home");
    std::fs::write(own.join(".gitconfig"), config).expect("its git configuration");
    std::fs::write(inside.join(".env"), "LAMP_KEY=not-a-real-key\n").expect("a file");
}

#[test]
fn a_thread_moves_to_a_server_without_its_project_which_is_cloned_there_first() {
    add_and_move("");
}

#[test]
fn a_project_below_its_repositorys_top_gets_its_ignored_files_there() {
    add_and_move("harbour");
}

/// A move from a project `below` the top of its repository to a machine that does not have it.
fn add_and_move(below: &str) {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (here, there) = (Home::new(), Home::new());
    for (home, name) in [(&here, "Desk"), (&there, "Tower")] {
        named(home, name);
    }
    cloneable(&here, &there, below);
    let (from, to, links) = tokio.block_on(async {
        let from = Server::start(&here, 0).await;
        let to = Server::start(&there, 0).await;
        let mine = from.pair().await;
        let theirs = to.pair().await;
        from.create_project(&here, &mine).await;
        if !below.is_empty() {
            // As git names it, which the subfolder is told by: a Mac's temporary folder is a link.
            let root = here.path().join("project").join(below);
            let root = std::fs::canonicalize(root).expect("the folder");
            let update = json!({"type": "project.update", "commandId": "command-below",
                "projectId": talia_native_testing::PROJECT, "workspaceRoot": root.display().to_string()});
            call(&mine, "projects.mutate", &update).await;
        }
        from.create_thread(&mine, "one", "The lamp").await;
        let code = to.new_pairing_url(&theirs).await;
        let (_, code) = code.split_once("#token=").expect("a code");
        let link = json!({"url": to.origin, "pairingCode": code, "access": "full-access"});
        call(&mine, "peerLinks.link", &link).await;
        let links = [
            to.new_pairing_url(&theirs).await,
            from.new_pairing_url(&mine).await,
        ];
        (from, to, links)
    });
    let store = Store::in_home(&here.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let [tower, desk] = links;
    paired(&mut runtime, &tower);
    let tower = runtime.state.machines.current.clone().expect("Tower");
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    paired(&mut runtime, &desk);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.links_offered())
    });
    until(&mut runtime, "the project's repository", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let projects = &main.view.shell.projects;
            projects.iter().any(|one| one.repository_identity.is_some())
        })
    });

    // The project's page in the settings asks the same, over the settings.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.open_settings(talia_native::app::settings::Page::Projects);
        main.open_project_page(talia_native_testing::PROJECT);
    });
    settle(&mut runtime);
    // The server's answers still make the page longer, so scroll until the button is there.
    let button = "project-add-elsewhere";
    let mut tries = 0;
    loop {
        runtime.update(|_, tx| tx.scroll_into_view(button));
        settle(&mut runtime);
        let Err(why) = runtime.try_click(button) else {
            break;
        };
        tries += 1;
        assert!(tries < 400, "{why}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    settle(&mut runtime);
    press(&mut runtime, "add-cancel");
    assert!(runtime.find("add-cancel").is_none(), "over the settings");
    runtime.update(|app, _| app.main_mut().expect("the screen").close_settings());

    runtime.update(|app, _| app.main_mut().expect("the screen").ask_move("one"));
    let machine = format!("handoff-machine:{tower}");
    let add = format!("handoff-add:one:{tower}");
    until(&mut runtime, "the other machine's answer", |runtime| {
        runtime.find(&machine).is_some()
    });
    press(&mut runtime, &machine);
    press(&mut runtime, &add);
    let go = format!("add-go:{tower}:1");
    until(&mut runtime, "the ignored files", |runtime| {
        runtime.find("add-file:.env").is_some()
    });
    assert!(!says(&runtime, "not-a-real-key"));
    press(&mut runtime, &go);
    // The app is connected to Tower, so it goes after the thread by itself.
    until(&mut runtime, "the clone and the move", |runtime| {
        let said = notices(runtime);
        assert!(
            !said.iter().any(|one| one.starts_with("Could not")),
            "{said:?}"
        );
        if let Some(handoff) = on_the_open_thread(runtime) {
            assert_ne!(handoff.state, "failed", "{:?}", handoff.last_error);
        }
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id().is_some_and(|id| id != "one"))
    });
    let said = notices(&runtime);
    // What was said here came along, with where it was said.
    assert!(
        said.iter()
            .any(|one| one.starts_with("Added “Lighthouse” to Tower")),
        "{said:?}"
    );
    // The ignored file went into the clone, which is the project's folder there.
    let main = runtime.state.main().expect("the screen");
    let project = main.view.shell.projects.first().expect("the project");
    let folder = std::path::PathBuf::from(&project.workspace_root);
    assert!(folder.starts_with(there.path()), "{folder:?}");
    assert!(folder.ends_with(below), "{folder:?}");
    let env = std::fs::read_to_string(folder.join(".env")).expect("the ignored file");
    assert_eq!(env, "LAMP_KEY=not-a-real-key\n");
    drop(runtime);
    tokio.block_on(async {
        from.kill().await;
        to.kill().await;
    });
}
