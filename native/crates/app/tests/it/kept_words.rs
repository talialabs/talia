//! What a person has written is not lost when something else takes the message field.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::{App, Main};
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{Item, Kind, Queued, ThreadView};
use talia_native_client::{Action, Event, Store};

use crate::requests::{ANSWER, change, open_question, resolve};
use crate::window::{actions, main_of, toast, toasted};
use crate::{scene, settle, stands};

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
            attachments: Vec::new(),
            editable: true,
            held: false,
            joins: None,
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
    types_in(runtime, "message", words);
}

fn types_in(runtime: &mut Runtime<App>, field: &str, words: &str) {
    runtime.click(field);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    stands(runtime);
    runtime.click(key);
    settle(runtime);
}

#[test]
fn a_message_that_comes_back_is_in_its_field_while_a_question_waits() {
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
    assert_eq!(written(&runtime), "Check the lamp");
    press(&mut runtime, "choice:1");
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "Check the lamp");
}

const SET_ASIDE: &str = "Your typed text was set aside";
const MOVED: &str = "It is in the message field now.";

/// What stands in the answer's own field.
fn answer(runtime: &Runtime<App>) -> String {
    main_of(runtime).answer_field.text.to_string()
}

/// Typed as the answer.
fn answers(runtime: &mut Runtime<App>, words: &str) {
    types_in(runtime, ANSWER, words);
}

/// Of the scene "question", where the message "Also" was being written.
fn asked_over_a_message() -> Runtime<App> {
    let mut runtime = scene("question");
    change(&mut runtime, "limit", resolve);
    typed(&mut runtime, "Also");
    change(&mut runtime, "limit", |kind| {
        if let Kind::Question(asked) = kind {
            asked.waiting.pending = true;
        }
    });
    open_question(&mut runtime);
    assert_eq!(written(&runtime), "Also");
    runtime
}

#[test]
fn half_an_answer_goes_to_the_message_when_a_choice_is_clicked() {
    let mut runtime = asked_over_a_message();
    answers(&mut runtime, " 800 m ");
    press(&mut runtime, "choice:0");
    assert_eq!(answer(&runtime), "");
    assert_eq!(written(&runtime), "Also\n\n800 m");
    let chosen = main_of(&runtime).answer().expect("an answer");
    assert_eq!(chosen.selected, ["200 m"]);
    assert_eq!(toasted(&runtime), toast(SET_ASIDE, MOVED));
    press(&mut runtime, "answer");
    // The second question takes several choices.
    answers(&mut runtime, "wind");
    press(&mut runtime, "choice:0");
    press(&mut runtime, "choice:1");
    let chosen = main_of(&runtime).answer().expect("an answer");
    assert_eq!(chosen.selected.len(), 2);
    // In another thread and back, all of it waits.
    press(&mut runtime, "t4/card");
    assert_eq!(written(&runtime), "");
    press(&mut runtime, "t1/card");
    change(&mut runtime, "limit", |_| {});
    assert_eq!(answer(&runtime), "");
    // The message was being written a moment ago, on this clock, and what asks waits closed.
    open_question(&mut runtime);
    press(&mut runtime, "answer");
    assert!(matches!(
        actions(&runtime).last(),
        Some(Action::Answer { .. })
    ));
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "Also\n\n800 m\n\nwind");
}

#[test]
fn half_an_answer_goes_to_the_message_when_a_digit_chooses() {
    let mut runtime = scene("question");
    answers(&mut runtime, "800 m");
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Text("2".to_owned())));
    settle(&mut runtime);
    let chosen = main_of(&runtime).answer().expect("an answer");
    assert_eq!(chosen.selected, ["500 m"]);
    assert_eq!(written(&runtime), "800 m");
    assert_eq!(toasted(&runtime), toast(SET_ASIDE, MOVED));
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "800 m");
}

/// Answered on another device: the words of all its questions come back, in their order.
#[test]
fn the_words_of_every_question_come_back_when_it_is_answered_elsewhere() {
    for back in [false, true] {
        let mut runtime = asked_over_a_message();
        answers(&mut runtime, "800 m");
        press(&mut runtime, "answer");
        answers(&mut runtime, "wind");
        if back {
            press(&mut runtime, "previous");
            answers(&mut runtime, "!");
        }
        change(&mut runtime, "limit", resolve);
        let first = if back { "800 m!" } else { "800 m" };
        assert_eq!(written(&runtime), format!("Also\n\n{first}\n\nwind"));
    }
}

/// Nor twice, where the question is no longer in the part of the thread that is loaded.
#[test]
fn half_an_answer_comes_back_once_when_its_question_is_gone_from_the_thread() {
    let mut runtime = asked_over_a_message();
    answers(&mut runtime, "800 m");
    press(&mut runtime, "t4/card");
    press(&mut runtime, "t1/card");
    change(&mut runtime, "limit", |_| {});
    assert_eq!(answer(&runtime), "800 m");
    server_says(&mut runtime, |view| {
        let items = view.items.iter().filter(|item| item.id != "limit");
        view.items = items.cloned().collect::<Vec<_>>().into();
    });
    assert_eq!(written(&runtime), "Also\n\n800 m");
}

/// Half an answer goes into the message, not into the queued one that is being edited, whose edit
/// ends when it starts, as in the web app.
#[test]
fn half_an_answer_over_an_edit_of_a_queued_message_goes_to_the_message() {
    let mut runtime = scene("cite");
    queue(&mut runtime, "t1", &[("r1", "first")]);
    with_main(&mut runtime, |main| main.edit_queued("r1"));
    typed(&mut runtime, "!");
    ask(&mut runtime);
    open_question(&mut runtime);
    answers(&mut runtime, "800 m");
    press(&mut runtime, "choice:0");
    assert_eq!(written(&runtime), "first!");
    // The message starts from somewhere else.
    queue(&mut runtime, "t1", &[]);
    assert_eq!(main_of(&runtime).editing_queued(), None);
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "800 m");
}

/// Nothing is said, and nothing changes, where nothing was typed.
#[test]
fn a_choice_with_an_empty_field_leaves_the_message_as_it_was() {
    let mut runtime = asked_over_a_message();
    let before = toasted(&runtime);
    press(&mut runtime, "choice:0");
    press(&mut runtime, "choice:1");
    assert_eq!(toasted(&runtime), before);
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "Also");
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
    open_question(&mut runtime);
    answers(&mut runtime, "800 m");
    // The message starts from somewhere else.
    queue(&mut runtime, "t1", &[]);
    assert_eq!(main_of(&runtime).editing_queued(), None);
    assert_eq!(answer(&runtime), "800 m");
    assert_eq!(written(&runtime), "mine");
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

/// Keeps what is written on this screen in `store`, after bringing back what is there.
fn kept_in(runtime: &mut Runtime<App>, store: &Store) {
    with_main(runtime, |main| main.keep_unsent_of(store, "server", true));
}

/// What a quit does.
fn quit(mut runtime: Runtime<App>) {
    with_main(&mut runtime, Main::flush_unsent);
}

#[test]
fn half_an_answer_is_there_again_after_a_quit() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let mut runtime = asked_over_a_message();
    kept_in(&mut runtime, &store);
    press(&mut runtime, "choice:1");
    press(&mut runtime, "answer");
    answers(&mut runtime, "the one in the west");
    quit(runtime);

    // The new app hears of the question only after it has read its files.
    let mut runtime = scene("light");
    kept_in(&mut runtime, &store);
    assert_eq!(written(&runtime), "Also");
    ask(&mut runtime);
    open_question(&mut runtime);
    assert_eq!(answer(&runtime), "the one in the west");
    press(&mut runtime, "previous");
    let first = main_of(&runtime).answer().expect("an answer");
    assert_eq!(first.selected, ["500 m"]);
    // Another quit, with the first question in front.
    quit(runtime);
    let mut runtime = scene("light");
    kept_in(&mut runtime, &store);
    ask(&mut runtime);
    open_question(&mut runtime);
    let first = main_of(&runtime).answer().expect("an answer");
    assert_eq!(first.selected, ["500 m"]);
    // A row of this conversation has the key of the button.
    let all = runtime.elements();
    let next = all
        .iter()
        .find(|one| one.path.ends_with("own-answer/answer"));
    let next = next.expect("the button to the next question").path.clone();
    press(&mut runtime, &next);
    assert_eq!(answer(&runtime), "the one in the west");
    change(&mut runtime, "limit", resolve);
    assert_eq!(written(&runtime), "Also\n\nthe one in the west");
}

#[test]
fn half_an_answer_whose_question_went_while_the_app_was_closed_is_in_the_message() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let mut runtime = asked_over_a_message();
    kept_in(&mut runtime, &store);
    answers(&mut runtime, "800 m");
    quit(runtime);
    let mut runtime = scene("light");
    kept_in(&mut runtime, &store);
    server_says(&mut runtime, |_| ());
    assert_eq!(written(&runtime), "Also\n\n800 m");
}

#[test]
fn half_an_answer_in_a_side_chat_is_there_again_after_a_quit() {
    use crate::forks::side_faults::{ASIDE, asked, hear, side_scene, waits};
    let words = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
        chat.field.text.clone()
    };
    let question = [asked(&[
        ("station", ["Fog", "Tides"]),
        ("time", ["Day", "Night"]),
    ])];
    let begun = |store: &Store| {
        let mut runtime = side_scene("tools");
        kept_in(&mut runtime, store);
        runtime
    };
    for goes in [false, true] {
        let home = tempfile::tempdir().expect("a folder");
        let store = Store::new(home.path().join("app"));
        let mut runtime = begun(&store);
        hear(&mut runtime, &question, &waits());
        press(&mut runtime, "side-choice:1");
        press(&mut runtime, "side-answer");
        press(&mut runtime, &format!("side-field-{ASIDE}"));
        for letter in "at dusk".chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        settle(&mut runtime);
        quit(runtime);

        let mut runtime = begun(&store);
        if goes {
            hear(&mut runtime, &[], &json!([]));
            assert!(main_of(&runtime).side_asked(ASIDE).is_none());
        } else {
            hear(&mut runtime, &question, &waits());
            assert_eq!(
                main_of(&runtime).side_asked(ASIDE).expect("asked").1.index,
                1
            );
        }
        assert_eq!(words(&runtime), "at dusk", "gone: {goes}");
    }
}
