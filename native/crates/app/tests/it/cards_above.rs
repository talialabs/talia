//! A card that asks for a secret or a link stands above the message field, and what is typed for
//! it is no message. What the user has to do for something that runs opens there by itself.

use std::sync::Arc;

use rune::{Key, PhysicalKeyCode, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native_client::secret::State;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::answer_keys::{done, stroke};
use crate::forks::side_faults::{hear, item, side_scene};
use crate::mcp_sign_in::press;
use crate::window::main_of;
use crate::{scene, settle};

fn path(runtime: &Runtime<App>, holds: &str, end: &str) -> Option<String> {
    let found = runtime.elements().into_iter().find(|element| {
        !element.exiting && element.path.contains(holds) && element.path.ends_with(end)
    });
    found.map(|element| element.path)
}

fn field(runtime: &Runtime<App>) -> Option<String> {
    path(runtime, "/secret/fields/field-0/", "/input")
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(Key::Text(letter.to_string()).into());
    }
    settle(runtime);
}

/// The request is over without an answer, as when the run that waits for it ends.
fn runs_out(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        let items = thread.items.iter().map(|item| {
            let mut item = Item::clone(item);
            if let Kind::Secret(asked) = &mut item.kind
                && asked.open()
            {
                asked.state = State::Ended;
            }
            Arc::new(item)
        });
        thread.items = items.collect();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn a_secret_is_asked_for_over_the_message_field() {
    let mut runtime = scene("secret");
    let typed = field(&runtime).expect("a field");
    assert!(typed.contains("pill:"), "{typed}");
    assert!(path(&runtime, "", "/card-waits").is_some(), "its line");

    // Closed, its line stays there and brings it back.
    press(&mut runtime, "Secret needed");
    assert!(field(&runtime).is_none());
    press(&mut runtime, "Secret needed");
    assert!(field(&runtime).is_some());
}

#[test]
fn what_is_typed_for_a_secret_is_never_a_message() {
    let mut runtime = scene("secret");
    // Beside every field, while the card waits.
    type_in(&mut runtime, "hush");
    assert_eq!(&*main_of(&runtime).draft.text, "");

    // And after the card has gone from under the keyboard.
    runtime.click(&field(&runtime).expect("a field"));
    type_in(&mut runtime, "hush");
    runs_out(&mut runtime);
    assert!(field(&runtime).is_none());
    type_in(&mut runtime, "4471");
    assert_eq!(&*main_of(&runtime).draft.text, "");

    // The message field takes what is typed into it, as ever.
    runtime.click("message");
    type_in(&mut runtime, "Done");
    assert_eq!(&*main_of(&runtime).draft.text, "Done");
}

#[test]
fn a_card_nobody_touched_takes_no_keys_with_it() {
    let mut runtime = scene("secret");
    runs_out(&mut runtime);
    type_in(&mut runtime, "Hi");
    assert_eq!(&*main_of(&runtime).draft.text, "Hi");
}

#[test]
fn a_press_after_a_card_has_gone_gives_the_keys_back() {
    let mut runtime = scene("secret");
    runtime.click(&field(&runtime).expect("a field"));
    runs_out(&mut runtime);
    type_in(&mut runtime, "4471");
    assert_eq!(&*main_of(&runtime).draft.text, "");
    // In the conversation, over the message field and its card.
    press_at(&mut runtime, 700.0, 200.0);
    type_in(&mut runtime, "Hi");
    assert_eq!(&*main_of(&runtime).draft.text, "Hi");
}

/// A press in a conversation, over its field and the card.
fn press_at(runtime: &mut Runtime<App>, x: f32, y: f32) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn side_card(status: &str) -> serde_json::Value {
    let mut card = item(
        "token",
        "secret_request",
        json!({"secretStatus": status, "label": "A token", "reason": "To try it"}),
    );
    card["threadId"] = json!("thread-aside");
    card
}

#[test]
fn leaving_a_side_chats_card_leaves_the_threads_question_answerable() {
    let mut runtime = side_scene("question");
    hear(&mut runtime, &[side_card("pending")], &json!([]));
    runtime.click(&field(&runtime).expect("a field over the side field"));
    press_at(&mut runtime, 500.0, 200.0);
    let before = done(&runtime);
    stroke(&mut runtime, PhysicalKeyCode::Digit1, false);
    assert_ne!(done(&runtime), before);
}

#[test]
fn what_is_typed_for_a_side_chats_secret_is_no_message_of_the_thread() {
    let mut runtime = side_scene("tools");
    let card = |status: &str| {
        let mut card = item(
            "token",
            "secret_request",
            json!({"secretStatus": status, "label": "A token", "reason": "To try it"}),
        );
        card["threadId"] = json!("thread-aside");
        card
    };
    hear(&mut runtime, &[card("pending")], &json!([]));
    runtime.click(&field(&runtime).expect("a field over the side field"));
    type_in(&mut runtime, "hush");
    hear(&mut runtime, &[card("cancelled")], &json!([]));
    assert!(field(&runtime).is_none());
    type_in(&mut runtime, "4471");
    assert_eq!(&*main_of(&runtime).draft.text, "");
}

#[test]
fn what_the_user_has_to_do_opens_once() {
    let mut runtime = scene("action-open");
    let done = |runtime: &Runtime<App>| runtime.find("action-done").is_some();
    assert!(done(&runtime));
    let close = path(&runtime, "pill:", "/pill-line").expect("its line");
    runtime.click(&close);
    settle(&mut runtime);
    assert!(!done(&runtime));
    // Closed by the user, it stays so, also when the thread is said again.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_at_once(main.view.clone());
    });
    settle(&mut runtime);
    assert!(!done(&runtime));
}
