//! What is added to the message while the field holds something else (the answer to the agent's
//! question, or a queued message's words) goes to the thread's own draft, apart from the field.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::diff_scenes;
use talia_native_client::send::Outgoing;
use talia_native_client::thread::Queued;
use talia_native_client::{Action, Event};

use crate::diff_comments::{comment, says};
use crate::requests::{change, resolve};
use crate::window::{actions, main_of};
use crate::{beside, enter, scene, settle};

const CHIP: &str = "](t3-context://v1/review-comment/";

/// A scene with the diff open beside its thread, and the keyboard in the conversation's field.
fn with_diff(name: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    runtime.update(|app, _| diff_scenes::opened(app));
    settle(&mut runtime);
    to_field(&mut runtime);
    runtime
}

/// The diff has a pane of its own: a comment in it takes the keyboard there.
fn to_field(runtime: &mut Runtime<App>) {
    runtime.click("message");
    settle(runtime);
}

fn main_do(runtime: &mut Runtime<App>, run: impl FnOnce(&mut talia_native::app::Main)) {
    runtime.update(|app, _| run(app.main_mut().expect("the main screen")));
    settle(runtime);
}

/// The same at the conversation: the diff beside it is a pane of its own, with the keyboard.
fn talk_do(runtime: &mut Runtime<App>, run: impl FnOnce(&mut talia_native::app::Main)) {
    main_do(runtime, |main| {
        let talk = main.talk_pane();
        main.in_pane(talk, run).expect("the conversation");
    });
}

fn draft(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, talia_native::app::Main::draft_words)
}

/// The comment is kept: its card and the tray show it, the person is told, the field is as it was.
/// Then the keyboard goes back to the field.
fn assert_kept(runtime: &mut Runtime<App>, field: &str) {
    assert_eq!(draft(runtime), field);
    assert!(says(runtime, "Why 900?"), "the card stays");
    assert!(says(runtime, "1 comment added to the composer"));
    assert!(says(runtime, "Added to your message"));
    to_field(runtime);
}

/// The message goes with the comment's record.
fn sends_the_record(runtime: &mut Runtime<App>) {
    to_field(runtime);
    enter(runtime, "please");
    settle(runtime);
    let sent: Option<&Outgoing> = actions(runtime).iter().rev().find_map(|one| match one {
        Action::Send { message, .. } => Some(message),
        _ => None,
    });
    let sent = sent.expect("a message");
    assert!(sent.text.contains(CHIP), "{}", sent.text);
    let context = sent.context.as_ref().expect("context");
    assert_eq!(context["records"][0]["text"], "Why 900?", "{context}");
}

#[test]
fn a_comment_made_while_a_question_waits_outlives_a_choice() {
    let mut runtime = with_diff("question");
    comment(&mut runtime, "Why 900?");
    assert_kept(&mut runtime, "");

    talk_do(&mut runtime, |main| {
        main.pick("200 m", 0);
        main.advance();
        main.pick("Fog", 0);
        main.advance();
    });
    change(&mut runtime, "limit", resolve);
    assert!(draft(&runtime).contains(CHIP), "{}", draft(&runtime));
    sends_the_record(&mut runtime);
}

#[test]
fn a_typed_answer_is_sent_without_the_comment_which_stays_for_the_message() {
    let mut runtime = with_diff("question");
    comment(&mut runtime, "Why 900?");
    runtime.click("message");
    enter(&mut runtime, "700");
    settle(&mut runtime);
    main_do(&mut runtime, |main| {
        main.pick("Fog", 0);
        main.advance();
    });
    let answer = actions(&runtime).iter().find_map(|one| match one {
        Action::Answer { answers, .. } => Some(format!("{answers:?}")),
        _ => None,
    });
    let answer = answer.expect("an answer");
    assert!(
        answer.contains("700") && !answer.contains("t3-context"),
        "{answer}"
    );
    change(&mut runtime, "limit", resolve);
    assert!(draft(&runtime).contains(CHIP), "{}", draft(&runtime));
    sends_the_record(&mut runtime);
}

#[test]
fn the_bin_takes_a_kept_comment_out_of_the_draft() {
    let mut runtime = with_diff("question");
    comment(&mut runtime, "Why 900?");
    runtime.click("comment-delete:review-comment_comment-1");
    settle(&mut runtime);
    assert!(!says(&runtime, "Why 900?"));
    change(&mut runtime, "limit", resolve);
    assert_eq!(draft(&runtime), "");
}

/// The queue scene with its second message's words in the field, and a comment made then.
fn editing() -> (Runtime<App>, String) {
    let mut runtime = with_diff("queue");
    let run = main_of(&runtime).thread().expect("a thread").queued[1]
        .run
        .clone();
    talk_do(&mut runtime, |main| main.edit_queued(&run));
    let words = draft(&runtime);
    assert!(!words.is_empty());
    comment(&mut runtime, "Why 900?");
    assert_kept(&mut runtime, &words);
    (runtime, words)
}

#[test]
fn a_comment_made_while_a_queued_message_is_edited_stays_when_the_edit_is_cancelled() {
    let (mut runtime, _) = editing();
    talk_do(&mut runtime, |main| main.cancel_queued_edit());
    assert!(draft(&runtime).contains(CHIP), "{}", draft(&runtime));
    sends_the_record(&mut runtime);
}

#[test]
fn a_comment_made_while_a_queued_message_is_edited_stays_when_the_edit_is_saved() {
    let (mut runtime, words) = editing();
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::End));
    enter(&mut runtime, " now");
    settle(&mut runtime);
    let (id, payload) = actions(&runtime)
        .iter()
        .rev()
        .find_map(|one| match one {
            Action::Call { number, call } => Some((*number, call.payload.clone())),
            _ => None,
        })
        .expect("the edit");
    assert_eq!(payload["type"], "queued-run.edit");
    assert_eq!(payload["text"], format!("{words} now"));
    main_do(&mut runtime, |main| {
        main.heard(talia_native_client::Event::Answered {
            number: id,
            answer: Ok(serde_json::Value::Null),
        });
    });
    assert!(draft(&runtime).contains(CHIP), "{}", draft(&runtime));
    sends_the_record(&mut runtime);
}

/// The agent's question of the `question` scene comes up in the open thread.
fn ask(runtime: &mut Runtime<App>) {
    let other = scene("question");
    let items = &main_of(&other).thread().expect("a thread").items;
    let question = items.iter().find(|one| one.id == "limit");
    let question = Arc::clone(question.expect("the question"));
    main_do(runtime, |main| {
        let mut view = main.view.clone();
        let thread = Arc::make_mut(view.thread.as_mut().expect("a thread"));
        let mut items = thread.items.to_vec();
        items.push(question);
        thread.items = items.into();
        main.show_at_once(view);
    });
}

/// The question is answered somewhere else, and the field is the message's again.
fn answered(runtime: &mut Runtime<App>) -> String {
    change(runtime, "limit", resolve);
    draft(runtime)
}

#[test]
fn a_task_of_a_pull_request_waits_for_the_message_while_a_question_waits() {
    let mut runtime = scene("pull-fix");
    ask(&mut runtime);
    runtime.click("pull-card-fix");
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "");
    assert!(says(&runtime, "Added to your message"));
    let words = answered(&mut runtime);
    assert!(words.contains("Fix the actionable findings"), "{words}");
    assert!(words.contains(CHIP), "{words}");
}

#[test]
fn a_side_chat_added_while_a_question_waits_goes_to_the_message() {
    let mut runtime = scene("question");
    main_do(&mut runtime, |main| main.add_to_chat("t2"));
    assert_eq!(draft(&runtime), "");
    assert!(says(&runtime, "Added to your message"));
    let words = answered(&mut runtime);
    assert!(words.contains("](t3-context://"), "{words}");
}

#[test]
fn terminal_output_added_while_a_queued_message_is_edited_goes_to_the_message() {
    let mut runtime = scene("terminal");
    crate::terminal::answer(&mut runtime);
    to_field(&mut runtime);
    main_do(&mut runtime, |main| {
        let thread = Arc::make_mut(main.view.thread.as_mut().expect("a thread"));
        thread.queued = vec![Queued {
            run: "queued".into(),
            text: "Later.".into(),
            attachments: 0,
            editable: true,
        }]
        .into();
    });
    // Edited at the conversation, then added from the terminal below it, which has the keyboard.
    runtime.click("edit-queued");
    settle(&mut runtime);
    let talk = main_of(&runtime).pane();
    assert_eq!(draft(&runtime), "Later.");
    runtime.click("screen:term-1");
    settle(&mut runtime);
    assert_ne!(main_of(&runtime).pane(), talk);
    main_do(&mut runtime, |main| {
        main.terminal_select_all("term-1");
        assert!(main.terminal_add_to_chat("term-1"));
    });
    assert!(says(&runtime, "Added to your message"));
    runtime.click("message");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pane(), talk);
    assert_eq!(draft(&runtime), "Later.");
    main_do(&mut runtime, |main| main.cancel_queued_edit());
    let main = main_of(&runtime);
    let words = main.draft_words();
    assert!(words.contains("](t3-context://v1/terminal/"), "{words}");
    assert_eq!(main.context_records(&words).len(), 1);
}

#[test]
fn a_message_that_comes_back_while_a_question_waits_is_not_put_into_the_answer() {
    let mut runtime = scene("question");
    let text = "[#52](t3-context://v1/review-comment/pr-52) as said".to_owned();
    main_do(&mut runtime, |main| main.heard(not_sent("t1", &text)));
    assert_eq!(draft(&runtime), "");
    assert_eq!(answered(&mut runtime), text);
}

/// The server's word that a message of `thread` did not reach it.
fn not_sent(thread: &str, text: &str) -> Event {
    Event::NotSent {
        thread: thread.to_owned(),
        message: Outgoing {
            text: text.to_owned(),
            ..Outgoing::default()
        },
        reason: "No.".to_owned(),
        maybe_arrived: false,
    }
}

#[test]
fn with_split_panes_what_is_added_goes_to_the_thread_that_was_meant() {
    let mut runtime = scene("question");
    let mut split = KeyEvent::from(Key::Command('\\'));
    split.mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    runtime.key(split);
    settle(&mut runtime);
    let beside = main_of(&runtime).pane();
    main_do(&mut runtime, |main| main.open_thread("t2"));
    // The conversation, its diff, and the other thread.
    assert_eq!(main_of(&runtime).panes().len(), 3);
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
    main_do(&mut runtime, |main| main.draft.insert("beside"));

    // Its thread's words come back while the other pane has the keyboard.
    main_do(&mut runtime, |main| {
        main.heard(not_sent("t1", "sent before"))
    });
    assert_eq!(draft(&runtime), "beside");

    main_do(&mut runtime, |main| main.open_thread("t1"));
    assert_ne!(main_of(&runtime).pane(), beside);
    runtime.update(|app, _| diff_scenes::opened(app));
    settle(&mut runtime);
    comment(&mut runtime, "Why 900?");
    assert_kept(&mut runtime, "");
    let words = answered(&mut runtime);
    assert!(words.starts_with("sent before"), "{words}");
    assert!(words.contains(CHIP), "{words}");
    main_do(&mut runtime, |main| main.open_thread("t2"));
    assert_eq!(draft(&runtime), "beside");
}
