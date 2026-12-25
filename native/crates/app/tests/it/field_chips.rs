//! A file chosen with `@` and a skill chosen with `$` are one chip each in the message field:
//! what is read, kept and sent stays the source text.

use std::sync::Arc;

use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime, clipboard};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native_client::{Action, Event};

use crate::window::{actions, main_of};
use crate::{scene, settle};

const FILE: &str = "[signal.rs](src/signal.rs)";

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn command(runtime: &mut Runtime<App>, letter: &str) {
    let mut event = KeyEvent::from(Key::Text(letter.to_owned()));
    event.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    runtime.key(event);
    settle(runtime);
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The field as it is drawn: a chip is its label.
fn drawn(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.to_string()
}

/// The field as it is kept and sent.
fn written(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

fn chips(runtime: &Runtime<App>) -> usize {
    main_of(runtime).draft.pills().count()
}

/// The server answers the newest file search with `path`.
fn found(runtime: &mut Runtime<App>, path: &str) {
    let number = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "projects.searchEntries" => {
                Some(*number)
            }
            _ => None,
        })
        .expect("a search");
    let answer = Ok(json!({"entries": [{"path": path, "kind": "file"}]}));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

/// "Look at " and the file chosen with `@`, with the caret after the space behind the chip.
fn with_file() -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.click("message");
    typed(&mut runtime, "Look at @src/sig");
    // One search at a time: the first answers the first letters, the second all of them.
    found(&mut runtime, "src/other.rs");
    found(&mut runtime, "src/signal.rs");
    key(&mut runtime, Key::Enter);
    assert_eq!(written(&runtime), format!("Look at {FILE} "));
    assert_eq!(drawn(&runtime), "Look at signal.rs ");
    assert_eq!(chips(&runtime), 1);
    runtime
}

fn sent(runtime: &Runtime<App>) -> String {
    let message = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Send { message, .. } => Some(message.text.clone()),
            _ => None,
        });
    message.expect("a sent message")
}

#[test]
fn a_chosen_file_is_one_chip_and_is_sent_as_its_link() {
    let mut runtime = with_file();
    typed(&mut runtime, "now");
    key(&mut runtime, Key::Enter);
    assert_eq!(sent(&runtime), format!("Look at {FILE} now"));
}

#[test]
fn a_chosen_skill_is_one_chip_and_is_sent_as_its_name() {
    let mut runtime = scene("tools");
    runtime.click("message");
    typed(&mut runtime, "Use $tide");
    key(&mut runtime, Key::Tab);
    assert_eq!(written(&runtime), "Use $tide-tables ");
    assert_eq!(chips(&runtime), 1);
    assert!(!drawn(&runtime).contains('$'), "{}", drawn(&runtime));
    typed(&mut runtime, "today");
    key(&mut runtime, Key::Enter);
    assert_eq!(sent(&runtime), "Use $tide-tables today");
}

#[test]
fn backspace_takes_the_whole_chip_and_undo_brings_the_chip_back() {
    let mut runtime = with_file();
    key(&mut runtime, Key::Backspace);
    key(&mut runtime, Key::Backspace);
    assert_eq!(written(&runtime), "Look at ");
    assert_eq!(chips(&runtime), 0);
    command(&mut runtime, "z");
    assert_eq!(written(&runtime), format!("Look at {FILE} "));
    assert_eq!(chips(&runtime), 1);
}

#[test]
fn the_arrows_step_over_a_chip() {
    let mut runtime = with_file();
    key(&mut runtime, Key::Left);
    key(&mut runtime, Key::Left);
    typed(&mut runtime, "<");
    key(&mut runtime, Key::Right);
    typed(&mut runtime, ">");
    assert_eq!(written(&runtime), format!("Look at <{FILE}> "));
    assert_eq!(chips(&runtime), 1);
}

#[test]
fn a_copied_or_cut_chip_gives_its_source_and_is_a_chip_again_where_pasted() {
    let mut runtime = with_file();
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    command(&mut runtime, "a");
    command(&mut runtime, "c");
    let copied = board.text().expect("a copy").to_string();
    assert_eq!(copied, format!("Look at {FILE} "));
    command(&mut runtime, "a");
    command(&mut runtime, "x");
    assert_eq!(written(&runtime), "");
    let cut = board.text().expect("a cut").to_string();
    assert_eq!(cut, copied);
    command(&mut runtime, "v");
    // The system answers the read of the clipboard when it likes.
    for read in runtime.take_clipboard_read_requests() {
        runtime.complete_clipboard_read(read.id, ClipboardContent::new(cut.as_str()));
    }
    settle(&mut runtime);
    assert_eq!(written(&runtime), copied);
    assert_eq!(chips(&runtime), 1);
}

#[test]
fn a_kept_draft_comes_back_with_its_chips() {
    let mut runtime = with_file();
    let open = |runtime: &mut Runtime<App>, thread: &'static str| {
        runtime.update(move |app, _| app.main_mut().expect("paired").open_thread(thread));
        settle(runtime);
    };
    open(&mut runtime, "t4");
    assert_eq!(written(&runtime), "");
    open(&mut runtime, "t1");
    assert_eq!(written(&runtime), format!("Look at {FILE} "));
    assert_eq!(drawn(&runtime), "Look at signal.rs ");
    assert_eq!(chips(&runtime), 1);
}

#[test]
fn a_queued_message_under_edit_has_chips_and_keeps_its_words() {
    let mut runtime = scene("queue");
    let words = format!("Read {FILE} first");
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = Arc::make_mut(main.view.thread.as_mut().expect("a thread"));
    let mut queued = thread.queued.to_vec();
    let run = queued[1].run.clone();
    queued[1].text = words.clone();
    thread.queued = queued.into();
    main.edit_queued(&run);
    settle(&mut runtime);
    assert_eq!(chips(&runtime), 1);
    assert_eq!(drawn(&runtime), "Read signal.rs first");
    runtime.click("message");
    key(&mut runtime, Key::End);
    typed(&mut runtime, " now");
    key(&mut runtime, Key::Enter);
    let Some(Action::Call { call, .. }) = actions(&runtime).last() else {
        panic!("{:?}", actions(&runtime));
    };
    assert_eq!(call.payload["type"], "queued-run.edit");
    assert_eq!(call.payload["text"], format!("{words} now"));
}

/// A side chat that was just made, with the keyboard in its field.
fn in_side_chat() -> (Runtime<App>, String) {
    let mut runtime = crate::forks::side_command::offered();
    runtime.click("message");
    crate::enter(&mut runtime, "/side one");
    settle(&mut runtime);
    let (number, payload) = crate::forks::asked(&runtime);
    crate::forks::answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    let child = payload["targetThreadId"]
        .as_str()
        .expect("an id")
        .to_owned();
    crate::forks::side_command::list(&mut runtime, &child);
    runtime.click(&format!("side-field-{child}"));
    (runtime, child)
}

#[test]
fn the_lists_open_in_a_side_chats_field_too() {
    let (mut runtime, child) = in_side_chat();
    typed(&mut runtime, "/");
    assert!(runtime.find("suggestion:slash:model").is_some());
    assert!(runtime.find("suggestion:slash:side").is_none());
    typed(&mut runtime, "rev");
    key(&mut runtime, Key::Enter);
    let written = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(&child).expect("the side chat");
        chat.field.text.to_string()
    };
    assert_eq!(written(&runtime), "/review ");
    assert!(runtime.find("suggestions").is_none());
    typed(&mut runtime, "@src/sig");
    found(&mut runtime, "src/other.rs");
    found(&mut runtime, "src/signal.rs");
    runtime.click("suggestion:path:src/signal.rs");
    settle(&mut runtime);
    typed(&mut runtime, "too");
    assert_eq!(written(&runtime), "/review signal.rs too");
    assert_eq!(main_of(&runtime).draft_words(), "");
}

#[test]
fn a_list_closed_in_one_field_stays_closed_after_a_visit_to_the_other() {
    let (mut runtime, child) = in_side_chat();
    runtime.click("message");
    typed(&mut runtime, "/rev");
    key(&mut runtime, Key::Escape);
    runtime.click(&format!("side-field-{child}"));
    typed(&mut runtime, "/");
    assert!(runtime.find("suggestions").is_some());
    runtime.click("message");
    typed(&mut runtime, "i");
    assert!(runtime.find("suggestions").is_none());
}

#[test]
fn a_side_chats_field_has_chips_and_sends_the_source() {
    let (mut runtime, child) = in_side_chat();
    typed(&mut runtime, &format!("Read {FILE} now"));
    let kept = main_of(&runtime).side_chat(&child).expect("the side chat");
    assert_eq!(kept.field.text.to_string(), "Read signal.rs now");
    assert_eq!(kept.field.pills().count(), 1);
    key(&mut runtime, Key::Enter);
    assert_eq!(sent(&runtime), format!("Read {FILE} now"));
}

/// A press on the chip that the field `key` begins with.
fn press_first_chip(runtime: &mut Runtime<App>, key: &str) {
    runtime.frame(crate::FRAME);
    let input = format!("{key}/scroll/input");
    let field = { runtime.elements().into_iter() }
        .find(|one| one.path.ends_with(&input))
        .expect("the field")
        .rect;
    let [x, y] = [field[0] + 24.0, field[1] + field[3] * 0.4];
    runtime.pointer_move(x, y);
    runtime.frame(crate::FRAME);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn shown_file(runtime: &Runtime<App>) -> Option<String> {
    match main_of(runtime).surface() {
        Some(Surface::File(path)) => Some(path.clone()),
        _ => None,
    }
}

#[test]
fn a_press_on_a_files_chip_opens_the_file() {
    let mut runtime = scene("tools");
    runtime.click("message");
    typed(&mut runtime, "@src/sig");
    found(&mut runtime, "src/other.rs");
    found(&mut runtime, "src/signal.rs");
    key(&mut runtime, Key::Enter);
    typed(&mut runtime, "now");
    assert_eq!(shown_file(&runtime), None);
    press_first_chip(&mut runtime, "message");
    assert_eq!(shown_file(&runtime).as_deref(), Some("src/signal.rs"));
    // The words and the chip stay as they were.
    // The file beside has the keyboard now.
    let words = crate::beside::talk(&runtime, talia_native::app::Main::draft_words);
    assert_eq!(words, format!("{FILE} now"));
    let kept = crate::beside::talk(&runtime, |main| main.draft.pills().count());
    assert_eq!(kept, 1);
}

#[test]
fn a_press_on_a_skills_chip_opens_no_file() {
    let mut runtime = scene("tools");
    runtime.click("message");
    typed(&mut runtime, "$tide");
    key(&mut runtime, Key::Tab);
    press_first_chip(&mut runtime, "message");
    assert_eq!(shown_file(&runtime), None);
}

const CITED: &str = "[Assistant quote](t3-citation://v1/environment/t1/source?text=Hi&start=0&end=2\
    &prefix=&suffix=&comment=Delete%20it)";

#[test]
fn a_pasted_quote_of_another_program_shows_its_comment_and_our_own_stays_a_chip() {
    let mut runtime = scene("tools");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.click("message");
    // As a person: some words first, so that the field surely has the keyboard.
    typed(&mut runtime, "x");
    key(&mut runtime, Key::Backspace);
    board.set_text(CITED);
    command(&mut runtime, "v");
    for read in runtime.take_clipboard_read_requests() {
        runtime.complete_clipboard_read(read.id, ClipboardContent::new(CITED));
    }
    settle(&mut runtime);
    assert_eq!(chips(&runtime), 0);
    assert_eq!(written(&runtime), "Hi\nComment: Delete it");

    // A chip of the app's own: a queued message's quote, under edit.
    let mut runtime = scene("queue");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = Arc::make_mut(main.view.thread.as_mut().expect("a thread"));
    let mut queued = thread.queued.to_vec();
    let run = queued[1].run.clone();
    queued[1].text = CITED.to_owned();
    thread.queued = queued.into();
    main.edit_queued(&run);
    settle(&mut runtime);
    assert_eq!(chips(&runtime), 1);
    runtime.click("message");
    command(&mut runtime, "a");
    command(&mut runtime, "x");
    let cut = board.text().expect("a cut").to_string();
    command(&mut runtime, "v");
    for read in runtime.take_clipboard_read_requests() {
        runtime.complete_clipboard_read(read.id, ClipboardContent::new(cut.as_str()));
    }
    settle(&mut runtime);
    assert_eq!(chips(&runtime), 1);
    assert_eq!(written(&runtime), CITED);
}

/// The pointer, pressed and let go `times` in a row, `right` of where the field's words begin.
fn click_field(runtime: &mut Runtime<App>, right: f32, times: u8) {
    runtime.frame(crate::FRAME);
    let field = { runtime.elements().into_iter() }
        .find(|one| one.path.ends_with("message/scroll/input"))
        .expect("the field")
        .rect;
    let [x, y] = [field[0] + right, field[1] + field[3] * 0.4];
    runtime.pointer_move(x, y);
    runtime.frame(crate::FRAME);
    for _ in 0..times {
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
    }
    settle(runtime);
}

fn talked(runtime: &Runtime<App>) -> String {
    crate::beside::talk(runtime, talia_native::app::Main::draft_words)
}

#[test]
fn the_pointer_on_and_beside_a_chip_leaves_the_field_the_keyboard() {
    for times in [1, 2] {
        let mut runtime = scene("tools");
        runtime.click("message");
        typed(&mut runtime, "@src/sig");
        found(&mut runtime, "src/other.rs");
        found(&mut runtime, "src/signal.rs");
        key(&mut runtime, Key::Enter);
        click_field(&mut runtime, 24.0, times);
        assert_eq!(shown_file(&runtime).as_deref(), Some("src/signal.rs"));
        // Typing goes on in the message, where the caret was.
        typed(&mut runtime, "on");
        assert_eq!(talked(&runtime), format!("{FILE} on"), "{times} press");
    }
    // Right of the words: the caret goes there, and no file is opened.
    let mut runtime = with_file();
    key(&mut runtime, Key::Home);
    click_field(&mut runtime, 300.0, 1);
    assert_eq!(shown_file(&runtime), None);
    typed(&mut runtime, "end");
    assert_eq!(written(&runtime), format!("Look at {FILE} end"));
}
