//! Pictures and files beside the answer to a question: where they are attached, what goes with the
//! answer, and where they are when it does not go.

use std::collections::BTreeMap;
use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main};
use talia_native_client::answering::Attached;
use talia_native_client::send::Picture;
use talia_native_client::thread::{Item, Kind, Status};
use talia_native_client::{Action, Event, Refusal, Store};

use crate::forks::side_faults::{ASIDE, asked, hear, hear_of, request, side_scene, waits};
use crate::many::{answer, calls};
use crate::providers::sized;
use crate::requests::{ANSWER, change, resolve};
use crate::threads::{ask_delete, say_to};
use crate::window::{actions, main_of};
use crate::{scene, settle, stands};

const ADDRESS: &str = "attachments.createUploadUrl";

fn with_main<T>(runtime: &mut Runtime<App>, with: impl FnOnce(&mut Main) -> T) -> T {
    let mut done = None;
    runtime.update(|app, _| done = Some(with(app.main_mut().expect("paired"))));
    settle(runtime);
    done.expect("the update ran")
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    stands(runtime);
    runtime.click(key);
    settle(runtime);
}

fn picture(name: &str) -> Picture {
    Picture::new(name, b"\x89PNG\r\n\x1a\n".to_vec()).expect("a picture")
}

/// Where the answer in the pill has its files.
fn beside(runtime: &Runtime<App>) -> String {
    main_of(runtime)
        .answer_files()
        .expect("an answer that takes files")
}

fn attach_picture(runtime: &mut Runtime<App>, to: &str, name: &str) {
    with_main(runtime, |main| main.attach_to(to, picture(name)));
}

fn attach_file(runtime: &mut Runtime<App>, to: &str, name: &str) {
    with_main(runtime, |main| {
        main.attach_file_to(to, name, b"two readings".to_vec());
    });
}

/// The server takes the file that was attached last, as `id`.
fn uploaded(runtime: &mut Runtime<App>, id: &str) {
    let (number, _) = calls(runtime, ADDRESS)
        .pop()
        .expect("an address is asked for");
    let address = json!({"attachmentId": id, "relativeUrl": "/api/attachments/upload/t.s"});
    answer(runtime, number, Ok(address));
    let number = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Upload { number, .. } => Some(*number),
        _ => None,
    });
    answer(runtime, number.expect("the bytes go"), Ok(Value::Null));
}

/// The answers that were sent: the words, and what goes with them.
fn sent(runtime: &Runtime<App>) -> Vec<(String, BTreeMap<String, Attached>)> {
    let of = |action: &Action| match action {
        Action::Answer {
            answers, attached, ..
        } => Some((Value::Object(answers.clone()).to_string(), attached.clone())),
        _ => None,
    };
    actions(runtime).iter().filter_map(of).collect()
}

/// The names of what is kept under this key.
fn names(runtime: &Runtime<App>, key: &str) -> Vec<String> {
    let main = main_of(runtime);
    let pictures = main.pictures_for(key).iter().map(|one| one.name.clone());
    let files = main.files_for(key).iter().map(|one| one.name.clone());
    pictures.chain(files).collect()
}

fn refuse(runtime: &mut Runtime<App>, thread: &str, request: &str, why: &str) {
    not_answered(runtime, (thread, request), why, false);
}

/// The connection ended before the server's word.
fn unknown(runtime: &mut Runtime<App>, thread: &str, request: &str) {
    not_answered(runtime, (thread, request), "The connection ended.", true);
}

fn not_answered(
    runtime: &mut Runtime<App>,
    (thread, request): (&str, &str),
    why: &str,
    maybe_arrived: bool,
) {
    let event = Event::NotAnswered {
        thread: thread.to_owned(),
        request: request.to_owned(),
        feedback: None,
        reason: why.to_owned(),
        maybe_arrived,
    };
    with_main(runtime, |main| main.heard(event));
}

#[test]
fn files_go_with_the_question_they_were_attached_to() {
    let mut runtime = scene("question");
    let first = beside(&runtime);
    attach_picture(&mut runtime, &first, "lamp.png");
    // A picture alone is an answer, and the message has none of it.
    assert!(names(&runtime, "t1").is_empty());
    press(&mut runtime, "answer");
    let second = beside(&runtime);
    assert_ne!(first, second);
    assert!(names(&runtime, &second).is_empty());
    attach_file(&mut runtime, &second, "log.txt");
    // Not before the server has the file.
    press(&mut runtime, "answer");
    assert!(sent(&runtime).is_empty());
    uploaded(&mut runtime, "upload-1");
    press(&mut runtime, "answer");

    let all = sent(&runtime);
    let [(_, attached)] = all.as_slice() else {
        panic!("{all:?}");
    };
    assert_eq!(attached["limit"].pictures[0].name, "lamp.png");
    assert!(attached["limit"].files.is_empty());
    assert_eq!(attached["stations"].files[0].name, "log.txt");
    // Once it was answered nothing of it is left, here or in the message.
    change(&mut runtime, "limit", resolve);
    taken(&mut runtime);
    for key in [first.as_str(), second.as_str(), "t1"] {
        assert!(names(&runtime, key).is_empty(), "{key}");
    }
}

#[test]
fn an_answer_that_was_refused_has_its_files_again() {
    let mut runtime = scene("question");
    let first = beside(&runtime);
    attach_file(&mut runtime, &first, "log.txt");
    uploaded(&mut runtime, "upload-1");
    press(&mut runtime, "answer");
    press(&mut runtime, "choice:0");
    press(&mut runtime, "answer");
    assert_eq!(sent(&runtime).len(), 1);
    refuse(
        &mut runtime,
        "t1",
        "which",
        "Attachment 'log.txt' is no longer available.",
    );
    assert_eq!(names(&runtime, &first), ["log.txt"]);
    // The server has it no longer: the answer waits until it is sent up again.
    press(&mut runtime, "answer");
    assert_eq!(sent(&runtime).len(), 1);
    let tag = main_of(&runtime).files_for(&first)[0].tag;
    with_main(&mut runtime, |main| main.retry_file(&first, tag));
    uploaded(&mut runtime, "upload-2");
    press(&mut runtime, "answer");
    assert_eq!(sent(&runtime).len(), 2);
}

/// The server says that it has the answer.
fn taken(runtime: &mut Runtime<App>) {
    let event = Event::Taken {
        request: "which".to_owned(),
    };
    with_main(runtime, |main| main.heard(event));
}

/// The question's card is closed, with these files in its answer.
fn close(runtime: &mut Runtime<App>, files: &[Value]) {
    close_with(runtime, files, &[]);
}

/// The same, with these words in its answer.
fn close_with(runtime: &mut Runtime<App>, files: &[Value], words: &[&str]) {
    with_main(runtime, |main| {
        let mut view = main.view.clone();
        let mut thread = view.thread.as_deref().expect("a thread").clone();
        let close = |one: &Arc<Item>| {
            let mut one = (**one).clone();
            if one.id == "limit" {
                one.status = Status::Done;
                if let Kind::Question(asked) = &mut one.kind {
                    asked.files = files.to_vec();
                    let given = words
                        .iter()
                        .map(|one| ("Which?".to_owned(), (*one).to_owned()));
                    asked.given = given.collect();
                }
            }
            Arc::new(one)
        };
        thread.items = thread.items.iter().map(close).collect::<Vec<_>>().into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
}

/// Answers both questions with a picture and sends them.
fn answered_with(runtime: &mut Runtime<App>, name: &str) -> String {
    let first = beside(runtime);
    attach_picture(runtime, &first, name);
    press(runtime, "answer");
    press(runtime, "choice:0");
    press(runtime, "answer");
    assert_eq!(sent(runtime).len(), 1);
    first
}

#[test]
fn files_whose_answer_came_too_late_are_with_the_message() {
    let mut runtime = scene("question");
    let first = answered_with(&mut runtime, "lamp.png");
    // Answered elsewhere, or stopped. The server says of ours what became of it.
    change(&mut runtime, "limit", resolve);
    close(&mut runtime, &[]);
    assert!(names(&runtime, "t1").is_empty());
    refuse(&mut runtime, "t1", "which", "It is closed.");
    assert!(names(&runtime, &first).is_empty());
    assert_eq!(names(&runtime, "t1"), ["lamp.png"]);
}

#[test]
fn files_that_arrived_before_the_connection_ended_are_not_kept() {
    // That the question does not wait any more is said first, and its answer after that. The
    // connection ends before the two, between them, or after them.
    for ends in 0..3 {
        for (file, left) in [("lamp.png", &[][..]), ("fog.png", &["lamp.png"][..])] {
            let mut runtime = scene("question");
            let first = answered_with(&mut runtime, "lamp.png");
            for step in 0..3 {
                if step == ends {
                    unknown(&mut runtime, "t1", "which");
                }
                match step {
                    0 => change(&mut runtime, "limit", resolve),
                    1 => close(&mut runtime, &[json!({"name": file})]),
                    _ => {}
                }
                if step == 0 {
                    assert!(names(&runtime, "t1").is_empty(), "{ends}");
                }
            }
            assert!(names(&runtime, &first).is_empty(), "{ends}");
            assert_eq!(names(&runtime, "t1"), left, "{ends}");
        }
    }
}

#[test]
fn files_of_a_side_chat_that_arrived_before_the_connection_ended_are_not_kept() {
    let mut runtime = side_scene("tools");
    let mut question = asked(&[("station", ["Fog", "Tides"])]);
    question["status"] = json!("waiting");
    hear(&mut runtime, std::slice::from_ref(&question), &waits());
    let key = main_of(&runtime).side_files(ASIDE);
    attach_picture(&mut runtime, &key, "lamp.png");
    press(&mut runtime, "side-answer");
    assert_eq!(sent(&runtime).len(), 1);
    unknown(&mut runtime, ASIDE, "ask");
    assert_eq!(names(&runtime, &key), ["lamp.png"]);
    let resolved = json!([request("ask", "user_input", "resolved")]);
    hear(&mut runtime, std::slice::from_ref(&question), &resolved);
    assert!(names(&runtime, ASIDE).is_empty());
    question["status"] = json!("completed");
    question["questionAnswer"] = json!({"requestId": "ask", "answers": {"station": ""},
        "attachmentsByQuestionId": {"station": [{"type": "image", "id": "a", "name": "lamp.png",
            "mimeType": "image/png", "sizeBytes": 8}]}});
    hear(&mut runtime, &[question], &resolved);
    for key in [key.as_str(), ASIDE] {
        assert!(names(&runtime, key).is_empty(), "{key}");
    }
}

#[test]
fn half_an_answer_is_not_taken_for_one_that_begins_with_it() {
    let mut runtime = scene("question");
    runtime.click(ANSWER);
    for letter in ["2", "0"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    }
    settle(&mut runtime);
    // Another window picks "200 m".
    close(&mut runtime, &[]);
    change(&mut runtime, "limit", resolve);
    assert_eq!(main_of(&runtime).draft_words(), "20");
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn words_whose_answer_came_too_late_are_with_the_message() {
    // What the closed card says, what becomes of ours, and what is in the message then.
    let refused = |runtime: &mut Runtime<App>| refuse(runtime, "t1", "which", "It is closed.");
    let ended = |runtime: &mut Runtime<App>| unknown(runtime, "t1", "which");
    type Word = fn(&mut Runtime<App>);
    let cases: [(&[&str], Word, &str); 5] = [
        (&[], refused, "800 m"),
        (&["800 m"], refused, "800 m"),
        (&[], ended, "800 m"),
        (&["800 m"], ended, ""),
        (&[], taken, ""),
    ];
    for (given, word, left) in cases {
        let mut runtime = scene("question");
        runtime.click(ANSWER);
        write(&mut runtime, "800 m");
        press(&mut runtime, "answer");
        press(&mut runtime, "choice:0");
        press(&mut runtime, "answer");
        assert_eq!(sent(&runtime).len(), 1);
        change(&mut runtime, "limit", resolve);
        close_with(&mut runtime, &[], given);
        assert_eq!(main_of(&runtime).draft_words(), "");
        word(&mut runtime);
        assert_eq!(main_of(&runtime).draft_words(), left, "{given:?}");
    }
}

#[test]
fn words_for_a_subagent_are_with_the_message_of_the_thread_they_were_written_in() {
    let mut runtime = scene("pill-question-below");
    runtime.click(ANSWER);
    write(&mut runtime, "The older one");
    press(&mut runtime, "answer");
    assert_eq!(sent(&runtime).len(), 1);
    // The question closes, and another thread is opened before the server's word.
    let id = "request-oil-question";
    let mut closed = asked(&[("gauge", ["The gauge", "The stick"])]);
    closed["requestId"] = json!(id);
    closed["status"] = json!("cancelled");
    let requests = json!([request(id, "user_input", "cancelled")]);
    hear_of(&mut runtime, "oil-thread", &[closed], &requests);
    assert!(main_of(&runtime).ask().is_none());
    with_main(&mut runtime, |main| main.open_thread("t4"));
    refuse(&mut runtime, "oil-thread", id, "It is closed.");
    assert_eq!(main_of(&runtime).draft_words(), "");
    with_main(&mut runtime, |main| main.open_thread("t1"));
    assert_eq!(main_of(&runtime).draft_words(), "The older one");
}

#[test]
fn words_of_a_side_chat_whose_answer_came_too_late_are_with_its_message() {
    let mut runtime = side_scene("tools");
    let question = [asked(&[("station", ["Fog", "Tides"])])];
    hear(&mut runtime, &question, &waits());
    press(&mut runtime, &format!("side-field-{ASIDE}"));
    write(&mut runtime, "Buoys");
    press(&mut runtime, "side-answer");
    assert_eq!(sent(&runtime).len(), 1);
    hear(&mut runtime, &[], &json!([]));
    let words = |runtime: &mut Runtime<App>| {
        with_main(runtime, |main| {
            main.side_field(ASIDE)
                .expect("a side chat")
                .text
                .to_string()
        })
    };
    assert_eq!(words(&mut runtime), "");
    refuse(&mut runtime, ASIDE, "ask", "It is closed.");
    assert_eq!(words(&mut runtime), "Buoys");
}

#[test]
fn a_quit_does_not_lose_files_that_are_on_their_way() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let mut runtime = scene("question");
    with_main(&mut runtime, |main| {
        main.keep_unsent_of(&store, "server", true);
    });
    let first = answered_with(&mut runtime, "lamp.png");
    with_main(&mut runtime, Main::flush_unsent);
    drop(runtime);
    let mut runtime = scene("question");
    with_main(&mut runtime, |main| {
        main.keep_unsent_of(&store, "server", true);
    });
    change(&mut runtime, "limit", |_| {});
    assert_eq!(names(&runtime, &first), ["lamp.png"]);
    // It had arrived all the same, which the first news after a start says at once.
    close(&mut runtime, &[json!({"name": "lamp.png"})]);
    change(&mut runtime, "limit", resolve);
    assert!(names(&runtime, &first).is_empty());
    assert!(names(&runtime, "t1").is_empty());
}

#[test]
fn a_file_that_was_not_uploaded_holds_the_answer_until_it_is_removed() {
    let mut runtime = scene("question");
    let first = beside(&runtime);
    attach_file(&mut runtime, &first, "log.txt");
    let (number, _) = calls(&runtime, ADDRESS).pop().expect("an address");
    let refused = Refusal {
        tag: String::new(),
        text: "The disk is full.".to_owned(),
    };
    answer(&mut runtime, number, Err(refused));
    let index = |runtime: &Runtime<App>| main_of(runtime).ask().expect("a question").index;
    press(&mut runtime, "answer");
    assert_eq!(index(&runtime), 0);
    let tag = main_of(&runtime).files_for(&first)[0].tag;
    press(&mut runtime, &format!("remove-file-{tag}"));
    // Then there is no answer at all.
    press(&mut runtime, "answer");
    assert_eq!(index(&runtime), 0);
}

#[test]
fn files_go_with_a_choice_and_with_several() {
    let mut runtime = scene("question");
    let first = beside(&runtime);
    attach_picture(&mut runtime, &first, "lamp.png");
    // Words make way for a choice, and what is attached does not.
    runtime.click(ANSWER);
    write(&mut runtime, "800 m");
    with_main(&mut runtime, |main| {
        main.pick("200 m", 0);
        main.pick("500 m", 0);
        assert_eq!(main.pictures_for(&first).len(), 1);
        main.advance();
    });
    assert_eq!(main_of(&runtime).draft_words(), "800 m");
    let second = beside(&runtime);
    attach_file(&mut runtime, &second, "log.txt");
    press(&mut runtime, "choice:0");
    press(&mut runtime, "choice:1");
    uploaded(&mut runtime, "upload-1");
    press(&mut runtime, "answer");

    let all = sent(&runtime);
    let [(words, attached)] = all.as_slice() else {
        panic!("{all:?}");
    };
    let words: Value = serde_json::from_str(words).expect("the answers");
    assert_eq!(
        words,
        json!({"limit": "500 m", "stations": ["Fog", "Tides"]})
    );
    assert_eq!(attached["limit"].pictures[0].name, "lamp.png");
    assert_eq!(attached["stations"].files[0].name, "log.txt");
    assert!(names(&runtime, "t1").is_empty());
}

#[test]
fn a_choice_waits_for_a_file_that_is_on_its_way() {
    let mut runtime = scene("question");
    let first = beside(&runtime);
    attach_file(&mut runtime, &first, "log.txt");
    let index = |runtime: &Runtime<App>| main_of(runtime).ask().expect("a question").index;
    // As a digit, or the moment after a press, goes on.
    with_main(&mut runtime, |main| {
        main.pick("200 m", 0);
        main.advance();
    });
    assert_eq!(index(&runtime), 0);
    let chosen = main_of(&runtime).answer().expect("an answer");
    assert_eq!(chosen.selected, ["200 m"]);
    uploaded(&mut runtime, "upload-1");
    press(&mut runtime, "answer");
    assert_eq!(index(&runtime), 1);
    assert_eq!(names(&runtime, &first), ["log.txt"]);
}

#[test]
fn a_choice_in_a_side_chat_takes_its_files_along() {
    let mut runtime = side_scene("tools");
    let question = [asked(&[("station", ["Fog", "Tides"])])];
    hear(&mut runtime, &question, &waits());
    let key = main_of(&runtime).side_files(ASIDE);
    attach_picture(&mut runtime, &key, "lamp.png");
    with_main(&mut runtime, |main| {
        main.side_pick(ASIDE, "Fog", 0);
        main.side_advance(ASIDE);
    });
    let all = sent(&runtime);
    let [(words, attached)] = all.as_slice() else {
        panic!("{all:?}");
    };
    assert_eq!(words, r#"{"station":"Fog"}"#);
    assert_eq!(attached["station"].pictures[0].name, "lamp.png");
    assert!(names(&runtime, ASIDE).is_empty());
}

/// The question of a subagent, answered in the pill of the thread above with a choice and a
/// picture, and closed before the server's word.
fn subagent_answered() -> Runtime<App> {
    let mut runtime = scene("pill-question-below");
    let key = beside(&runtime);
    attach_picture(&mut runtime, &key, "lamp.png");
    with_main(&mut runtime, |main| {
        main.pick("The gauge", 0);
        main.advance();
    });
    let all = sent(&runtime);
    let [(words, attached)] = all.as_slice() else {
        panic!("{all:?}");
    };
    assert_eq!(words, r#"{"gauge":"The gauge"}"#);
    assert_eq!(attached["gauge"].pictures[0].name, "lamp.png");
    let mut closed = asked(&[("gauge", ["The gauge", "The stick"])]);
    closed["requestId"] = json!(OIL);
    closed["status"] = json!("cancelled");
    let requests = json!([request(OIL, "user_input", "cancelled")]);
    hear_of(&mut runtime, "oil-thread", &[closed], &requests);
    runtime
}

const OIL: &str = "request-oil-question";

#[test]
fn files_for_a_subagent_do_not_come_back_to_a_thread_that_is_gone() {
    let mut runtime = subagent_answered();
    refuse(&mut runtime, "oil-thread", OIL, "It is closed.");
    assert_eq!(names(&runtime, "t1"), ["lamp.png"]);

    let mut runtime = subagent_answered();
    ask_delete(&mut runtime, "t1");
    say_to(&mut runtime, "delete-confirm");
    crate::threads::answer(
        &mut runtime,
        "orchestration.dispatchCommand",
        Ok(json!({"sequence": 1})),
    );
    refuse(&mut runtime, "oil-thread", OIL, "It is closed.");
    assert!(names(&runtime, "t1").is_empty());
}

#[test]
fn files_are_with_the_message_when_the_question_is_answered_elsewhere() {
    let mut runtime = scene("question");
    let first = beside(&runtime);
    attach_picture(&mut runtime, &first, "lamp.png");
    attach_file(&mut runtime, &first, "log.txt");
    change(&mut runtime, "limit", resolve);
    assert!(names(&runtime, &first).is_empty());
    assert_eq!(names(&runtime, "t1"), ["lamp.png", "log.txt"]);
    // The upload that was under way ends there, and so does what was chosen for the answer.
    uploaded(&mut runtime, "upload-1");
    assert!(main_of(&runtime).files_ready_of("t1"));
    attach_picture(&mut runtime, &first, "late.png");
    assert_eq!(names(&runtime, "t1"), ["lamp.png", "late.png", "log.txt"]);
}

#[test]
fn a_dismissed_question_takes_its_files_along() {
    let mut runtime = scene("question");
    change(&mut runtime, "limit", |kind| {
        if let Kind::Question(asked) = kind {
            asked.message = true;
        }
    });
    let first = beside(&runtime);
    attach_picture(&mut runtime, &first, "lamp.png");
    press(&mut runtime, "dismiss");
    change(&mut runtime, "limit", resolve);
    assert!(names(&runtime, &first).is_empty());
    assert!(names(&runtime, "t1").is_empty());
}

#[test]
fn a_question_of_choices_alone_takes_no_files() {
    let mut runtime = scene("question");
    change(&mut runtime, "limit", |kind| {
        if let Kind::Question(asked) = kind {
            asked.questions[0].allow_custom_answer = Some(false);
        }
    });
    assert_eq!(main_of(&runtime).answer_files(), None);
    assert!(runtime.find("answer-attach").is_none());
}

#[test]
fn the_limit_counts_the_files_of_all_answers() {
    let mut runtime = scene("question");
    let first = beside(&runtime);
    for _ in 0..99 {
        attach_picture(&mut runtime, &first, "lamp.png");
    }
    // So many leave the button in sight.
    press(&mut runtime, "answer");
    let second = beside(&runtime);
    for _ in 0..3 {
        attach_picture(&mut runtime, &second, "fog.png");
    }
    assert_eq!(names(&runtime, &second).len(), 1);
}

#[test]
fn many_files_leave_the_button_in_sight_in_a_low_window() {
    let mut runtime = sized("question", (1000.0, 600.0));
    let first = beside(&runtime);
    for _ in 0..30 {
        attach_picture(&mut runtime, &first, "lamp.png");
    }
    press(&mut runtime, "answer");
    assert_ne!(beside(&runtime), first);

    let mut runtime = sized("question-files-side", (1000.0, 600.0));
    let key = main_of(&runtime).side_files("aside");
    for _ in 0..30 {
        attach_picture(&mut runtime, &key, "lamp.png");
    }
    uploaded(&mut runtime, "upload-1");
    press(&mut runtime, "side-answer");
    assert_ne!(main_of(&runtime).side_files("aside"), key);
}

#[test]
fn files_of_an_answer_are_there_again_after_a_quit() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let keep = |runtime: &mut Runtime<App>| {
        with_main(runtime, |main| main.keep_unsent_of(&store, "server", true));
    };
    // There, and gone when the app starts again.
    for waits in [true, false] {
        let mut runtime = scene("question");
        keep(&mut runtime);
        let first = beside(&runtime);
        if waits {
            attach_picture(&mut runtime, &first, "lamp.png");
        }
        with_main(&mut runtime, Main::flush_unsent);
        drop(runtime);
        let mut runtime = scene("question");
        if !waits {
            change(&mut runtime, "limit", resolve);
        }
        keep(&mut runtime);
        change(&mut runtime, "limit", |_| {});
        let (there, not) = if waits {
            (first.as_str(), "t1")
        } else {
            ("t1", first.as_str())
        };
        assert_eq!(names(&runtime, there), ["lamp.png"]);
        assert!(names(&runtime, not).is_empty());
    }
}

#[test]
fn the_answer_of_a_side_chat_has_files_of_its_own() {
    let mut runtime = side_scene("tools");
    attach_picture(&mut runtime, ASIDE, "before.png");
    let question = [asked(&[("station", ["Fog", "Tides"])])];
    hear(&mut runtime, &question, &waits());
    let key = main_of(&runtime).side_files(ASIDE);
    assert_ne!(key, ASIDE);
    attach_picture(&mut runtime, &key, "lamp.png");
    press(&mut runtime, "side-answer");
    let all = sent(&runtime);
    let [(_, attached)] = all.as_slice() else {
        panic!("{all:?}");
    };
    assert_eq!(attached["station"].pictures[0].name, "lamp.png");
    // Refused: it is beside the answer again. Gone: it is with the message that was written before.
    refuse(&mut runtime, ASIDE, "ask", "Not connected.");
    assert_eq!(names(&runtime, &key), ["lamp.png"]);
    hear(&mut runtime, &[], &json!([]));
    assert_eq!(main_of(&runtime).side_files(ASIDE), ASIDE);
    assert_eq!(names(&runtime, ASIDE), ["lamp.png", "before.png"]);
}
