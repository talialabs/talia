//! What a person has written is not lost when something else takes the message field.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::{App, Main};
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{Item, Queued, ThreadView};
use talia_native_client::{Action, Event};

use crate::requests::{change, resolve};
use crate::window::{actions, main_of, toast, toasted};
use crate::{scene, settle};

fn with_main(runtime: &mut Runtime<App>, with: impl FnOnce(&mut Main)) {
    runtime.update(|app, _| with(app.main_mut().expect("paired")));
    settle(runtime);
}

/// The server says something else about the thread it shows.
fn server_says(runtime: &mut Runtime<App>, say: impl FnOnce(&mut ThreadView)) {
    with_main(runtime, |main| {
        let mut view = main.view.clone();
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        say(&mut thread);
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
}

/// The server shows `thread` with these messages waiting behind its turn.
pub(crate) fn queue(runtime: &mut Runtime<App>, thread: &str, waiting: &[(&str, &str)]) {
    server_says(runtime, |view| {
        thread.clone_into(&mut view.id);
        let queued = waiting.iter().map(|(run, text)| Queued {
            run: (*run).to_owned(),
            message: String::new(),
            text: (*text).to_owned(),
            attachments: 0,
            editable: true,
        });
        view.queued = queued.collect::<Vec<_>>().into();
    });
}

/// The agent's question of the scene "question" arrives.
fn ask(runtime: &mut Runtime<App>) {
    let asked: Arc<Item> = {
        let other = scene("question");
        let thread = main_of(&other).thread().expect("a thread");
        let found = thread.items.iter().find(|item| item.id == "limit");
        Arc::clone(found.expect("the question"))
    };
    server_says(runtime, |view| {
        let mut items = view.items.to_vec();
        items.push(asked);
        view.items = items.into();
    });
}

fn written(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

#[test]
fn a_message_that_comes_back_waits_with_the_thread_while_a_question_has_the_field() {
    let mut runtime = scene("question");
    with_main(&mut runtime, |main| {
        main.heard(Event::NotSent {
            thread: "t1".into(),
            message: Outgoing {
                text: "Check the lamp".into(),
                ..Outgoing::default()
            },
            reason: "Not connected.".into(),
            maybe_arrived: false,
        });
    });
    assert_eq!(written(&runtime), "");
    press(&mut runtime, "choice:1");
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "Check the lamp");
}

#[test]
fn an_open_quote_comment_is_kept_before_a_question_takes_the_field() {
    let mut runtime = scene("cite-comment");
    press(&mut runtime, "citation-comment");
    for letter in ["z", "z"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    }
    settle(&mut runtime);
    ask(&mut runtime);
    assert!(runtime.find("citation").is_none());
    assert_eq!(written(&runtime), "");
    change(&mut runtime, "limit", resolve);
    let words = written(&runtime);
    assert!(words.contains("zz"), "{words}");
}

#[test]
fn each_thread_keeps_its_own_edit_of_a_queued_message() {
    let mut runtime = scene("cite");
    queue(&mut runtime, "t1", &[("r1", "first")]);
    with_main(&mut runtime, |main| main.edit_queued("r1"));
    typed(&mut runtime, "!");
    assert_eq!(written(&runtime), "first!");
    press(&mut runtime, "t4/card");
    queue(&mut runtime, "t4", &[("r2", "other")]);
    with_main(&mut runtime, |main| main.edit_queued("r2"));
    typed(&mut runtime, "?");
    assert_eq!(written(&runtime), "other?");
    press(&mut runtime, "t1/card");
    queue(&mut runtime, "t1", &[("r1", "first")]);
    assert_eq!(main_of(&runtime).editing_queued(), Some("r1"));
    assert_eq!(written(&runtime), "first!");
    press(&mut runtime, "t4/card");
    queue(&mut runtime, "t4", &[("r2", "other")]);
    assert_eq!(written(&runtime), "other?");
}

#[test]
fn an_edit_that_ends_under_a_question_leaves_the_answer_alone() {
    let mut runtime = scene("cite");
    typed(&mut runtime, "mine");
    queue(&mut runtime, "t1", &[("r1", "first")]);
    with_main(&mut runtime, |main| main.edit_queued("r1"));
    ask(&mut runtime);
    typed(&mut runtime, "800 m");
    // The message starts from somewhere else.
    queue(&mut runtime, "t1", &[]);
    assert_eq!(main_of(&runtime).editing_queued(), None);
    assert_eq!(written(&runtime), "800 m");
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "mine\n\n800 m");
}

#[test]
fn words_typed_while_an_edit_is_saved_stay() {
    let mut runtime = scene("cite");
    typed(&mut runtime, "mine");
    queue(&mut runtime, "t1", &[("r1", "first")]);
    with_main(&mut runtime, |main| main.edit_queued("r1"));
    typed(&mut runtime, "!");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let number = actions(&runtime).iter().rev().find_map(|one| match one {
        Action::Call { number, .. } => Some(*number),
        _ => None,
    });
    let number = number.expect("the edit is sent");
    typed(&mut runtime, "?");
    with_main(&mut runtime, |main| {
        main.heard(Event::Answered {
            number,
            answer: Ok(json!({ "sequence": 1 })),
        });
    });
    assert_eq!(written(&runtime), "first!?");
    assert_eq!(main_of(&runtime).editing_queued(), Some("r1"));
    let said = main_of(&runtime).notice.as_deref();
    assert_eq!(
        said,
        Some("The earlier edit was saved. Review your newer changes and save again.")
    );
}

#[test]
fn a_queued_message_does_not_take_side_into_its_thread() {
    let mut runtime = scene("cite");
    queue(&mut runtime, "t1", &[("r1", "first")]);
    with_main(&mut runtime, |main| main.edit_queued("r1"));
    let mut all = KeyEvent::from(Key::Text("a".to_owned()));
    all.mods.cmd = true;
    runtime.click("message");
    runtime.key(all);
    // Not `typed`, whose click would take the selection away.
    for letter in "/side why".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert_eq!(written(&runtime), "/side why");
    runtime.update(|app, tx| app.main_mut().expect("paired").send(tx));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).editing_queued(), Some("r1"));
    let why = "A queued message can't move to a side chat. Remove /side or /btw to save it.";
    assert_eq!(toasted(&runtime), toast("Queued message not updated", why));
}

#[test]
fn a_long_paste_that_became_a_file_says_how_to_keep_it_in_the_words() {
    let mut runtime = scene("cite");
    with_main(&mut runtime, |main| {
        main.paste_text(&"x".repeat(100_000), true);
    });
    let keys = if cfg!(target_os = "macos") {
        "\u{2318}\u{21e7}V"
    } else {
        "Ctrl+Shift+V"
    };
    let why = format!("Use {keys} to keep a large paste inline. 97.7 KB");
    let title = "Large paste attached as pasted-text.txt";
    assert_eq!(toasted(&runtime), toast(title, &why));
}
