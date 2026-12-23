//! What is put into the message field: a paste.

use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;

use crate::window::main_of;
use crate::{scene, settle};

fn command(key: Key, shift: bool) -> KeyEvent {
    let mut event = KeyEvent::from(key);
    event.mods = Mods {
        cmd: true,
        shift,
        ..Mods::NONE
    };
    event
}

fn field() -> Runtime<App> {
    let mut runtime = scene("tools");
    // No picture is on the clipboard, whatever the machine's own holds.
    runtime.state.clipboard = || None;
    runtime.click("message");
    runtime
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Ctrl or ⌘ with V, and the clipboard's answer.
fn paste(runtime: &mut Runtime<App>, text: &str) {
    runtime.key(command(Key::Command('v'), false));
    settle(runtime);
    let asked = runtime.take_paste_requests();
    let id = asked.first().expect("the clipboard is asked").id;
    runtime.complete_paste(id, Some(ClipboardContent::new(text)));
    settle(runtime);
}

fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.to_string()
}

fn files(runtime: &Runtime<App>) -> Vec<(String, usize)> {
    let files = main_of(runtime).files().iter();
    files
        .map(|file| (file.name.clone(), file.bytes.len()))
        .collect()
}

#[test]
fn a_long_pasted_text_becomes_a_file_of_the_message() {
    let mut runtime = field();
    type_in(&mut runtime, "See ");
    let long = "x".repeat(40_000);
    paste(&mut runtime, &long);
    paste(&mut runtime, &long);
    assert_eq!(draft(&runtime), "See ");
    let names = [("pasted-text.txt", 40_000), ("pasted-text-2.txt", 40_000)];
    let names = names.map(|(name, size)| (name.to_owned(), size));
    assert_eq!(files(&runtime), names);
    assert!(runtime.find("files").is_some());
}

#[test]
fn a_paste_as_plain_text_stays_in_the_message_however_long() {
    let mut runtime = field();
    runtime.key(command(Key::Command('v'), true));
    settle(&mut runtime);
    let asked = runtime.take_clipboard_read_requests();
    let id = asked.first().expect("the clipboard is read").id;
    let long = "x".repeat(40_000);
    runtime.complete_clipboard_read(id, ClipboardContent::new(long.clone()));
    settle(&mut runtime);
    assert_eq!(draft(&runtime), long);
    assert!(files(&runtime).is_empty());
}

#[test]
fn a_text_too_long_for_a_message_is_refused_as_plain_text() {
    let mut runtime = field();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.paste_plain(&"x".repeat(120_001));
    });
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "");
    let notice = main_of(&runtime).notice.clone().expect("it is said");
    assert!(notice.starts_with("Pasted text is too large for this message."));
}

#[test]
fn pasted_lines_go_on_with_the_list_and_the_quote_they_are_pasted_into() {
    let mut runtime = field();
    type_in(&mut runtime, "- ");
    paste(&mut runtime, "one\r\ntwo");
    assert_eq!(draft(&runtime), "- one\n- two");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let end = main.draft.text.len();
        main.draft.set_selection(0, end);
    });
    type_in(&mut runtime, "> ");
    paste(&mut runtime, "one\ntwo");
    assert_eq!(draft(&runtime), "> one\n> two");
    // What is only text is the field's own to paste.
    paste(&mut runtime, " three");
    assert_eq!(draft(&runtime), "> one\n> two three");
}
